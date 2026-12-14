//! The rules of "Upload a Sound" (module 122998) and of Server Settings > Soundboard (module 989433), apart from
//! drawing: which files are taken, the waveform (worker module 787776), the trimmer's range inputs and handles
//! (component `et`), the Upload button's rule, the request bodies (module 796774 `lT` and `xV`), the API error's
//! field messages (module 319400) and the slot counts (module 473145).

use dc_intl::Arg;
use serde_json::{Map, Value, json};

/// `maxLength` of the name field.
pub(super) const NAME_MAX: usize = 32;
/// `S.length >= 2`.
const NAME_MIN: usize = 2;
/// `t > 0 && t <= 5` seconds: the longest clip.
pub(super) const CLIP_MAX_MS: f64 = 5000.;
/// `Jh` of module 335416.
pub(super) const BLOCK_WIDTH: f32 = 2.;
pub(super) const BAR_WIDTH: f32 = 0.5;
pub(super) const FINE_TUNING_DELAY_MS: u64 = 500;
pub(super) const FINE_TUNING_SCALE: f64 = 10.;
const LOUDNESS_THRESHOLD: f64 = 0.3;
/// `--__trimmer-height`, `--__handle-width`, `--__playhead-width`, `--__playhead-offset` of `timeline_LGRor2`.
pub(super) const TRIMMER_HEIGHT: f32 = 72.;
pub(super) const HANDLE_WIDTH: f32 = 16.;
pub(super) const PLAYHEAD_WIDTH: f32 = 6.;
pub(super) const PLAYHEAD_OFFSET: f32 = 3.;

/// `VM` of module 335416: the file types `loadAudioFromFile` accepts.
const SUPPORTED_TYPES: [&str; 9] = [
    "audio/mpeg",
    "audio/mp3",
    "audio/wav",
    "audio/x-wav",
    "audio/ogg",
    "application/ogg",
    "audio/opus",
    "audio/x-opus+ogg",
    "video/mp4",
];

/// `File.type` of a chosen file: the browser names it by extension (Chromium's primary mapping, which the
/// official client sees); an extension it does not know gives the empty type.
pub(super) fn file_type(path: &std::path::Path) -> &'static str {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    match extension.as_str() {
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "flac" => "audio/flac",
        "weba" => "audio/webm",
        "m4a" => "audio/x-m4a",
        "mp4" | "m4v" => "video/mp4",
        "ogv" | "ogm" => "video/ogg",
        "webm" => "video/webm",
        _ => "",
    }
}

/// `2y3xGU` when the type is not taken: "Invalid audio file type. {fileType} is not supported."
pub(super) fn type_error(file_type: &str) -> Option<String> {
    (!SUPPORTED_TYPES.contains(&file_type))
        .then(|| dc_intl::format("2y3xGU", &[("fileType", Arg::Str(file_type.into()))]))
}

/// `6w+Dyr`: the file could not be played.
pub(super) fn decode_error() -> String {
    dc_intl::t("6w+Dyr").to_owned()
}

/// `Number.prototype.toString` for the worker's averages: shortest round-trip digits, in exponent form under 1e-6.
fn js_string(value: f64) -> String {
    if value != 0. && value.abs() < 1e-6 {
        format!("{value:e}")
    } else {
        format!("{value}")
    }
}

/// `Number.prototype.toFixed`: the nearest of the two candidates, the larger one on a tie.
pub(super) fn to_fixed(value: f64, digits: usize) -> String {
    let rounded = format!("{value:.digits$}");
    let exact = format!("{value:.60}");
    let Some(point) = exact.find('.') else {
        return rounded;
    };
    let rest = &exact[point + 1 + digits..];
    let tie = rest.starts_with('5') && rest[1..].bytes().all(|byte| byte == b'0');
    if !tie {
        return rounded;
    }
    let step = 10f64.powi(-(digits as i32));
    let down = format!("{:.digits$}", value - step / 2.);
    let up = format!("{:.digits$}", value + step / 2.);
    if value >= 0. { up } else { down }
}

/// The waveform's window: `-1` and the whole file, or the fine-tuning zoom around a value (all in milliseconds).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Window {
    pub fine_tuning: f64,
    pub resolution: f64,
    pub duration: f64,
}

impl Window {
    pub(super) fn whole(duration: f64) -> Self {
        Self {
            fine_tuning: -1.,
            resolution: duration / FINE_TUNING_SCALE,
            duration,
        }
    }

    /// `P`: the range inputs' `min`.
    pub(super) fn min(&self) -> f64 {
        if self.fine_tuning == -1. {
            0.
        } else {
            self.fine_tuning - self.resolution * self.fine_tuning / self.duration
        }
    }

    /// `R`: the range inputs' `max`.
    pub(super) fn max(&self) -> f64 {
        if self.fine_tuning == -1. {
            self.duration
        } else {
            self.fine_tuning + self.resolution * (self.duration - self.fine_tuning) / self.duration
        }
    }

    fn zoomed(&self) -> bool {
        self.fine_tuning >= 0. && self.resolution > 0.
    }

    /// `L`: a value's distance from the left, in percent of the handle container.
    pub(super) fn left_percent(&self, value: f64) -> f64 {
        if self.zoomed() {
            (value - self.min()) * 100. / self.resolution
        } else {
            100. * value / self.duration
        }
    }

    /// The end handle frame's `right`, in percent.
    pub(super) fn right_percent(&self, value: f64) -> f64 {
        if self.zoomed() {
            -((value - self.max()) * 100.) / self.resolution
        } else {
            -(100. * value) / self.duration + 100.
        }
    }
}

/// Module 787776: `floor(width / 2)` blocks of channel 0 (of the window), each the mean of its absolute samples,
/// scaled so the loudest is 1; and `min(loudnessThreshold / c, 1)` with `c` the value at 95% of the blocks sorted
/// as strings (the worker's `sort()` has no comparator).
pub(super) fn waveform(data: &[f32], width: f32, window: Window) -> (Vec<f32>, f64) {
    let blocks = (width / BLOCK_WIDTH).floor().max(0.) as usize;
    if blocks == 0 || data.is_empty() {
        return (Vec::new(), 1.);
    }
    let length = data.len() as f64;
    let slice = if window.fine_tuning >= 0. {
        let (l, s, n) = (window.fine_tuning, window.resolution, window.duration);
        let from = ((length * (l - s * l / n) / n).floor().max(0.) as usize).min(data.len());
        let to = ((length * (l + s * (n - l) / n) / n).floor().max(0.) as usize).min(data.len());
        &data[from..to.max(from)]
    } else {
        data
    };
    let per = slice.len() / blocks;
    let means: Vec<f64> = (0..blocks)
        .map(|block| {
            let start = per * block;
            let sum: f64 = slice[start..start + per]
                .iter()
                .map(|sample| f64::from(sample.abs()))
                .sum();
            sum / per as f64
        })
        .collect();
    let loudest = means.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let scale = loudest.powi(-1);
    let normalized = means
        .iter()
        .map(|mean| {
            let value = mean * scale;
            if value.is_finite() { value as f32 } else { 0. }
        })
        .collect();
    let mut sorted: Vec<(String, f64)> =
        means.iter().map(|&mean| (js_string(mean), mean)).collect();
    sorted.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
    let c = sorted[(0.95 * means.len() as f64).floor() as usize].1;
    let multiplier = (LOUDNESS_THRESHOLD / c).min(1.);
    (
        normalized,
        if multiplier.is_nan() { 1. } else { multiplier },
    )
}

/// The three range inputs of the trimmer, in the order of `_`'s switch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Handle {
    Start,
    Playhead,
    End,
}

/// A range input's box in the timeline (CSS px): its content box and thumb (`rangeHandle_LGRor2`, 16px narrower than
/// the timeline; the start input has 16px of end padding, the end input 16px of start padding).
struct Input {
    content_left: f32,
    content_width: f32,
    thumb: f32,
    shift: f32,
}

fn input(handle: Handle, width: f32) -> Input {
    let box_width = (width - HANDLE_WIDTH).max(0.);
    match handle {
        Handle::Start => Input {
            content_left: 0.,
            content_width: (box_width - HANDLE_WIDTH).max(0.),
            thumb: HANDLE_WIDTH,
            shift: -PLAYHEAD_OFFSET,
        },
        Handle::End => Input {
            content_left: HANDLE_WIDTH,
            content_width: (box_width - HANDLE_WIDTH).max(0.),
            thumb: HANDLE_WIDTH,
            shift: PLAYHEAD_OFFSET,
        },
        Handle::Playhead => Input {
            content_left: 0.,
            content_width: box_width,
            thumb: PLAYHEAD_WIDTH,
            shift: PLAYHEAD_WIDTH,
        },
    }
}

/// The trimmer's state (`et`): positions in milliseconds, the fine-tuning value (`T`, -1 when off) and which handle
/// is held.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Trim {
    pub start: f64,
    pub playhead: f64,
    pub end: f64,
    pub duration: f64,
    pub fine_tuning: f64,
    pub held: Option<Handle>,
}

impl Trim {
    /// The effect on a new `audio`: everything from 0 to the whole length.
    pub(super) fn new(duration_ms: f64) -> Self {
        Self {
            start: 0.,
            playhead: 0.,
            end: duration_ms,
            duration: duration_ms,
            fine_tuning: -1.,
            held: None,
        }
    }

    pub(super) fn window(&self) -> Window {
        Window {
            fine_tuning: self.fine_tuning,
            resolution: self.duration / FINE_TUNING_SCALE,
            duration: self.duration,
        }
    }

    fn value(&self, handle: Handle) -> f64 {
        match handle {
            Handle::Start => self.start,
            Handle::Playhead => self.playhead,
            Handle::End => self.end,
        }
    }

    /// Where a thumb is drawn (left edge and width, timeline px), as Chromium lays out a range input's thumb.
    fn thumb(&self, handle: Handle, width: f32) -> (f32, f32) {
        let input = input(handle, width);
        let window = self.window();
        let span = window.max() - window.min();
        let fraction = if span > 0. {
            ((self.value(handle) - window.min()) / span).clamp(0., 1.) as f32
        } else {
            0.
        };
        let travel = (input.content_width - input.thumb).max(0.);
        (
            input.content_left + fraction * travel + input.shift,
            input.thumb,
        )
    }

    /// The handle under `x`: the end and start thumbs lie over the playhead's, the end one last in the DOM.
    pub(super) fn hit(&self, x: f32, width: f32) -> Option<Handle> {
        [Handle::End, Handle::Start, Handle::Playhead]
            .into_iter()
            .find(|&handle| {
                let (left, size) = self.thumb(handle, width);
                x >= left && x < left + size
            })
    }

    /// The value a range input takes for a pointer at `x` (Chromium: the thumb centred on the pointer, the step 1).
    pub(super) fn value_at(&self, handle: Handle, x: f32, width: f32) -> f64 {
        let input = input(handle, width);
        let window = self.window();
        let travel = (input.content_width - input.thumb).max(1.);
        let fraction =
            f64::from(((x - input.content_left - input.thumb / 2.) / travel).clamp(0., 1.));
        let (min, max) = (window.min(), window.max());
        let value = min + (fraction * (max - min)).round();
        // `parseInt` of the input's value.
        value.min(max).trunc()
    }

    /// `V`, `z` and `B`: a held handle moved to `value`. Returns the audio's new `currentTime` in milliseconds.
    pub(super) fn set(&mut self, handle: Handle, value: f64) -> f64 {
        match handle {
            Handle::Start => {
                let start = value.min(self.end);
                self.start = start;
                self.playhead = start;
                start
            }
            Handle::Playhead => {
                let playhead = value.clamp(self.start, self.end.max(self.start));
                self.playhead = playhead;
                playhead
            }
            Handle::End => {
                self.end = value.max(self.start);
                self.playhead = self.start;
                self.start
            }
        }
    }

    /// The fine-tuning timer: a handle held still for 500 ms zooms on its value.
    pub(super) fn fine_tune(&mut self) {
        if self.fine_tuning == -1.
            && let Some(handle) = self.held
        {
            self.fine_tuning = self.value(handle);
        }
    }

    /// `U`: the mouse let go, the zoom ends.
    pub(super) fn release(&mut self) {
        self.held = None;
        self.fine_tuning = -1.;
    }

    /// `x = f - h`: the selection.
    pub(super) fn length(&self) -> f64 {
        self.end - self.start
    }
}

/// The readout under the play button: `(x / 1000).toFixed(2)s`, in the warning colour over five seconds.
pub(super) fn duration_label(length_ms: f64) -> (String, bool) {
    (
        format!("{}s", to_fixed(length_ms / 1000., 2)),
        length_ms > CLIP_MAX_MS,
    )
}

/// The slider's tooltip: `(100 * v / max).toFixed(0)%`.
pub(super) fn volume_label(volume: f64, max: f64) -> String {
    format!("{}%", to_fixed(100. * volume / max, 0))
}

/// `el`: Upload (or Save) is enabled.
pub(super) fn ready(
    name: &str,
    editing: bool,
    has_file: bool,
    has_guild: bool,
    trim: Option<(f64, f64)>,
) -> bool {
    name.encode_utf16().count() >= NAME_MIN
        && (editing || has_file)
        && has_guild
        && trim.is_none_or(|(start, end)| {
            let seconds = (end - start) / 1000.;
            seconds > 0. && seconds <= CLIP_MAX_MS / 1000.
        })
}

/// `lT`: the body of `POST /guilds/{id}/soundboard-sounds`. An emoji field left `undefined` is not written.
pub(super) fn create_body(
    name: &str,
    sound: &str,
    volume: f64,
    emoji_id: Option<&str>,
    emoji_name: Option<&str>,
) -> Value {
    let mut body = Map::new();
    body.insert("name".into(), json!(name));
    body.insert("sound".into(), json!(sound));
    body.insert("volume".into(), json!(volume));
    if let Some(id) = emoji_id {
        body.insert("emoji_id".into(), json!(id));
    }
    if let Some(name) = emoji_name {
        body.insert("emoji_name".into(), json!(name));
    }
    Value::Object(body)
}

/// `xV`: the body of `PATCH /guilds/{id}/soundboard-sounds/{sound}`, the emoji as `?? null`.
pub(super) fn update_body(
    name: &str,
    volume: f64,
    emoji_id: Option<&str>,
    emoji_name: Option<&str>,
) -> Value {
    json!({"name": name, "volume": volume, "emoji_id": emoji_id, "emoji_name": emoji_name})
}

/// `Math.round(100 * e) / 100` on the slider's change end.
pub(super) fn committed_volume(value: f64) -> f64 {
    (100. * value).round() / 100.
}

/// The `APIError` (module 319400) of a failed request: its message and its fields' messages.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct ApiError {
    pub message: String,
    pub fields: Vec<(String, String)>,
}

impl ApiError {
    /// An error of the dialog itself (`{status: 500, body: {message}}`).
    pub(super) fn plain(message: String) -> Self {
        Self {
            message,
            fields: Vec::new(),
        }
    }

    /// From a REST report `{"status", "body"}`: a body with a `message` keeps its `errors`; a body of fields
    /// (`{name: ["..."]}`) becomes field errors; without either the message is module 181658's default.
    pub(super) fn from_report(report: &Value) -> Self {
        let fallback = || {
            dc_intl::format(
                "aTVNes",
                &[(
                    "statusPageURL",
                    Arg::Str("https://discordstatus.com".into()),
                )],
            )
        };
        let body = &report["body"];
        if !body.is_object() {
            return Self::plain(fallback());
        }
        let message = &body["message"];
        if !message.is_null() && !message.is_array() && !body["code"].is_array() {
            let mut fields = Vec::new();
            if let Some(errors) = body["errors"].as_object() {
                for (field, value) in errors {
                    if let Some(first) = value["_errors"][0]["message"].as_str() {
                        fields.push((field.clone(), first.to_owned()));
                    } else if !value.is_null() {
                        fields.push((field.clone(), String::new()));
                    }
                }
            }
            return Self {
                message: message.as_str().map_or_else(fallback, str::to_owned),
                fields,
            };
        }
        let fields = body
            .as_object()
            .map(|object| {
                object
                    .iter()
                    .map(|(field, value)| {
                        let field = if field == "_misc" { "_errors" } else { field };
                        let first = value[0]
                            .as_str()
                            .or_else(|| value.as_str())
                            .unwrap_or_default();
                        (field.to_owned(), first.to_owned())
                    })
                    .collect()
            })
            .unwrap_or_default();
        Self {
            message: fallback(),
            fields,
        }
    }

    /// `hasFieldErrors`.
    pub(super) fn has_field_errors(&self) -> bool {
        !self.fields.is_empty()
    }

    /// `getFirstFieldErrorMessage(field)`.
    pub(super) fn field(&self, name: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(field, message)| field == name && !message.is_empty())
            .map(|(_, message)| message.as_str())
    }
}

/// `y7`: the sound slots of each boost level, for the upsell.
const TIER_SLOTS: [usize; 4] = [8, 24, 36, 48];

/// `tO`: free slots; a tier the client does not know has none.
pub(super) fn available(total: usize, sounds: usize, tier: u64) -> usize {
    if tier > 3 {
        0
    } else {
        total.saturating_sub(sounds)
    }
}

/// `fs`: `7E9Hdz` without boosts, `HHCdvU` with the level.
pub(super) fn slots_line(free: usize, total: usize, tier: u64) -> String {
    if tier == 0 {
        dc_intl::format(
            "7E9Hdz",
            &[
                ("slots", Arg::Num(free as f64)),
                ("totalSlots", Arg::Num(total as f64)),
            ],
        )
    } else {
        dc_intl::format(
            "HHCdvU",
            &[
                ("slots", Arg::Num(free as f64)),
                ("totalSlots", Arg::Num(total as f64)),
                ("boostLevel", Arg::Num(tier as f64)),
            ],
        )
    }
}

/// `j8`: the next level and the slots it adds, when the server is two short of its level's slots or fuller.
pub(super) fn upsell(tier: u64, sounds: usize) -> Option<(u64, usize)> {
    let index = usize::try_from(tier).ok().filter(|&index| index < 3)?;
    let next = index + 1;
    (sounds >= TIER_SLOTS[index].saturating_sub(2))
        .then(|| (next as u64, TIER_SLOTS[next] - TIER_SLOTS[index]))
}

/// `A` of module 931991: a sound is managed with `MANAGE_GUILD_EXPRESSIONS`, or by its uploader with
/// `CREATE_GUILD_EXPRESSIONS`.
pub(super) fn can_manage(
    sound: &Value,
    me: Option<u64>,
    can_create: bool,
    can_manage_all: bool,
) -> bool {
    if can_manage_all {
        return true;
    }
    let uploader = sound["user_id"]
        .as_str()
        .or_else(|| sound["user"]["id"].as_str())
        .and_then(|id| id.parse::<u64>().ok());
    can_create && me.is_some() && uploader == me
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn files_are_taken_by_the_browsers_type() {
        assert_eq!(file_type(Path::new("a.MP3")), "audio/mpeg");
        assert_eq!(file_type(Path::new("a.opus")), "audio/ogg");
        assert_eq!(file_type(Path::new("a.mp4")), "video/mp4");
        assert_eq!(type_error("audio/mpeg"), None);
        assert_eq!(type_error("video/mp4"), None);
        assert_eq!(
            type_error(file_type(Path::new("a.flac"))).as_deref(),
            Some("Invalid audio file type. audio/flac is not supported.")
        );
        assert_eq!(
            type_error("").as_deref(),
            Some("Invalid audio file type.  is not supported.")
        );
        assert_eq!(
            decode_error(),
            "This audio file could not be read. It may be corrupt or use an unsupported codec."
        );
    }

    #[test]
    fn to_fixed_rounds_ties_up_like_javascript() {
        assert_eq!(to_fixed(4.9, 2), "4.90");
        assert_eq!(to_fixed(4.125, 2), "4.13");
        assert_eq!(to_fixed(0.5, 0), "1");
        assert_eq!(to_fixed(99.4, 0), "99");
        assert_eq!(to_fixed(1.005, 2), "1.00");
    }

    #[test]
    fn the_readout_is_the_selection_and_warns_over_five_seconds() {
        assert_eq!(duration_label(4900.), ("4.90s".to_owned(), false));
        assert_eq!(duration_label(5000.), ("5.00s".to_owned(), false));
        assert_eq!(duration_label(5001.), ("5.00s".to_owned(), true));
        assert_eq!(volume_label(0.5, 1.), "50%");
        assert_eq!(volume_label(0.3, 0.6), "50%");
    }

    #[test]
    fn upload_waits_for_a_name_of_two_a_file_and_a_clip_of_at_most_five_seconds() {
        assert!(!ready("a", false, true, true, None));
        assert!(ready("ab", false, true, true, None));
        // One astral character is two UTF-16 units.
        assert!(ready("\u{1F600}", false, true, true, None));
        assert!(!ready("ab", false, false, true, None));
        assert!(ready("ab", true, false, true, None));
        assert!(!ready("ab", false, true, false, None));
        assert!(ready("ab", false, true, true, Some((0., 5000.))));
        assert!(!ready("ab", false, true, true, Some((0., 5001.))));
        assert!(!ready("ab", false, true, true, Some((300., 300.))));
    }

    #[test]
    fn the_create_body_leaves_out_an_unset_emoji_and_the_update_sends_null() {
        let body = create_body(" hi ", "data:audio/ogg;base64,AA==", 0.5, None, Some("🔥"));
        assert_eq!(
            body,
            json!({"name": " hi ", "sound": "data:audio/ogg;base64,AA==", "volume": 0.5, "emoji_name": "🔥"})
        );
        assert!(body.get("emoji_id").is_none());
        let custom = create_body("hi", "x", 1., Some("42"), None);
        assert_eq!(custom["emoji_id"], "42");
        assert!(custom.get("emoji_name").is_none());
        assert_eq!(
            update_body("hi", 0.25, None, None),
            json!({"name": "hi", "volume": 0.25, "emoji_id": null, "emoji_name": null})
        );
        assert_eq!(committed_volume(0.456), 0.46);
    }

    #[test]
    fn the_window_maps_values_like_p_r_and_l() {
        let whole = Window::whole(10_000.);
        assert_eq!((whole.min(), whole.max()), (0., 10_000.));
        assert_eq!(whole.left_percent(2500.), 25.);
        assert_eq!(whole.right_percent(7500.), 25.);
        let zoom = Window {
            fine_tuning: 5000.,
            resolution: 1000.,
            duration: 10_000.,
        };
        assert_eq!((zoom.min(), zoom.max()), (4500., 5500.));
        assert_eq!(zoom.left_percent(5000.), 50.);
        assert_eq!(zoom.right_percent(5500.), 0.);
    }

    #[test]
    fn handles_follow_v_z_and_b() {
        let mut trim = Trim::new(8000.);
        assert_eq!(trim.set(Handle::End, 3000.), 0.);
        assert_eq!((trim.start, trim.end), (0., 3000.));
        assert_eq!(trim.set(Handle::Start, 4000.), 3000.);
        assert_eq!((trim.start, trim.playhead), (3000., 3000.));
        trim.set(Handle::Start, 1000.);
        assert_eq!(trim.set(Handle::Playhead, 9000.), 3000.);
        assert_eq!(trim.set(Handle::Playhead, 0.), 1000.);
        // The end never passes the start, and the playhead goes back to the start.
        assert_eq!(trim.set(Handle::End, 500.), 1000.);
        assert_eq!(trim.end, 1000.);
        assert_eq!(trim.length(), 0.);
    }

    #[test]
    fn fine_tuning_zooms_on_the_held_value_until_release() {
        let mut trim = Trim::new(10_000.);
        trim.held = Some(Handle::End);
        trim.set(Handle::End, 6000.);
        trim.fine_tune();
        assert_eq!(trim.fine_tuning, 6000.);
        assert_eq!((trim.window().min(), trim.window().max()), (5400., 6400.));
        trim.release();
        assert_eq!(trim.fine_tuning, -1.);
        assert_eq!(trim.held, None);
    }

    #[test]
    fn range_inputs_map_like_chromium() {
        // A 432px timeline: the start input's content box is 0..400 with a 16px thumb.
        let trim = Trim::new(10_000.);
        assert_eq!(trim.value_at(Handle::Start, 8., 432.), 0.);
        assert_eq!(trim.value_at(Handle::Start, 8. + 192., 432.), 5000.);
        assert_eq!(trim.value_at(Handle::End, 16. + 8. + 384., 432.), 10_000.);
        assert_eq!(trim.value_at(Handle::Playhead, 3., 432.), 0.);
        // The start thumb sits at 0 (shifted 3 left), the end thumb at the right; both lie over the playhead's.
        assert_eq!(trim.hit(0., 432.), Some(Handle::Start));
        assert_eq!(trim.hit(16. + 384. + 3. + 8., 432.), Some(Handle::End));
        assert_eq!(trim.hit(200., 432.), None);
    }

    #[test]
    fn the_waveform_is_block_means_scaled_to_the_loudest() {
        let data: Vec<f32> = (0..400)
            .map(|index| if index < 200 { 0.5 } else { -0.25 })
            .collect();
        let (bars, multiplier) = waveform(&data, 8., Window::whole(1000.));
        assert_eq!(bars, [1., 1., 0.5, 0.5]);
        // c is the block at 95% (index 3) of the string-sorted means ["0.25", "0.25", "0.5", "0.5"].
        assert_eq!(multiplier, (0.3f64 / 0.5).min(1.));
        let (silent, multiplier) = waveform(&[0.; 100], 8., Window::whole(1000.));
        assert_eq!(silent, [0.; 4]);
        assert_eq!(multiplier, 1.);
        assert_eq!(waveform(&data, 1., Window::whole(1000.)).0.len(), 0);
    }

    #[test]
    fn the_worker_sorts_its_means_as_strings() {
        // 1e-7 prints in exponent form and sorts after every "0.…" value.
        let mut values = [js_string(1e-7), js_string(0.5), js_string(0.)];
        values.sort();
        assert_eq!(values, ["0", "0.5", "1e-7"]);
        assert_eq!(js_string(1.5e-7), "1.5e-7");
        assert_eq!(js_string(0.000001), "0.000001");
    }

    #[test]
    fn api_errors_keep_field_messages_apart() {
        let report = json!({"ok": false, "status": 400, "body": {
            "message": "Invalid Form Body", "code": 50035,
            "errors": {"sound": {"_errors": [{"code": "X", "message": "Too long"}]}}}});
        let error = ApiError::from_report(&report);
        assert_eq!(error.message, "Invalid Form Body");
        assert!(error.has_field_errors());
        assert_eq!(error.field("sound"), Some("Too long"));
        assert_eq!(error.field("name"), None);
        let fields = ApiError::from_report(&json!({"status": 400, "body": {"name": ["Bad name"]}}));
        assert_eq!(fields.field("name"), Some("Bad name"));
        let plain = ApiError::from_report(
            &json!({"status": 429, "body": {"message": "Slow down", "code": 0}}),
        );
        assert!(!plain.has_field_errors());
        assert_eq!(plain.message, "Slow down");
        assert!(
            ApiError::from_report(&json!({"status": 0, "body": null}))
                .message
                .starts_with("Oops!")
        );
    }

    #[test]
    fn slots_follow_fs_and_the_upsell_follows_j8() {
        assert_eq!(available(8, 3, 0), 5);
        assert_eq!(available(8, 9, 0), 0);
        assert_eq!(available(8, 0, 4), 0);
        assert_eq!(slots_line(8, 8, 0), "8 Slots of 8 available");
        assert_eq!(slots_line(1, 8, 0), "1 Slot of 8 available");
        assert_eq!(slots_line(3, 24, 1), "Level 1 - 3 Slots of 24 available");
        assert_eq!(upsell(0, 5), None);
        assert_eq!(upsell(0, 6), Some((1, 16)));
        assert_eq!(upsell(1, 22), Some((2, 12)));
        assert_eq!(upsell(2, 40), Some((3, 12)));
        assert_eq!(upsell(3, 48), None);
        assert_eq!(
            dc_intl::format(
                "OKqEAU",
                &[("level", Arg::Num(1.)), ("numAdditional", Arg::Num(16.))]
            ),
            "Boost your server to Level 1 to unlock 16 more soundboard slots!"
        );
    }

    #[test]
    fn a_sound_is_managed_by_the_managers_or_its_uploader() {
        let sound = json!({"sound_id": "1", "user_id": "7"});
        assert!(can_manage(&sound, Some(9), false, true));
        assert!(can_manage(&sound, Some(7), true, false));
        assert!(!can_manage(&sound, Some(7), false, false));
        assert!(!can_manage(&sound, Some(9), true, false));
        assert!(can_manage(
            &json!({"user": {"id": "7"}}),
            Some(7),
            true,
            false
        ));
    }
}
