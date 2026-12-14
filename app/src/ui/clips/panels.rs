//! The Quick Bar: `I7` in module 596339, styled by module 442420 (`quickBar_y2dW7E`). It sits in the bottom-left stack
//! above the account panel and shows the newest clips of the game being played. A thumbnail opens the editor and the
//! fourth of a longer session opens the gallery on the game.
use super::super::{Root, color, icon};
use crate::parity::Parity;
use dc_clips::library::Clip;
use gpui::{AnyElement, Context, FontWeight, ObjectFit, RenderImage, div, img, prelude::*, px};
use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Whether the bar is drawn at all.
const QUICK_BAR_PROVEN: bool = true;

/// Slots in the bar (`slice(0, 4)` padded to four).
const SLOTS: usize = 4;

/// Maximum concurrent background keyframe decodes for clips without embedded thumbnails.
const MAX_THUMB_IN_FLIGHT: usize = 2;

/// Deduplicated, bounded queue for lazily decoding the first keyframe of saved clips whose metadata thumbnail is empty.
#[derive(Default)]
pub(in crate::ui) struct ThumbFallback {
    queued: VecDeque<(String, PathBuf)>,
    pending: HashSet<String>,
    failed: HashSet<String>,
    in_flight: usize,
}

impl ThumbFallback {
    /// Queues `(id, path)` if not already queued/in-flight and not permanently failed.
    /// Returns `true` when the caller should pump the queue.
    pub(super) fn enqueue(&mut self, id: &str, path: &Path) -> bool {
        if self.pending.contains(id) || self.failed.contains(id) {
            return false;
        }
        self.pending.insert(id.to_owned());
        self.queued.push_back((id.to_owned(), path.to_path_buf()));
        true
    }

    /// Pops up to `MAX_THUMB_IN_FLIGHT - in_flight` items to launch on the background executor.
    pub(super) fn pop_ready(&mut self) -> Vec<(String, PathBuf)> {
        let mut ready = Vec::new();
        while self.in_flight < MAX_THUMB_IN_FLIGHT {
            let Some(item) = self.queued.pop_front() else {
                break;
            };
            self.in_flight += 1;
            ready.push(item);
        }
        ready
    }

    /// Marks an in-flight decode completed; failed IDs are latched so they are never retried in a loop.
    pub(super) fn finish(&mut self, id: &str, succeeded: bool) {
        self.in_flight = self.in_flight.saturating_sub(1);
        self.pending.remove(id);
        if !succeeded {
            self.failed.insert(id.to_owned());
        }
    }

    /// Clears failure/queued state when a clip is deleted or its metadata document is rewritten.
    pub(in crate::ui) fn forget(&mut self, id: &str) {
        self.failed.remove(id);
        let was_queued = self.queued.iter().any(|(queued_id, _)| queued_id == id);
        if was_queued {
            self.queued.retain(|(queued_id, _)| queued_id != id);
            self.pending.remove(id);
        }
    }
}

/// Reads only the first sync video sample of `path` and decodes it to area-averaged BGRA fitting `fit`.
fn decode_file_thumbnail(path: &Path, fit: (u32, u32)) -> Option<(u32, u32, Vec<u8>)> {
    let mut file = std::fs::File::open(path).ok()?;
    let first_unit = dc_clips::mp4::read_first_keyframe(&mut file).ok()?;
    let picture = super::player::decode_keyframe(&first_unit)?;
    dc_clips::preview::scaled_bgra_area(&picture, fit.0, fit.1)
}

/// The clip picture from its data URL, as an image the renderer takes (BGRA). `None` when there is none or it does
/// not decode.
pub(super) fn decode(data_url: &str) -> Option<Arc<RenderImage>> {
    use base64::Engine as _;
    let payload = data_url.strip_prefix("data:")?.split_once(";base64,")?.1;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(payload)
        .ok()?;
    let mut rgba = image::load_from_memory(&bytes).ok()?.to_rgba8();
    for pixel in rgba.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(rgba)])))
}

/// Whether `clip` belongs to `game` (`e.applicationId === visibleGame.id`; a game with no id is told by its name).
#[cfg(windows)]
fn belongs(clip: &Clip, game: &crate::clips_capture::Game) -> bool {
    clip.meta.application_id == game.application_id
        && (game.application_id.is_some() || clip.meta.application_name == game.name)
}

impl Root {
    /// Returns the cached thumbnail for `clip`, decoding its embedded data URL immediately when present, or scheduling
    /// a bounded off-thread first-keyframe decode when the stored metadata thumbnail is empty or unreadable.
    pub(super) fn clip_picture(
        &self,
        clip: &Clip,
        cx: &mut Context<Self>,
    ) -> Option<Arc<RenderImage>> {
        let id = &clip.meta.id;
        if let Some(cached) = self.clips.engine.ui.pictures.borrow().get(id) {
            return cached.clone();
        }
        if !clip.meta.thumbnail.is_empty()
            && let Some(image) = decode(&clip.meta.thumbnail)
        {
            self.clips
                .engine
                .ui
                .pictures
                .borrow_mut()
                .insert(id.clone(), Some(image.clone()));
            return Some(image);
        }
        let queued = self
            .clips
            .engine
            .ui
            .thumb_fallback
            .borrow_mut()
            .enqueue(id, &clip.filepath);
        if queued {
            let root = self.weak.clone();
            cx.defer(move |cx| {
                let _ = root.update(cx, |root, cx| root.clips_pump_thumb_fallback(cx));
            });
        }
        None
    }

    fn clips_pump_thumb_fallback(&mut self, cx: &mut Context<Self>) {
        let batch = self.clips.engine.ui.thumb_fallback.borrow_mut().pop_ready();
        for (id, path) in batch {
            cx.spawn(async move |this, cx| {
                let decoded = cx
                    .background_executor()
                    .spawn(async move { decode_file_thumbnail(&path, (640, 360)) })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    let succeeded = decoded.is_some();
                    this.clips
                        .engine
                        .ui
                        .thumb_fallback
                        .borrow_mut()
                        .finish(&id, succeeded);
                    if this.clips.engine.clips.contains_key(&id) {
                        let image = decoded.and_then(|(width, height, bgra)| {
                            let buffer = image::RgbaImage::from_raw(width, height, bgra)?;
                            Some(Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])))
                        });
                        let mut pictures = this.clips.engine.ui.pictures.borrow_mut();
                        // Do not overwrite a newer embedded thumbnail saved while this fallback decode was in flight.
                        if !pictures.get(&id).is_some_and(Option::is_some) {
                            let had_image = image.is_some();
                            if let Some(Some(old)) = pictures.insert(id, image) {
                                cx.drop_image(old, None);
                            }
                            drop(pictures);
                            if had_image {
                                cx.notify();
                            }
                        }
                    }
                    this.clips_pump_thumb_fallback(cx);
                });
            })
            .detach();
        }
    }

    /// The new clips of the visible game, newest first (`getLastClipsSession().clipIds` of that application, sorted
    /// `MOST_RECENT`).
    #[cfg(windows)]
    fn clips_quick_bar_clips(&self) -> Vec<&Clip> {
        let engine = &self.clips.engine;
        let Some(game) = engine.game.as_ref() else {
            return Vec::new();
        };
        let mut clips: Vec<&Clip> = engine
            .new_clip_ids
            .iter()
            .filter_map(|id| engine.clips.get(id))
            .filter(|clip| belongs(clip, game))
            .collect();
        clips.sort_by_key(|clip| std::cmp::Reverse(clip.meta.created_at));
        clips
    }

    /// Without game capture there is no visible game, so no clip of one.
    #[cfg(not(windows))]
    fn clips_quick_bar_clips(&self) -> Vec<&Clip> {
        Vec::new()
    }

    /// `canShowReminders()` and a clip of the visible game in this session.
    pub(in crate::ui) fn clips_quick_bar_has_clips(&self) -> bool {
        self.clips.reminders_enabled() && !self.clips_quick_bar_clips().is_empty()
    }

    /// The Quick Bar, or nothing: shown while it is open, reminders are on and the visible game has a clip.
    pub(in crate::ui) fn clips_panels(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        // The reminder panel takes the bar's place while it is open (`I7` returns nothing when the store `isOpen`).
        if self.clips_reminder_open() {
            return self.clips_reminder_view(cx);
        }
        if !QUICK_BAR_PROVEN
            || !self.clips.engine.ui.quick_bar_open
            || !self.clips_quick_bar_has_clips()
        {
            return None;
        }
        let clips = self.clips_quick_bar_clips();
        let more = clips.len() > SLOTS;
        #[cfg(windows)]
        let game_facet = self
            .clips
            .engine
            .game
            .as_ref()
            .and_then(|game| game.application_id.clone())
            .map_or(super::Facet::All, super::Facet::Game);
        #[cfg(not(windows))]
        let game_facet = super::Facet::All;
        let mut slots = Vec::with_capacity(SLOTS);
        for index in 0..SLOTS {
            // `.WK`: flex 1 1 0, 47px, `--radius-sm` (8px, module 952007), `--background-mod-subtle`, opacity .9.
            let slot = div()
                .flex_1()
                .min_w(px(0.))
                .h(px(47.))
                .rounded(px(8.))
                .overflow_hidden()
                .relative()
                .bg(color("--background-mod-subtle"))
                .opacity(0.9);
            let Some(clip) = clips.get(index) else {
                slots.push(slot.into_any_element());
                continue;
            };
            let overflow = index == SLOTS - 1 && more;
            let opened = (*clip).clone();
            let facet = game_facet.clone();
            // `onClick`: the fourth slot of a longer session opens the gallery on the game, the others the editor.
            let slot = slot
                .id(("clips-quick-slot", index))
                .cursor_pointer()
                .hover(|style| style.opacity(1.))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if overflow {
                        this.clips_open_gallery(facet.clone(), cx);
                    } else {
                        this.open_clip_editor(opened.clone(), cx);
                    }
                }));
            let picture = self.clip_picture(clip, cx);
            let slot = slot.children(picture.map(|picture| {
                img(picture)
                    .size_full()
                    .object_fit(ObjectFit::Cover)
                    .into_any_element()
            }));
            // The fourth slot of a longer session counts the rest: `+{length - 3}` (`N7`: black 45%, centred).
            let slot = if overflow {
                slot.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(8.))
                        .bg(gpui::rgba(0x0000_0073))
                        .text_size(px(14.))
                        .line_height(px(18.))
                        .font_weight(FontWeight(500.))
                        .text_color(color("--text-overlay-light"))
                        .child(format!("+{}", clips.len() - 3)),
                )
            } else if clip.meta.clip_method == "auto" {
                // `3Y2DJ8` "Auto Clip": the sparkles glyph 4 px from the top left corner.
                slot.child(div().absolute().top(px(4.)).left(px(4.)).child(icon(
                    "clips_auto",
                    16.,
                    "--text-strong",
                )))
            } else {
                slot
            };
            slots.push(slot.into_any_element());
        }
        Some(
            div()
                .parity("clips-quick-bar")
                .w_full()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(8.))
                .p(px(12.))
                .bg(color("--background-surface-high"))
                .border_b_1()
                .border_color(color("--border-subtle"))
                .children(slots)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumb_fallback_deduplicates_bounds_concurrency_and_latches_failures() {
        let mut queue = ThumbFallback::default();
        let p = Path::new("clip.mp4");
        assert!(queue.enqueue("a", p));
        // Duplicate while queued is ignored.
        assert!(!queue.enqueue("a", p));
        assert!(queue.enqueue("b", p));
        assert!(queue.enqueue("c", p));

        // Bounded concurrency: at most `MAX_THUMB_IN_FLIGHT` (2) launch at once.
        let batch1 = queue.pop_ready();
        assert_eq!(batch1.len(), MAX_THUMB_IN_FLIGHT);
        assert_eq!(batch1[0].0, "a");
        assert_eq!(batch1[1].0, "b");
        assert!(queue.pop_ready().is_empty());
        // Duplicate while in flight is ignored.
        assert!(!queue.enqueue("a", p));

        // Completing "a" with failure latches it so it never retries in a loop, and frees one slot for "c".
        queue.finish("a", false);
        assert!(!queue.enqueue("a", p));
        let batch2 = queue.pop_ready();
        assert_eq!(batch2.len(), 1);
        assert_eq!(batch2[0].0, "c");

        // Completing "b" with success releases its slot; `forget("a")` clears the failure latch after metadata rewrite.
        queue.finish("b", true);
        queue.finish("c", true);
        queue.forget("a");
        assert!(queue.enqueue("a", p));
        // Forgetting a queued-but-not-in-flight entry drops it from the queue.
        queue.forget("a");
        assert!(queue.pop_ready().is_empty());
    }

    #[test]
    fn decode_file_thumbnail_reads_first_keyframe_from_profile_main_clip() {
        let mut generator = dc_media::synthetic::Generator::new(160, 96, 30, 800_000).unwrap();
        let kf = generator.next(true).unwrap().expect("keyframe");
        let sps = dc_media::h264::nals(&kf.data)
            .find(|nal| nal[0] & 31 == dc_media::h264::NAL_SPS)
            .expect("sps")
            .to_vec();
        let pps = dc_media::h264::nals(&kf.data)
            .find(|nal| nal[0] & 31 == dc_media::h264::NAL_PPS)
            .expect("pps")
            .to_vec();
        let info = dc_clips::sps::parse(&sps).unwrap();
        let video = dc_clips::mp4::VideoInput {
            sps,
            pps,
            info,
            samples: vec![dc_clips::mp4::VideoSample {
                data: dc_clips::mp4::to_length_prefixed(&kf.data),
                duration: 3_000,
                sync: true,
            }],
        };
        let path = std::env::temp_dir().join(format!(
            "cloudcord-clip-thumb-fallback-{}.mp4",
            uuid::Uuid::new_v4()
        ));
        let mut file = std::fs::File::create(&path).unwrap();
        dc_clips::mp4::write(&mut file, &video, &[], b"{}").unwrap();
        drop(file);

        let decoded = decode_file_thumbnail(&path, (640, 360));
        let _ = std::fs::remove_file(&path);
        let (width, height, bgra) = decoded.expect("fallback thumbnail decoded");
        assert_eq!((width, height), (160, 96));
        assert_eq!(bgra.len(), (width * height * 4) as usize);
    }
}
