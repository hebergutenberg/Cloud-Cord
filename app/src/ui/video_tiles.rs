//! What the call view's tiles show: which tiles exist, in which order, and how a decoded picture gets onto one.
//!
//! The rules are the official `ChannelRTCStore` (module 568598 `participantByIndex` and its sort key `w`) and the
//! video tile of module 83982: with "Show Non-Video Participants" off only tiles with video stay (`FILTERED`), a user
//! whose camera is switched off locally (`localVideoDisabled`, our own "Show My Own Camera") is not drawn as video,
//! and tiles are sorted by a key that puts streams first, then cameras, then Go Live users, then the rest.
//!
//! Pictures: [`Slots`] holds one gpui image per source and the sequence number it was made from. The conversion
//! (`Picture::to_bgra`, BGRA being what gpui's atlas takes) runs on a worker; a finished image
//! replaces the old one, and the old one is handed back so the caller can release it from the atlas with
//! `App::drop_image`. That keeps memory flat however long a call lasts.

use dc_voice::VideoSource;
use gpui::RenderImage;
use std::collections::HashMap;
use std::sync::Arc;

/// One source of pictures: a user's camera, or a stream (owned by the user).
pub(super) type Key = (u64, VideoSource);

// ---- image slots ----

struct Slot<T> {
    image: Option<T>,
    /// The picture sequence number `image` was made from.
    shown: u64,
    /// A conversion of a newer picture (`seq`) is running, since then.
    pending: Option<(u64, std::time::Instant)>,
}

/// A conversion that has not come back after this long is given up, so one lost conversion cannot hold a tile on its
/// last picture for the rest of the stream. A 2560x1440 conversion takes under 10 ms.
pub(super) const CONVERSION_LOST: std::time::Duration = std::time::Duration::from_secs(2);

/// The image of every source, with the lifetime rules in one place so they can be tested without a window.
pub(super) struct Slots<T> {
    slots: HashMap<Key, Slot<T>>,
    /// Conversions given up after [`CONVERSION_LOST`].
    pub reclaimed: u64,
}

impl<T> Default for Slots<T> {
    fn default() -> Self {
        Self {
            slots: HashMap::new(),
            reclaimed: 0,
        }
    }
}

impl<T> Slots<T> {
    /// A picture with sequence number `latest` exists: whether a conversion should start now. At most one conversion
    /// runs per source, so a slow worker never queues work; one that never came back is given up after
    /// [`CONVERSION_LOST`].
    pub fn wanted(&mut self, key: Key, latest: u64, now: std::time::Instant) -> bool {
        let slot = self.slots.entry(key).or_insert(Slot {
            image: None,
            shown: 0,
            pending: None,
        });
        if let Some((_, since)) = slot.pending {
            if now.saturating_duration_since(since) < CONVERSION_LOST {
                return false;
            }
            self.reclaimed += 1;
            tracing::warn!(
                waited_ms = now.saturating_duration_since(since).as_millis() as u64,
                "video tile: a picture conversion never finished; converting the latest picture again"
            );
        }
        if latest <= slot.shown {
            slot.pending = None;
            return false;
        }
        slot.pending = Some((latest, now));
        true
    }

    /// How long the conversion of `key` has been running, if one is.
    pub fn pending_for(&self, key: &Key, now: std::time::Instant) -> Option<std::time::Duration> {
        let (_, since) = self.slots.get(key)?.pending?;
        Some(now.saturating_duration_since(since))
    }

    /// Whether a finished conversion of `seq` will be accepted into `key`'s slot (the slot still exists and no newer
    /// picture is already shown). Must be checked before updating a shared atlas tile in place.
    pub fn accepts(&self, key: &Key, seq: u64) -> bool {
        self.slots.get(key).is_some_and(|slot| seq >= slot.shown)
    }

    /// The conversion of picture `seq` is done (`None` when the picture was invalid). The image it replaces comes
    /// back, to be released; so does the new one when a newer picture is shown already (a conversion that was given
    /// up and came back late).
    pub fn finish(&mut self, key: Key, seq: u64, image: Option<T>) -> Option<T> {
        let Some(slot) = self.slots.get_mut(&key) else {
            return image;
        };
        if slot
            .pending
            .is_some_and(|(pending_seq, _)| pending_seq == seq)
        {
            slot.pending = None;
        }
        let image = image?;
        if seq < slot.shown {
            return Some(image);
        }
        slot.shown = seq;
        slot.image.replace(image)
    }

    /// The image of `key` is converted again from its latest picture, even when it already shows it (a view grew).
    pub fn redo(&mut self, key: &Key) {
        if let Some(slot) = self.slots.get_mut(key) {
            slot.shown = 0;
        }
    }

    /// Whether `key`'s image is older than its picture `latest`.
    pub fn behind(&self, key: &Key, latest: u64) -> bool {
        self.slots.get(key).is_none_or(|slot| slot.shown < latest)
    }

    /// The sequence number of the picture `key`'s image shows.
    #[cfg(feature = "capture")]
    pub fn shown_seq(&self, key: &Key) -> Option<u64> {
        let slot = self.slots.get(key)?;
        slot.image.as_ref().map(|_| slot.shown)
    }

    pub fn image(&self, key: &Key) -> Option<&T> {
        self.slots.get(key)?.image.as_ref()
    }

    /// Drops every source `keep` rejects; the images that were held come back.
    pub fn retain(&mut self, keep: impl Fn(&Key) -> bool) -> Vec<T> {
        let gone: Vec<Key> = self
            .slots
            .keys()
            .filter(|key| !keep(key))
            .copied()
            .collect();
        gone.into_iter()
            .filter_map(|key| self.slots.remove(&key)?.image)
            .collect()
    }

    pub fn clear(&mut self) -> Vec<T> {
        let dropped = self.retain(|_| false);
        self.slots.shrink_to_fit();
        dropped
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.slots.len()
    }
}

/// A gpui image of a picture: `None` for an invalid one. gpui's atlas wants BGRA, which `Picture::to_bgra` writes in one
/// banded integer pass (6 ms for a 2560x1440 picture against 92 ms for `to_rgba` plus a byte swap, so a 60 fps stream
/// is no longer cut to about 11 pictures a second here).
pub(super) fn render_image(picture: &dc_media::Picture) -> Option<Arc<RenderImage>> {
    render_image_mirrored(picture, false)
}

/// [`render_image`], flipped left to right when `mirror` is set (our own camera's preview, see [`mirrored`]).
pub(super) fn render_image_mirrored(
    picture: &dc_media::Picture,
    mirror: bool,
) -> Option<Arc<RenderImage>> {
    let mut bgra = picture.to_bgra()?;
    if mirror {
        mirror_rows(&mut bgra, picture.width as usize);
    }
    let buffer = image::RgbaImage::from_raw(picture.width, picture.height, bgra)?;
    Some(Arc::new(
        RenderImage::new(vec![image::Frame::new(buffer)]).transient(),
    ))
}

// ---- mirroring ----

/// Whether the pictures of `key` are drawn mirrored. The official client mirrors our own camera wherever it shows it
/// to us: the call tile (`mirror: user.id === currentUserId`, module 83982), the focused participant (`mirror` when it
/// is us with video on, module 806911), the Voice & Video preview (`.camera_3LYQ5J { transform: scaleX(-1) }`) and the
/// camera preview modal (`.camera_xC6zgi`, the same transform). It has no setting for it; EquiTweaks' "No Mirrored
/// Camera" (`unmirrored`) turns it off. Nobody else's camera and no stream is mirrored, and the pictures sent to the
/// call never are: this is applied to what is drawn only.
pub(super) fn mirrored(key: Key, me: Option<u64>, unmirrored: bool) -> bool {
    !unmirrored && me == Some(key.0) && key.1 == VideoSource::Camera
}

/// Flips 4-byte pixels left to right, row by row, in place. `width` is pixels per row.
pub(super) fn mirror_rows(pixels: &mut [u8], width: usize) {
    if width < 2 {
        return;
    }
    for row in pixels.chunks_exact_mut(width * 4) {
        let (row, _) = row.as_chunks_mut::<4>();
        row.reverse();
    }
}

/// [`render_image`] for samples in `colour` (what the stream's SPS declares), at most `fit` (width, height) in pixels:
/// a picture larger than that is converted, then shrunk to
/// fit by an area average (`dc_media::shrink_packed`) before it reaches the atlas, where the renderer would draw it
/// smaller with one bilinear tap per screen pixel. Measured on a 2560x1440 stream against the area average of the
/// original (`dc-media` `quality_of_a_source_stream_drawn_into_smaller_tiles`): drawn at 1920x1080 30.4 dB before,
/// 37.1 dB shrunk; 1600x900 23.6 and 38.5; 960x540 17.9 and 42.6; at exactly half size both are 41.5. The call view
/// makes the same pixels with [`bgra_fitted`], which reuses its buffers.
#[cfg(test)]
pub(super) fn render_image_fitted(
    picture: &dc_media::Picture,
    fit: Option<(u32, u32)>,
    colour: dc_media::Colour,
) -> Option<Arc<RenderImage>> {
    let bgra = picture.to_bgra_in(colour)?;
    let (width, height) = match fit {
        Some((w, h)) if w < picture.width && h < picture.height => {
            dc_media::fit_size(picture.width, picture.height, w, h)
        }
        _ => {
            let buffer = image::RgbaImage::from_raw(picture.width, picture.height, bgra)?;
            return Some(Arc::new(
                RenderImage::new(vec![image::Frame::new(buffer)]).transient(),
            ));
        }
    };
    let small = dc_media::shrink_packed(
        &bgra,
        picture.width as usize,
        picture.height as usize,
        width as usize,
        height as usize,
    )?;
    let buffer = image::RgbaImage::from_raw(width, height, small)?;
    Some(Arc::new(
        RenderImage::new(vec![image::Frame::new(buffer)]).transient(),
    ))
}

/// Buffers one source's conversions use again: the whole-size BGRA picture a shrunk one is made from, and the pixels of
/// an image no view draws any more.
#[derive(Default)]
pub(super) struct Spare {
    pub whole: Vec<u8>,
    pub out: Vec<u8>,
}

/// [`render_image_fitted`]'s pixels, written into `spare`'s buffers rather than new ones (a 1080p picture is 8 MB, which
/// the heap maps and unmaps on every allocation). The buffers come back for the next picture.
pub(super) fn bgra_fitted(
    picture: &dc_media::Picture,
    fit: Option<(u32, u32)>,
    colour: dc_media::Colour,
    mut spare: Spare,
) -> (Option<image::RgbaImage>, Spare) {
    let whole_len = dc_media::Layout::Rgba.len(picture.width, picture.height);
    let shrunk = match fit {
        Some((w, h)) if w < picture.width && h < picture.height => {
            Some(dc_media::fit_size(picture.width, picture.height, w, h))
        }
        _ => None,
    };
    let Some(whole_len) = whole_len else {
        return (None, spare);
    };
    let sized = |mut buffer: Vec<u8>, len: usize| {
        buffer.resize(len, 0);
        buffer
    };
    match shrunk {
        None => {
            let mut out = sized(std::mem::take(&mut spare.out), whole_len);
            if picture.write_bgra_in(&mut out, colour).is_none() {
                spare.out = out;
                return (None, spare);
            }
            (
                image::RgbaImage::from_raw(picture.width, picture.height, out),
                spare,
            )
        }
        Some((width, height)) => {
            spare.whole = sized(std::mem::take(&mut spare.whole), whole_len);
            if picture.write_bgra_in(&mut spare.whole, colour).is_none() {
                return (None, spare);
            }
            let mut out = sized(
                std::mem::take(&mut spare.out),
                width as usize * height as usize * 4,
            );
            if dc_media::shrink_packed_into(
                &spare.whole,
                picture.width as usize,
                picture.height as usize,
                width as usize,
                height as usize,
                &mut out,
            )
            .is_none()
            {
                spare.out = out;
                return (None, spare);
            }
            (image::RgbaImage::from_raw(width, height, out), spare)
        }
    }
}

/// How a view draws a source's picture, in device pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Shown {
    /// Fitted inside a box (`ObjectFit::Contain`).
    Contain(f32, f32),
    /// At a size this bookkeeping does not know: the picture is kept whole.
    Whole,
}

/// A view's note counts for this long; a source no view noted lately is converted whole. Longer than the 500 ms a
/// still share repeats its picture at, so a view that repaints only when a picture comes keeps its size.
const SHOWN_FRESH: std::time::Duration = std::time::Duration::from_secs(2);

/// A picture is shrunk before upload only when the largest view draws it at most this share of its size. Drawn
/// larger, one bilinear tap per screen pixel still touches every source pixel and the picture stays whole.
const SHRINK_BELOW: f32 = 0.75;

/// Where each source was drawn in the last frames, so a picture is uploaded no larger than its largest view needs.
#[derive(Default)]
pub(super) struct ShownSizes {
    notes: HashMap<Key, Vec<(Shown, std::time::Instant)>>,
}

impl ShownSizes {
    pub fn note(&mut self, key: Key, shown: Shown, now: std::time::Instant) {
        let notes = self.notes.entry(key).or_default();
        notes.retain(|(_, at)| now.saturating_duration_since(*at) < SHOWN_FRESH);
        if let Some(note) = notes.iter_mut().find(|(old, _)| *old == shown) {
            note.1 = now;
        } else if notes.len() < 8 {
            notes.push((shown, now));
        } else {
            notes[0] = (Shown::Whole, now);
        }
    }

    /// Whether a view drew any source within the last [`SHOWN_FRESH`].
    pub fn any_fresh(&self, now: std::time::Instant) -> bool {
        self.notes.keys().any(|key| self.fresh(key, now))
    }

    /// Whether a view drew `key` within the last [`SHOWN_FRESH`].
    pub fn fresh(&self, key: &Key, now: std::time::Instant) -> bool {
        self.notes.get(key).is_some_and(|notes| {
            notes
                .iter()
                .any(|(_, at)| now.saturating_duration_since(*at) < SHOWN_FRESH)
        })
    }

    /// The size a `width` x `height` picture of `key` is uploaded at, or `None` to keep it whole.
    pub fn fit(
        &self,
        key: &Key,
        width: u32,
        height: u32,
        now: std::time::Instant,
    ) -> Option<(u32, u32)> {
        let (pw, ph) = (width as f32, height as f32);
        let mut scale: Option<f32> = None;
        for (shown, at) in self.notes.get(key)? {
            if now.saturating_duration_since(*at) >= SHOWN_FRESH {
                continue;
            }
            let needed = match *shown {
                Shown::Contain(w, h) => (w / pw).min(h / ph),
                Shown::Whole => return None,
            };
            scale = Some(scale.map_or(needed, |scale| scale.max(needed)));
        }
        let scale =
            scale.filter(|scale| scale.is_finite() && *scale > 0. && *scale <= SHRINK_BELOW)?;
        let out = (
            ((pw * scale).ceil() as u32).clamp(1, width),
            ((ph * scale).ceil() as u32).clamp(1, height),
        );
        (out.0 < width && out.1 < height).then_some(out)
    }
}

// ---- covered tiles ----

/// The part of the main window an opaque layer hides while it rests (User Settings, or a full-window layer that faded
/// the app out), in logical pixels: `rect` with corners rounded by `radius`. A tile entirely under it is not drawn as
/// far as its source is concerned, so its pictures are neither converted nor repainted.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Cover {
    /// Left, top, right, bottom.
    pub rect: (f32, f32, f32, f32),
    pub radius: f32,
}

impl Cover {
    /// Whether a tile at `tile` (left, top, right, bottom) is hidden entirely. A tile that reaches into a rounded
    /// corner's square counts as visible, which is never wrong.
    pub fn hides(&self, tile: (f32, f32, f32, f32)) -> bool {
        let (left, top, right, bottom) = self.rect;
        let (l, t, r, b) = tile;
        if l < left || t < top || r > right || b > bottom || l >= r || t >= b {
            return false;
        }
        let radius = self.radius.max(0.);
        if radius == 0. {
            return true;
        }
        // A rectangle that reaches into a column band and a row band reaches into the corner square they share.
        let in_corner_columns = l < left + radius || r > right - radius;
        let in_corner_rows = t < top + radius || b > bottom - radius;
        !(in_corner_columns && in_corner_rows)
    }
}

/// Main-window call-view tile rectangles tagged by render generation, double-buffered across frames so unmounted call
/// tiles never linger and mask PiP or secondary windows when an opaque cover (such as Settings) is present.
#[derive(Default)]
pub(super) struct TileBounds {
    generation: u64,
    current: HashMap<Key, (f32, f32, f32, f32)>,
    previous: HashMap<Key, (f32, f32, f32, f32)>,
}

impl TileBounds {
    /// Advances to a new main-window frame: the completed frame's layout moves to `previous` (checked while the new
    /// frame is built), and `current` is cleared for the new frame's probes.
    pub fn begin_frame(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        std::mem::swap(&mut self.previous, &mut self.current);
        self.current.clear();
        self.generation
    }

    /// The generation of the active main-window frame.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Records `key`'s laid-out rectangle for `generation`, ignoring probes from older frames.
    pub fn record(&mut self, generation: u64, key: Key, rect: (f32, f32, f32, f32)) {
        if generation == self.generation {
            self.current.insert(key, rect);
        }
    }

    /// Rectangle of `key` laid out in the frame before the one currently being built (`render` time).
    pub fn previous_of(&self, key: &Key) -> Option<(f32, f32, f32, f32)> {
        self.previous.get(key).copied()
    }

    /// Rectangle of `key` laid out in the most recent frame (outside `render`).
    pub fn current_of(&self, key: &Key) -> Option<(f32, f32, f32, f32)> {
        self.current.get(key).copied()
    }

    pub fn retain(&mut self, keep: impl Fn(&Key) -> bool) {
        self.current.retain(|key, _| keep(key));
        self.previous.retain(|key, _| keep(key));
    }

    pub fn clear(&mut self) {
        self.current.clear();
        self.current.shrink_to_fit();
        self.previous.clear();
        self.previous.shrink_to_fit();
    }
}

// ---- which tiles ----

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum TileKind {
    /// A person: their camera when it is on, else their avatar.
    User,
    /// A Go Live stream of the person.
    Stream,
}

/// What the official participant carries that the selection and the order read.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Candidate {
    pub user: u64,
    pub kind: TileKind,
    pub name: String,
    /// The user's voice state says `self_video`.
    pub video: bool,
    /// The user's voice state says `self_stream`.
    pub going_live: bool,
    /// Our own camera is hidden from us (`isLocalVideoDisabled`).
    pub local_video_disabled: bool,
    /// A stream tile whose stream we send or watch (`streamId` is set).
    pub connected: bool,
}

impl Candidate {
    /// `w(e)`: `\x02` stream of a user with camera, `\x03` other stream; users: `\x03` with camera, `\x04` going live,
    /// `\x05` otherwise; then the lower-cased name padded to 32 with `!`, then the id.
    pub fn sort_key(&self) -> String {
        let lead = match self.kind {
            TileKind::Stream if self.video => '\x02',
            TileKind::Stream => '\x03',
            TileKind::User if self.video => '\x03',
            TileKind::User if self.going_live => '\x04',
            TileKind::User => '\x05',
        };
        let mut name = self.name.to_lowercase();
        while name.chars().count() < 32 {
            name.push('!');
        }
        let tail = if self.kind == TileKind::Stream {
            "\x03"
        } else {
            ""
        };
        format!("{lead}{name}{}{tail}", self.user)
    }

    /// `FILTERED`: what stays while non-video participants are hidden.
    fn has_video(&self) -> bool {
        match self.kind {
            TileKind::User => self.video && !self.local_video_disabled,
            TileKind::Stream => self.connected,
        }
    }
}

/// The tiles of the grid, sorted. `show_non_video` is "Show Non-Video Participants" (`!getVoiceParticipantsHidden`).
pub(super) fn select(mut all: Vec<Candidate>, show_non_video: bool) -> Vec<Candidate> {
    all.sort_by_cached_key(Candidate::sort_key);
    if !show_non_video {
        all.retain(Candidate::has_video);
    }
    all
}

pub(super) fn hides_participants(all: &[Candidate], show_non_video: bool) -> bool {
    !show_non_video && all.iter().any(|candidate| !candidate.has_video())
}

/// Whether the video of a user tile is drawn (module 83982: `!localVideoDisabled && hasVideo`), else the avatar.
pub(super) fn shows_video(candidate: &Candidate) -> bool {
    candidate.kind == TileKind::User && candidate.video && !candidate.local_video_disabled
}

// ---- focus ----

/// The tile the grid is zoomed on (`selectedParticipant`), or none for the grid.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Focus {
    pub tile: Option<(u64, TileKind)>,
}

impl Focus {
    /// A click on a tile: focus it, or back to the grid when it already is the focused one.
    pub fn click(&mut self, user: u64, kind: TileKind) {
        let tile = Some((user, kind));
        self.tile = if self.tile == tile { None } else { tile };
    }

    pub fn grid(&mut self) {
        self.tile = None;
    }

    /// The focused tile left the call (or its stream ended): the view goes back to the grid, as the official store
    /// does when the selected participant disappears.
    pub fn keep_if(&mut self, exists: impl Fn(u64, TileKind) -> bool) {
        if let Some((user, kind)) = self.tile
            && !exists(user, kind)
        {
            self.tile = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> std::time::Instant {
        std::time::Instant::now()
    }

    fn user(id: u64, name: &str, video: bool) -> Candidate {
        Candidate {
            user: id,
            kind: TileKind::User,
            name: name.to_owned(),
            video,
            going_live: false,
            local_video_disabled: false,
            connected: false,
        }
    }

    fn stream(id: u64, name: &str, connected: bool) -> Candidate {
        Candidate {
            kind: TileKind::Stream,
            connected,
            // The owner has a camera on: the stream sorts first (``).
            ..user(id, name, true)
        }
    }

    #[test]
    fn hidden_notice_requires_a_participant_removed_by_the_filter() {
        assert!(!hides_participants(&[], false));
        let people = vec![user(1, "one", false)];
        assert!(!hides_participants(&people, true));
        assert_eq!(select(people.clone(), true).len(), 1);
        assert!(hides_participants(&people, false));
        assert!(select(people, false).is_empty());

        let cameras = vec![user(2, "two", true), stream(2, "two", true)];
        assert!(!hides_participants(&cameras, false));
        assert_eq!(select(cameras, false).len(), 2);
        let hidden_camera = vec![Candidate {
            local_video_disabled: true,
            ..user(2, "two", true)
        }];
        assert!(hides_participants(&hidden_camera, false));
        assert!(select(hidden_camera, false).is_empty());
    }

    #[test]
    fn a_slot_converts_one_picture_at_a_time_and_hands_back_the_old_image() {
        let mut slots: Slots<&'static str> = Slots::default();
        let key = (1, VideoSource::Camera);
        assert!(
            slots.wanted(key, 1, now()),
            "the first picture starts a conversion"
        );
        assert!(
            !slots.wanted(key, 2, now()),
            "a second one waits while one runs"
        );
        assert_eq!(slots.finish(key, 1, Some("a")), None);
        assert_eq!(slots.image(&key), Some(&"a"));
        assert!(
            !slots.wanted(key, 1, now()),
            "a picture already shown is not converted again"
        );
        assert!(slots.wanted(key, 5, now()));
        assert_eq!(
            slots.finish(key, 5, Some("b")),
            Some("a"),
            "the old image is released"
        );
        assert_eq!(slots.image(&key), Some(&"b"));
    }

    #[test]
    fn a_lost_conversion_is_given_up_and_a_late_one_never_replaces_a_newer_picture() {
        let start = std::time::Instant::now();
        let mut slots: Slots<&'static str> = Slots::default();
        let key = (1, VideoSource::Stream(1));
        assert!(slots.wanted(key, 1, start));
        assert_eq!(slots.finish(key, 1, Some("a")), None);
        // The conversion of picture 2 never comes back: the tile would hold "a" for the rest of the stream.
        assert!(slots.wanted(key, 2, start));
        let later = start + std::time::Duration::from_millis(500);
        assert!(
            !slots.wanted(key, 9, later),
            "a running conversion is waited for"
        );
        assert_eq!(
            slots.pending_for(&key, later),
            Some(std::time::Duration::from_millis(500))
        );
        let lost = start + CONVERSION_LOST + std::time::Duration::from_millis(1);
        assert!(
            slots.wanted(key, 9, lost),
            "past the limit the latest picture goes"
        );
        assert_eq!(slots.reclaimed, 1);
        assert_eq!(slots.finish(key, 9, Some("c")), Some("a"));
        // The lost conversion comes back after all: its older picture is handed back, not shown.
        assert_eq!(slots.finish(key, 2, Some("b")), Some("b"));
        assert_eq!(slots.image(&key), Some(&"c"));
        assert_eq!(slots.pending_for(&key, lost), None);
    }

    #[test]
    fn an_invalid_picture_keeps_the_old_image_and_frees_the_slot() {
        let mut slots: Slots<u8> = Slots::default();
        let key = (1, VideoSource::Camera);
        assert!(slots.wanted(key, 1, now()));
        slots.finish(key, 1, Some(1));
        assert!(slots.wanted(key, 2, now()));
        assert_eq!(slots.finish(key, 2, None), None);
        assert_eq!(slots.image(&key), Some(&1));
        assert!(slots.wanted(key, 3, now()), "the next picture is tried");
    }

    #[test]
    fn an_image_is_behind_until_it_shows_the_latest_picture() {
        let mut slots: Slots<u8> = Slots::default();
        let key = (1, VideoSource::Camera);
        assert!(slots.behind(&key, 1), "no image yet");
        assert!(slots.wanted(key, 1, now()));
        slots.finish(key, 1, Some(1));
        assert!(!slots.behind(&key, 1));
        assert!(slots.behind(&key, 2), "a newer picture came");
        slots.redo(&key);
        assert!(slots.behind(&key, 1), "a view grew: converted again");
    }

    #[test]
    fn memory_stays_flat_over_many_pictures() {
        let mut slots: Slots<u32> = Slots::default();
        let key = (1, VideoSource::Stream(1));
        let mut released = 0;
        for seq in 1..=1000 {
            if slots.wanted(key, seq, now()) && slots.finish(key, seq, Some(seq as u32)).is_some() {
                released += 1;
            }
        }
        assert_eq!(slots.len(), 1);
        assert_eq!(released, 999, "every replaced image went back for release");
    }

    #[test]
    fn leaving_sources_release_their_images() {
        let mut slots: Slots<u8> = Slots::default();
        for user in 1..=3 {
            let key = (user, VideoSource::Camera);
            slots.wanted(key, 1, now());
            slots.finish(key, 1, Some(user as u8));
        }
        let gone = slots.retain(|(user, _)| *user == 2);
        assert_eq!(gone.len(), 2);
        assert_eq!(slots.len(), 1);
        assert_eq!(slots.clear(), vec![2]);
        assert_eq!(slots.len(), 0);
    }

    #[test]
    fn a_picture_becomes_a_bgra_image() {
        let picture = dc_media::Picture::rgba(2, 1, vec![1, 2, 3, 255, 10, 20, 30, 255]).unwrap();
        let image = render_image(&picture).unwrap();
        assert_eq!(image.as_bytes(0).unwrap(), [3, 2, 1, 255, 30, 20, 10, 255]);
        let bad = dc_media::Picture::from_bytes(4, 4, dc_media::Layout::Rgba, vec![0; 3]);
        assert!(render_image(&bad).is_none());
    }

    #[test]
    fn streams_sort_before_cameras_before_the_rest() {
        let mut live = user(3, "Live", false);
        live.going_live = true;
        let tiles = select(
            vec![
                user(1, "zed", false),
                live,
                user(2, "amy", true),
                stream(3, "Live", true),
            ],
            true,
        );
        let order: Vec<(u64, TileKind)> = tiles.iter().map(|t| (t.user, t.kind)).collect();
        assert_eq!(
            order,
            vec![
                (3, TileKind::Stream),
                (2, TileKind::User),
                (3, TileKind::User),
                (1, TileKind::User)
            ]
        );
    }

    #[test]
    fn hiding_non_video_keeps_cameras_and_connected_streams_only() {
        let all = vec![
            user(1, "a", false),
            user(2, "b", true),
            stream(3, "c", true),
            stream(4, "d", false),
        ];
        let kept = select(all.clone(), false);
        let ids: Vec<u64> = kept.iter().map(|t| t.user).collect();
        assert_eq!(ids, vec![3, 2], "a stream nobody watches is not video");
        assert_eq!(select(all, true).len(), 4);
        assert!(select(vec![user(1, "a", false)], false).is_empty());
    }

    #[test]
    fn a_hidden_own_camera_is_neither_video_nor_kept_in_the_filtered_grid() {
        let mut own = user(1, "me", true);
        assert!(shows_video(&own));
        own.local_video_disabled = true;
        assert!(!shows_video(&own), "the tile falls back to the avatar");
        assert!(select(vec![own.clone()], false).is_empty());
        assert_eq!(select(vec![own], true).len(), 1);
    }

    #[test]
    fn the_sort_key_pads_and_lower_cases_the_name() {
        let key = user(7, "Ab", false).sort_key();
        assert_eq!(key, format!("\x05ab{}7", "!".repeat(30)));
        assert!(stream(7, "Ab", true).sort_key().ends_with("7\x03"));
    }

    #[test]
    fn focus_toggles_on_the_same_tile_and_falls_back_when_it_leaves() {
        let mut focus = Focus::default();
        focus.click(1, TileKind::Stream);
        assert_eq!(focus.tile, Some((1, TileKind::Stream)));
        focus.click(2, TileKind::User);
        assert_eq!(focus.tile, Some((2, TileKind::User)));
        focus.click(2, TileKind::User);
        assert_eq!(focus.tile, None, "a second click returns to the grid");
        focus.click(1, TileKind::Stream);
        focus.keep_if(|user, kind| !(user == 1 && kind == TileKind::Stream));
        assert_eq!(focus.tile, None);
        focus.click(1, TileKind::User);
        focus.grid();
        assert_eq!(focus.tile, None);
    }

    #[test]
    fn a_picture_is_uploaded_no_larger_than_its_largest_view() {
        let now = std::time::Instant::now();
        let key = (1, VideoSource::Stream(1));
        let mut sizes = ShownSizes::default();
        // Nothing noted: whole.
        assert_eq!(sizes.fit(&key, 2560, 1440, now), None);
        // A 960x540 tile shrinks a 1440p picture to it.
        sizes.note(key, Shown::Contain(960., 540.), now);
        assert_eq!(sizes.fit(&key, 2560, 1440, now), Some((960, 540)));
        // A taller box than the picture's shape: the width decides.
        sizes.note(key, Shown::Contain(960., 900.), now);
        assert_eq!(sizes.fit(&key, 2560, 1440, now), Some((960, 540)));
        // The largest view wins; one drawn at more than three quarters keeps it whole.
        sizes.note(key, Shown::Contain(1280., 720.), now);
        assert_eq!(sizes.fit(&key, 2560, 1440, now), Some((1280, 720)));
        sizes.note(key, Shown::Contain(2000., 1125.), now);
        assert_eq!(sizes.fit(&key, 2560, 1440, now), None);
        // Whole and stale notes.
        let mut sizes = ShownSizes::default();
        sizes.note(key, Shown::Contain(640., 360.), now);
        sizes.note(key, Shown::Whole, now);
        assert_eq!(sizes.fit(&key, 2560, 1440, now), None);
        let later = now + SHOWN_FRESH;
        let mut sizes = ShownSizes::default();
        sizes.note(key, Shown::Contain(640., 360.), now);
        assert_eq!(sizes.fit(&key, 2560, 1440, later), None);
        assert_eq!(sizes.fit(&(2, VideoSource::Camera), 2560, 1440, now), None);
    }

    #[test]
    fn a_source_counts_as_drawn_only_for_a_while_after_a_view_drew_it() {
        let now = std::time::Instant::now();
        let key = (1, VideoSource::Stream(1));
        let mut sizes = ShownSizes::default();
        assert!(!sizes.fresh(&key, now));
        sizes.note(key, Shown::Whole, now);
        assert!(sizes.fresh(&key, now + SHOWN_FRESH / 2));
        assert!(!sizes.fresh(&key, now + SHOWN_FRESH));
        assert!(!sizes.fresh(&(2, VideoSource::Camera), now));
    }

    #[test]
    fn a_cover_hides_only_tiles_entirely_under_its_opaque_part() {
        let modal = Cover {
            rect: (40., 40., 1240., 680.),
            radius: 12.,
        };
        assert!(modal.hides((300., 100., 900., 500.)));
        assert!(
            modal.hides((40., 100., 1240., 500.)),
            "edge to edge, away from the corners"
        );
        assert!(
            !modal.hides((300., 100., 1260., 500.)),
            "a strip shows beside the dialog"
        );
        assert!(!modal.hides((300., 20., 900., 500.)));
        assert!(
            !modal.hides((40., 40., 400., 400.)),
            "a rounded corner shows the scrim"
        );
        assert!(!modal.hides((1230., 670., 1240., 680.)));
        assert!(modal.hides((52., 52., 400., 400.)));
        assert!(
            !modal.hides((500., 500., 500., 600.)),
            "an empty tile is not hidden"
        );
        let window = Cover {
            rect: (0., 0., 1000., 700.),
            radius: 0.,
        };
        assert!(window.hides((0., 0., 1000., 700.)));
        assert!(!window.hides((0., 0., 1001., 700.)));
    }

    #[test]
    fn only_our_own_camera_is_mirrored_and_the_switch_turns_it_off() {
        let me = Some(7);
        assert!(mirrored((7, VideoSource::Camera), me, false));
        assert!(!mirrored((7, VideoSource::Camera), me, true));
        // Someone else's camera, our own stream, a stream of someone else, and before we know who we are.
        assert!(!mirrored((8, VideoSource::Camera), me, false));
        assert!(!mirrored((7, VideoSource::Stream(7)), me, false));
        assert!(!mirrored((8, VideoSource::Stream(8)), me, false));
        assert!(!mirrored((7, VideoSource::Camera), None, false));
    }

    #[test]
    fn mirroring_flips_each_row_and_twice_is_the_original() {
        // 3x2 pixels, each pixel's bytes tagged with its (column, row).
        let original: Vec<u8> = (0..2u8)
            .flat_map(|row| (0..3u8).flat_map(move |col| [col, row, 100 + col, 255]))
            .collect();
        let mut pixels = original.clone();
        mirror_rows(&mut pixels, 3);
        let first_row: Vec<u8> = pixels[..12].to_vec();
        assert_eq!(first_row, [2, 0, 102, 255, 1, 0, 101, 255, 0, 0, 100, 255]);
        assert_eq!(&pixels[12..16], &[2, 1, 102, 255]);
        mirror_rows(&mut pixels, 3);
        assert_eq!(pixels, original);
        // One pixel wide is its own mirror.
        let mut narrow = vec![1, 2, 3, 4, 5, 6, 7, 8];
        mirror_rows(&mut narrow, 1);
        assert_eq!(narrow, [1, 2, 3, 4, 5, 6, 7, 8]);
    }

    #[test]
    fn a_mirrored_preview_image_is_the_picture_flipped() {
        let picture =
            dc_media::Picture::rgba(2, 1, vec![10, 20, 30, 255, 40, 50, 60, 255]).unwrap();
        let plain = render_image(&picture).unwrap();
        let flipped = render_image_mirrored(&picture, true).unwrap();
        let (plain, flipped) = (plain.as_bytes(0).unwrap(), flipped.as_bytes(0).unwrap());
        assert_eq!(&plain[..4], &flipped[4..8]);
        assert_eq!(&plain[4..8], &flipped[..4]);
    }

    #[test]
    fn reused_buffers_give_the_pixels_new_ones_give() {
        let mut data = vec![0u8; 64 * 36 * 4];
        for (at, byte) in data.iter_mut().enumerate() {
            *byte = (at * 7 % 251) as u8;
        }
        let picture = dc_media::Picture::rgba(64, 36, data).unwrap();
        let colour = dc_media::Colour::default();
        for fit in [None, Some((32, 18)), Some((20, 12))] {
            let fresh = render_image_fitted(&picture, fit, colour).unwrap();
            // Spare buffers of other sizes and contents, as a source that changed size leaves.
            let spare = Spare {
                whole: vec![9; 17],
                out: vec![3; 64 * 36 * 4 + 100],
            };
            let (pixels, spare) = bgra_fitted(&picture, fit, colour, spare);
            let pixels = pixels.unwrap();
            assert_eq!(pixels.dimensions(), {
                let size = fresh.size(0);
                (size.width.0 as u32, size.height.0 as u32)
            });
            assert_eq!(pixels.as_raw().as_slice(), fresh.as_bytes(0).unwrap());
            assert!(
                spare.out.is_empty(),
                "the output buffer went into the image"
            );
        }
    }

    #[test]
    fn a_fitted_image_has_the_size_asked_for() {
        let picture = dc_media::Picture::rgba(64, 36, vec![200; 64 * 36 * 4]).unwrap();
        let image =
            render_image_fitted(&picture, Some((32, 18)), dc_media::Colour::default()).unwrap();
        assert_eq!(
            image.size(0),
            gpui::size(gpui::DevicePixels(32), gpui::DevicePixels(18))
        );
        let whole =
            render_image_fitted(&picture, Some((64, 36)), dc_media::Colour::default()).unwrap();
        assert_eq!(
            whole.size(0),
            gpui::size(gpui::DevicePixels(64), gpui::DevicePixels(36))
        );
        assert_eq!(
            render_image_fitted(&picture, None, dc_media::Colour::default())
                .unwrap()
                .size(0),
            whole.size(0)
        );
    }

    #[test]
    fn late_bgra_conversion_is_rejected_before_in_place_atlas_replace() {
        let start = std::time::Instant::now();
        let mut slots: Slots<&'static str> = Slots::default();
        let key = (42, VideoSource::Stream(42));
        assert!(!slots.accepts(&key, 1), "missing slot rejects completion");
        assert!(slots.wanted(key, 1, start));
        assert!(slots.accepts(&key, 1));
        assert_eq!(slots.finish(key, 1, Some("v1")), None);

        // seq 2 stalls past CONVERSION_LOST and seq 9 finishes first.
        assert!(slots.wanted(key, 2, start));
        let lost = start + CONVERSION_LOST + std::time::Duration::from_millis(1);
        assert!(slots.wanted(key, 9, lost));
        assert!(slots.accepts(&key, 9));
        assert_eq!(slots.finish(key, 9, Some("v9")), Some("v1"));

        // A third conversion (seq 12) starts; late seq 2 returns.
        assert!(slots.wanted(key, 12, lost));
        assert!(
            !slots.accepts(&key, 2),
            "older seq must fail accepts before replace_image touches the GPU atlas"
        );
        // Completing late seq 2 with None must not wipe seq 12's in-flight pending state or slot image.
        assert_eq!(slots.finish(key, 2, None), None);
        assert_eq!(slots.image(&key), Some(&"v9"));
        assert!(
            slots.pending_for(&key, lost).is_some(),
            "newer in-flight conversion stays pending"
        );
        assert!(slots.accepts(&key, 12));
        assert_eq!(slots.finish(key, 12, Some("v12")), Some("v9"));
        assert_eq!(slots.pending_for(&key, lost), None);
    }

    #[test]
    fn stale_tile_bounds_from_unmounted_call_view_never_cover_pip_or_overlay() {
        let modal = Cover {
            rect: (0., 0., 1280., 720.),
            radius: 0.,
        };
        let key = (7, VideoSource::Stream(7));
        let mut bounds = TileBounds::default();

        // Frame 1: call view tile lays out under the modal cover.
        let gen1 = bounds.begin_frame();
        bounds.record(gen1, key, (100., 100., 800., 500.));
        assert!(bounds.current_of(&key).is_some_and(|r| modal.hides(r)));

        // Frame 2: user leaves the call channel (e.g. switches to text channel with PiP); no probe runs.
        let _gen2 = bounds.begin_frame();
        // Ignoring a late probe carrying Frame 1's generation.
        bounds.record(gen1, key, (100., 100., 800., 500.));
        assert_eq!(
            bounds.current_of(&key),
            None,
            "unmounted call tile must not stay covered between frames"
        );
        // Frame 3: previous frame also has no call tile bounds left.
        let _gen3 = bounds.begin_frame();
        assert_eq!(bounds.previous_of(&key), None);
        assert_eq!(bounds.current_of(&key), None);
    }
}
