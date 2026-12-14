//! The running activity's page: a `dc-webhost` child surface over the call view's stage, the Embedded App SDK bridge
//! behind it, and the answers to the commands that need the network or the user.
//!
//! Compositing (Appendix C spike 5): the surface paints above GPUI, so it is hidden whenever one of the app's overlays
//! (a menu, a modal, the shelf) is open, and when the call view is not the page on screen.

use super::activity_launch::ACTIVITY_PREFIX;
use super::tooltip::{Body, Side, Tip};
use super::{Root, color, icon};
use crate::net::Request;
use crate::parity::Parity;
use dc_webhost::sdk::{self, Action, Ask, Bridge};
use dc_webhost::{Area, HostEvent, Placement, WebHost};
use gpui::{AnyElement, Context, FontWeight, Task, Window, deferred, div, img, prelude::*, px};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::time::Duration;

/// The activity stage's box among the boxes tested for layers over them (`web_frames.rs`).
const STAGE_ANCHOR: &str = "activity-stage-web";
const POLL: Duration = Duration::from_millis(40);

pub(crate) struct ActivityHost {
    web: WebHost,
    bridge: Bridge,
    ctx: sdk::Context,
    url: String,
    launch_id: String,
    ready: bool,
    visible: bool,
    bounds: Placement,
    /// Commands waiting for an answer: nonce to (command, the token the page handed over).
    pending: HashMap<String, (String, Option<String>)>,
    /// The commands the page sent, for the harness.
    seen: Vec<String>,
    _poll: Task<()>,
}

/// The picture-in-picture window (`pictureInPictureWindow_69M0s9`): 320 by 180, measured at 400 from the right edge and
/// 312 from the bottom of the 1280 by 720 frame.
fn pip_bounds(window: &Window) -> (f32, f32, f32, f32) {
    let size = window.viewport_size();
    let vw = f32::from(size.width);
    let vh = f32::from(size.height);
    let w = 320_f32.min((vw - 16.).max(160.));
    let h = 180_f32.min((vh - 16.).max(90.));
    (
        (vw - 400.).clamp(8., (vw - w - 8.).max(8.)),
        (vh - 312.).clamp(8., (vh - h - 8.).max(8.)),
        w,
        h,
    )
}

/// A user as the SDK commands carry one (module 639621): `flags` and `public_flags` are both the public flags,
/// `premium_type` is always 0.
fn user_json(user: &dc_state::User) -> Value {
    // 574165: a decoration needs its SKU and its asset.
    let decoration = user
        .avatar_decoration
        .as_deref()
        .and_then(|decoration| {
            Some(json!({
                "asset": decoration.asset.as_deref()?,
                "sku_id": decoration.sku_id.to_string(),
                "expires_at": decoration.expires_at,
            }))
        })
        .unwrap_or(Value::Null);
    json!({
        "id": user.id.to_string(),
        "username": user.username,
        "discriminator": user.discriminator,
        "global_name": user.global_name,
        "avatar": user.avatar,
        "avatar_decoration_data": decoration,
        "bot": user.bot,
        "flags": user.public_flags,
        "public_flags": user.public_flags,
        "premium_type": 0,
    })
}

/// Whether the application's bot is a member of the activity's guild (the `bot` scope of 596339's handshake): never
/// outside a guild or for an application without a bot, yes when the member list has it, and `None` when that cannot
/// be told (the bot is not known yet, or the member list has not loaded it).
fn bot_membership(
    guild: Option<dc_state::Id>,
    bot: Option<&Option<dc_state::Id>>,
    is_member: impl Fn(dc_state::Id, dc_state::Id) -> bool,
) -> Option<bool> {
    let Some(guild) = guild else {
        return Some(false);
    };
    match bot {
        Some(None) => Some(false),
        Some(Some(bot)) if is_member(guild, *bot) => Some(true),
        _ => None,
    }
}

/// `{quest_id, is_enrolled, enrolled_at}` (`Ra` of module 596339).
fn quest_enrollment_payload(quest: &dc_state::quests::Quest) -> Value {
    let enrolled_at = quest
        .user_status
        .as_ref()
        .and_then(|u| u.enrolled_at.as_deref());
    json!({
        "quest_id": quest.id,
        "is_enrolled": enrolled_at.is_some(),
        "enrolled_at": enrolled_at,
    })
}

/// The answer to `GET_QUEST` (module 596339): every quest of `jm(quests, applicationId, true)`, sorted by enrollment
/// with unenrolled ones last, and the first one told. Completed quests stay eligible.
pub(super) fn get_quest_reply(
    store: &dc_state::quests::QuestStore,
    application_id: &str,
    now_ms: i64,
) -> Option<Value> {
    let enrolled_ms = |quest: &dc_state::quests::Quest| {
        quest
            .user_status
            .as_ref()
            .and_then(|u| u.enrolled_at.as_deref())
            .map(|at| {
                chrono::DateTime::parse_from_rfc3339(at)
                    .map(|t| t.timestamp_millis())
                    .unwrap_or_default()
            })
    };
    let mut quests = store.activity_quests_for(application_id, now_ms, true);
    // `Array.prototype.sort` is stable, as is `sort_by`.
    quests.sort_by(|a, b| match (enrolled_ms(a), enrolled_ms(b)) {
        (None, None) => std::cmp::Ordering::Equal,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (Some(_), None) => std::cmp::Ordering::Less,
        (Some(a), Some(b)) => a.cmp(&b),
    });
    let quest = quests.first()?;
    let status = quest.user_status.as_ref();
    Some(json!({
        "quest_id": quest.id,
        "enrolled_at": status.and_then(|u| u.enrolled_at.as_deref()),
        "completed_at": status.and_then(|u| u.completed_at.as_deref()),
        "external_cta_url": quest.config.cta_link,
    }))
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(val) = u8::from_str_radix(hex, 16)
        {
            out.push(val);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

impl ActivityHost {
    /// For the capture harness: created, relay ready, handshake done, authenticated, commands seen.
    #[cfg(feature = "capture")]
    pub(super) fn state(&self) -> String {
        format!(
            "ready={} handshake={} authed={} visible={} commands={}",
            self.ready,
            self.bridge.origin().is_some(),
            self.bridge.authenticated(),
            self.visible,
            self.seen.join(",")
        )
    }
}

/// Module 677793: secondary-bundle (`590467.js`) intl helper with English fallback when the key
/// is not present in the primary `177354.js` table.
pub(crate) fn pip_intl_or(key: &'static str, fallback: &'static str) -> String {
    if dc_intl::has_key(key) {
        dc_intl::t(key).to_owned()
    } else {
        fallback.to_owned()
    }
}

/// Module 677793 (`dPf03z` "Open {appName}"): tooltip for maximizing the Activity PiP back into stage.
pub(crate) fn pip_open_label(app_name: &str) -> String {
    if dc_intl::has_key("dPf03z") {
        dc_intl::format(
            "dPf03z",
            &[(
                "appName",
                dc_intl::Arg::Str(std::borrow::Cow::Borrowed(app_name)),
            )],
        )
    } else {
        format!("Open {app_name}")
    }
}

/// Module 677793: audio mute toggle label (`dxBzpe` "Turn off sound" / `bd0Ufh` "Turn on sound").
pub(crate) fn pip_mute_label(muted: bool) -> String {
    if muted {
        pip_intl_or("bd0Ufh", "Turn on sound")
    } else {
        pip_intl_or("dxBzpe", "Turn off sound")
    }
}

/// `renderTime` of the elapsed counter (module 492684): hours only when there are some, every part two digits.
pub(super) fn elapsed_text(seconds: u64) -> String {
    let (hours, minutes, seconds) = ((seconds / 3600) % 24, (seconds / 60) % 60, seconds % 60);
    let duration = if hours > 0 {
        format!("{hours:02}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    };
    dc_intl::format("M9Fexd", &[("duration", duration.into())])
}

impl Root {
    /// `panel_8eCwJY activityPanel`: the visible game first, otherwise the embedded activity and Leave. It sits
    /// above the call panel (golden: 57px, a 12px pad, the 32px row, a 1px rule).
    pub(super) fn activity_panel(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if let Some(panel) = self.running_game_panel(cx) {
            return Some(panel);
        }
        let running = self.activities.running.as_ref()?;
        let app = running.application_id.clone();
        let name = if running.name.is_empty() {
            self.activities.names.get(&app).cloned().unwrap_or_default()
        } else {
            running.name.clone()
        };
        let picture = self.images.get(&format!("shelf-icon:{app}")).cloned();
        let elapsed = elapsed_text(running.started.elapsed().as_secs());
        let invite_app = app.clone();
        let invite_name = name.clone();
        let invite_btn = self.with_tip(
            "activity-invite-tip",
            Tip::text(dc_intl::t("6F9ivu"), Side::Top),
            div()
                .id("activity-invite-play")
                .size(px(32.))
                .rounded(px(8.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|style| style.bg(color("--interactive-background-hover")))
                .child(icon("user_plus", 18., "--interactive-icon-default"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let is_private = this
                        .stores
                        .me()
                        .and_then(|u| this.stores.known_status(u.id))
                        .is_some_and(|s| s == "invisible");
                    this.open_activity_invite_modal(
                        invite_app.clone(),
                        invite_name.clone(),
                        format!("party-{}", invite_app),
                        is_private,
                        cx,
                    );
                })),
            cx,
        );
        let leave = self.with_tip(
            "activity-leave-tip",
            Tip::text("Leave Activity", Side::Top),
            div()
                .id("activity-leave")
                .size(px(32.))
                .rounded(px(8.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|style| style.bg(color("--interactive-background-hover")))
                .child(icon("activity_leave", 20., "--interactive-icon-default"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.leave_activity_by_hand(cx);
                    cx.notify();
                })),
            cx,
        );
        Some(
            div()
                .parity_below("activity-panel", 1.)
                .id("activity-panel")
                .w_full()
                .h(px(57.))
                .flex_none()
                .px(px(12.))
                .py(px(12.))
                .bg(color("--background-surface-high"))
                .border_b_1()
                .border_color(color("--background-mod-subtle"))
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .size(px(32.))
                                .flex_none()
                                .rounded(px(8.))
                                .overflow_hidden()
                                .children(
                                    picture
                                        .map(|picture| img(picture).size(px(32.)).rounded(px(8.))),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .text_size(px(16.))
                                        .line_height(px(18.))
                                        .font_weight(FontWeight(500.))
                                        .text_color(color("--text-strong"))
                                        .child(name),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .line_height(px(13.))
                                        .font_weight(FontWeight(500.))
                                        .text_color(color("--text-subtle"))
                                        .child(elapsed),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .child(invite_btn)
                        .child(leave),
                )
                .into_any_element(),
        )
    }

    /// Module 677793 — Floating Activity / Conjure Frame PiP window (`card_SX_Cl2`, 320x180):
    /// renders the activity's cover art, a 40px top hover toolbar (`toolbar_SX_Cl2`, mini guild
    /// icon, app name, Open/Maximize, Hide overlay, and `VkMnR2` "Close App"), plus the
    /// bottom-right audio mute pill (`dxBzpe` / `bd0Ufh`). Drawn above the consent scrim.
    pub(super) fn activity_pip_layer(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        // The video window takes the place first (`pipVideoWindow ?? pipActivityWindow`, module 197808), unless the
        // user switched to Activity via module 6155 (`PictureInPictureStore`).
        if !self.activities.pip || self.activities.pip_hidden || self.video_pip_shown() {
            return None;
        }
        let running = self.activities.running.as_ref()?;
        let (x, y, width, height) = pip_bounds(window);
        let app_id = running.application_id.clone();
        let raw_app_name = if running.name.is_empty() {
            self.activities
                .names
                .get(&app_id)
                .cloned()
                .unwrap_or_default()
        } else {
            running.name.clone()
        };
        let target_guild = running.guild;
        let target_channel = running.channel;
        let ch_name = self
            .stores
            .guild(target_guild)
            .and_then(|g| g.channels.iter().find(|c| c.id == target_channel))
            .map(|c| c.name.as_str());
        let resolved_title = pip_activity_title(
            (!raw_app_name.is_empty()).then_some(raw_app_name.as_str()),
            ch_name,
        );
        let app_name = if resolved_title.is_empty() {
            "Activity".to_owned()
        } else {
            resolved_title.to_owned()
        };
        let me_id = self.stores.current_user.as_ref().map(|u| u.id).unwrap_or(0);
        let pip_candidates: Vec<ActivityPipCandidate> = self
            .stores
            .voice_members(target_guild, target_channel)
            .iter()
            .map(|vs| ActivityPipCandidate {
                user_id: vs.user_id,
                is_activity: false,
                is_stream: vs.self_stream,
                has_video: vs.self_video || vs.self_stream,
            })
            .collect();
        let _featured_pip_participant = select_activity_pip_participant(&pip_candidates, me_id);
        let cover = self.images.get(&format!("shelf-banner:{app_id}")).cloned();
        let guild_icon_img = self.images.get(&format!("guild:{target_guild}")).cloned();
        let guild_acronym: String = self
            .stores
            .guild(target_guild)
            .map(|g| {
                g.name
                    .split_whitespace()
                    .filter_map(|w| w.chars().next())
                    .take(2)
                    .collect()
            })
            .unwrap_or_default();
        let guild_badge = (target_guild != 0).then(|| match guild_icon_img {
            Some(pic) => img(pic)
                .size(px(20.))
                .rounded(px(4.))
                .flex_none()
                .into_any_element(),
            None => div()
                .size(px(20.))
                .rounded(px(4.))
                .flex_none()
                .bg(color("--background-brand"))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(9.))
                .font_weight(FontWeight(600.))
                .text_color(color("--white"))
                .child(guild_acronym)
                .into_any_element(),
        });
        let muted = self.activities.pip_muted;
        let open_tip = pip_open_label(&app_name);
        let hide_tip = pip_intl_or("tfKtLw", "Hide overlay");
        let close_tip = dc_intl::t("VkMnR2");
        let mute_tip = pip_mute_label(muted);
        #[cfg(feature = "capture")]
        let controls_always_visible = self.activities.pip_controls_pinned;
        #[cfg(not(feature = "capture"))]
        let controls_always_visible = false;

        let toolbar_btn = |id: &'static str, glyph: &'static str, tint: &'static str| {
            div()
                .id(id)
                .size(px(26.))
                .rounded(px(6.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|s| s.bg(color("--interactive-background-hover")))
                .child(icon(glyph, 16., tint))
        };

        let open_btn = self.with_tip(
            "activity-pip-open-tip",
            Tip::body(Body::Text(open_tip.into()), Side::Top),
            toolbar_btn(
                "activity-pip-open",
                "maximize",
                "--interactive-icon-default",
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.activities.pip = false;
                this.activities.text_stage_minimized = false;
                this.activities.pip_hidden = false;
                if target_guild != 0 {
                    this.guild = Some(target_guild);
                }
                if target_channel != 0 {
                    this.channel = Some(target_channel);
                }
                cx.notify();
            })),
            cx,
        );
        let hide_btn = self.with_tip(
            "activity-pip-hide-tip",
            Tip::body(Body::Text(hide_tip.into()), Side::Top),
            toolbar_btn(
                "activity-pip-hide",
                "minimize",
                "--interactive-icon-default",
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.activities.pip_hidden = true;
                cx.notify();
            })),
            cx,
        );
        let app_id_num = app_id.parse::<dc_state::Id>().unwrap_or_default();
        let more_btn = self.with_tip(
            "activity-pip-more-tip",
            Tip::text(dc_intl::t("SS9Y6P"), Side::Top),
            toolbar_btn(
                "activity-pip-more",
                "more_horizontal",
                "--interactive-icon-default",
            )
            .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                if app_id_num != 0 {
                    this.open_context_menu(
                        super::context_menu::Target::ActivityPopoutOverflow {
                            app_id: app_id_num,
                            show_device_permissions: false,
                        },
                        event.position(),
                        cx,
                    );
                }
            })),
            cx,
        );
        let close_btn = self.with_tip(
            "activity-pip-close-tip",
            Tip::text(close_tip, Side::Top),
            toolbar_btn("activity-pip-close", "close", "--interactive-icon-default").on_click(
                cx.listener(|this, _, _, cx| {
                    this.leave_activity_by_hand(cx);
                    cx.notify();
                }),
            ),
            cx,
        );

        let toolbar = div()
            .parity("activity-pip-toolbar")
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(40.))
            .px(px(10.))
            .bg(color("--background-surface-high"))
            .border_b_1()
            .border_color(color("--border-subtle"))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .when(!controls_always_visible, |bar| {
                bar.invisible()
                    .group_hover("activity-pip-card", |s| s.visible())
            })
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .children(guild_badge)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .text_size(px(14.))
                            .line_height(px(18.))
                            .font_weight(FontWeight(500.))
                            .text_color(color("--text-strong"))
                            .child(app_name),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(more_btn)
                    .child(open_btn)
                    .child(hide_btn)
                    .child(close_btn),
            );

        let mute_badge = div().absolute().bottom(px(8.)).right(px(8.)).child(
            self.with_tip(
                "activity-pip-mute-tip",
                Tip::body(Body::Text(mute_tip.into()), Side::Top),
                div()
                    .id("activity-pip-mute")
                    .size(px(28.))
                    .rounded_full()
                    .bg(gpui::rgba(0x111214cc))
                    .border_1()
                    .border_color(gpui::rgba(0xffffff22))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|s| s.bg(gpui::rgba(0x111214ee)))
                    .child(icon(
                        if muted {
                            "clips_voice_off"
                        } else {
                            "clips_voice_on"
                        },
                        16.,
                        if muted { "--status-danger" } else { "--white" },
                    ))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.activities.pip_muted = !this.activities.pip_muted;
                        cx.notify();
                    })),
                cx,
            ),
        );

        let switcher = self.activity_pip_switcher_overlay(cx);
        Some(
            deferred(
                div()
                    .parity("activity-pip")
                    .id("activity-pip")
                    .group("activity-pip-card")
                    .occlude()
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(width))
                    .h(px(height))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .overflow_hidden()
                    .bg(color("--background-surface-high"))
                    .shadow(vec![gpui::BoxShadow {
                        color: gpui::hsla(0., 0., 0., 0.32),
                        offset: gpui::point(px(0.), px(8.)),
                        blur_radius: px(20.),
                        spread_radius: px(0.),
                        inset: false,
                    }])
                    .children(
                        cover
                            .map(|cover| img(cover).size_full().object_fit(gpui::ObjectFit::Cover)),
                    )
                    .when(
                        self.images.get(&format!("shelf-banner:{app_id}")).is_none(),
                        |card| {
                            card.child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .bg(gpui::rgba(0x1b1e2bff))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon("activity_game", 44., "--text-muted")),
                            )
                        },
                    )
                    .child(toolbar)
                    .child(mute_badge)
                    .children(switcher),
            )
            .with_priority(2)
            .into_any_element(),
        )
    }

    fn activity_context(&self) -> Option<sdk::Context> {
        let running = self.activities.running.as_ref()?;
        let me = self.stores.current_user.as_ref()?;
        let guild_id = Some(running.guild).filter(|g| *g != 0);
        let guild = guild_id.and_then(|gid| self.stores.guild(gid));
        let channel_id = Some(running.channel).filter(|c| *c != 0);

        let participants = running
            .instance
            .participants
            .iter()
            .filter_map(|p| p.user_id.parse::<u64>().ok())
            .filter_map(|id| {
                self.stores
                    .users
                    .get(&id)
                    .cloned()
                    .or_else(|| Some(me.clone()).filter(|me| me.id == id))
            })
            .map(|user| {
                let mut val = user_json(&user);
                let nick = guild_id
                    .and_then(|gid| self.stores.members.get(gid, user.id))
                    .and_then(|m| m.nick.as_deref());
                val["nickname"] = json!(nick);
                val
            })
            .collect();

        let channel = channel_id.and_then(|cid| {
            if let Some(g) = guild {
                if let Some(ch) = g.channels.iter().find(|c| c.id == cid) {
                    return Some(json!({
                        "id": ch.id.to_string(),
                        "guild_id": g.id.to_string(),
                        "name": ch.name,
                        "type": ch.kind.as_u64(),
                        "topic": ch.topic,
                        "bitrate": ch.bitrate,
                        "user_limit": ch.user_limit,
                        "position": ch.position,
                        "voice_states": [],
                        "messages": [],
                    }));
                }
                if let Some(thread) = g.threads.iter().find(|t| t.id == cid) {
                    return Some(json!({
                        "id": thread.id.to_string(),
                        "guild_id": g.id.to_string(),
                        "name": thread.name,
                        "type": thread.kind,
                        "topic": null,
                        "bitrate": 0,
                        "user_limit": 0,
                        "position": 0,
                        "voice_states": [],
                        "messages": [],
                    }));
                }
            }
            self.stores
                .private_channels
                .iter()
                .find(|c| c.id == cid)
                .map(|dm| {
                    json!({
                        "id": dm.id.to_string(),
                        "guild_id": null,
                        "name": dm.name,
                        "type": dm.kind,
                        "topic": null,
                        "bitrate": 0,
                        "user_limit": 0,
                        "position": 0,
                        "voice_states": [],
                        "messages": [],
                    })
                })
        });

        let guild_json = guild.map(|g| {
            let icon_url = g
                .icon
                .as_ref()
                .map(|h| format!("https://cdn.discordapp.com/icons/{}/{h}.webp", g.id));
            json!({
                "id": g.id.to_string(),
                "name": g.name,
                "icon_url": icon_url,
                "members": [],
            })
        });

        let guild_channels = guild
            .map(|g| {
                g.channels
                    .iter()
                    .map(|c| {
                        json!({
                            "id": c.id.to_string(),
                            "name": c.name,
                            "type": c.kind.as_u64(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();

        let channel_permissions = match (guild, self.stores.me()) {
            (Some(g), Some(me_perms)) => {
                let perm_ch = channel_id.and_then(|cid| {
                    g.channels.iter().find(|c| c.id == cid).or_else(|| {
                        g.threads
                            .iter()
                            .find(|t| t.id == cid)
                            .and_then(|t| g.channels.iter().find(|c| c.id == t.parent_id))
                    })
                });
                let bits = match perm_ch {
                    Some(ch) => dc_state::permissions::channel_permissions(g, ch, me_perms),
                    None => dc_state::permissions::guild_permissions(g, me_perms),
                };
                bits.to_string()
            }
            _ => "0".to_owned(),
        };

        let current_guild_member = guild_id.map(|gid| {
            self.stores
                .members
                .get(gid, me.id)
                .map(dc_state::members::Member::to_cache_value)
                .unwrap_or_else(|| {
                    let roles: Vec<String> = guild
                        .map(|g| g.my_roles.iter().map(dc_state::Id::to_string).collect())
                        .unwrap_or_default();
                    json!({
                        "user": user_json(me),
                        "roles": roles,
                        "nick": null,
                        "avatar": null,
                    })
                })
        });

        let guild_members = guild_id
            .map(|gid| {
                self.stores
                    .members
                    .of(gid)
                    .iter()
                    .take(250)
                    .map(dc_state::members::Member::to_cache_value)
                    .collect()
            })
            .unwrap_or_default();

        let relationships = self
            .stores
            .relationships
            .iter()
            .map(|(&uid, &kind)| {
                json!({
                    "id": uid.to_string(),
                    "type": kind,
                    "nickname": self.stores.friend_nickname(uid),
                    "user": self.stores.users.get(&uid).map(user_json),
                })
            })
            .collect();

        Some(sdk::Context {
            application_id: running.application_id.clone(),
            application_name: running.name.clone(),
            party_privacy: crate::rpc::party_privacy(),
            bot_member: bot_membership(
                guild_id,
                self.activities.bot_users.get(&running.application_id),
                |gid, bot| self.stores.members.get(gid, bot).is_some(),
            ),
            origin: super::activity_launch::activity_origin(&running.application_id),
            frame_id: running.frame_id.clone(),
            user: user_json(me),
            channel_id: running.instance.channel_id.clone(),
            guild_id: running.instance.guild_id.clone(),
            participants,
            locale: dc_intl::locale().to_owned(),
            cdn_host: "cdn.discordapp.com".to_owned(),
            api_endpoint: "//discord.com/api".to_owned(),
            custom_id: None,
            referrer_id: None,
            channel,
            guild: guild_json,
            guild_channels,
            channel_permissions,
            current_guild_member,
            guild_members,
            relationships,
        })
    }

    /// Whether one of the app's own overlays is up (the surface would cover it).
    fn overlay_open(&self, _pip: bool) -> bool {
        self.vv.menu.is_some()
            || self.activity_shelf.is_some()
            || self.activities.dialog_open()
            || self.oauth_open()
            || self.voice_dialog_open()
            || self.quick_switcher.is_some()
            || self.rest_captcha.is_some()
    }

    /// The call view's stage in window coordinates, as the last frame painted it.
    fn activity_stage(&self) -> Option<(f32, f32, f32, f32)> {
        let bounds = self.tip_anchors.borrow().get("activity-stage").copied()?;
        Some((
            f32::from(bounds.origin.x),
            f32::from(bounds.origin.y),
            f32::from(bounds.size.width),
            f32::from(bounds.size.height),
        ))
    }

    /// Makes the page match `activities.running`: created once its URL is known and the stage has been painted,
    /// placed on the stage, hidden under overlays, dropped when the activity ends. Called every frame.
    pub(super) fn activity_host_frame(&mut self, window: &Window, cx: &mut Context<Self>) {
        let wanted = self
            .activities
            .running
            .as_ref()
            .and_then(|running| Some((running.launch_id.clone(), running.url.clone()?)));
        let stage_seen = std::mem::take(&mut self.activities.stage_seen);
        self.activities.pip = self.activities.running.is_some() && !stage_seen;
        let Some((launch_id, url)) = wanted else {
            if self.activities.host.take().is_some() {
                cx.notify();
            }
            return;
        };
        if self
            .activities
            .host
            .as_ref()
            .is_some_and(|host| host.launch_id != launch_id || host.url != url)
        {
            self.activities.host = None;
        }
        // With the call view's stage out of sight the page is the picture-in-picture window.
        let pip = !stage_seen;
        // On the stage it steps aside for any layer of the app drawn over it (`web_frames.rs`) and for the sign-in
        // page, a web view of its own that no hitbox stands for.
        let visible = if pip {
            !self.overlay_open(true)
        } else {
            !self.oauth_open() && self.web_surface_shown(STAGE_ANCHOR)
        };
        let stage = if pip {
            Some(pip_bounds(window))
        } else {
            self.activity_stage()
        }
        .map(|bounds| Placement::whole(Area::logical(bounds, window.scale_factor())));
        if self.activities.host.is_none() {
            let (Some(bounds), Some(ctx)) = (stage, self.activity_context()) else {
                return;
            };
            let Some(dir) = crate::storage::data_dir().map(|dir| dir.join("webview")) else {
                return;
            };
            match WebHost::new_with_youtube(
                window,
                dir,
                bounds,
                super::plugin_hooks::youtube_embed_policy(),
            ) {
                Ok(web) => {
                    web.set_visible(visible);
                    let task = cx.spawn(async move |this, cx| {
                        loop {
                            cx.background_executor().timer(POLL).await;
                            if this
                                .update(cx, |root, cx| root.activity_host_poll(cx))
                                .is_err()
                            {
                                return;
                            }
                        }
                    });
                    self.activities.host = Some(ActivityHost {
                        web,
                        bridge: Bridge::new(),
                        ctx,
                        url,
                        launch_id,
                        ready: false,
                        visible,
                        bounds,
                        pending: HashMap::new(),
                        seen: Vec::new(),
                        _poll: task,
                    });
                    tracing::info!("activity page created");
                }
                Err(error) => {
                    tracing::warn!("activity page could not be created: {error}");
                    self.activities.host_failed(&error.to_string());
                }
            }
            return;
        }
        let ctx = self.activity_context();
        let Some(host) = self.activities.host.as_mut() else {
            return;
        };
        if let Some(ctx) = ctx {
            let changed = ctx.participants != host.ctx.participants;
            host.ctx.participants = ctx.participants.clone();
            if changed {
                let actions = host.bridge.participants_changed(&host.ctx);
                self.activity_actions(actions, cx);
            }
        }
        let Some(host) = self.activities.host.as_mut() else {
            return;
        };
        if let Some(bounds) = stage.filter(|bounds| *bounds != host.bounds) {
            host.web.set_placement(bounds);
            host.bounds = bounds;
        }
        if visible != host.visible {
            host.web.set_visible(visible);
            host.visible = visible;
        }
        let actions = host.bridge.set_pip(pip);
        self.activity_actions(actions, cx);
    }

    /// The relay page's events since the last poll.
    fn activity_host_poll(&mut self, cx: &mut Context<Self>) {
        // The panel's counter shows whole seconds.
        let seconds = self
            .activities
            .running
            .as_ref()
            .map(|running| running.started.elapsed().as_secs());
        if seconds != self.activities.shown_seconds {
            self.activities.shown_seconds = seconds;
            cx.notify();
        }
        let Some(host) = self.activities.host.as_mut() else {
            return;
        };
        let events = host.web.poll();
        let mut actions: Vec<Action> = Vec::new();
        let mut failure: Option<String> = None;
        for event in events {
            host.seen.push(
                match &event {
                    HostEvent::Ready => "#ready",
                    HostEvent::Loaded => "#loaded",
                    HostEvent::Message { .. } => "#message",
                    HostEvent::Failed(_) => "#failed",
                }
                .to_owned(),
            );
            match event {
                HostEvent::Failed(why) => {
                    tracing::warn!("activity page failed: {why}");
                    failure = Some(why);
                }
                HostEvent::Ready => {
                    host.ready = true;
                    host.web.open(&host.url);
                }
                HostEvent::Loaded => {
                    // The frame's query parameters, as the page gets them in HELLO.
                    let query: serde_json::Map<String, Value> = host
                        .url
                        .split_once('?')
                        .map(|(_, query)| query)
                        .unwrap_or_default()
                        .split('&')
                        .filter_map(|pair| pair.split_once('='))
                        .filter(|(name, _)| *name != "discord_proxy_ticket")
                        .map(|(name, value)| (name.to_owned(), json!(percent_decode(value))))
                        .collect();
                    let hello = Bridge::hello(&host.ctx, &Value::Object(query));
                    let origin = host.ctx.origin.clone();
                    host.web.post(&hello, &origin);
                }
                HostEvent::Message { origin, data } => {
                    if let Some(cmd) = data[1]["cmd"].as_str().or(data[0]
                        .as_u64()
                        .map(|op| if op == 0 { "HANDSHAKE" } else { "" }))
                        && !cmd.is_empty()
                        // Every console line of a ready page arrives as CAPTURE_LOG.
                        && cmd != "CAPTURE_LOG"
                        && host.seen.len() < 40
                    {
                        host.seen.push(cmd.to_owned());
                    }
                    actions.extend(host.bridge.handle(&origin, &data, &host.ctx));
                }
            }
        }
        if let Some(why) = failure {
            self.activities.host = None;
            self.activities.host_failed(&why);
            self.leave_activity(cx);
            return;
        }
        self.activity_actions(actions, cx);
    }

    /// Carries out what the bridge decided.
    fn activity_actions(&mut self, actions: Vec<Action>, cx: &mut Context<Self>) {
        let mut disconnect = false;
        for action in actions {
            let Some(host) = self.activities.host.as_mut() else {
                return;
            };
            let origin = host
                .bridge
                .origin()
                .map(str::to_owned)
                .unwrap_or_else(|| host.ctx.origin.clone());
            match action {
                Action::Post(message) => host.web.post(&message, &origin),
                Action::Close { code, message } => {
                    host.web.post(
                        &json!([2, {"code": code, "message": message}]),
                        &host.ctx.origin,
                    );
                }
                Action::Unhandled(command) => {
                    tracing::warn!(
                        command,
                        "activity asked for something this client does not do"
                    );
                }
                Action::Disconnected { code } => {
                    tracing::info!(code, "activity closed its connection");
                    disconnect = true;
                }
                Action::Ask(ask) => self.activity_ask(ask, cx),
            }
        }
        if disconnect {
            self.leave_activity(cx);
        }
    }

    fn activity_ask(&mut self, ask: Ask, cx: &mut Context<Self>) {
        let Some(host) = self.activities.host.as_mut() else {
            return;
        };
        match ask {
            Ask::Authorize { nonce, args } => self.oauth_begin(nonce, &args, cx),
            Ask::Authenticate { nonce, token } => {
                host.pending.insert(
                    nonce.clone(),
                    ("AUTHENTICATE".to_owned(), Some(token.clone())),
                );
                let _ = self.requests.send(Request::BearerGet {
                    key: format!("{ACTIVITY_PREFIX}ask:{nonce}"),
                    route: "/oauth2/@me".to_owned(),
                    bearer: token,
                });
            }
            Ask::ProxyTicket { nonce } => {
                host.pending.insert(
                    nonce.clone(),
                    ("REQUEST_PROXY_TICKET_REFRESH".to_owned(), None),
                );
                let (Some(app), Some(channel)) = (
                    self.activities
                        .running
                        .as_ref()
                        .map(|r| r.application_id.clone()),
                    self.activities.running.as_ref().map(|r| r.channel),
                ) else {
                    return;
                };
                let _ = self.requests.send(Request::Rest {
                    key: Some(format!("{ACTIVITY_PREFIX}ask:{nonce}")),
                    method: reqwest::Method::POST,
                    route: format!("/applications/{app}/proxy-tickets"),
                    body: Some(super::activity_launch::ticket_body(channel)),
                });
            }
            Ask::EncourageHardwareAcceleration { nonce } => {
                let answer = self.encourage_hardware_acceleration();
                cx.notify();
                if let Some(host) = self.activities.host.as_mut() {
                    let action =
                        host.bridge
                            .answer("ENCOURAGE_HW_ACCELERATION", &nonce, Ok(answer));
                    self.activity_actions(vec![action], cx);
                }
            }
            Ask::OpenExternalLink { nonce, url } => {
                // The untrusted-link confirmation of the official client is not built: no link opens.
                tracing::debug!(
                    length = url.len(),
                    "activity asked to open a link: not opened"
                );
                let action =
                    host.bridge
                        .answer("OPEN_EXTERNAL_LINK", &nonce, Ok(json!({"opened": false})));
                self.activity_actions(vec![action], cx);
            }
            Ask::ShareLink {
                nonce,
                message,
                custom_id,
                link_id,
            } => {
                let (app_id, app_name) = self
                    .activities
                    .running
                    .as_ref()
                    .map(|r| (r.application_id.clone(), r.name.clone()))
                    .unwrap_or_else(|| ("0".to_owned(), "Activity".to_owned()));
                let me = self.stores.current_user.as_ref().map(|u| u.id.to_string());
                let share_url = super::forward::build_activity_share_url(
                    &app_id,
                    custom_id.as_deref(),
                    link_id.as_deref(),
                    me.as_deref(),
                );
                let content = if message.trim().is_empty() {
                    share_url.clone()
                } else {
                    format!("{message}\n{share_url}")
                };
                self.open_share_activity(
                    super::forward::ShareActivity {
                        application_id: app_id,
                        application_name: app_name,
                        preview_title: None,
                        subtitle: (!message.trim().is_empty()).then_some(message),
                        share_url,
                        content,
                        image_url: None,
                        media_counts: (0, 0, 0),
                        extra_media: 0,
                        sdk_cmd: Some(("SHARE_LINK".to_owned(), nonce)),
                        did_copy_link: false,
                    },
                    None,
                    cx,
                );
            }
            Ask::ShareContent { nonce, args } => {
                let (app_id, app_name) = self
                    .activities
                    .running
                    .as_ref()
                    .map(|r| (r.application_id.clone(), r.name.clone()))
                    .unwrap_or_else(|| ("0".to_owned(), "Activity".to_owned()));
                let me = self.stores.current_user.as_ref().map(|u| u.id.to_string());
                let custom_id = args["custom_id"].as_str();
                let link_id = args["link_id"].as_str();
                let share_url = super::forward::build_activity_share_url(
                    &app_id,
                    custom_id,
                    link_id,
                    me.as_deref(),
                );
                let preview_title = args["preview_title"]
                    .as_str()
                    .or_else(|| args["title"].as_str())
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                let subtitle = args["subtitle"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                let content = args["content"]
                    .as_str()
                    .or_else(|| args["message"].as_str())
                    .unwrap_or(&share_url)
                    .to_owned();
                let image_url = args["media_urls"]
                    .as_array()
                    .and_then(|arr| arr.first())
                    .and_then(Value::as_str)
                    .or_else(|| args["image_url"].as_str())
                    .map(str::to_owned);
                let mut imgs = 0usize;
                let mut vids = 0usize;
                let mut files = 0usize;
                if let Some(arr) = args["media_urls"].as_array() {
                    for u in arr.iter().filter_map(Value::as_str) {
                        let lower = u.to_lowercase();
                        if lower.ends_with(".mp4")
                            || lower.ends_with(".webm")
                            || lower.ends_with(".mov")
                        {
                            vids += 1;
                        } else if lower.ends_with(".png")
                            || lower.ends_with(".jpg")
                            || lower.ends_with(".jpeg")
                            || lower.ends_with(".gif")
                            || lower.ends_with(".webp")
                        {
                            imgs += 1;
                        } else {
                            files += 1;
                        }
                    }
                }
                let total_media = imgs + vids + files;
                self.open_share_activity(
                    super::forward::ShareActivity {
                        application_id: app_id,
                        application_name: app_name,
                        preview_title,
                        subtitle,
                        share_url,
                        content,
                        image_url,
                        media_counts: (imgs, vids, files),
                        extra_media: total_media.saturating_sub(1),
                        sdk_cmd: Some(("SHARE_CONTENT".to_owned(), nonce)),
                        did_copy_link: false,
                    },
                    None,
                    cx,
                );
            }
            Ask::ShareMoment { nonce, media_url } => {
                let (app_id, app_name) = self
                    .activities
                    .running
                    .as_ref()
                    .map(|r| (r.application_id.clone(), r.name.clone()))
                    .unwrap_or_else(|| ("0".to_owned(), "Activity".to_owned()));
                self.open_share_moment(
                    super::forward::ShareMoment {
                        application_id: app_id,
                        application_name: app_name,
                        media_url,
                        copied: false,
                        sdk_cmd: Some(("OPEN_SHARE_MOMENT_DIALOG".to_owned(), nonce)),
                    },
                    None,
                    cx,
                );
            }
            Ask::GetEntitlements { nonce, cmd } => {
                host.pending.insert(nonce.clone(), (cmd, None));
                let Some(app) = self
                    .activities
                    .running
                    .as_ref()
                    .map(|r| r.application_id.clone())
                else {
                    return;
                };
                let _ = self.requests.send(Request::Fetch {
                    key: format!("{ACTIVITY_PREFIX}ask:{nonce}"),
                    route: format!("/applications/{app}/entitlements?exclude_ended=true"),
                });
            }
            Ask::GetSkus { nonce, cmd } => {
                host.pending.insert(nonce.clone(), (cmd, None));
                let Some(app) = self
                    .activities
                    .running
                    .as_ref()
                    .map(|r| r.application_id.clone())
                else {
                    return;
                };
                let _ = self.requests.send(Request::Fetch {
                    key: format!("{ACTIVITY_PREFIX}ask:{nonce}"),
                    route: format!("/applications/{app}/skus"),
                });
            }
            Ask::OpenInviteDialog { nonce } => {
                let (app_id, app_name) = self
                    .activities
                    .running
                    .as_ref()
                    .map(|r| (r.application_id.clone(), r.name.clone()))
                    .unwrap_or_else(|| ("0".to_owned(), "Activity".to_owned()));
                let is_private = self
                    .stores
                    .me()
                    .and_then(|u| self.stores.known_status(u.id))
                    .is_some_and(|s| s == "invisible");
                self.open_activity_invite_modal(
                    app_id.clone(),
                    app_name,
                    format!("party-{app_id}"),
                    is_private,
                    cx,
                );
                if let Some(host) = self.activities.host.as_mut() {
                    let action = host.bridge.answer("OPEN_INVITE_DIALOG", &nonce, Ok(Value::Null));
                    self.activity_actions(vec![action], cx);
                }
            }
            Ask::GetQuestEnrollmentStatus { nonce, quest_id } => {
                // Module 596339 `LX[GET_QUEST_ENROLLMENT_STATUS]`.
                let result = self.activity_quest_enrollment(&quest_id).ok_or_else(|| {
                    (
                        sdk::code::INVALID_COMMAND,
                        format!("Quest not found: {quest_id}"),
                    )
                });
                self.activity_reply("GET_QUEST_ENROLLMENT_STATUS", &nonce, result, cx);
            }
            Ask::QuestStartTimer { nonce, quest_id } => {
                // Module 596339 `LX[QUEST_START_TIMER]` + module 378187 `QUEST_APPLICATION_START_TIMER`.
                let app_id = self
                    .activities
                    .running
                    .as_ref()
                    .map(|r| r.application_id.as_str());
                let result = match self.quests.store.get_quest(&quest_id) {
                    Some(q)
                        if app_id.is_some() && q.play_activity_task_application_id() == app_id =>
                    {
                        if q.is_enrolled() {
                            Ok(())
                        } else {
                            Err((
                                sdk::code::INVALID_COMMAND,
                                "User is not enrolled in quest".to_owned(),
                            ))
                        }
                    }
                    _ => Err((
                        sdk::code::INVALID_COMMAND,
                        format!("Quest not found: {quest_id}"),
                    )),
                };
                let result = result.map(|()| {
                    self.quests.manual_activity_heartbeats.insert(quest_id);
                    self.sync_quest_heartbeats(cx);
                    json!({ "success": true })
                });
                self.activity_reply("QUEST_START_TIMER", &nonce, result, cx);
            }
            Ask::GetQuest { nonce } => {
                // Module 596339 `LX[GET_QUEST]`: `jm(quests, applicationId, true)`, the earliest enrollment first and
                // unenrolled quests last.
                let app_id = self
                    .activities
                    .running
                    .as_ref()
                    .map(|r| r.application_id.clone())
                    .unwrap_or_default();
                let now_ms = chrono::Utc::now().timestamp_millis();
                let result =
                    get_quest_reply(&self.quests.store, &app_id, now_ms).ok_or_else(|| {
                        (
                            sdk::code::INVALID_COMMAND,
                            "No eligible quests found".to_owned(),
                        )
                    });
                self.activity_reply("GET_QUEST", &nonce, result, cx);
            }
            Ask::QuestEnrollmentSubscribe { nonce, quest_id } => {
                // Module 596339 `yk[QUEST_ENROLLMENT_STATUS_UPDATE]` refuses a quest of another application; otherwise
                // the subscription is answered and the current status follows.
                let enrollment = self.activity_quest_enrollment(&quest_id);
                let Some(host) = self.activities.host.as_mut() else {
                    return;
                };
                let actions = match enrollment {
                    Some(payload) => host.bridge.quest_subscribed(&nonce, &quest_id, payload),
                    None => vec![host.bridge.answer(
                        "SUBSCRIBE",
                        &nonce,
                        Err((
                            sdk::code::INVALID_COMMAND,
                            format!("Quest not found: {quest_id}"),
                        )),
                    )],
                };
                self.activity_actions(actions, cx);
            }
        }
    }

    /// Answers a command of the page that waited for the user or the network.
    /// The `QUEST_ENROLLMENT_STATUS_UPDATE` payload of a quest the running activity may ask about (module 596339:
    /// `TP(quest)` must be the activity's application), `None` otherwise.
    fn activity_quest_enrollment(&self, quest_id: &str) -> Option<Value> {
        let app_id = self.activities.running.as_ref()?.application_id.as_str();
        let quest = self.quests.store.get_quest(quest_id)?;
        (quest.activity_task_application_id() == Some(app_id))
            .then(|| quest_enrollment_payload(quest))
    }

    /// `handleQuestEnrollSuccess` of module 596339: an enrollment is pushed to the activity subscribed to that quest.
    pub(super) fn push_activity_quest_enrollment(
        &mut self,
        quest_id: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(payload) = self.activity_quest_enrollment(quest_id) else {
            return;
        };
        let Some(host) = self.activities.host.as_ref() else {
            return;
        };
        let actions = host.bridge.quest_enrollment_status(quest_id, payload);
        self.activity_actions(actions, cx);
    }

    pub(super) fn activity_reply(
        &mut self,
        cmd: &str,
        nonce: &str,
        result: Result<Value, (u32, String)>,
        cx: &mut Context<Self>,
    ) {
        let Some(host) = self.activities.host.as_mut() else {
            return;
        };
        let action = host.bridge.answer(cmd, nonce, result);
        self.activity_actions(vec![action], cx);
    }

    /// The network answer to an `Ask`.
    pub(super) fn activity_ask_answered(
        &mut self,
        nonce: &str,
        body: &Value,
        cx: &mut Context<Self>,
    ) {
        let me = self
            .stores
            .current_user
            .as_ref()
            .map(|user| user.id.to_string());
        let app = self
            .activities
            .running
            .as_ref()
            .map(|r| r.application_id.clone());
        let Some(host) = self.activities.host.as_mut() else {
            return;
        };
        let Some((cmd, token)) = host.pending.remove(nonce) else {
            return;
        };
        let ok = body["ok"].as_bool() == Some(true);
        let data = &body["body"];
        let result: Result<Value, (u32, String)> = match cmd.as_str() {
            "AUTHENTICATE" => {
                if !ok {
                    Err((sdk::code::INVALID_TOKEN, "Invalid access token".to_owned()))
                } else if data["application"]["id"].as_str() != app.as_deref() {
                    Err((
                        sdk::code::INVALID_CLIENTID,
                        "Application does not match the connection's".to_owned(),
                    ))
                } else if data["user"]["id"].as_str() != me.as_deref() {
                    Err((
                        sdk::code::INVALID_TOKEN,
                        "Token does not match current user".to_owned(),
                    ))
                } else {
                    Ok(json!({
                        "application": data["application"],
                        "user": data["user"],
                        "access_token": token,
                        "expires": data["expires"],
                        "scopes": data["scopes"],
                    }))
                }
            }
            "GET_ENTITLEMENTS" | "GET_ENTITLEMENTS_EMBEDDED" => {
                let list = if ok {
                    data.as_array()
                        .cloned()
                        .or_else(|| data["entitlements"].as_array().cloned())
                        .unwrap_or_default()
                } else {
                    Vec::new()
                };
                Ok(json!({ "entitlements": list }))
            }
            "GET_SKUS" | "GET_SKUS_EMBEDDED" => {
                let list = if ok {
                    data.as_array()
                        .cloned()
                        .or_else(|| data["skus"].as_array().cloned())
                        .unwrap_or_default()
                } else {
                    Vec::new()
                };
                Ok(json!({ "skus": list }))
            }
            _ => match data["ticket"].as_str() {
                Some(ticket) if ok => {
                    if let Some(running) = self.activities.running.as_mut() {
                        running.ticket = Some(ticket.to_owned());
                    }
                    Ok(json!({"ticket": ticket}))
                }
                _ => Err((
                    sdk::code::UNKNOWN_ERROR,
                    "Failed to create proxy ticket".to_owned(),
                )),
            },
        };
        let Some(host) = self.activities.host.as_mut() else {
            return;
        };
        let action = host.bridge.answer(&cmd, nonce, result);
        self.activity_actions(vec![action], cx);
    }

    #[cfg(feature = "capture")]
    pub(crate) fn script_activity_pip(&mut self, arg: &str, cx: &mut Context<Self>) -> String {
        if arg.eq_ignore_ascii_case("close") {
            self.activities.pip = false;
            self.activities.pip_controls_pinned = false;
            self.activities.running = None;
            cx.notify();
            return "activity-pip: closed".to_owned();
        }
        let gid = self
            .guild
            .or_else(|| self.stores.guilds.first().map(|g| g.id))
            .unwrap_or(1);
        let cid = self.channel.unwrap_or(1);
        self.activities.running = Some(super::activity_launch::Running {
            application_id: "880218394199220334".to_owned(),
            name: "Watch Together".to_owned(),
            launch_id: "capture-launch".to_owned(),
            location_id: "capture-loc".to_owned(),
            channel: cid,
            guild: gid,
            instance: super::activity_launch::Instance {
                application_id: "880218394199220334".to_owned(),
                launch_id: "capture-launch".to_owned(),
                composite_instance_id: "capture-comp".to_owned(),
                location_id: "capture-loc".to_owned(),
                channel_id: Some(cid.to_string()),
                guild_id: Some(gid.to_string()),
                participants: Vec::new(),
            },
            ticket: None,
            url: None,
            frame_id: "capture-frame".to_owned(),
            started: std::time::Instant::now(),
        });
        self.activities.pip = true;
        self.activities.pip_hidden = false;
        self.activities.pip_muted = arg.eq_ignore_ascii_case("muted");
        self.activities.pip_controls_pinned = true;
        cx.notify();
        format!("activity-pip: open muted={}", self.activities.pip_muted)
    }
}

/// Module 12830 (`111518.n`): 7 lifecycle states of the Voice Channel Conjure / Embedded App Surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub(crate) enum VoiceAppSurfaceState {
    Launched,
    RenderingElsewhere,
    NoApplication,
    DoesNotSupportSurface,
    Error,
    AwaitingLaunch,
    Loading,
}

/// Module 12830: candidate voice participant for the single-slot Activity PiP overlay.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ActivityPipCandidate {
    pub user_id: dc_state::Id,
    pub is_activity: bool,
    pub is_stream: bool,
    pub has_video: bool,
}

/// Module 12830 (`A`): selects the single priority non-self video participant for the PiP overlay
/// (excludes `ACTIVITY`, self, and non-video; prefers first `STREAM` participant else first video).
pub(crate) fn select_activity_pip_participant(
    candidates: &[ActivityPipCandidate],
    me_id: dc_state::Id,
) -> Option<dc_state::Id> {
    let eligible = candidates
        .iter()
        .filter(|c| !c.is_activity && c.user_id != me_id && c.has_video);
    eligible
        .clone()
        .find(|c| c.is_stream)
        .or_else(|| eligible.into_iter().next())
        .map(|c| c.user_id)
}

/// Module 12830 (`378859.A`): localized status heading & optional error line for each non-launched state.
pub(crate) fn voice_app_surface_status_copy(
    state: VoiceAppSurfaceState,
) -> Option<(String, Option<String>)> {
    match state {
        VoiceAppSurfaceState::RenderingElsewhere => Some((dc_intl::t("2KIDX+").to_owned(), None)),
        VoiceAppSurfaceState::NoApplication => Some((
            if dc_intl::has_key("TQptZV") {
                dc_intl::t("TQptZV").to_owned()
            } else {
                "This app couldn't be found.".to_owned()
            },
            None,
        )),
        VoiceAppSurfaceState::DoesNotSupportSurface => Some((
            if dc_intl::has_key("13FYwI") {
                dc_intl::t("13FYwI").to_owned()
            } else {
                "This app can't run in a voice channel.".to_owned()
            },
            None,
        )),
        VoiceAppSurfaceState::Error => Some((
            dc_intl::t("VquUff").to_owned(),
            Some(dc_intl::t("Sd9D/R").to_owned()),
        )),
        _ => None,
    }
}

/// Module 56129 (`Mp` / `gE` / `tM`): embedded-activity PiP control modes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub(crate) enum EmbeddedActivityPipMode {
    /// `tM`: interactive PiP collapsible 12px -> 40px top header with `2TiKgS` / `oN8bqe` chevron.
    InteractiveHeader { expanded: bool, show_expand: bool },
    /// `Mp`: text-channel activity PiP overlay (top back/title + bottom participants + leave).
    TextActivity,
    /// `gE`: voice-channel non-interactive activity PiP overlay (video toggle + popout + leave).
    VoiceActivity {
        can_popout: bool,
        camera_unavailable: bool,
    },
}

/// Module 56129 (`F`): expand/collapse aria-label (`2TiKgS` "Collapse" vs `oN8bqe` "Picture in Picture, Expand").
pub(crate) fn pip_expand_aria_label(expanded: bool) -> &'static str {
    if expanded {
        dc_intl::t("2TiKgS")
    } else {
        dc_intl::t("oN8bqe")
    }
}

/// Module 56129: resolves PiP header title (`application.name ?? channel_name ?? ""`).
pub(crate) fn pip_activity_title<'a>(
    app_name: Option<&'a str>,
    channel_name: Option<&'a str>,
) -> &'a str {
    app_name
        .filter(|s| !s.trim().is_empty())
        .or_else(|| channel_name.filter(|s| !s.trim().is_empty()))
        .unwrap_or("")
}

impl Root {
    /// Whether an embedded Activity WebView stage is actively focused in the main view (voice call stage or
    /// non-minimized text-channel stage). Ephemeral sidebar hover popouts (`VoiceUserPopout`) stay closed while this
    /// is true so hovering over call participants in the sidebar does not occlude and hide the live Activity window.
    pub(super) fn activity_stage_focused(&self) -> bool {
        let Some(running) = self.activities.running.as_ref() else {
            return false;
        };
        if running.url.is_none() || self.activities.pip_hidden {
            return false;
        }
        let in_running_call = self
            .call
            .as_ref()
            .is_some_and(|call| call.channel == running.channel);
        let in_voice_stage = in_running_call
            && (self.vv.fullscreen
                || (self.channel == Some(running.channel)
                    && self.voice_view_open()
                    && !self.call_popped_out()));
        let in_text_stage = !in_running_call
            && self.channel == Some(running.channel)
            && !self.activities.text_stage_minimized;
        let in_frame_stage = running.channel == 0 && !self.activities.text_stage_minimized;
        in_voice_stage || in_text_stage || in_frame_stage
    }

    /// The `setInterval` of `ew` (module 61387): while the shown quest progresses, its header reads the progress again
    /// a second later. Armed from the render, so it stops with the stage or once the quest stops progressing.
    fn schedule_quest_header_refresh(&self, cx: &mut Context<Self>) {
        if self.activities.quest_refresh_armed.replace(true) {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(1000))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.activities.quest_refresh_armed.set(false);
                cx.notify();
            });
        })
        .detach();
    }

    /// Renders the focused overlay stage for a contextless Main Frame activity (`channel == 0`,
    /// e.g. Quest activities launched from Quest Home / Quest Bar via `launch_frame_activity`).
    pub(super) fn frame_activity_stage_layer(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let running = self.activities.running.as_ref()?;
        if running.channel != 0
            || self.activities.text_stage_minimized
            || self.activities.pip_hidden
        {
            return None;
        }
        let app_id = running.application_id.clone();
        let app_name = if running.name.is_empty() {
            self.activities
                .names
                .get(&app_id)
                .cloned()
                .unwrap_or_else(|| "Activity".to_owned())
        } else {
            running.name.clone()
        };
        let now_ms = chrono::Utc::now().timestamp_millis();
        // Module 131862: the header follows `jm(quests, applicationId, true)[0]` and reads `O9(quest, true)`.
        let store = &self.quests.store;
        let header = store.activity_header_quest(&app_id, now_ms).map(|q| {
            let progressing = store.is_progressing_on_desktop(&q.id);
            (
                q.activity_header_progress(now_ms, progressing),
                q.progress_refreshes(now_ms, progressing),
            )
        });
        if header.as_ref().is_some_and(|(_, refreshes)| *refreshes) {
            self.schedule_quest_header_refresh(cx);
        }
        let quest_progress = header.map(|(progress, _)| progress);
        self.activities.stage_seen = true;
        let stage_inner: AnyElement = if running.url.is_some() {
            div()
                .relative()
                .size_full()
                .child(self.anchor_probe("activity-stage"))
                .child(self.web_frames.probe_stage(STAGE_ANCHOR.to_owned()))
                .into_any_element()
        } else {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(super::voice_view::spinner())
                .into_any_element()
        };
        Some(
            div()
                .id("frame-activity-backdrop")
                .absolute()
                .inset_0()
                .bg(gpui::rgba(0x000000A6))
                .p(px(28.))
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .id("frame-activity-stage")
                        .size_full()
                        .max_w(px(1160.))
                        .max_h(px(740.))
                        .rounded(px(12.))
                        .border_1()
                        .border_color(color("--border-subtle"))
                        .bg(color("--black"))
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .h(px(40.))
                                .flex_none()
                                .px(px(12.))
                                .bg(color("--background-surface-high"))
                                .border_b_1()
                                .border_color(color("--border-subtle"))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .min_w_0()
                                        .child(icon("activity_game", 16., "--icon-subtle"))
                                        .child(
                                            div()
                                                .truncate()
                                                .text_size(px(14.))
                                                .font_weight(FontWeight(600.))
                                                .text_color(color("--text-strong"))
                                                .child(app_name),
                                        ),
                                )
                                .children(quest_progress.map(|progress| {
                                    let fill_w = (120. * (progress.percent_complete as f32 / 100.))
                                        .clamp(0., 120.);
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .px(px(10.))
                                        .h(px(26.))
                                        .rounded(px(6.))
                                        .bg(color("--background-base-lowest"))
                                        .border_1()
                                        .border_color(color("--border-subtle"))
                                        .child(icon("home_quests", 14., "--icon-subtle"))
                                        .child(
                                            div()
                                                .text_size(px(12.))
                                                .font_weight(FontWeight(600.))
                                                .text_color(color("--text-strong"))
                                                .child(progress.label),
                                        )
                                        .child(
                                            div()
                                                .w(px(120.))
                                                .h(px(5.))
                                                .rounded_full()
                                                .bg(gpui::rgba(0xffffff1f))
                                                .overflow_hidden()
                                                .child(
                                                    div()
                                                        .h_full()
                                                        .w(px(fill_w))
                                                        .rounded_full()
                                                        .bg(gpui::linear_gradient(
                                                            90.,
                                                            gpui::linear_color_stop(
                                                                gpui::rgba(0x5865f2ff),
                                                                0.,
                                                            ),
                                                            gpui::linear_color_stop(
                                                                gpui::rgba(0x44fc7eff),
                                                                1.,
                                                            ),
                                                        )),
                                                ),
                                        )
                                }))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .child(
                                            div()
                                                .id("frame-activity-minimize")
                                                .size(px(28.))
                                                .rounded(px(6.))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .cursor_pointer()
                                                .hover(|s| {
                                                    s.bg(color("--interactive-background-hover"))
                                                })
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.activities.text_stage_minimized = true;
                                                    cx.notify();
                                                }))
                                                .child(icon(
                                                    "minimize",
                                                    16.,
                                                    "--interactive-icon-default",
                                                )),
                                        )
                                        .child(
                                            div()
                                                .id("frame-activity-leave")
                                                .size(px(28.))
                                                .rounded(px(6.))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .cursor_pointer()
                                                .hover(|s| {
                                                    s.bg(color("--interactive-background-hover"))
                                                })
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.leave_activity_by_hand(cx);
                                                    cx.notify();
                                                }))
                                                .child(icon(
                                                    "close",
                                                    16.,
                                                    "--interactive-icon-default",
                                                )),
                                        ),
                                ),
                        )
                        .child(div().flex_1().min_h(px(0.)).w_full().child(stage_inner)),
                )
                .into_any_element(),
        )
    }

    /// Renders the inline Activity stage panel when an activity is running in the currently viewed text/DM channel.
    pub(super) fn text_activity_stage(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let running = self.activities.running.as_ref()?;
        let current_channel = self.channel?;
        if running.channel != current_channel
            || self.activities.text_stage_minimized
            || self.activities.pip_hidden
            || self.call.as_ref().is_some_and(|c| c.channel == running.channel)
        {
            return None;
        }
        let app_name = if running.name.is_empty() {
            self.activities
                .names
                .get(&running.application_id)
                .cloned()
                .unwrap_or_else(|| "Activity".to_owned())
        } else {
            running.name.clone()
        };
        self.activities.stage_seen = true;
        let stage_inner: AnyElement = if running.url.is_some() {
            div()
                .relative()
                .size_full()
                .child(self.anchor_probe("activity-stage"))
                .child(self.web_frames.probe_stage(STAGE_ANCHOR.to_owned()))
                .into_any_element()
        } else {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(super::voice_view::spinner())
                .into_any_element()
        };
        Some(
            div()
                .id("text-activity-stage")
                .flex_none()
                .mx(px(16.))
                .mt(px(8.))
                .mb(px(8.))
                .h(px(420.))
                .rounded(px(10.))
                .border_1()
                .border_color(color("--border-subtle"))
                .bg(color("--black"))
                .overflow_hidden()
                .flex()
                .flex_col()
                .child(
                    div()
                        .h(px(40.))
                        .flex_none()
                        .px(px(12.))
                        .bg(color("--background-surface-high"))
                        .border_b_1()
                        .border_color(color("--border-subtle"))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .min_w_0()
                                .child(icon("activity_game", 16., "--icon-subtle"))
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(14.))
                                        .font_weight(FontWeight(600.))
                                        .text_color(color("--text-strong"))
                                        .child(app_name),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .id("text-activity-minimize")
                                        .size(px(28.))
                                        .rounded(px(6.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .hover(|s| s.bg(color("--interactive-background-hover")))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.activities.text_stage_minimized = true;
                                            cx.notify();
                                        }))
                                        .child(icon("minimize", 16., "--interactive-icon-default")),
                                )
                                .child(
                                    div()
                                        .id("text-activity-leave")
                                        .size(px(28.))
                                        .rounded(px(6.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .hover(|s| s.bg(color("--interactive-background-hover")))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.leave_activity_by_hand(cx);
                                            cx.notify();
                                        }))
                                        .child(icon(
                                            "activity_leave",
                                            16.,
                                            "--interactive-icon-default",
                                        )),
                                ),
                        ),
                )
                .child(div().flex_1().min_h(px(0.)).w_full().child(stage_inner))
                .into_any_element(),
        )
    }

    /// Module 12830 (`VoiceChannelAppSurface`, CSS `649914`): renders the 16:9 embedded app stage
    /// over `--black` with all 7 lifecycle states (`Launched`, `RenderingElsewhere`, `NoApplication`,
    /// `DoesNotSupportSurface`, `Error`, `AwaitingLaunch`/`Loading`).
    pub(super) fn render_voice_channel_app_surface(
        &self,
        state: VoiceAppSurfaceState,
    ) -> AnyElement {
        let stage_inner: AnyElement = match state {
            VoiceAppSurfaceState::Launched => div()
                .relative()
                .size_full()
                .child(self.anchor_probe("activity-stage"))
                // Where the page's view sits, tested for layers drawn over it (`web_frames.rs`).
                .child(self.web_frames.probe_stage(STAGE_ANCHOR.to_owned()))
                .into_any_element(),
            VoiceAppSurfaceState::AwaitingLaunch | VoiceAppSurfaceState::Loading => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(super::voice_view::spinner())
                .into_any_element(),
            _ => {
                let (heading, err) = voice_app_surface_status_copy(state)
                    .unwrap_or_else(|| (dc_intl::t("VquUff").to_owned(), None));
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .p(px(24.))
                    .child(icon("home_shop", 32., "--icon-muted"))
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight(600.))
                            .text_color(color("--text-default"))
                            .child(heading),
                    )
                    .children(err.map(|e| {
                        div()
                            .text_size(px(13.))
                            .text_color(color("--text-feedback-critical"))
                            .child(e)
                    }))
                    .into_any_element()
            }
        };
        div()
            .absolute()
            .left(px(8.))
            .right(px(8.))
            .top(px(56.))
            .bottom(px(96.))
            .rounded(px(8.))
            .bg(color("--black"))
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center()
            .child(div().size_full().child(stage_inner))
            .into_any_element()
    }

    /// Module 56129 (`tM` / `Mp` / `gE` / `ll`): renders the embedded-activity PiP controls bar.
    #[allow(dead_code)]
    pub(super) fn render_embedded_activity_pip_controls(
        &self,
        mode: EmbeddedActivityPipMode,
        title: &str,
        show_toggle_participants: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match mode {
            EmbeddedActivityPipMode::InteractiveHeader {
                expanded,
                show_expand,
            } => div()
                .w_full()
                .h(if expanded { px(40.) } else { px(12.) })
                .px(px(8.))
                .bg(color("--black"))
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(12.))
                        .font_weight(FontWeight(600.))
                        .text_color(color("--white"))
                        .child(if expanded {
                            title.to_owned()
                        } else {
                            String::new()
                        }),
                )
                .when(expanded, |row| {
                    row.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .when(show_expand, |btns| {
                                btns.child(
                                    div()
                                        .id("pip-activity-expand")
                                        .size(px(24.))
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .aria_label(gpui::SharedString::from(
                                            pip_expand_aria_label(expanded),
                                        ))
                                        .child(icon("chevron_down", 16., "--white")),
                                )
                            })
                            .child(
                                div()
                                    .id("pip-activity-leave")
                                    .size(px(24.))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .aria_label(gpui::SharedString::from(dc_intl::t("R/FK4A")))
                                    .child(icon("modal_close", 14., "--white"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.leave_activity(cx);
                                    })),
                            ),
                    )
                })
                .into_any_element(),
            EmbeddedActivityPipMode::TextActivity
            | EmbeddedActivityPipMode::VoiceActivity { .. } => div()
                .relative()
                .size_full()
                .p(px(8.))
                .flex()
                .flex_col()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(icon("clips_back", 16., "--white"))
                        .child(
                            div()
                                .text_size(px(13.))
                                .font_weight(FontWeight(600.))
                                .text_color(color("--white"))
                                .child(title.to_owned()),
                        ),
                )
                .when(show_toggle_participants, |box_el| {
                    box_el.child(
                        div()
                            .id("pip-activity-participants-toggle")
                            .absolute()
                            .right(px(16.))
                            .top(px(72.))
                            .size(px(28.))
                            .rounded_full()
                            .bg(gpui::rgba(0x00000099))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("members_nav", 14., "--white")),
                    )
                })
                .child(
                    div().flex().items_center().justify_end().child(
                        div()
                            .id("pip-activity-bottom-leave")
                            .size(px(28.))
                            .rounded_full()
                            .bg(color("--control-critical-primary-background-default"))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .aria_label(gpui::SharedString::from(dc_intl::t("R/FK4A")))
                            .child(icon("modal_close", 14., "--white"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.leave_activity(cx);
                            })),
                    ),
                )
                .into_any_element(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ActivityPipCandidate, VoiceAppSurfaceState, elapsed_text, pip_activity_title,
        pip_expand_aria_label, pip_mute_label, pip_open_label, select_activity_pip_participant,
        voice_app_surface_status_copy,
    };

    #[test]
    fn the_bot_membership_is_told_only_from_what_the_stores_know() {
        use super::bot_membership;
        let member = |guild: u64, bot: u64| guild == 44 && bot == 7;
        // Outside a guild there is no bot scope; nor for an application the authorize GET named no bot for.
        assert_eq!(bot_membership(None, Some(&Some(7)), member), Some(false));
        assert_eq!(bot_membership(Some(44), Some(&None), member), Some(false));
        // The member list has the bot: it is a member.
        assert_eq!(bot_membership(Some(44), Some(&Some(7)), member), Some(true));
        // The bot is not known yet, or the member list does not have it: cannot be told.
        assert_eq!(bot_membership(Some(44), None, member), None);
        assert_eq!(bot_membership(Some(44), Some(&Some(8)), member), None);
    }

    #[test]
    fn the_sdk_user_carries_the_public_flags_and_the_decoration_like_module_639621() {
        let user = dc_state::User {
            id: 9,
            username: "me".into(),
            discriminator: "0".into(),
            public_flags: 64,
            flags: 1 << 20,
            avatar_decoration: Some(Box::new(dc_state::collectibles::AvatarDecoration {
                sku_id: 77,
                asset: Some("a_deco".into()),
                expires_at: None,
            })),
            ..Default::default()
        };
        let value = super::user_json(&user);
        assert_eq!(value["flags"], 64);
        assert_eq!(value["public_flags"], 64);
        assert_eq!(value["premium_type"], 0);
        assert_eq!(
            value["avatar_decoration_data"],
            serde_json::json!({"asset": "a_deco", "sku_id": "77", "expires_at": null})
        );
        assert!(value["avatar"].is_null());
        let plain = super::user_json(&dc_state::User::default());
        assert!(plain["avatar_decoration_data"].is_null());
    }

    #[test]
    fn the_counter_reads_like_the_official_one() {
        assert_eq!(elapsed_text(3), "00:03 elapsed");
        assert_eq!(elapsed_text(75), "01:15 elapsed");
        assert_eq!(elapsed_text(3600 + 61), "01:01:01 elapsed");
    }

    #[test]
    fn pip_toolbar_labels_match_module_677793() {
        assert!(pip_open_label("Watch Together").contains("Watch Together"));
        assert_eq!(pip_mute_label(false), "Turn off sound");
        assert_eq!(pip_mute_label(true), "Turn on sound");
        assert_eq!(dc_intl::t("VkMnR2"), "Close App");
    }

    #[test]
    fn voice_app_surface_12830_and_pip_controls_56129() {
        for key in ["2KIDX+", "VquUff", "Sd9D/R", "2TiKgS", "oN8bqe", "R/FK4A"] {
            assert!(dc_intl::has_key(key), "missing 12830/56129 key {key}");
        }
        let cands = vec![
            ActivityPipCandidate {
                user_id: 1,
                is_activity: false,
                is_stream: true,
                has_video: true,
            },
            ActivityPipCandidate {
                user_id: 2,
                is_activity: false,
                is_stream: false,
                has_video: true,
            },
            ActivityPipCandidate {
                user_id: 3,
                is_activity: false,
                is_stream: true,
                has_video: true,
            },
        ];
        // Self (1) excluded; stream (3) preferred over non-stream video (2).
        assert_eq!(select_activity_pip_participant(&cands, 1), Some(3));
        assert!(voice_app_surface_status_copy(VoiceAppSurfaceState::RenderingElsewhere).is_some());
        assert!(voice_app_surface_status_copy(VoiceAppSurfaceState::Error).is_some());
        assert_eq!(pip_expand_aria_label(true), dc_intl::t("2TiKgS"));
        assert_eq!(pip_expand_aria_label(false), dc_intl::t("oN8bqe"));
        assert_eq!(pip_activity_title(Some("Chess"), Some("General")), "Chess");
        assert_eq!(pip_activity_title(None, Some("General")), "General");
    }

    /// Launching the activity of a quest the user already completed (modules 787389, 273626, 456006, 921575, 596339,
    /// 378187): the frame opens the same way, the activity hears the quest is completed, and no heartbeat is sent.
    #[test]
    fn a_completed_quests_activity_launches_as_a_plain_main_frame() {
        use super::super::activity_launch::{main_frame_url, ticket_body};
        use super::super::quests::matching_quest_heartbeats;
        let app = "1300000000000000001";
        let quest = dc_state::quests::Quest::from_value(&serde_json::json!({
            "id": "q_dune",
            "config": {
                "id": "q_dune",
                "config_version": 2,
                "starts_at": "2026-12-01T00:00:00Z",
                "expires_at": "2099-01-01T00:00:00Z",
                "features": [dc_state::quests::feature::MANUAL_HEARTBEAT_INITIALIZATION],
                "application": {"id": app, "name": "Quest Activity"},
                "messages": {"quest_name": "Dune Quest", "game_title": "Quest Activity", "game_publisher": "Pub"},
                "cta_config": {"link": "https://example.com/quest"},
                "task_config_v2": {
                    "tasks": {
                        "PLAY_ACTIVITY": {"type": "PLAY_ACTIVITY", "target": 900, "applications": [{"id": app}]}
                    }
                },
                "rewards_config": {"rewards": [], "platforms": [0]}
            },
            "user_status": {
                "quest_id": "q_dune",
                "enrolled_at": "2026-12-08T10:00:00Z",
                "completed_at": "2026-12-08T10:15:00Z",
                "progress": {"PLAY_ACTIVITY": {"event_name": "PLAY_ACTIVITY", "value": 900, "heartbeat": null}}
            }
        }))
        .unwrap();
        let mut store = dc_state::quests::QuestStore::default();
        store.quests.push(quest);
        let now = chrono::DateTime::parse_from_rfc3339("2026-12-09T12:00:00Z")
            .unwrap()
            .timestamp_millis();
        let quest = &store.quests[0];

        // The launch target is the quest's activity; completion changes nothing about it.
        assert_eq!(quest.activity_application_id(), Some(app));
        assert_eq!(
            ticket_body(0),
            serde_json::json!({"use_stateless_ticket": true, "surface": 0})
        );
        let url = main_frame_url(app, Some("tk"), "fr");
        assert_eq!(
            url,
            format!(
                "https://{app}.discordsays.com/?{}",
                concat!(
                    "instance_id=example-cl-instance&platform=desktop&discord_proxy_ticket=tk",
                    "&theme=darker&ui_density=cozy&message_display_compact=false&font_scale=100",
                    "&reduced_motion=false&high_contrast=false&forced_colors=false",
                    "&underline_links=false",
                    "&surface=0&frame_id=fr&discord_shim=1",
                )
            )
        );
        assert!(!url.contains("launch_id") && !url.contains("location_id"));

        // `GET_QUEST` still names the quest, with its completion.
        let reply = super::get_quest_reply(&store, app, now).unwrap();
        assert_eq!(reply["quest_id"], "q_dune");
        assert_eq!(reply["completed_at"], "2026-12-08T10:15:00Z");
        assert_eq!(reply["external_cta_url"], "https://example.com/quest");
        assert!(super::get_quest_reply(&store, "1300000000000000002", now).is_none());

        // Even after `QUEST_START_TIMER` unlocks it, a completed quest gets no heartbeat (`M` of module 378187).
        let manual: std::collections::HashSet<String> = ["q_dune".to_owned()].into();
        let beats = matching_quest_heartbeats(
            &store.quests,
            &[],
            &[],
            &std::collections::HashMap::new(),
            &[],
            None,
            Some(app),
            &manual,
            now,
        );
        assert!(beats.is_empty());

        // The header shows the finished quest at 100% and does not tick.
        let header = store.activity_header_quest(app, now).unwrap();
        assert_eq!(header.activity_header_progress(now, false).label, "100%");
        assert!(!header.progress_refreshes(now, false));
    }

    #[test]
    fn heartbeat_delay_is_a_minute_or_the_time_left_plus_a_second() {
        use super::super::quests::heartbeat_delay_ms;
        assert_eq!(heartbeat_delay_ms(900., 0.), 60_000);
        assert_eq!(heartbeat_delay_ms(900., 840.), 61_000);
        assert_eq!(heartbeat_delay_ms(900., 870.5), 30_500);
        assert_eq!(heartbeat_delay_ms(900., 900.), 1_000);
        assert_eq!(heartbeat_delay_ms(900., 950.), 1_000);
    }
}
