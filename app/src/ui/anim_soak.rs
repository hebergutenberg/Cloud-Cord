//! Deterministic multi-hour simulated-clock soak suite for `AlwaysAnimate` across all five animated surfaces
//! (nameplates, avatar decorations, profile effects, animated avatars, and animated emoji) plus GIF picker tiles,
//! memory pressure releases, window visibility/focus churn, full-cache eviction, and forward/backward clock jumps.

use super::{
    avatar_play, full_profile, gif_tiles, image_cache,
    image_retry::{Demand, Failure, Images, MAX_RETRIES, REST_MS, REST_PERMANENT_MS, Retries},
    member_avatars,
    memory_release::{self, Mode as ReleaseMode, Reason, Stage},
    nameplate_animation::Playback,
    nameplates, profile_effects, request_image_in, resolve_inline_emoji,
};
use dc_state::{
    collectibles::AvatarDecoration,
    profile_effects::{AnimationType, EffectLayer, ProfileEffect, ProfileEffectStore},
};
use gpui::{EntityId, Image, ImageFormat, WindowVisibility};
use image::{Rgba, RgbaImage};
use serde_json::json;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::{Duration, Instant},
};

fn ms(value: u64) -> Duration {
    Duration::from_millis(value)
}

fn static_png(width: u32, height: u32, color: [u8; 4]) -> Vec<u8> {
    let img = RgbaImage::from_pixel(width, height, Rgba(color));
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

fn looping_gif(frames: usize, width: u32, height: u32, delay_ms: u32, seed: u8) -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
        encoder
            .set_repeat(image::codecs::gif::Repeat::Infinite)
            .unwrap();
        let encoded = (0..frames).map(|i| {
            image::Frame::from_parts(
                RgbaImage::from_pixel(
                    width,
                    height,
                    Rgba([seed.wrapping_add(i as u8 * 40), 120, 200, 255]),
                ),
                0,
                0,
                image::Delay::from_numer_denom_ms(delay_ms, 1),
            )
        });
        encoder.encode_frames(encoded).unwrap();
    }
    bytes
}

fn make_image(format: ImageFormat, bytes: Vec<u8>) -> Arc<Image> {
    Arc::new(Image::from_bytes(format, bytes))
}

/// Deterministic LCG for reproducible soak event schedules without external RNG crates.
struct Rng(u64);
impl Rng {
    fn next_u64(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0
    }
    fn range(&mut self, upper: u64) -> u64 {
        (self.next_u64() >> 17) % upper
    }
}

fn sample_spec(placement: nameplates::Placement) -> nameplates::Spec {
    nameplates::Spec {
        width: 16,
        height: 8,
        mask_start: 0f32.to_bits(),
        scale: 1f32.to_bits(),
        tint: None,
        hovered: false,
        selected: false,
        placement,
    }
}

fn sample_effect_json(
    sku: u64,
    animation_type: i64,
    src_a: &str,
    src_b: &str,
) -> serde_json::Value {
    json!({
        "sku_id": sku.to_string(),
        "name": "SoakEffect",
        "type": 1,
        "items": [{
            "type": 1,
            "sku_id": sku.to_string(),
            "title": "SoakEffect",
            "description": "deterministic test effect",
            "accessibilityLabel": "soak",
            "animationType": animation_type,
            "thumbnailPreviewSrc": format!("{src_a}?thumb=1"),
            "reducedMotionSrc": format!("{src_a}?still=1"),
            "effects": [
                {
                    "src": src_a,
                    "loop": false,
                    "duration": 2000.0,
                    "start": 0.0,
                    "zIndex": 1
                },
                {
                    "src": src_b,
                    "loop": true,
                    "duration": 3000.0,
                    "start": 1000.0,
                    "loopDelay": 1500.0,
                    "zIndex": 2
                }
            ]
        }]
    })
}

/// Feeds a deterministic full round of frames + `RoundEnd` into every newly spawned GIF tile stream,
/// promoting small infinite-looping tiles to `CachedLoop` cleanly without spawning OS threads.
fn drive_stream_round(
    cache: &mut gif_tiles::Cache,
    senders: &mut Vec<gif_tiles::TestStreamJob>,
    register_visible: &mut impl FnMut(&mut gif_tiles::Cache),
    now: &mut Instant,
    reused: &HashSet<EntityId>,
) {
    let active_jobs = std::mem::take(senders);
    if active_jobs.is_empty() {
        return;
    }
    for round_frame in 0..3u8 {
        for job in &active_jobs {
            let _ = job.sender.try_send(gif_tiles::decoded_frame_for_test(
                ms(80),
                job.size.0,
                job.size.1,
                round_frame * 60,
            ));
        }
        register_visible(cache);
        let work = cache.step_for_test(true, *now, reused);
        senders.extend(work.streams);
        *now += ms(80);
    }
    for job in &active_jobs {
        let _ = job.sender.try_send(gif_tiles::decoded_round_end_for_test());
    }
    register_visible(cache);
    let work = cache.step_for_test(true, *now, reused);
    senders.extend(work.streams);
}

#[test]
fn always_animate_multi_hour_soak_across_all_five_surfaces() {
    // Anchor the simulated `Instant` clock safely after process start using a future base epoch so we can
    // exercise backward jumps below `base` AND backward jumps below `nameplates` epoch without underflow.
    let anchor = Instant::now();
    let base = anchor + Duration::from_secs(7_200);
    let mut sim_now = base;
    let mut sim_ms: u64 = 7_200_000;
    let mut simulated_forward_secs: u64 = 0;

    let mut rng = Rng(0x50A4_2026_1206_0001);

    let member_view = EntityId::from(11u64);
    let chat_view = EntityId::from(12u64);
    let picker_view = EntityId::from(13u64);
    let empty_reused: HashSet<EntityId> = HashSet::new();

    // Shared image / retry / decoded-image state.
    let mut images = Images::default();
    let mut requested: HashSet<String> = HashSet::new();
    let mut tracker: image_cache::Tracker<String> =
        image_cache::Tracker::new(4096, Duration::from_secs(300));

    // Surface caches.
    let mut nameplates = nameplates::Cache::with_epoch(base);
    let mut member_avatars = member_avatars::Cache::default();
    let mut gif_tiles = gif_tiles::Cache::default();
    let mut profile_effects = profile_effects::Cache::default();

    // Fixtures (small valid PNGs & 3-frame infinite-looping 80ms GIFs).
    let np_static_bytes = static_png(16, 8, [220, 80, 90, 255]);
    let np_anim_bytes = looping_gif(3, 16, 8, 80, 10);
    let avatar_static_bytes = static_png(8, 8, [70, 160, 240, 255]);
    let avatar_live_bytes = looping_gif(3, 8, 8, 80, 40);
    let guild_live_bytes = looping_gif(3, 8, 8, 80, 70);
    let deco_static_bytes = static_png(8, 8, [250, 210, 40, 255]);
    let deco_anim_bytes = looping_gif(3, 8, 8, 80, 100);
    let emoji_static_bytes = static_png(8, 8, [80, 230, 120, 255]);
    let emoji_anim_bytes = looping_gif(3, 8, 8, 80, 130);
    let picker_gif_bytes = looping_gif(3, 8, 8, 80, 160);

    // Keys & URLs for all 5 surfaces + picker tiles.
    let np_members: Vec<(u64, u64, nameplates::Placement)> = vec![
        (1, 1001, nameplates::Placement::MemberList),
        (2, 1002, nameplates::Placement::Channel),
        (
            u64::MAX,
            1003,
            nameplates::Placement::Account { light: false },
        ),
    ];
    let np_member_pairs: Vec<(u64, u64)> = np_members.iter().map(|&(u, s, _)| (u, s)).collect();

    let deco = AvatarDecoration {
        sku_id: 4001,
        asset: Some("a_deco_soak".to_owned()),
        expires_at: None,
    };
    let deco_static_key = member_avatars::decoration_static_key(&deco);
    let deco_static_url = deco.asset_url(false, 64);
    let deco_anim_key = member_avatars::decoration_animated_key(&deco);
    let deco_anim_url = deco.asset_url(true, 64);
    let deco_tile_key = "deco-live:member:1:32:round:40:4001";

    let avatar_static_key = "avatar:1".to_owned();
    let avatar_static_url = "https://cdn.discordapp.com/avatars/1/a_hero.png?size=64".to_owned();
    let avatar_live_key = "avatar-live:https://cdn.discordapp.com/avatars/1/a_hero:64".to_owned();
    let avatar_live_url =
        avatar_play::animated_url("https://cdn.discordapp.com/avatars/1/a_hero", 64);
    let guild_live_key = "guild-live:77:a_guild:80".to_owned();
    let guild_live_url =
        "https://cdn.discordapp.com/icons/77/a_guild.webp?size=80&quality=lossless&animated=true"
            .to_owned();

    let emoji_id = 9001u64;
    let emoji_static_key = format!("custom:{emoji_id}");
    let emoji_static_url =
        format!("https://cdn.discordapp.com/emojis/{emoji_id}.webp?size=96&quality=lossless");
    let emoji_anim_key = format!("custom-animated:{emoji_id}");
    let emoji_anim_url =
        format!("https://cdn.discordapp.com/emojis/{emoji_id}.webp?size=96&animated=true");
    let emoji_tile_key = format!("emoji-popout-{emoji_anim_key}");

    let status_emoji_id = 9002u64;
    let status_static_key = format!("custom:{status_emoji_id}");
    let status_static_url =
        format!("https://cdn.discordapp.com/emojis/{status_emoji_id}.webp?size=96");
    let status_anim_key = format!("custom-animated:{status_emoji_id}");
    let status_anim_url =
        format!("https://cdn.discordapp.com/emojis/{status_emoji_id}.webp?size=96&animated=true");

    let picker_visible_key = "gif-result:visible-1".to_owned();
    let picker_offscreen_key = "gif-result:offscreen-2".to_owned();
    let picker_url_1 = "https://media.tenor.com/soak/1.gif".to_owned();
    let picker_url_2 = "https://media.tenor.com/soak/2.gif".to_owned();
    assert!(gif_tiles::keeps_poster_off_screen(&picker_visible_key));
    assert!(gif_tiles::keeps_poster_off_screen(&picker_offscreen_key));

    let persistent_sku = 8001u64;
    let intermittent_sku = 8002u64;
    let pe_src_a = "https://cdn.discordapp.com/media/v1/collectibles-shop/soak_a.png";
    let pe_src_b = "https://cdn.discordapp.com/media/v1/collectibles-shop/soak_b.png";
    let pe_src_c = "https://cdn.discordapp.com/media/v1/collectibles-shop/soak_c.png";
    let pe_src_d = "https://cdn.discordapp.com/media/v1/collectibles-shop/soak_d.png";
    let pe_body_persistent = sample_effect_json(persistent_sku, 1, pe_src_a, pe_src_b);
    let pe_body_intermittent = sample_effect_json(intermittent_sku, 2, pe_src_c, pe_src_d);

    let mut payload_for_key: HashMap<String, (ImageFormat, Vec<u8>)> = HashMap::from([
        (
            avatar_static_key.clone(),
            (ImageFormat::Png, avatar_static_bytes.clone()),
        ),
        (
            avatar_live_key.clone(),
            (ImageFormat::Gif, avatar_live_bytes.clone()),
        ),
        (
            guild_live_key.clone(),
            (ImageFormat::Gif, guild_live_bytes.clone()),
        ),
        (
            deco_static_key.clone(),
            (ImageFormat::Png, deco_static_bytes.clone()),
        ),
        (
            deco_anim_key.clone(),
            (ImageFormat::Gif, deco_anim_bytes.clone()),
        ),
        (
            emoji_static_key.clone(),
            (ImageFormat::Png, emoji_static_bytes.clone()),
        ),
        (
            emoji_anim_key.clone(),
            (ImageFormat::Gif, emoji_anim_bytes.clone()),
        ),
        (
            status_static_key.clone(),
            (ImageFormat::Png, emoji_static_bytes.clone()),
        ),
        (
            status_anim_key.clone(),
            (ImageFormat::Gif, emoji_anim_bytes.clone()),
        ),
        (
            picker_visible_key.clone(),
            (ImageFormat::Gif, picker_gif_bytes.clone()),
        ),
        (
            picker_offscreen_key.clone(),
            (ImageFormat::Gif, picker_gif_bytes.clone()),
        ),
    ]);
    for &(_, sku, _) in &np_members {
        payload_for_key.insert(
            format!("nameplate:{sku}"),
            (ImageFormat::Png, np_static_bytes.clone()),
        );
    }

    // Track `Fade` for profile effect across cycles including backward jumps.
    let mut pe_fade = profile_effects::Fade {
        from: 1.0,
        to: 1.0,
        since: sim_now,
    };

    // Helper: fulfill any pending image demands (including stale `requested` or evicted misses).
    let fulfill_requests = |reqs: Vec<(String, String)>,
                            images: &mut Images,
                            requested: &mut HashSet<String>,
                            nameplates: &mut nameplates::Cache,
                            at_ms: u64,
                            inject_transient_fail: bool| {
        for (key, url) in reqs {
            let mut dispatched = Vec::new();
            request_image_in(
                images,
                requested,
                |req| {
                    if let crate::net::Request::Image { key, url } = req {
                        dispatched.push((key, url));
                    }
                },
                key,
                url,
            );
            for (d_key, d_url) in dispatched {
                if inject_transient_fail {
                    // Exhaust 1..=MAX_RETRIES transient failures, then recover via `online` or rest expiry.
                    for step in 0..MAX_RETRIES {
                        let retry = images
                            .retries
                            .failed(&d_key, Failure::Transient, at_ms, 0.25);
                        assert!(retry.is_some(), "expected retry {step} for {d_key}");
                        assert_eq!(
                            images.retries.resend(&d_key).as_deref(),
                            Some(d_url.as_str())
                        );
                    }
                    assert_eq!(
                        images
                            .retries
                            .failed(&d_key, Failure::Transient, at_ms, 0.25),
                        None
                    );
                    assert!(images.retries.is_resting(&d_key));
                    let _ = images.retries.online(at_ms.saturating_add(1));
                    assert_eq!(
                        images.retries.demand(&d_key, None, at_ms.saturating_add(1)),
                        Demand::Send(d_url.clone())
                    );
                }
                if d_key.starts_with(nameplates::ANIMATION_PREFIX) {
                    assert!(nameplates::animation_arrived(
                        nameplates,
                        &mut images.retries,
                        &d_key,
                        np_anim_bytes.clone(),
                    ));
                } else if let Some((fmt, bytes)) = payload_for_key.get(&d_key) {
                    let img = make_image(*fmt, bytes.clone());
                    images.insert_at(d_key.clone(), img, at_ms);
                    if images.retries.arrived(&d_key) {
                        images.retries.online(at_ms);
                    }
                }
            }
        }
    };

    // Initial seed of static + animated images.
    let mut seed_reqs: Vec<(String, String)> = vec![
        (avatar_static_key.clone(), avatar_static_url.clone()),
        (avatar_live_key.clone(), avatar_live_url.clone()),
        (guild_live_key.clone(), guild_live_url.clone()),
        (deco_static_key.clone(), deco_static_url.clone()),
        (deco_anim_key.clone(), deco_anim_url.clone()),
        (emoji_static_key.clone(), emoji_static_url.clone()),
        (emoji_anim_key.clone(), emoji_anim_url.clone()),
        (status_static_key.clone(), status_static_url.clone()),
        (status_anim_key.clone(), status_anim_url.clone()),
        (picker_visible_key.clone(), picker_url_1.clone()),
        (picker_offscreen_key.clone(), picker_url_2.clone()),
    ];
    for &(_, sku, _) in &np_members {
        seed_reqs.push((
            format!("nameplate:{sku}"),
            format!("https://cdn.discordapp.com/media/v1/collectibles-shop/{sku}/static.png"),
        ));
    }
    fulfill_requests(
        seed_reqs,
        &mut images,
        &mut requested,
        &mut nameplates,
        sim_ms,
        false,
    );

    // Fetch profile effects into store (exercise 1 failed product fetch + recovery first).
    assert!(
        profile_effects
            .store
            .begin_fetch(persistent_sku, sim_ms as f64)
    );
    assert!(
        !profile_effects
            .store
            .fetched(persistent_sku, &json!({}), sim_ms as f64)
    );
    assert!(
        !profile_effects
            .store
            .begin_fetch(persistent_sku, (sim_ms + 30_000) as f64)
    );
    sim_ms += 60_000;
    sim_now += Duration::from_secs(60);
    simulated_forward_secs += 60;
    assert!(
        profile_effects
            .store
            .begin_fetch(persistent_sku, sim_ms as f64)
    );
    assert!(
        profile_effects
            .store
            .fetched(persistent_sku, &pe_body_persistent, sim_ms as f64)
    );
    assert!(
        profile_effects
            .store
            .begin_fetch(intermittent_sku, sim_ms as f64)
    );
    assert!(
        profile_effects
            .store
            .fetched(intermittent_sku, &pe_body_intermittent, sim_ms as f64)
    );

    let mut focus_cycles = 0usize;
    let mut hide_cycles = 0usize;
    let mut moderate_cycles = 0usize;
    let mut critical_cycles = 0usize;
    let mut full_evict_cycles = 0usize;
    let mut forward_jumps = 0usize;
    let mut backward_jumps = 0usize;
    let mut total_nameplate_advances = 0usize;
    let mut total_tile_advances = 0usize;

    let mut filler_seq = 0u64;
    let mut pending_streams: Vec<gif_tiles::TestStreamJob> = Vec::new();
    let mut reduced_motion = false;
    let mut game_mode = false;

    const CYCLES: usize = 360;
    for cycle in 0..CYCLES {
        if cycle % 15 == 0 {
            reduced_motion = !reduced_motion;
        }
        if cycle % 20 == 0 {
            game_mode = !game_mode;
        }

        // Advance simulated clock between cycles (~1 to 5 minutes so 360 cycles spans >12 simulated hours).
        let step_secs = 60 + rng.range(180);
        sim_now += Duration::from_secs(step_secs);
        sim_ms = sim_ms.saturating_add(step_secs * 1_000);
        simulated_forward_secs += step_secs;

        // Every cycle ensures all 5 surfaces are live and advancing under AlwaysAnimate while focused.
        let always = true;
        assert!(avatar_play::should_animate(
            true,
            always,
            reduced_motion,
            true,
            false
        ));
        assert!(avatar_play::should_animate_guild_icon(
            true, true, false, always
        ));
        assert!(member_avatars::should_animate_decoration(
            true,
            true,
            false,
            reduced_motion,
            true,
            always
        ));
        assert!(nameplates::should_animate_nameplate(
            true,
            true,
            reduced_motion,
            false,
            false,
            always
        ));

        // 1) Resolve inline & full-profile animated emoji (verifying static fallback never suppresses primary demand).
        let _ = resolve_inline_emoji(&images, emoji_anim_key.clone(), emoji_anim_url.clone());
        let _ = full_profile::resolve_status_emoji(
            &images,
            status_anim_key.clone(),
            status_anim_url.clone(),
            &status_static_key,
        );
        // Drain any evicted/missing keys for all 5 surfaces and fulfill them (periodically injecting transient failures).
        let mut needed: Vec<(String, String)> = images.take_wants();
        for miss in images.take_misses() {
            if let Some(url) = images.take_evicted_url(&miss) {
                requested.remove(&miss);
                needed.push((miss, url));
            }
        }
        for (key, url) in [
            (&avatar_static_key, &avatar_static_url),
            (&avatar_live_key, &avatar_live_url),
            (&guild_live_key, &guild_live_url),
            (&deco_static_key, &deco_static_url),
            (&deco_anim_key, &deco_anim_url),
            (&emoji_static_key, &emoji_static_url),
            (&emoji_anim_key, &emoji_anim_url),
            (&status_static_key, &status_static_url),
            (&status_anim_key, &status_anim_url),
            (&picker_visible_key, &picker_url_1),
            (&picker_offscreen_key, &picker_url_2),
        ] {
            if images.get_at(key, sim_ms).is_none() {
                needed.push((key.clone(), url.clone()));
            }
        }
        for &(_, sku, _) in &np_members {
            let np_key = format!("nameplate:{sku}");
            if images.get_at(&np_key, sim_ms).is_none() {
                needed.push((
                    np_key,
                    format!(
                        "https://cdn.discordapp.com/media/v1/collectibles-shop/{sku}/static.png"
                    ),
                ));
            }
        }
        let inject_fail = cycle % 19 == 0;
        fulfill_requests(
            needed,
            &mut images,
            &mut requested,
            &mut nameplates,
            sim_ms,
            inject_fail,
        );

        // 2) Paint & drive nameplates until all 3 placements are playing and composed.
        for &(user, sku, placement) in &np_members {
            let static_img = images
                .get_at(&format!("nameplate:{sku}"), sim_ms)
                .expect("nameplate static present")
                .clone();
            nameplates.mark_seen(user, Some(member_view));
            assert!(
                nameplates
                    .paint_at(
                        user,
                        sku,
                        static_img.bytes(),
                        sample_spec(placement),
                        sim_now
                    )
                    .is_some()
            );
        }
        let np_active: Vec<(u64, u64, bool)> = np_members
            .iter()
            .filter(|_| {
                nameplates::should_animate_nameplate(
                    true,
                    true,
                    reduced_motion,
                    false,
                    false,
                    always,
                )
            })
            .map(|&(u, s, _)| (u, s, true))
            .collect();
        for _ in 0..3 {
            for &(user, _, _) in &np_members {
                nameplates.mark_seen(user, Some(member_view));
            }
            let work = nameplates.prepare_at(&np_active, &np_member_pairs, &empty_reused, sim_now);
            if !work.fetch.is_empty() {
                let fetch_reqs: Vec<_> = work
                    .fetch
                    .into_iter()
                    .map(|sku| {
                        (
                            nameplates::animation_key(sku),
                            format!(
                                "https://cdn.discordapp.com/media/v1/collectibles-shop/{sku}/animated"
                            ),
                        )
                    })
                    .collect();
                fulfill_requests(
                    fetch_reqs,
                    &mut images,
                    &mut requested,
                    &mut nameplates,
                    sim_ms,
                    cycle % 23 == 0,
                );
            }
            for (sku, bytes, height) in work.decode {
                nameplates.finish_decode(sku, &bytes, height);
            }
            if nameplates.playing_users().len() == np_members.len() {
                assert!(
                    work.deadline.is_some(),
                    "cycle {cycle}: missing nameplate wake"
                );
                break;
            }
        }
        assert_eq!(
            nameplates.playing_users().len(),
            np_members.len(),
            "cycle {cycle}: nameplates failed to play under AlwaysAnimate"
        );
        // Paint composed animated frames and verify `active_skus()` protects them even after moving from `frames` to `composed`.
        for &(user, sku, placement) in &np_members {
            let static_img = images
                .get_at(&format!("nameplate:{sku}"), sim_ms)
                .unwrap()
                .clone();
            nameplates.paint_at(
                user,
                sku,
                static_img.bytes(),
                sample_spec(placement),
                sim_now,
            );
        }
        assert_eq!(nameplates.composed_count(), np_members.len());
        let active_skus: HashSet<u64> = nameplates.active_skus().collect();
        for &(_, sku, _) in &np_members {
            assert!(
                active_skus.contains(&sku),
                "cycle {cycle}: composed nameplate sku {sku} missing from active_skus"
            );
        }
        // Advance 100 ms and confirm nameplate frame index actually progresses.
        let before_np_idx = nameplates.frozen_index(1).expect("frozen frame index");
        sim_now += ms(100);
        sim_ms += 100;
        for &(user, _, _) in &np_members {
            nameplates.mark_seen(user, Some(member_view));
        }
        let work = nameplates.prepare_at(&np_active, &np_member_pairs, &empty_reused, sim_now);
        let after_np_idx = nameplates
            .frozen_index(1)
            .expect("frozen frame index after tick");
        assert_ne!(
            before_np_idx, after_np_idx,
            "cycle {cycle}: nameplate stalled on frame {before_np_idx}"
        );
        let np_deadline = work.deadline.expect("nameplate wake deadline");
        assert!(
            np_deadline.saturating_duration_since(sim_now) <= Duration::from_secs(1),
            "cycle {cycle}: runaway nameplate deadline"
        );
        total_nameplate_advances += 1;

        // 3) Paint member avatar static composite + decoration composite.
        let avatar_static_img = images.get_at(&avatar_static_key, sim_ms).unwrap().clone();
        let deco_static_img = images.get_at(&deco_static_key, sim_ms).unwrap().clone();
        assert!(member_avatars.paint_for_test(
            1,
            &avatar_static_img,
            Some(&deco_static_img),
            member_avatars::Size::Member,
            sim_now,
        ));

        // 4) Register and advance animated avatars, guild icon, avatar decoration, animated emoji, and GIF picker tile.
        let avatar_live_img = images.get_at(&avatar_live_key, sim_ms).unwrap().clone();
        let guild_live_img = images.get_at(&guild_live_key, sim_ms).unwrap().clone();
        let deco_anim_img = images.get_at(&deco_anim_key, sim_ms).unwrap().clone();
        let emoji_anim_img = images.get_at(&emoji_anim_key, sim_ms).unwrap().clone();
        let status_anim_img = images.get_at(&status_anim_key, sim_ms).unwrap().clone();
        let picker_vis_img = images.get_at(&picker_visible_key, sim_ms).unwrap().clone();
        let picker_off_img = images
            .get_at(&picker_offscreen_key, sim_ms)
            .unwrap()
            .clone();

        // Warm animated avatar when its frame is absent or its Arc pointer changed after eviction.
        if !gif_tiles.has_frame_for(&avatar_live_key, &avatar_live_img, (8, 8), true) {
            let _ = gif_tiles.warm(&avatar_live_key, &avatar_live_img, (8, 8), true);
        }
        let mut register_all_tiles = |tiles: &mut gif_tiles::Cache| {
            tiles.register_visible_for_test(
                &avatar_live_key,
                &avatar_live_img,
                (8, 8),
                true,
                Some(member_view),
            );
            tiles.register_visible_for_test(
                &guild_live_key,
                &guild_live_img,
                (8, 8),
                true,
                Some(member_view),
            );
            tiles.register_visible_for_test(
                deco_tile_key,
                &deco_anim_img,
                (8, 8),
                true,
                Some(member_view),
            );
            tiles.register_visible_for_test(
                &emoji_tile_key,
                &emoji_anim_img,
                (8, 8),
                true,
                Some(chat_view),
            );
            tiles.register_visible_for_test(
                &picker_visible_key,
                &picker_vis_img,
                (8, 8),
                true,
                Some(picker_view),
            );
            tiles.register_offscreen_for_test(
                &picker_offscreen_key,
                &picker_off_img,
                (8, 8),
                true,
                Some(picker_view),
            );
        };
        register_all_tiles(&mut gif_tiles);
        let work = gif_tiles.step_for_test(true, sim_now, &empty_reused);
        if !work.posters.is_empty() {
            gif_tiles.decode_posters_for_test(&work);
        }
        pending_streams.extend(work.streams);

        register_all_tiles(&mut gif_tiles);
        let work = gif_tiles.step_for_test(true, sim_now, &empty_reused);
        pending_streams.extend(work.streams);
        drive_stream_round(
            &mut gif_tiles,
            &mut pending_streams,
            &mut register_all_tiles,
            &mut sim_now,
            &empty_reused,
        );
        sim_ms += 240;

        let tracked_keys = [
            avatar_live_key.as_str(),
            guild_live_key.as_str(),
            deco_tile_key,
            emoji_tile_key.as_str(),
            picker_visible_key.as_str(),
        ];
        let shown_before: Vec<u64> = tracked_keys
            .iter()
            .map(|k| gif_tiles.shown_count_for_test(k))
            .collect();
        sim_now += ms(100);
        sim_ms += 100;
        register_all_tiles(&mut gif_tiles);
        let work = gif_tiles.step_for_test(true, sim_now, &empty_reused);
        assert!(
            work.deadline.is_some(),
            "cycle {cycle}: gif_tiles stopped scheduling wakes while focused"
        );
        assert!(
            work.deadline.unwrap().saturating_duration_since(sim_now) <= Duration::from_secs(1),
            "cycle {cycle}: runaway gif_tiles deadline"
        );
        for (idx, key) in tracked_keys.iter().enumerate() {
            assert!(
                gif_tiles.is_playing_for_test(key),
                "cycle {cycle}: tile {key} is not playing"
            );
            assert!(
                gif_tiles.shown_count_for_test(key) > shown_before[idx],
                "cycle {cycle}: tile {key} frame counter stalled at {}",
                shown_before[idx]
            );
        }
        // Coalescing check between nameplate and gif_tiles deadlines stays bounded.
        let coalesced = gif_tiles::coalesce_deadline(work.deadline, Some(np_deadline), sim_now);
        assert!(coalesced.is_some());
        total_tile_advances += 1;

        // Record painted inline & status emoji in `image_cache::Tracker`.
        tracker.painted(
            1,
            [
                (emoji_anim_img.id, emoji_anim_key.clone(), 64),
                (status_anim_img.id, status_anim_key.clone(), 64),
            ],
            sim_now,
        );

        // 5) Exercise profile effects art cache + mode transitions + fade.
        let p_effect = profile_effects.store.get(persistent_sku).unwrap().clone();
        let i_effect = profile_effects.store.get(intermittent_sku).unwrap().clone();
        let surface = profile_effects::Surface::profile(300., cycle % 2 == 0);
        let expected_focused_mode = if reduced_motion {
            profile_effects::Mode::Still { thumbnail: false }
        } else {
            profile_effects::Mode::Live
        };
        assert_eq!(
            profile_effects::mode(&p_effect, &surface, true, reduced_motion),
            expected_focused_mode
        );
        assert_eq!(
            profile_effects::mode(&i_effect, &surface, true, reduced_motion),
            expected_focused_mode
        );
        assert_eq!(
            profile_effects::mode(&p_effect, &surface, false, reduced_motion),
            profile_effects::Mode::Still { thumbnail: false }
        );
        assert_eq!(
            profile_effects::mode(&i_effect, &surface, false, reduced_motion),
            profile_effects::Mode::Hidden
        );
        for url in [pe_src_a, pe_src_b, pe_src_c, pe_src_d] {
            if !profile_effects.has_art_for_test(url) {
                let _ = profile_effects.request_art_for_test(url);
                profile_effects.record_art_for_test(url, vec![0x5A; 128], sim_now);
            }
        }
        // Mirror `profile_effects_sweep`, which refreshes `last_shown` while an effect is active.
        profile_effects.set_last_shown_for_test(sim_now);
        pe_fade.target(if surface.hovering { 0.35 } else { 1.0 }, sim_now);
        assert!(profile_effects::layer_needed_for_test(
            &p_effect.layers[1],
            (cycle as f64) * 120_000.0
        ));
        assert!(
            profile_effects::layer_toggle_for_test(&p_effect.layers[1], (cycle as f64) * 120_000.0)
                .is_some()
        );

        // Inject off-screen filler pictures to simulate a full cache under continuous scrolling.
        for _ in 0..3 {
            filler_seq += 1;
            let fk = format!("attachment:filler-{filler_seq}");
            let fu = format!("https://cdn.discordapp.com/attachments/1/2/{filler_seq}.webp");
            images.remember_url(&fk, &fu);
            images.insert_at(
                fk.clone(),
                make_image(ImageFormat::Webp, vec![0xCD; 512]),
                sim_ms,
            );
            requested.insert(fk);
        }

        // Snapshot helper matching `Root::protected_image_ids()`.
        let snapshot_protected = |tracker: &image_cache::Tracker<String>,
                                  tiles: &gif_tiles::Cache,
                                  avatars: &member_avatars::Cache,
                                  plates: &nameplates::Cache,
                                  imgs: &Images|
         -> HashSet<u64> {
            let mut protected = tracker.protected_ids();
            protected.extend(tiles.active_image_ids());
            protected.extend(avatars.active_image_ids());
            for sku in plates.active_skus() {
                if let Some(id) = imgs.peek_id(&format!("nameplate:{sku}")) {
                    protected.insert(id);
                }
            }
            protected
        };

        // Pick a stress scenario for this cycle.
        match rng.range(7) {
            // (0) Focus loss (`Reason::Unfocused`) while visible:
            //     - AlwaysAnimate ON keeps every surface live.
            //     - AlwaysAnimate OFF pauses cleanly (official parity) while keeping `cached_loop` warm.
            //     - Heavy GPUI / Lottie trims do not run synchronously on `Unfocused`.
            0 => {
                focus_cycles += 1;
                // AlwaysAnimate ON + visible & unfocused -> keeps animating!
                let eff_always = super::motion::effective_focus(false, true, true);
                assert!(eff_always);
                assert!(avatar_play::should_animate(
                    eff_always, true, false, true, false
                ));
                assert!(avatar_play::should_animate_guild_icon(
                    false, true, false, true
                ));
                assert!(member_avatars::should_animate_decoration(
                    false, true, false, true, true, true
                ));
                assert!(nameplates::should_animate_nameplate(
                    false, true, true, false, false, true
                ));
                assert!(gif_tiles::should_play(true, eff_always, true));
                assert_eq!(
                    profile_effects::mode(&p_effect, &surface, eff_always, reduced_motion),
                    expected_focused_mode
                );
                assert_eq!(
                    profile_effects::mode(&i_effect, &surface, eff_always, reduced_motion),
                    expected_focused_mode
                );

                // AlwaysAnimate OFF + visible & unfocused -> pauses cleanly (official Discord parity).
                let eff_off = super::motion::effective_focus(false, true, false);
                assert!(!eff_off);
                assert!(!avatar_play::should_animate(
                    eff_off, true, false, false, true
                ));
                assert!(!avatar_play::should_animate_guild_icon(
                    false, true, true, false
                ));
                assert!(!member_avatars::should_animate_decoration(
                    false, true, true, false, false, false
                ));
                assert!(!nameplates::should_animate_nameplate(
                    false, true, false, true, true, false
                ));
                assert!(!gif_tiles::should_play(true, eff_off, true));

                // `Unfocused` skips store trims, immediate GPUI buffer trims, and prepared Lottie release.
                assert!(!memory_release::trims_stores(Reason::Unfocused));
                assert!(!memory_release::trims_gpui_immediately(Reason::Unfocused));
                assert!(!memory_release::releases_prepared_lottie(Reason::Unfocused));

                // Pausing tiles under official unfocused mode stops ticks & clears displayed frame to poster
                // while keeping `cached_loop` warm for instant zero-redecode resume on refocus.
                register_all_tiles(&mut gif_tiles);
                let tile_work = gif_tiles.step_for_test(false, sim_now, &empty_reused);
                assert!(tile_work.deadline.is_none());
                assert!(!gif_tiles.any_playing_for_test());
                for key in &tracked_keys {
                    assert!(
                        gif_tiles.has_cached_loop_for_test(key),
                        "cycle {cycle}: cached_loop dropped on unfocused pause for {key}"
                    );
                    assert!(
                        !gif_tiles.has_live_frame_for_test(key),
                        "cycle {cycle}: unfocused official pause kept live frame instead of poster for {key}"
                    );
                }
                pending_streams.clear();

                // Refocus resumes directly from warm `cached_loop` with zero decoder stream spawns.
                sim_now += ms(40);
                sim_ms += 40;
                register_all_tiles(&mut gif_tiles);
                let resume_work = gif_tiles.step_for_test(true, sim_now, &empty_reused);
                assert!(resume_work.streams.is_empty());
                assert!(resume_work.deadline.is_some());
            }
            // (1) Window minimize/hide (`Reason::Hidden`) -> sustained hide (`Reason::HiddenAgain`) -> restore.
            1 => {
                hide_cycles += 1;
                let hidden_at = sim_now;
                // Truly hidden (`visible = false`): every gate stops, even with AlwaysAnimate ON.
                let eff_hidden = super::motion::effective_focus(false, false, true);
                assert!(!eff_hidden);
                assert!(!avatar_play::should_animate_guild_icon(
                    false, false, true, true
                ));
                assert!(!member_avatars::should_animate_decoration(
                    false, false, true, false, false, true
                ));
                assert!(!nameplates::should_animate_nameplate(
                    false, false, false, true, true, true
                ));
                assert!(profile_effects::should_preserve_live_while_hidden(
                    true,
                    false,
                    false,
                    Some(profile_effects::Mode::Live),
                    profile_effects::Mode::Live
                ));
                assert!(!profile_effects::should_preserve_live_while_hidden(
                    false,
                    false,
                    false,
                    Some(profile_effects::Mode::Live),
                    profile_effects::Mode::Live
                ));

                assert!(!memory_release::releases_sprite_composites(Reason::Hidden));
                assert!(!memory_release::trims_gpui_immediately(Reason::Hidden));
                assert!(memory_release::releases_prepared_lottie(Reason::Hidden));
                assert_eq!(memory_release::HIDDEN_DETACH_AFTER, Duration::from_secs(10));
                assert!(!memory_release::should_run_hidden_detach(1, 2, true));
                assert!(memory_release::redraws(Reason::Hidden));
                assert!(memory_release::releases_sprite_composites(
                    Reason::HiddenAgain
                ));
                assert!(memory_release::trims_gpui_immediately(Reason::HiddenAgain));
                assert!(memory_release::trims_stores(Reason::HiddenAgain));

                // Immediate Hidden under AlwaysAnimate: pause ticks cleanly, drop off-screen posters, keep
                // sprite composites, `cached_loop`, and current live `frame` warm for zero-snap restore.
                let _ = gif_tiles.take_off_screen_posters_for_test();
                register_all_tiles(&mut gif_tiles);
                let hidden_work =
                    gif_tiles.step_with_pause_for_test(false, true, false, sim_now, &empty_reused);
                assert!(hidden_work.deadline.is_none());
                assert!(!gif_tiles.any_playing_for_test());
                for key in &tracked_keys {
                    assert!(gif_tiles.has_cached_loop_for_test(key));
                    assert!(gif_tiles.has_live_frame_for_test(key));
                }
                assert!(nameplates.composed_count() > 0);
                assert!(member_avatars.frame_count_for_test() > 0);

                // Advance past `hidden_purge_after(game_mode)` (30s in game mode, 300s normal).
                let wait = memory_release::hidden_purge_after(game_mode);
                assert_eq!(
                    memory_release::remaining_hidden_purge(
                        Some(hidden_at),
                        hidden_at + wait,
                        game_mode
                    ),
                    Some(Duration::ZERO)
                );
                sim_now += wait + Duration::from_secs(1);
                sim_ms = sim_ms.saturating_add((wait.as_secs() + 1) * 1_000);
                simulated_forward_secs += wait.as_secs() + 1;

                let pre_protected =
                    snapshot_protected(&tracker, &gif_tiles, &member_avatars, &nameplates, &images);
                let _ = nameplates::release_all(&mut nameplates, &mut requested);
                assert!(nameplates.is_empty_after_release());
                let _ = member_avatars.retain_at_for_test(&HashSet::new(), sim_now);
                assert_eq!(member_avatars.frame_count_for_test(), 0);
                profile_effects.trim_idle(sim_now);
                assert_eq!(profile_effects.encoded_count_for_test(), 0);

                let mut protected =
                    snapshot_protected(&tracker, &gif_tiles, &member_avatars, &nameplates, &images);
                protected.extend(pre_protected);
                let dropped = images.evict_with_shop_idle(sim_ms, &protected, 0, 0, 0, 0, None);
                for key in dropped {
                    requested.remove(&key);
                }
                // Static nameplate sources remained protected via `pre_protected` snapshot!
                for &(_, sku, _) in &np_members {
                    assert!(
                        images.contains_key(&format!("nameplate:{sku}")),
                        "cycle {cycle}: active composed nameplate:{sku} evicted on HiddenAgain"
                    );
                }
                assert!(memory_release::should_notify_on_visibility(
                    false,
                    WindowVisibility::Visible
                ));
                assert!(!memory_release::should_notify_on_visibility(
                    true,
                    WindowVisibility::Visible
                ));
            }
            // (2) Moderate memory pressure: drop kept loops & verify owning views wake without stalling.
            2 => {
                moderate_cycles += 1;
                let stage_list: Vec<_> = memory_release::stages(Reason::Moderate).collect();
                assert!(stage_list.contains(&(Stage::KeptAnimationLoops, ReleaseMode::All)));
                assert!(!memory_release::redraws(Reason::Moderate));
                let (dropped_loops, wake_views) = gif_tiles.take_kept_loops_for_test();
                assert!(
                    dropped_loops >= tracked_keys.len(),
                    "cycle {cycle}: expected kept loops for all tracked tiles, got {dropped_loops}"
                );
                let wake_views = wake_views.expect("all tiles had recorded region views");
                assert!(wake_views.contains(&member_view));
                assert!(wake_views.contains(&chat_view));
                assert!(wake_views.contains(&picker_view));

                let protected =
                    snapshot_protected(&tracker, &gif_tiles, &member_avatars, &nameplates, &images);
                let dropped = images.evict_with_shop_idle(
                    sim_ms + 300_000,
                    &protected,
                    1024,
                    512,
                    180_000,
                    30_000,
                    None,
                );
                for key in dropped {
                    requested.remove(&key);
                }
                for &(_, sku, _) in &np_members {
                    assert!(images.contains_key(&format!("nameplate:{sku}")));
                }
            }
            // (3) Critical memory pressure: release all decoded images + sprite composites + kept loops.
            3 => {
                critical_cycles += 1;
                assert!(memory_release::releases_sprite_composites(Reason::Critical));
                assert!(memory_release::redraws(Reason::Critical));
                let pre_protected =
                    snapshot_protected(&tracker, &gif_tiles, &member_avatars, &nameplates, &images);
                let _ = tracker.take_all();
                let _ = gif_tiles.take_off_screen_posters_for_test();
                let _ = gif_tiles.take_kept_loops_for_test();
                let _ = nameplates::release_all(&mut nameplates, &mut requested);
                let _ = member_avatars.retain_at_for_test(&HashSet::new(), sim_now);
                profile_effects.trim_idle(sim_now + profile_effects::TEST_IDLE_RELEASE);

                let mut protected =
                    snapshot_protected(&tracker, &gif_tiles, &member_avatars, &nameplates, &images);
                protected.extend(pre_protected);
                let dropped =
                    images.evict_with_shop_idle(sim_ms + 1_000_000, &protected, 0, 0, 0, 0, None);
                for key in dropped {
                    requested.remove(&key);
                }
                // On-screen animated sources survived Critical thanks to pre-release snapshot.
                assert!(images.contains_key(&emoji_anim_key));
                assert!(images.contains_key(&status_anim_key));
                assert!(images.contains_key(&avatar_live_key));
                assert!(images.contains_key(&deco_anim_key));
                for &(_, sku, _) in &np_members {
                    assert!(images.contains_key(&format!("nameplate:{sku}")));
                }
            }
            // (4) Full cache wipe / off-screen eviction of ALL 5 surfaces (even leaving `requested` stale on odd hits!).
            4 => {
                full_evict_cycles += 1;
                let _ = nameplates::release_all(&mut nameplates, &mut requested);
                let _ = member_avatars.retain_at_for_test(&HashSet::new(), sim_now);
                gif_tiles.clear_all_for_test();
                pending_streams.clear();
                let _ = tracker.take_all();
                tracker.window_closed(1);

                // Force-evict every animated key while keeping static `custom:{id}` fallbacks pinned to ensure
                // fallback rendering never masks demand for `custom-animated:{id}`.
                let keep_static: HashSet<u64> = [
                    images.peek_id(&emoji_static_key),
                    images.peek_id(&status_static_key),
                ]
                .into_iter()
                .flatten()
                .collect();
                let dropped =
                    images.evict_with_shop_idle(sim_ms + 1_000_000, &keep_static, 0, 0, 0, 0, None);
                assert!(!images.contains_key(&emoji_anim_key));
                assert!(!images.contains_key(&status_anim_key));
                assert!(!images.contains_key(&avatar_live_key));
                assert!(!images.contains_key(&deco_anim_key));
                // Keep `requested` intentionally stale half the time to verify `request_image_in` self-heals.
                if cycle % 2 == 0 {
                    for key in dropped {
                        requested.remove(&key);
                    }
                }
                // Immediately verify both inline and status emoji show static fallback AND queue animated want.
                assert!(
                    resolve_inline_emoji(&images, emoji_anim_key.clone(), emoji_anim_url.clone())
                        .is_some()
                );
                assert!(
                    full_profile::resolve_status_emoji(
                        &images,
                        status_anim_key.clone(),
                        status_anim_url.clone(),
                        &status_static_key,
                    )
                    .is_some()
                );
                let queued: HashSet<String> =
                    images.take_wants().into_iter().map(|(k, _)| k).collect();
                assert!(queued.contains(&emoji_anim_key));
                assert!(queued.contains(&status_anim_key));
                // Re-queue so the next cycle fulfills them through `request_image_in`.
                images.want(emoji_anim_key.clone(), emoji_anim_url.clone());
                images.want(status_anim_key.clone(), status_anim_url.clone());

                // Also force profile effect encoded cache overflow past ENCODED_BUDGET to verify eviction clears `requested`.
                profile_effects.record_art_for_test(
                    "https://cdn.discordapp.com/media/v1/collectibles-shop/huge.png",
                    vec![1u8; profile_effects::TEST_ENCODED_BUDGET + 1],
                    sim_now,
                );
                assert!(!profile_effects.has_art_for_test(pe_src_a));
                assert!(!profile_effects.is_requested_for_test(pe_src_a));
            }
            // (5) Large forward clock jump (system sleep/resume: 30m to 2h).
            5 => {
                forward_jumps += 1;
                let jump_secs = 1_800 + rng.range(5_400);
                sim_now += Duration::from_secs(jump_secs);
                sim_ms = sim_ms.saturating_add(jump_secs * 1_000);
                simulated_forward_secs += jump_secs;

                for &(user, _, _) in &np_members {
                    nameplates.mark_seen(user, Some(member_view));
                }
                let np_work =
                    nameplates.prepare_at(&np_active, &np_member_pairs, &empty_reused, sim_now);
                assert!(np_work.deadline.is_some());
                assert!(
                    np_work.deadline.unwrap().saturating_duration_since(sim_now)
                        <= Duration::from_secs(1)
                );

                // CachedLoop resets gracefully on jumps > CATCH_UP (250ms) without spinning.
                register_all_tiles(&mut gif_tiles);
                let tile_work = gif_tiles.step_for_test(true, sim_now, &empty_reused);
                assert!(tile_work.deadline.is_some());
                assert!(
                    tile_work
                        .deadline
                        .unwrap()
                        .saturating_duration_since(sim_now)
                        <= Duration::from_secs(1)
                );
            }
            // (6) Backward clock jump (NTP/resume skew: 5s to 45m backward).
            _ => {
                backward_jumps += 1;
                let rewind_secs = match cycle % 3 {
                    0 => 5,
                    1 => 120,
                    _ => 2_700,
                };
                if let Some(rewound) = sim_now.checked_sub(Duration::from_secs(rewind_secs))
                    && rewound >= anchor
                {
                    sim_now = rewound;
                }
                sim_ms = sim_ms.saturating_sub(rewind_secs * 1_000);

                // Rewound clock must NEVER freeze CachedLoop, nameplates, Fade, or profile effect backoff.
                register_all_tiles(&mut gif_tiles);
                let tile_work = gif_tiles.step_for_test(true, sim_now, &empty_reused);
                let dl = tile_work.deadline.expect("deadline after backward jump");
                assert!(
                    dl.saturating_duration_since(sim_now) <= ms(250),
                    "cycle {cycle}: gif_tiles deadline froze after -{rewind_secs}s rewind: {:?}",
                    dl.saturating_duration_since(sim_now)
                );
                let before_shown = gif_tiles.shown_count_for_test(&avatar_live_key);
                sim_now += ms(120);
                sim_ms += 120;
                register_all_tiles(&mut gif_tiles);
                let _ = gif_tiles.step_for_test(true, sim_now, &empty_reused);
                assert!(
                    gif_tiles.shown_count_for_test(&avatar_live_key) > before_shown,
                    "cycle {cycle}: animated avatar stalled after -{rewind_secs}s backward jump"
                );

                for &(user, _, _) in &np_members {
                    nameplates.mark_seen(user, Some(member_view));
                }
                let np_work =
                    nameplates.prepare_at(&np_active, &np_member_pairs, &empty_reused, sim_now);
                let np_dl = np_work.deadline.expect("nameplate deadline after rewind");
                assert!(
                    np_dl.saturating_duration_since(sim_now) <= ms(250),
                    "cycle {cycle}: nameplate deadline froze after -{rewind_secs}s rewind"
                );
                pe_fade.target(0.35, sim_now);
                assert!((pe_fade.value(sim_now + ms(600)) - 0.35).abs() < 1e-5);
            }
        }
    }

    // Confirm every category executed many times and simulated time spanned well over multiple hours.
    assert!(
        simulated_forward_secs >= 12 * 3_600,
        "simulated {simulated_forward_secs}s"
    );
    assert!(focus_cycles >= 30, "focus_cycles={focus_cycles}");
    assert!(hide_cycles >= 30, "hide_cycles={hide_cycles}");
    assert!(moderate_cycles >= 30, "moderate_cycles={moderate_cycles}");
    assert!(critical_cycles >= 30, "critical_cycles={critical_cycles}");
    assert!(
        full_evict_cycles >= 30,
        "full_evict_cycles={full_evict_cycles}"
    );
    assert!(forward_jumps >= 30, "forward_jumps={forward_jumps}");
    assert!(backward_jumps >= 30, "backward_jumps={backward_jumps}");
    assert_eq!(total_nameplate_advances, CYCLES);
    assert_eq!(total_tile_advances, CYCLES);

    // Final pin-leak check: once every surface closes/releases, zero pins remain.
    let _ = nameplates::release_all(&mut nameplates, &mut requested);
    let _ = member_avatars.retain_at_for_test(&HashSet::new(), sim_now);
    gif_tiles.clear_all_for_test();
    let _ = tracker.take_all();
    tracker.window_closed(1);
    profile_effects.trim_idle(sim_now + profile_effects::TEST_IDLE_RELEASE);
    assert!(nameplates.active_skus().next().is_none());
    assert!(member_avatars.active_image_ids().next().is_none());
    assert_eq!(member_avatars.decoded_count_for_test(), 0);
    assert!(gif_tiles.active_image_ids().next().is_none());
    assert_eq!(gif_tiles.entry_count_for_test(), 0);
    assert!(tracker.protected_ids().is_empty());
    assert_eq!(profile_effects.encoded_count_for_test(), 0);
    assert!(!images.retries.is_tracked(&avatar_live_key));
    assert!(!images.retries.is_tracked(&deco_anim_key));
    assert!(!images.retries.is_tracked(&emoji_anim_key));
}

#[test]
fn nameplates_active_skus_includes_composed_animated_plates() {
    let base = Instant::now();
    let mut cache = nameplates::Cache::with_epoch(base);
    let mut images = Images::default();
    let mut requested = HashSet::new();

    let static_bytes = static_png(16, 8, [255, 40, 40, 255]);
    let anim_bytes = looping_gif(3, 16, 8, 80, 15);
    let static_img = make_image(ImageFormat::Png, static_bytes.clone());
    let static_id = static_img.id;
    images.remember_url("nameplate:777", "https://cdn.discordapp.com/np/777.png");
    images.insert_at("nameplate:777".to_owned(), static_img, 1_000);

    let spec = sample_spec(nameplates::Placement::MemberList);
    cache.paint_at(1, 777, &static_bytes, spec, base);
    assert_eq!(cache.static_frame_count(), 1);
    assert_eq!(cache.composed_count(), 0);

    assert!(nameplates::animation_arrived(
        &mut cache,
        &mut images.retries,
        &nameplates::animation_key(777),
        anim_bytes.clone(),
    ));
    let work = cache.prepare_at(&[(1, 777, true)], &[(1, 777)], &HashSet::new(), base);
    assert_eq!(work.decode.len(), 1);
    cache.finish_decode(777, &anim_bytes, work.decode[0].2);
    cache.mark_seen(1, None);
    let _ = cache.prepare_at(
        &[(1, 777, true)],
        &[(1, 777)],
        &HashSet::new(),
        base + ms(20),
    );

    // Painting the animated frame moves user 1 out of `frames` and into `composed`.
    cache.paint_at(1, 777, &static_bytes, spec, base + ms(20));
    assert_eq!(cache.static_frame_count(), 0);
    assert_eq!(cache.composed_count(), 1);

    let protected: HashSet<u64> = cache
        .active_skus()
        .filter_map(|sku| images.peek_id(&format!("nameplate:{sku}")))
        .collect();
    assert!(protected.contains(&static_id));

    let dropped = images.evict_with_shop_idle(1_000_000, &protected, 0, 0, 0, 0, None);
    assert!(dropped.is_empty());
    assert!(images.contains_key("nameplate:777"));

    let _ = nameplates::release_all(&mut cache, &mut requested);
    assert!(cache.active_skus().next().is_none());
}

#[test]
fn retries_demand_and_touch_recover_from_backward_clock_jump_and_saturation() {
    let mut retries = Retries::default();
    let key = "avatar-live:1";
    let url = "https://cdn.discordapp.com/avatars/1/a_x.webp?size=64&animated=true";
    retries.sent(key, url);
    for _ in 0..MAX_RETRIES {
        assert!(
            retries
                .failed(key, Failure::Transient, 1_000_000, 0.0)
                .is_some()
        );
        assert_eq!(retries.resend(key).as_deref(), Some(url));
    }
    assert_eq!(
        retries.failed(key, Failure::Transient, 1_000_000, 0.0),
        None
    );
    assert_eq!(
        retries.demand(key, None, 1_000_000 + REST_MS - 1),
        Demand::Later(1_000_000 + REST_MS)
    );
    // Clock rewinds below `at`: must recover immediately instead of waiting behind the stale timestamp.
    assert_eq!(
        retries.demand(key, None, 500_000),
        Demand::Send(url.to_owned())
    );

    // Permanent 404 near u64::MAX must not overflow on `saturating_add`.
    retries.sent("perm", "https://cdn/404.png");
    assert_eq!(
        retries.failed("perm", Failure::Permanent, u64::MAX - 10, 0.0),
        None
    );
    assert_eq!(
        retries.demand("perm", None, u64::MAX - 5),
        Demand::Later(u64::MAX)
    );
    assert_eq!(
        retries.demand("perm", None, REST_PERMANENT_MS),
        Demand::Send("https://cdn/404.png".to_owned())
    );

    // `Images::touch_at` re-anchors downward on backward skew so idle eviction is never suppressed.
    let mut images = Images::default();
    images.remember_url("old", "https://cdn/old.webp");
    images.insert_at(
        "old".to_owned(),
        make_image(ImageFormat::Webp, vec![1; 128]),
        5_000_000,
    );
    // Backward skew to t=10_000 during a draw refreshes `touched` to 10_000.
    assert!(images.get_at("old", 10_000).is_some());
    // 60s later (t=70_000, still far below old 5_000_000), idle eviction sees age=60_000 >= 30_000.
    let dropped = images.evict_with_shop_idle(70_000, &HashSet::new(), 0, 0, 30_000, 5_000, None);
    assert_eq!(dropped, vec!["old".to_owned()]);
}

#[test]
fn gif_tiles_stream_and_cached_loop_recover_from_backward_clock_jump() {
    let anchor = Instant::now();
    let t_future = anchor + Duration::from_secs(3_600);
    let image = make_image(ImageFormat::Gif, looping_gif(3, 4, 4, 80, 22));
    let mut cache = gif_tiles::Cache::default();
    let reused = HashSet::new();

    // Start tile and decode poster.
    cache.register_visible_for_test("tile:1", &image, (4, 4), true, None);
    let work = cache.step_for_test(true, t_future, &reused);
    cache.decode_posters_for_test(&work);

    // Start streaming round 1 at t_future.
    cache.register_visible_for_test("tile:1", &image, (4, 4), true, None);
    let mut work = cache.step_for_test(true, t_future, &reused);
    let job = work.streams.pop().expect("stream spawned");
    job.sender
        .try_send(gif_tiles::decoded_frame_for_test(ms(80), 4, 4, 1))
        .unwrap();
    job.sender
        .try_send(gif_tiles::decoded_frame_for_test(ms(80), 4, 4, 2))
        .unwrap();
    cache.register_visible_for_test("tile:1", &image, (4, 4), true, None);
    let _ = cache.step_for_test(true, t_future, &reused);
    assert_eq!(cache.shown_count_for_test("tile:1"), 1);

    // Jump clock BACKWARD by 30 minutes mid-stream: Stream must re-anchor due to `rewound + 80ms`.
    let t_rewound = anchor + Duration::from_secs(1_800);
    cache.register_visible_for_test("tile:1", &image, (4, 4), true, None);
    let work = cache.step_for_test(true, t_rewound, &reused);
    let dl = work.deadline.expect("stream deadline after rewind");
    // 80 ms frame delay + up to one 80 ms shared-tick snap regardless of global epoch phase.
    assert!(dl.saturating_duration_since(t_rewound) <= ms(160));

    // Advance 80ms from the rewound clock: second frame renders immediately!
    let t_after = t_rewound + ms(80);
    cache.register_visible_for_test("tile:1", &image, (4, 4), true, None);
    let _ = cache.step_for_test(true, t_after, &reused);
    assert_eq!(cache.shown_count_for_test("tile:1"), 2);

    // Promote to CachedLoop via RoundEnd.
    job.sender
        .try_send(gif_tiles::decoded_round_end_for_test())
        .unwrap();
    cache.register_visible_for_test("tile:1", &image, (4, 4), true, None);
    let _ = cache.step_for_test(true, t_after + ms(80), &reused);
    assert!(cache.has_cached_loop_for_test("tile:1"));

    // Jump clock BACKWARD again while in CachedLoop: must not stall waiting for old `due`.
    let t_rewound2 = anchor + Duration::from_secs(60);
    cache.register_visible_for_test("tile:1", &image, (4, 4), true, None);
    let work = cache.step_for_test(true, t_rewound2, &reused);
    let dl = work.deadline.expect("cached_loop deadline after rewind");
    // 80 ms frame delay + up to one 80 ms shared-tick snap regardless of global epoch phase.
    assert!(dl.saturating_duration_since(t_rewound2) <= ms(160));
    let before = cache.shown_count_for_test("tile:1");
    cache.register_visible_for_test("tile:1", &image, (4, 4), true, None);
    let _ = cache.step_for_test(true, t_rewound2 + ms(80), &reused);
    assert!(cache.shown_count_for_test("tile:1") > before);
}

#[test]
fn shared_tick_and_playback_stay_bounded_when_clock_rewinds_before_epoch() {
    let now = Instant::now();
    let future_epoch = now + Duration::from_secs(3_600);
    let grid = ms(40);
    let wake = nameplates::shared_tick(now + ms(15), future_epoch, grid, now);
    assert_eq!(wake, now + ms(40));
    let past_wake = nameplates::shared_tick(now, future_epoch, grid, now);
    assert_eq!(past_wake, now + ms(40));

    // Playback handles backward durations cleanly and resumes advancing on the next forward step.
    let mut clock = Playback::default();
    clock.tick(ms(5000), true, true, ms(300));
    clock.tick(ms(5100), true, true, ms(300));
    assert_eq!(clock.elapsed, ms(100));
    clock.tick(ms(1000), true, true, ms(300));
    assert_eq!(clock.elapsed, ms(100));
    assert!(clock.playing);
    clock.tick(ms(1100), true, true, ms(300));
    assert_eq!(clock.elapsed, ms(200));
}

#[test]
fn full_profile_status_emoji_fallback_still_requests_animated_primary() {
    let mut images = Images::default();
    let still = make_image(ImageFormat::Webp, vec![1, 2, 3, 4]);
    let anim = make_image(ImageFormat::Webp, vec![5, 6, 7, 8]);
    images.insert("custom:55".to_owned(), still.clone());
    let url = "https://cdn.discordapp.com/emojis/55.webp?size=96&animated=true".to_owned();

    let shown = full_profile::resolve_status_emoji(
        &images,
        "custom-animated:55".to_owned(),
        url.clone(),
        "custom:55",
    )
    .expect("static fallback should display");
    assert!(Arc::ptr_eq(&shown, &still));
    assert_eq!(
        images.take_wants(),
        vec![("custom-animated:55".to_owned(), url.clone())]
    );

    images.insert("custom-animated:55".to_owned(), anim.clone());
    let shown = full_profile::resolve_status_emoji(
        &images,
        "custom-animated:55".to_owned(),
        url,
        "custom:55",
    )
    .expect("animated primary should display");
    assert!(Arc::ptr_eq(&shown, &anim));
    assert!(images.take_wants().is_empty());
}

#[test]
fn profile_effect_fade_store_and_trim_idle_recover_from_backward_clock_jump() {
    let anchor = Instant::now();
    let t_future = anchor + Duration::from_secs(3_600);
    let mut fade = profile_effects::Fade {
        from: 1.0,
        to: 0.35,
        since: t_future,
    };
    let t_rewound = anchor + Duration::from_secs(60);
    // Calling `target` with the same target value after a backward jump still re-anchors `since`.
    fade.target(0.35, t_rewound);
    assert_eq!(fade.since, t_rewound);
    assert!((fade.value(t_rewound + ms(600)) - 0.35).abs() < 1e-6);

    // `trim_idle` re-anchors `last_shown` downward on backward skew so idle release is never delayed for hours.
    let mut cache = profile_effects::Cache::default();
    cache.record_art_for_test("https://cdn/layer.png", vec![1; 16], t_future);
    cache.mark_failed_for_test("https://cdn/bad.png");
    cache.set_last_shown_for_test(t_future);
    cache.trim_idle(t_rewound);
    assert_eq!(
        cache.encoded_count_for_test(),
        1,
        "re-anchored without premature drop"
    );
    cache.trim_idle(t_rewound + profile_effects::TEST_IDLE_RELEASE);
    assert_eq!(cache.encoded_count_for_test(), 0);
    assert!(!cache.is_requested_for_test("https://cdn/layer.png"));
    assert!(!cache.is_failed_for_test("https://cdn/bad.png"));

    // Store product backoff across forward and backward jumps.
    let mut store = ProfileEffectStore::default();
    assert!(store.begin_fetch(42, 10_000_000.0));
    assert!(!store.fetched(42, &json!({}), 10_000_000.0));
    assert!(!store.begin_fetch(42, 10_030_000.0));
    assert!(store.begin_fetch(42, 500_000.0));
    let effect = ProfileEffect {
        sku_id: 42,
        animation_type: AnimationType::Persistent,
        layers: vec![EffectLayer {
            src: "https://cdn/l.png".to_owned(),
            looping: true,
            start_ms: 0.0,
            duration_ms: 1000.0,
            loop_delay_ms: Some(500.0),
            ..EffectLayer::default()
        }],
        ..ProfileEffect::default()
    };
    store.insert(effect);
    assert!(store.get(42).is_some());
}
