//! Server Settings > Soundboard (module 989433 `fi`, `fo`, rows `fd`; requests module 796774; dialog module 122998).
//!
//! `GET /guilds/{id}/soundboard-sounds` lists them. Upload Sound opens "Upload a Sound": a file (Browse, or dropped on
//! the file field, which the hidden file input covers), then the Preview: the file decoded, its waveform, a play
//! button over the selection's length and the trimmer's start, end and playhead handles. Upload cuts the selection,
//! encodes it to Ogg Opus (module 903259) and `POST`s it as a data URI with the name, volume and emoji. Edit `PATCH`es
//! a sound with a plain preview; a row's remove asks first, then `DELETE`s it.
//! Measured in `design/dom/settings/guild-soundboard-darker-cozy.json`, `modals/sound-upload-darker-cozy.json`.

use super::menu_slider::{
    BAR_ACTIVE, BAR_IDLE, GRABBER_ACTIVE, GRABBER_IDLE, TRANSITION_MS, show_slider_tip,
};
use super::motion::{self, Ease, css};
use super::sound_upload::{
    self as rules, ApiError, HANDLE_WIDTH, PLAYHEAD_OFFSET, TRIMMER_HEIGHT, Trim, Window as Span,
};
use super::tooltip::{Body, Side, Tip};
use super::{Root, avatar_source, color, icon};
use crate::editor::{Editor, EditorEvent};
use crate::net::Request;
use crate::parity::Parity as _;
use crate::ui::settings::client_theme::solid;
use dc_state::{Id, User, permissions};
use dc_voice::sound::{self, Decoded, Handle, Output};
use gpui::{
    AnyElement, BoxShadow, Context, Entity, FontWeight, Image, ImageFormat, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, PathPromptOptions, SharedString, Subscription,
    Window, div, hsla, img, point, prelude::*, px,
};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

pub(super) const SOUNDS_PREFIX: &str = "guild-sounds:";
const CHANGED_PREFIX: &str = "guild-sounds:changed:";
/// The dialog's slider track (`track_OnqacX`), inside the 430px field.
const SLIDER_WIDTH: f32 = 420.;
/// `fakeInput_m5hADq`: 94 high in the 430 wide field, 8 of padding inside a 1px border.
const PREVIEW_HEIGHT: f32 = 94.;
const PREVIEW_INNER: f32 = 430. - 2. - 16.;
/// `playButtonContainer_fpCtzK`: the 32px button and 4px either side.
const PLAY_COLUMN: f32 = 32. + 8.;
/// `timeline_LGRor2` takes the rest of the row.
const TIMELINE_WIDTH: f32 = PREVIEW_INNER - PLAY_COLUMN;
/// The waveform inside the timeline (`waveformContainer_LGRor2`, 16px in on either side).
const TRIMMER_WAVE_WIDTH: f32 = TIMELINE_WIDTH - 2. * HANDLE_WIDTH;
/// `previewContainer_BhZWkc` of an existing sound: the 32px button, 8 apart, then the waveform across the box.
const EDIT_WAVE_WIDTH: f32 = PREVIEW_INNER - 32. - 8.;
const EDIT_WAVE_HEIGHT: f32 = PREVIEW_HEIGHT - 2. - 16.;
/// The fine-tuning timer and the playback poll of `et` (`setInterval(…, 16)`).
const PLAYBACK_POLL: Duration = Duration::from_millis(16);

/// `Q` of module 122998: where a request stands (`ready`, `encoding`, `encoding-failed`, `uploading`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Ready,
    Encoding,
    EncodingFailed,
    Uploading,
}

impl Stage {
    /// `Z`: the slider's helper text.
    fn helper(self) -> Option<&'static str> {
        match self {
            Stage::Encoding => Some(dc_intl::t("4IMMdB")),
            Stage::EncodingFailed => Some(dc_intl::t("Ka29xq")),
            Stage::Uploading => Some(dc_intl::t("ndr58Q")),
            Stage::Ready => None,
        }
    }
}

/// The store's `file`: the chosen file and the type the browser gives it.
#[derive(Clone)]
struct Chosen {
    name: String,
    path: Option<PathBuf>,
    kind: &'static str,
}

/// A preview playing: from where, since when, until where.
struct Playing {
    handle: Handle,
    started: Instant,
    from_ms: f64,
    until_ms: f64,
}

/// "Upload a Sound" while it is open.
pub(crate) struct SoundDialog {
    /// The server the sound is uploaded to or belongs to.
    guild: Id,
    pub(super) name: Entity<Editor>,
    file: Option<Chosen>,
    /// `audio`: the file decoded at 48 kHz once it could be played; `decoded` also holds a file of another type.
    audio: Option<Arc<Decoded>>,
    decoded: Option<Arc<Decoded>>,
    channel: Arc<Vec<f32>>,
    loading: bool,
    /// The waveform as last drawn: for which window and size, and its bars.
    bars: Option<(Span, f32, Vec<f32>)>,
    emoji_name: Option<String>,
    emoji_id: Option<String>,
    /// `M`, the volume sent; `k`, the slider's value while it moves; `J`, its maximum.
    volume: f64,
    shown_volume: f64,
    max_volume: f64,
    dragging: bool,
    volume_hover: bool,
    /// `Y`: the trimmer, once the audio loaded (never for an existing sound).
    trim: Option<Trim>,
    tune_generation: u64,
    load_generation: u64,
    stage: Stage,
    submitting: bool,
    error: Option<ApiError>,
    playing: Option<Playing>,
    /// "Edit Sound": the sound being edited; there is no file to choose then.
    editing: Option<Value>,
    _events: Subscription,
}

impl Drop for SoundDialog {
    /// The preview stops with the dialog (`r.pause()` on unmount).
    fn drop(&mut self) {
        if let Some(playing) = self.playing.take() {
            playing.handle.stop();
        }
    }
}

impl SoundDialog {
    /// The playhead's time: where the audio is while it plays.
    fn position(&self) -> Option<f64> {
        let playing = self.playing.as_ref()?;
        Some(playing.from_ms + playing.started.elapsed().as_secs_f64() * 1000.)
    }

    fn stop(&mut self) {
        if let Some(playing) = self.playing.take() {
            playing.handle.stop();
        }
    }

    /// Recomputes the waveform for the window and size now wanted; the worker's loudness sets the volume's maximum.
    fn refresh_bars(&mut self) {
        if self.decoded.is_none() {
            return;
        }
        let (span, width) = match &self.trim {
            Some(trim) => (trim.window(), TRIMMER_WAVE_WIDTH),
            None if self.editing.is_some() => (
                Span::whole(self.duration_ms().unwrap_or(1.)),
                EDIT_WAVE_WIDTH,
            ),
            // `k` stays 0 until the audio loads, so a file that cannot play shows the whole waveform.
            None => (Span::whole(0.), TRIMMER_WAVE_WIDTH),
        };
        if self
            .bars
            .as_ref()
            .is_some_and(|(known, known_width, _)| *known == span && *known_width == width)
        {
            return;
        }
        let (bars, multiplier) = rules::waveform(&self.channel, width, span);
        self.bars = Some((span, width, bars));
        // `setMaxVolume`, then `E(Math.min(M, J))`.
        self.max_volume = multiplier;
        self.volume = self.volume.min(self.max_volume);
        self.shown_volume = self.volume;
    }

    fn duration_ms(&self) -> Option<f64> {
        self.audio
            .as_ref()
            .map(|audio| audio.duration().as_secs_f64() * 1000.)
    }
}

/// An audio file as the data URI `readAsDataURL` makes of it (`application/octet-stream` without a type).
fn data_uri(kind: &str, bytes: &[u8]) -> String {
    use base64::Engine;
    let kind = if kind.is_empty() {
        "application/octet-stream"
    } else {
        kind
    };
    format!(
        "data:{kind};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    )
}

/// Channel 0 of a decoded file (`getChannelData(0)`).
fn first_channel(decoded: &Decoded) -> Vec<f32> {
    let channels = usize::from(decoded.channels.max(1));
    decoded.samples.iter().step_by(channels).copied().collect()
}

/// Module 358431: the boost gem beside a boosted server's slot count.
fn gem() -> Arc<Image> {
    static GEM: LazyLock<Arc<Image>> = LazyLock::new(|| {
        Arc::new(Image::from_bytes(
            ImageFormat::Svg,
            include_bytes!("../../assets/icons/sound_boost_gem.svg").to_vec(),
        ))
    });
    GEM.clone()
}

/// `convertSurrogateToName`: the emoji's first name.
fn surrogate_name(surrogates: &str) -> Option<&'static str> {
    dc_tokens::emoji_data::EMOJIS
        .iter()
        .find(|emoji| emoji.surrogates == surrogates)
        .and_then(|emoji| emoji.names.first().copied())
}

/// The critical notice (module 683071 `w`, `type: "critical"`) at the top of the dialog.
fn critical_notice(message: String) -> AnyElement {
    div()
        .mb(px(16.))
        .p(px(12.))
        .rounded(px(8.))
        .border_1()
        .border_color(color("--inlinenotice-border-critical"))
        .bg(color("--background-feedback-mod-critical"))
        .flex()
        .gap(px(8.))
        .child(
            div()
                .flex_none()
                .h(px(18.))
                .flex()
                .items_center()
                .child(icon("shop_circle_error", 16., "--icon-feedback-critical")),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .text_size(px(14.))
                .line_height(px(18.))
                .text_color(color("--text-strong"))
                .child(message),
        )
        .into_any_element()
}

/// A field's error under it (`FormField` `errorMessage`).
fn field_error(message: Option<&str>) -> Option<AnyElement> {
    message.map(|message| {
        div()
            .mt(px(8.))
            .text_size(px(14.))
            .line_height(px(18.))
            .text_color(color("--text-feedback-critical"))
            .child(message.to_owned())
            .into_any_element()
    })
}

impl Root {
    pub(super) fn request_sounds(&mut self, guild: Id) {
        let _ = self.requests.send(Request::Fetch {
            key: format!("{SOUNDS_PREFIX}{guild}"),
            route: format!("/guilds/{guild}/soundboard-sounds"),
        });
    }

    pub(super) fn sounds_fetched(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(guild) = key.strip_prefix(CHANGED_PREFIX) {
            let report = self.fetched.get(key).cloned().unwrap_or_default();
            if let Ok(guild) = guild.parse::<Id>() {
                self.request_sounds(guild);
            }
            self.sound_request_done(&report, cx);
        } else if let Some(guild) = key
            .strip_prefix(SOUNDS_PREFIX)
            .and_then(|guild| guild.parse::<Id>().ok())
        {
            for sound in self.sounds_of(guild) {
                if let Some(user) = sound["user"]
                    .as_object()
                    .map(|_| &sound["user"])
                    .and_then(User::from_value)
                {
                    let (key, url) = avatar_source(&user);
                    self.request_image(key, url);
                }
                if let Some(id) = sound["emoji_id"].as_str() {
                    self.request_image(
                        format!("custom:{id}"),
                        format!("https://cdn.discordapp.com/emojis/{id}.webp?size=48"),
                    );
                } else if let Some(name) = sound["emoji_name"].as_str() {
                    let name = name.to_owned();
                    self.request_emoji_image(&name);
                }
            }
        }
        cx.notify();
    }

    /// The `finally` of `es` once the create or edit answered: success closes the dialog (with "Sound uploaded" for a
    /// new sound), failure keeps it with the error; either way the volume and its maximum go back to 1.
    fn sound_request_done(&mut self, report: &Value, cx: &mut Context<Self>) {
        let Some(dialog) = self.sound_dialog.as_mut() else {
            return;
        };
        if !dialog.submitting {
            return;
        }
        if report["ok"] == true {
            let created = dialog.editing.is_none();
            self.sound_dialog = None;
            if created {
                self.show_success_toast(dc_intl::t("T7dhBL").to_owned(), cx);
            }
            return;
        }
        dialog.error = Some(ApiError::from_report(report));
        Self::finish_sound_request(dialog);
    }

    fn finish_sound_request(dialog: &mut SoundDialog) {
        dialog.stage = Stage::Ready;
        dialog.submitting = false;
        dialog.volume = 1.;
        dialog.shown_volume = 1.;
        dialog.max_volume = 1.;
    }

    fn sounds_of(&self, guild: Id) -> Vec<Value> {
        self.fetched
            .get(&format!("{SOUNDS_PREFIX}{guild}"))
            .and_then(|body| body["items"].as_array().cloned())
            .unwrap_or_default()
    }

    /// "Upload a Sound" for `guild` (module 122998), drawn over whatever is open: Server Settings or the app.
    pub(super) fn open_sound_dialog(
        &mut self,
        guild: Id,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = cx.new(|cx| {
            let mut editor = Editor::new(super::editor_style(), cx);
            editor.set_placeholder(dc_intl::t("NpJGaM").to_owned());
            editor
        });
        let events = cx.subscribe(&name, |this, editor, event: &EditorEvent, cx| {
            match event {
                EditorEvent::Cancel => this.sound_dialog = None,
                EditorEvent::Submit(text) => {
                    let text = text.clone();
                    editor.update(cx, |editor, _| editor.set_text(&text));
                }
                EditorEvent::Edited => {
                    // `maxLength: 32`, counted in UTF-16 units as the input counts them.
                    let text = editor.read(cx).text().to_owned();
                    if text.encode_utf16().count() > rules::NAME_MAX {
                        let mut units = 0;
                        let cut: String = text
                            .chars()
                            .take_while(|c| {
                                units += c.len_utf16();
                                units <= rules::NAME_MAX
                            })
                            .collect();
                        editor.update(cx, |editor, _| editor.set_text(&cut));
                    }
                }
            }
            cx.notify();
        });
        let handle = gpui::Focusable::focus_handle(name.read(cx), cx);
        window.focus(&handle, cx);
        // Opening resets the store (`loadAudioFromFile(null)`).
        self.sound_dialog = Some(SoundDialog {
            guild,
            name,
            file: None,
            audio: None,
            decoded: None,
            channel: Arc::default(),
            loading: false,
            bars: None,
            emoji_name: None,
            emoji_id: None,
            volume: 1.,
            shown_volume: 1.,
            max_volume: 1.,
            dragging: false,
            volume_hover: false,
            trim: None,
            tune_generation: 0,
            load_generation: 0,
            stage: Stage::Ready,
            submitting: false,
            error: None,
            playing: None,
            editing: None,
            _events: events,
        });
        cx.notify();
    }

    /// Edit on a row, or Edit Sound of a sound's menu (module 923819 opens 122998 with `existingSound`): the same
    /// dialog with the sound's values and its plain preview (the file fetched from the CDN as `audio/mp3`), saved
    /// with `PATCH` (module 796774 `xV`).
    pub(super) fn edit_sound(
        &mut self,
        guild: Id,
        sound: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_sound_dialog(guild, window, cx);
        let name = sound["name"].as_str().unwrap_or_default().to_owned();
        let id = sound["sound_id"].as_str().unwrap_or_default().to_owned();
        if let Some(dialog) = self.sound_dialog.as_mut() {
            dialog.name.update(cx, |editor, _| editor.set_text(&name));
            dialog.volume = sound["volume"].as_f64().unwrap_or(1.);
            dialog.shown_volume = dialog.volume;
            dialog.emoji_id = sound["emoji_id"].as_str().map(str::to_owned);
            dialog.emoji_name = sound["emoji_name"].as_str().map(str::to_owned);
            dialog.editing = Some(sound.clone());
        }
        if !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()) {
            let url = format!("{}{id}", super::soundboard::CDN);
            let chosen = Chosen {
                name,
                path: None,
                kind: "audio/mp3",
            };
            self.load_sound_file(chosen, Source::Url(url), cx);
        }
        cx.notify();
    }

    /// `loadAudioFromFile`: the file is set at once and the audio cleared; a type outside `VM` is an error, and a
    /// file that does not decode is another. The waveform is drawn from whatever decodes.
    fn load_sound_file(&mut self, chosen: Chosen, source: Source, cx: &mut Context<Self>) {
        let Some(dialog) = self.sound_dialog.as_mut() else {
            return;
        };
        dialog.stop();
        dialog.load_generation += 1;
        let generation = dialog.load_generation;
        let type_error = rules::type_error(chosen.kind);
        dialog.file = Some(chosen);
        dialog.audio = None;
        dialog.decoded = None;
        dialog.channel = Arc::default();
        dialog.bars = None;
        dialog.trim = None;
        dialog.loading = true;
        if let Some(message) = type_error.clone() {
            dialog.error = Some(ApiError::plain(message));
        }
        cx.notify();
        let decode = cx.background_spawn(async move {
            let bytes = match source {
                Source::Path(path) => std::fs::read(path).map_err(|_| ()),
                Source::Url(url) => crate::sounds::fetch_url(&url).map_err(|_| ()),
            }?;
            let decoded = sound::decode_attachment(bytes).map_err(|_| ())?;
            let decoded = dc_voice::sound_clip::at_rate(&decoded);
            let channel = first_channel(&decoded);
            Ok::<_, ()>((Arc::new(decoded), Arc::new(channel)))
        });
        cx.spawn(async move |this, cx| {
            let result = decode.await;
            let _ = this.update(cx, |this, cx| {
                let Some(dialog) = this.sound_dialog.as_mut() else {
                    return;
                };
                if dialog.load_generation != generation {
                    return;
                }
                match result {
                    Ok((decoded, channel)) => {
                        dialog.decoded = Some(decoded.clone());
                        dialog.channel = channel;
                        if type_error.is_none() {
                            let duration = decoded.duration().as_secs_f64() * 1000.;
                            dialog.audio = Some(decoded);
                            dialog.loading = false;
                            dialog.stage = Stage::Ready;
                            dialog.error = None;
                            if dialog.editing.is_none() {
                                dialog.trim = Some(Trim::new(duration));
                            }
                        }
                        dialog.refresh_bars();
                    }
                    Err(()) => {
                        if type_error.is_none() {
                            dialog.error = Some(ApiError::plain(rules::decode_error()));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// A chosen or dropped file.
    fn set_sound_file(&mut self, path: &std::path::Path, cx: &mut Context<Self>) {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
            .to_owned();
        let chosen = Chosen {
            name,
            path: Some(path.to_owned()),
            kind: rules::file_type(path),
        };
        self.load_sound_file(chosen, Source::Path(path.to_owned()), cx);
    }

    fn browse_sound_file(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await
                && let Some(path) = paths.first()
            {
                let _ = this.update(cx, |this, cx| this.set_sound_file(path, cx));
            }
        })
        .detach();
    }

    /// `onSelectEmoji` of module 759886: a Unicode emoji sets only the name, a custom one only the id.
    pub(super) fn set_sound_emoji(
        &mut self,
        id: Option<String>,
        name: String,
        cx: &mut Context<Self>,
    ) {
        if id.is_none() {
            self.request_emoji_image(&name);
        } else if let Some(id) = id.as_ref() {
            self.request_image(
                format!("custom:{id}"),
                format!("https://cdn.discordapp.com/emojis/{id}.webp?size=48"),
            );
        }
        if let Some(dialog) = self.sound_dialog.as_mut() {
            match id {
                Some(id) => {
                    dialog.emoji_id = Some(id);
                    dialog.emoji_name = None;
                }
                None => {
                    dialog.emoji_id = None;
                    dialog.emoji_name = Some(name);
                }
            }
        }
        cx.notify();
    }

    /// The custom emoji's name in this session's servers.
    fn custom_emoji_name(&self, id: &str) -> Option<String> {
        let id = id.parse::<Id>().ok()?;
        self.stores.guilds.iter().find_map(|guild| {
            guild
                .emojis
                .iter()
                .find(|emoji| emoji.id == id)
                .map(|emoji| emoji.name.clone())
        })
    }

    /// `es`: `PATCH` an existing sound, or cut and encode the selection (`Yo`), read it as a data URI (`YK`) and
    /// `POST` it (`JX`).
    fn upload_sound(&mut self, guild: Id, cx: &mut Context<Self>) {
        let Some(dialog) = self.sound_dialog.as_mut() else {
            return;
        };
        let name = dialog.name.read(cx).text().to_owned();
        let span = dialog.trim.as_ref().map(|trim| (trim.start, trim.end));
        if dialog.submitting
            || !rules::ready(
                &name,
                dialog.editing.is_some(),
                dialog.file.is_some(),
                true,
                span,
            )
        {
            return;
        }
        dialog.stop();
        dialog.submitting = true;
        dialog.error = None;
        let (volume, emoji_id, emoji_name) = (
            dialog.volume,
            dialog.emoji_id.clone(),
            dialog.emoji_name.clone(),
        );
        if let Some(sound) = dialog.editing.as_ref() {
            let id = sound["sound_id"].as_str().unwrap_or_default().to_owned();
            let _ = self.requests.send(Request::Rest {
                key: Some(format!("{CHANGED_PREFIX}{guild}")),
                method: reqwest::Method::PATCH,
                route: format!("/guilds/{guild}/soundboard-sounds/{id}"),
                body: Some(rules::update_body(
                    &name,
                    volume,
                    emoji_id.as_deref(),
                    emoji_name.as_deref(),
                )),
            });
            cx.notify();
            return;
        }
        let Some(file) = dialog.file.clone() else {
            return;
        };
        let audio = dialog.audio.clone();
        if audio.is_some() {
            dialog.stage = Stage::Encoding;
        }
        cx.notify();
        let prepare = cx.background_spawn(async move {
            match (audio, span) {
                (Some(audio), Some((start, end))) => {
                    let clip = dc_voice::sound_clip::cut(&audio, start, end);
                    dc_voice::sound_clip::encode(&clip)
                        .map(|bytes| data_uri("audio/ogg", &bytes))
                        .map_err(|error| (true, error.to_owned()))
                }
                _ => {
                    let bytes = file
                        .path
                        .as_ref()
                        .and_then(|path| std::fs::read(path).ok())
                        .unwrap_or_default();
                    Ok(data_uri(file.kind, &bytes))
                }
            }
        });
        cx.spawn(async move |this, cx| {
            let prepared = prepare.await;
            let _ = this.update(cx, |this, cx| {
                let Some(dialog) = this.sound_dialog.as_mut() else {
                    return;
                };
                match prepared {
                    Ok(sound) => {
                        dialog.stage = Stage::Uploading;
                        let _ = this.requests.send(Request::Rest {
                            key: Some(format!("{CHANGED_PREFIX}{guild}")),
                            method: reqwest::Method::POST,
                            route: format!("/guilds/{guild}/soundboard-sounds"),
                            body: Some(rules::create_body(
                                &name,
                                &sound,
                                volume,
                                emoji_id.as_deref(),
                                emoji_name.as_deref(),
                            )),
                        });
                    }
                    Err((encoding, message)) => {
                        if encoding {
                            dialog.stage = Stage::EncodingFailed;
                        }
                        dialog.error = Some(ApiError::plain(message));
                        Self::finish_sound_request(dialog);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// `k.A(volume)`: the preview's gain, through the engine that multiplies by the output volume itself.
    fn preview_factor(volume: f64) -> f32 {
        let output_gain = dc_voice::prefs().output_gain();
        let official = super::soundboard::playback_volume(
            volume,
            super::settings::soundboard_volume(),
            output_gain,
        );
        super::soundboard::engine_factor(official, output_gain)
    }

    /// The play button: `j` of the trimmer (from the playhead, or the start once at the end) or `eu`'s toggle of an
    /// existing sound (from 0).
    fn toggle_sound_preview(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.sound_dialog.as_mut() else {
            return;
        };
        let Some(audio) = dialog.audio.clone() else {
            return;
        };
        if dialog.playing.is_some() {
            let at = dialog.position();
            dialog.stop();
            if let (Some(trim), Some(at)) = (dialog.trim.as_mut(), at) {
                trim.playhead = at.clamp(trim.start, trim.end).max(trim.playhead);
            }
            cx.notify();
            return;
        }
        let duration = dialog.duration_ms().unwrap_or(0.);
        let (from, until) = match &dialog.trim {
            Some(trim) if trim.playhead >= trim.end => (trim.start, trim.end),
            Some(trim) => (trim.playhead, trim.end),
            None => (0., duration),
        };
        let clip = Arc::new(dc_voice::sound_clip::cut(&audio, from, until));
        let handle = Handle::new();
        sound::play(
            clip,
            Self::preview_factor(dialog.volume),
            Output::Default,
            &handle,
        );
        dialog.playing = Some(Playing {
            handle,
            started: Instant::now(),
            from_ms: from,
            until_ms: until,
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(PLAYBACK_POLL).await;
                let more = this
                    .update(cx, |this, cx| {
                        let Some(dialog) = this.sound_dialog.as_mut() else {
                            return false;
                        };
                        let Some(at) = dialog.position() else {
                            return false;
                        };
                        let until = dialog.playing.as_ref().map_or(0., |p| p.until_ms);
                        if at < until {
                            if let Some(trim) = dialog.trim.as_mut()
                                && at >= trim.playhead
                            {
                                trim.playhead = at;
                            }
                        } else {
                            // `l(O(h))`: paused back at the start.
                            dialog.stop();
                            if let Some(trim) = dialog.trim.as_mut() {
                                trim.playhead = trim.start;
                            }
                        }
                        cx.notify();
                        dialog.playing.is_some()
                    })
                    .unwrap_or(false);
                if !more {
                    break;
                }
            }
        })
        .detach();
    }

    /// The fine-tuning timer (`fineTuningDelay`): restarted by every change while a handle is held.
    fn schedule_fine_tuning(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.sound_dialog.as_mut() else {
            return;
        };
        dialog.tune_generation += 1;
        let generation = dialog.tune_generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(rules::FINE_TUNING_DELAY_MS))
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(dialog) = this.sound_dialog.as_mut()
                    && dialog.tune_generation == generation
                    && let Some(trim) = dialog.trim.as_mut()
                {
                    trim.fine_tune();
                    dialog.refresh_bars();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn timeline_x(&self, x: gpui::Pixels) -> f32 {
        let left = self
            .tip_anchors
            .borrow()
            .get("sound-timeline")
            .map_or(0., |bounds| f32::from(bounds.left()));
        f32::from(x) - left
    }

    /// `_`: a press on a handle's thumb pauses the preview and holds the handle.
    fn trim_press(&mut self, x: gpui::Pixels, cx: &mut Context<Self>) {
        let x = self.timeline_x(x);
        let Some(dialog) = self.sound_dialog.as_mut() else {
            return;
        };
        if dialog.submitting || dialog.audio.is_none() {
            return;
        }
        let Some(grip) = dialog
            .trim
            .as_ref()
            .and_then(|trim| trim.hit(x, TIMELINE_WIDTH))
        else {
            return;
        };
        let at = dialog.position();
        dialog.stop();
        if let Some(trim) = dialog.trim.as_mut() {
            if let Some(at) = at
                && at >= trim.playhead
                && at < trim.end
            {
                trim.playhead = at;
            }
            trim.held = Some(grip);
        }
        self.schedule_fine_tuning(cx);
        cx.notify();
    }

    /// `V`, `z`, `B`: the held handle follows the pointer.
    fn trim_drag(&mut self, x: gpui::Pixels, cx: &mut Context<Self>) {
        let x = self.timeline_x(x);
        let Some(trim) = self
            .sound_dialog
            .as_mut()
            .and_then(|dialog| dialog.trim.as_mut())
        else {
            return;
        };
        let Some(grip) = trim.held else {
            return;
        };
        let before = (trim.start, trim.playhead, trim.end);
        let value = trim.value_at(grip, x, TIMELINE_WIDTH);
        trim.set(grip, value);
        if before != (trim.start, trim.playhead, trim.end) {
            self.schedule_fine_tuning(cx);
            cx.notify();
        }
    }

    /// `U`: the handle let go, the zoom ends.
    fn trim_release(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.sound_dialog.as_mut() else {
            return;
        };
        let Some(trim) = dialog.trim.as_mut() else {
            return;
        };
        if trim.held.is_none() {
            return;
        }
        trim.release();
        dialog.tune_generation += 1;
        dialog.refresh_bars();
        cx.notify();
    }

    fn set_sound_volume(&mut self, x: gpui::Pixels, left: f32, cx: &mut Context<Self>) {
        let fraction = f64::from(((f32::from(x) - left) / SLIDER_WIDTH).clamp(0., 1.));
        if let Some(dialog) = self.sound_dialog.as_mut() {
            // `step: .01` from 0 to `J`.
            let value = (fraction * dialog.max_volume * 100.).round() / 100.;
            dialog.shown_volume = value.min(dialog.max_volume);
        }
        cx.notify();
    }

    /// `onChangeEnd`: `E(Math.round(100 * e) / 100)`, kept under `J`.
    fn commit_sound_volume(&mut self, cx: &mut Context<Self>) {
        if let Some(dialog) = self.sound_dialog.as_mut() {
            dialog.dragging = false;
            dialog.volume = rules::committed_volume(dialog.shown_volume).min(dialog.max_volume);
            dialog.shown_volume = dialog.volume;
        }
        cx.notify();
    }

    fn show_volume_tip(&mut self, window: &Window) {
        let Some(dialog) = self.sound_dialog.as_ref() else {
            return;
        };
        let Some(bounds) = self.tip_anchors.borrow().get("sound-volume").copied() else {
            return;
        };
        let track = gpui::Bounds::new(
            point(bounds.left() + px(5.), bounds.top()),
            gpui::size(px(SLIDER_WIDTH), px(24.)),
        );
        let fraction = (dialog.shown_volume / dialog.max_volume).clamp(0., 1.) as f32;
        let text = rules::volume_label(dialog.shown_volume, dialog.max_volume);
        show_slider_tip(
            self,
            "sound-volume-tip".into(),
            track,
            fraction,
            text,
            window,
        );
    }

    fn hide_volume_tip(&mut self) {
        if self
            .tip
            .as_ref()
            .is_some_and(|tip| tip.key() == "sound-volume-tip")
        {
            self.tip = None;
        }
    }

    /// The play button of the preview (`playButton_fpCtzK`, or `playButton_BhZWkc` of an existing sound).
    fn preview_button(&self, editing: bool, ready: bool, cx: &mut Context<Self>) -> AnyElement {
        let playing = self
            .sound_dialog
            .as_ref()
            .is_some_and(|dialog| dialog.playing.is_some());
        let glyph = if playing { "vm_stop" } else { "sb_play" };
        let label = if playing {
            dc_intl::t("hHBkuG")
        } else {
            dc_intl::t("RscU7I")
        };
        let button = div()
            .id("sound-preview-play")
            .parity("sound-preview-play")
            .size(px(32.))
            .flex_none()
            .rounded_full()
            .flex()
            .items_center()
            .justify_center();
        let button = if editing {
            button
                .bg(color("--background-surface-high"))
                .cursor_pointer()
                .child(icon(glyph, 16., "--text-default"))
        } else {
            button
                .group("sound-preview-play")
                .bg(color("--background-base-lowest"))
                .when(ready, |this| this.cursor_pointer())
                .hover(|style| style.bg(color("--background-mod-normal")))
                .child(
                    div()
                        .text_color(color("--interactive-text-default"))
                        .group_hover("sound-preview-play", |style| {
                            style.text_color(color("--interactive-text-hover"))
                        })
                        .child(
                            gpui::svg()
                                .path(format!("icons/{glyph}.svg"))
                                .size(px(16.))
                                .text_color(color("--interactive-text-default")),
                        ),
                )
        };
        self.with_tip(
            "sound-preview-play",
            Tip::body(Body::Text(label.into()), Side::Top),
            button.on_click(cx.listener(|this, _, _, cx| this.toggle_sound_preview(cx))),
            cx,
        )
        .into_any_element()
    }

    /// The waveform (`K`): bars of `--icon-strong`, `waveformBarWidth` of each block wide and centred in it.
    fn waveform_bars(dialog: &SoundDialog, width: f32, height: f32) -> AnyElement {
        let mut canvas = div().relative().w(px(width)).h(px(height)).flex_none();
        let spinning = dialog.file.is_some() && dialog.bars.is_none();
        if let Some((_, _, bars)) = &dialog.bars
            && !bars.is_empty()
        {
            let step = width / bars.len() as f32;
            let inset = step * (1. - rules::BAR_WIDTH);
            for (index, bar) in bars.iter().enumerate() {
                let tall = bar * height;
                canvas = canvas.child(
                    div()
                        .absolute()
                        .left(px(index as f32 * step + inset))
                        .top(px(height / 2. - tall / 2.))
                        .w(px(step - inset))
                        .h(px(tall))
                        .bg(color("--icon-strong")),
                );
            }
        }
        if spinning {
            // `loading_MgdmgI`: the spinner over the box at .6.
            canvas = canvas.child(
                div()
                    .absolute()
                    .inset_0()
                    .opacity(0.6)
                    .child(super::voice_view::spinner()),
            );
        }
        canvas.into_any_element()
    }

    /// The trimmer (`es` with `et`): the play button over the selection's length, then the timeline with its dimmed
    /// outside, the start and end handles and the playhead.
    fn sound_trimmer(&self, dialog: &SoundDialog, cx: &mut Context<Self>) -> AnyElement {
        let loaded = dialog.audio.is_some();
        let trim = dialog.trim.clone().unwrap_or_else(|| Trim::new(0.));
        let (length, warning) = rules::duration_label(trim.length());
        let span = trim.window();
        let inner = TIMELINE_WIDTH - 2. * HANDLE_WIDTH;
        let at = |percent: f64| HANDLE_WIDTH + inner * (percent as f32) / 100.;
        let (start_x, end_x, playhead_x) = if trim.duration > 0. {
            (
                at(span.left_percent(trim.start)),
                HANDLE_WIDTH + inner - inner * (span.right_percent(trim.end) as f32) / 100.,
                at(span.left_percent(trim.playhead)),
            )
        } else {
            (HANDLE_WIDTH, HANDLE_WIDTH + inner, HANDLE_WIDTH)
        };
        let frame = |x: f32, glyph: &'static str| {
            div()
                .absolute()
                .left(px(x))
                .top(px(0.))
                .w(px(2.))
                .h(px(TRIMMER_HEIGHT))
                .rounded(px(10.))
                .bg(color("--interactive-text-active"))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .flex_none()
                        .w(px(6.))
                        .h(px(20.))
                        .rounded(px(50.))
                        .bg(color("--interactive-text-active"))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon(glyph, 16., "--background-mod-normal")),
                )
        };
        let dim = |left: f32, width: f32| {
            div()
                .absolute()
                .left(px(left))
                .top(px(0.))
                .w(px(width.max(0.)))
                .h(px(TRIMMER_HEIGHT))
                .bg(color("--background-base-lower"))
                .opacity(0.7)
        };
        let timeline = div()
            .id("sound-timeline")
            .parity("sound-timeline")
            .relative()
            .w(px(TIMELINE_WIDTH))
            .h(px(TRIMMER_HEIGHT))
            .flex_none()
            .overflow_hidden()
            .child(self.anchor_probe("sound-timeline"))
            .child(
                div()
                    .absolute()
                    .left(px(HANDLE_WIDTH))
                    .top(px(0.))
                    .child(Self::waveform_bars(dialog, inner, TRIMMER_HEIGHT)),
            )
            .child(dim(0., start_x))
            .child(dim(end_x, TIMELINE_WIDTH - end_x))
            .child(frame(start_x - 2., "bot_chevron_small_right"))
            .child(frame(end_x, "chevron_small_left"))
            .child(
                div()
                    .absolute()
                    .left(px(playhead_x - PLAYHEAD_OFFSET))
                    .top(px(4.))
                    .w(px(PLAYHEAD_OFFSET))
                    .h(px(TRIMMER_HEIGHT - 8.))
                    .rounded(px(50.))
                    .bg(color("--brand-500")),
            )
            .when(loaded, |this| {
                this.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event: &MouseDownEvent, _, cx| {
                        this.trim_press(event.position.x, cx);
                    }),
                )
                .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                    if event.dragging() {
                        this.trim_drag(event.position.x, cx);
                    }
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.trim_release(cx)),
                )
                .on_mouse_up_out(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.trim_release(cx)),
                )
            });
        div()
            .id("sound-trimmer")
            .parity("sound-trimmer")
            .w_full()
            .h(px(TRIMMER_HEIGHT))
            .flex()
            // `.container.disabled{opacity:.5}`, lifted again once the audio loaded (`.initialized`).
            .when(!loaded, |this| this.opacity(0.5))
            .child(
                div()
                    .w(px(PLAY_COLUMN))
                    .h(px(TRIMMER_HEIGHT))
                    .flex_none()
                    .px(px(4.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .child(self.preview_button(false, loaded, cx))
                    .child(
                        div().h(px(0.)).mt(px(4.)).child(
                            div()
                                .text_size(px(12.))
                                .line_height(px(16.))
                                .text_color(if warning {
                                    color("--text-feedback-warning")
                                } else {
                                    color("--text-feedback-positive")
                                })
                                .child(length),
                        ),
                    ),
            )
            .child(timeline)
            .into_any_element()
    }

    /// `ec`: the "Preview" field once there is a file or a sound.
    fn sound_preview(&self, dialog: &SoundDialog, cx: &mut Context<Self>) -> AnyElement {
        let editing = dialog.editing.is_some();
        let content = if editing {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .child(self.preview_button(true, dialog.audio.is_some(), cx))
                .child(Self::waveform_bars(
                    dialog,
                    EDIT_WAVE_WIDTH,
                    EDIT_WAVE_HEIGHT,
                ))
                .into_any_element()
        } else {
            self.sound_trimmer(dialog, cx)
        };
        div()
            .mb(px(24.))
            .child(
                div()
                    .mb(px(8.))
                    .text_size(px(16.))
                    .line_height(px(20.))
                    .font_weight(FontWeight(500.))
                    .text_color(color("--text-strong"))
                    .child(dc_intl::t("CCRKNz")),
            )
            .child(
                div()
                    .id("sound-preview")
                    .parity_with_border("sound-preview", 1.)
                    .h(px(PREVIEW_HEIGHT))
                    .p(px(8.))
                    .rounded(px(4.))
                    .border_1()
                    .border_color(color("--background-base-lowest"))
                    .bg(color("--background-base-lower"))
                    .flex()
                    .items_center()
                    .justify_center()
                    // A disabled trimmer during encoding and upload.
                    .when(dialog.submitting, |this| this.opacity(0.5))
                    .child(content),
            )
            .into_any_element()
    }

    /// "Upload a Sound".
    pub(super) fn sound_dialog_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Some(dialog) = self.sound_dialog.as_ref() else {
            return self.sound_delete_modal(cx);
        };
        let guild = dialog.guild;
        let editing = dialog.editing.is_some();
        let name_text = dialog.name.read(cx).text().to_owned();
        let ready = rules::ready(
            &name_text,
            editing,
            dialog.file.is_some(),
            true,
            dialog.trim.as_ref().map(|trim| (trim.start, trim.end)),
        );
        let error = dialog.error.as_ref();
        let required = |text: &'static str| {
            div()
                .mb(px(8.))
                .flex()
                .gap(px(4.))
                .text_size(px(16.))
                .line_height(px(20.))
                .font_weight(FontWeight(500.))
                .text_color(color("--text-strong"))
                .child(text)
                .child(
                    div()
                        .font_weight(FontWeight(400.))
                        .text_color(color("--text-feedback-critical"))
                        .child("*"),
                )
        };
        let plain = |text: &'static str| {
            div()
                .mb(px(8.))
                .text_size(px(16.))
                .line_height(px(20.))
                .font_weight(FontWeight(500.))
                .text_color(color("--text-strong"))
                .child(text)
        };
        // The emoji (`renderButtonContents`) and `:name:` once one is chosen.
        let picked = dialog
            .emoji_id
            .as_ref()
            .and_then(|id| self.images.get(&format!("custom:{id}")))
            .or_else(|| {
                dialog
                    .emoji_name
                    .as_ref()
                    .and_then(|name| self.images.get(&format!("emoji:{name}")))
            })
            .cloned();
        let emoji_label = match (&dialog.emoji_id, &dialog.emoji_name) {
            (Some(id), _) => self.custom_emoji_name(id),
            (None, Some(name)) => surrogate_name(name).map(str::to_owned),
            (None, None) => None,
        };
        let emoji_button = self.images.get("emoji_button").cloned();
        let shown_file = dialog.file.as_ref().map(|file| file.name.clone());
        let fraction = (dialog.shown_volume / dialog.max_volume).clamp(0., 1.) as f32;
        let active = dialog.dragging || dialog.volume_hover;
        let grow = motion::value(
            motion::key("sound-volume-grow"),
            if active { 1. } else { 0. },
            css(TRANSITION_MS, Ease::Ease),
        );
        let bar_h = BAR_IDLE + (BAR_ACTIVE - BAR_IDLE) * grow;
        let grabber = GRABBER_IDLE + (GRABBER_ACTIVE - GRABBER_IDLE) * grow;
        let body = div()
            .flex()
            .flex_col()
            .children(
                error
                    .filter(|error| !error.has_field_errors())
                    .map(|error| critical_notice(error.message.clone())),
            )
            .when(editing || dialog.file.is_some(), |this| {
                this.child(self.sound_preview(dialog, cx))
            })
            .when(!editing, |this| {
                this.child(required("File"))
                    .child(
                        div()
                            .id("sound-file")
                            .parity_with_border("sound-file", 1.)
                            .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, _, cx| {
                                if let Some(path) = paths.paths().first() {
                                    this.set_sound_file(path, cx);
                                }
                            }))
                            // The hidden file input covers the whole field.
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| this.browse_sound_file(cx)))
                            .h(px(40.))
                            .pl(px(10.))
                            .pr(px(4.))
                            .rounded(px(8.))
                            .border_1()
                            .border_color(color("--input-border-default"))
                            .bg(color("--input-background-default"))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(icon("sound_file_upload", 16., "--interactive-text-default"))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .truncate()
                                    .text_size(px(16.))
                                    .line_height(px(20.))
                                    .text_color(if shown_file.is_some() {
                                        color("--text-default")
                                    } else {
                                        color("--input-placeholder-text-default")
                                    })
                                    .child(
                                        shown_file
                                            .unwrap_or_else(|| dc_intl::t("x+YUL9").to_owned()),
                                    ),
                            )
                            .child(
                                div()
                                    .id("sound-browse")
                                    .h(px(32.))
                                    .px(px(11.))
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(color("--control-secondary-border-default"))
                                    .bg(color("--control-secondary-background-default"))
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .text_size(px(14.))
                                    .line_height(px(18.))
                                    .font_weight(FontWeight(500.))
                                    .text_color(color("--control-secondary-text-default"))
                                    .child(dc_intl::t("zpi3XG")),
                            ),
                    )
                    .children(field_error(error.and_then(|error| error.field("sound"))))
            })
            .child(
                div()
                    .when(!editing, |this| this.mt(px(24.)))
                    .flex()
                    .gap(px(8.))
                    .child(
                        div()
                            .w(px(266.))
                            .flex_none()
                            .child(required("Sound Name"))
                            .child(
                                div()
                                    .h(px(40.))
                                    .px(px(12.))
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(color("--input-border-default"))
                                    .bg(color("--input-background-default"))
                                    .flex()
                                    .items_center()
                                    .child(div().w_full().child(dialog.name.clone())),
                            )
                            .children(field_error(error.and_then(|error| error.field("name")))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .child(plain("Related Emoji"))
                            .child(
                                div()
                                    .id("sound-emoji")
                                    .relative()
                                    .group("sound-emoji")
                                    .child(self.anchor_probe("sound-emoji"))
                                    .h(px(40.))
                                    .pl(px(12.))
                                    .pr(px(8.))
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(color("--input-border-default"))
                                    .bg(color("--input-background-default"))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .children(
                                        picked
                                            .clone()
                                            .or(emoji_button)
                                            .map(|picture| img(picture).size(px(18.))),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w(px(0.))
                                            .truncate()
                                            .text_size(px(16.))
                                            .line_height(px(20.))
                                            .text_color(if emoji_label.is_some() {
                                                color("--text-default")
                                            } else {
                                                color("--input-placeholder-text-default")
                                            })
                                            .child(
                                                emoji_label
                                                    .as_ref()
                                                    .map(|name| format!(":{name}:"))
                                                    .unwrap_or_else(|| {
                                                        dc_intl::t("QTK0TJ").to_owned()
                                                    }),
                                            ),
                                    )
                                    // `m.A`: clears the emoji, shown while the field is hovered.
                                    .when(emoji_label.is_some(), |this| {
                                        this.child(
                                            div()
                                                .id("sound-emoji-clear")
                                                .flex_none()
                                                .opacity(0.)
                                                .group_hover("sound-emoji", |style| {
                                                    style.opacity(1.)
                                                })
                                                .child(icon(
                                                    "x_small",
                                                    16.,
                                                    "--interactive-text-default",
                                                ))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    if let Some(dialog) = this.sound_dialog.as_mut()
                                                    {
                                                        dialog.emoji_id = None;
                                                        dialog.emoji_name = None;
                                                    }
                                                    cx.stop_propagation();
                                                    cx.notify();
                                                })),
                                        )
                                    })
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        let anchor =
                                            this.tip_anchors.borrow().get("sound-emoji").copied();
                                        if let Some(bounds) = anchor {
                                            this.open_picker(
                                                super::picker::Target::SoundEmoji,
                                                gpui::point(bounds.left() + px(12.), bounds.top()),
                                                window,
                                                cx,
                                            );
                                        }
                                    })),
                            )
                            .children(field_error(error.and_then(|error| error.field("emoji")))),
                    ),
            )
            .child(div().mt(px(24.)).child(plain("Sound Volume")))
            .child(
                div()
                    .id("sound-volume")
                    .relative()
                    .h(px(24.))
                    .cursor_pointer()
                    .child(self.anchor_probe("sound-volume"))
                    .on_hover(cx.listener(|this, inside: &bool, window, cx| {
                        if let Some(dialog) = this.sound_dialog.as_mut() {
                            dialog.volume_hover = *inside;
                        }
                        let dragging = this
                            .sound_dialog
                            .as_ref()
                            .is_some_and(|dialog| dialog.dragging);
                        if *inside {
                            this.show_volume_tip(window);
                        } else if !dragging {
                            this.hide_volume_tip();
                        }
                        cx.notify();
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, window, cx| {
                            let left = this
                                .tip_anchors
                                .borrow()
                                .get("sound-volume")
                                .map_or(0., |bounds| f32::from(bounds.left()) + 5.);
                            if let Some(dialog) = this.sound_dialog.as_mut() {
                                dialog.dragging = true;
                            }
                            this.set_sound_volume(event.position.x, left, cx);
                            this.show_volume_tip(window);
                        }),
                    )
                    .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                        let dragging = this
                            .sound_dialog
                            .as_ref()
                            .is_some_and(|dialog| dialog.dragging);
                        if dragging && event.dragging() {
                            let left = this
                                .tip_anchors
                                .borrow()
                                .get("sound-volume")
                                .map_or(0., |bounds| f32::from(bounds.left()) + 5.);
                            this.set_sound_volume(event.position.x, left, cx);
                            this.show_volume_tip(window);
                        }
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| this.commit_sound_volume(cx)),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            let dragging = this
                                .sound_dialog
                                .as_ref()
                                .is_some_and(|dialog| dialog.dragging);
                            if dragging {
                                this.commit_sound_volume(cx);
                                this.hide_volume_tip();
                            }
                        }),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(0.))
                            .top(px(12. - bar_h / 2.))
                            .w(px(430.))
                            .h(px(bar_h))
                            .rounded(px(4.))
                            .bg(color("--background-mod-strong"))
                            .child(
                                div()
                                    .h_full()
                                    .w(px(10. + SLIDER_WIDTH * fraction))
                                    .rounded(px(4.))
                                    .bg(color("--background-brand")),
                            ),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(5. + SLIDER_WIDTH * fraction - grabber / 2.))
                            .top(px(12. - grabber / 2.))
                            .size(px(grabber))
                            .rounded_full()
                            .bg(gpui::rgb(0xffffff))
                            .border_1()
                            .border_color(color("--border-normal"))
                            .shadow(vec![BoxShadow {
                                color: hsla(0., 0., 0., 0.14),
                                offset: point(px(0.), px(1.)),
                                blur_radius: px(4.),
                                spread_radius: px(0.),
                                inset: false,
                            }]),
                    ),
            )
            .children(dialog.stage.helper().map(|helper| {
                div()
                    .mt(px(8.))
                    .text_size(px(14.))
                    .line_height(px(18.))
                    .text_color(color("--text-muted"))
                    .child(helper)
            }))
            .children(field_error(error.and_then(|error| error.field("volume"))))
            .into_any_element();
        let close = |this: &mut Root| this.sound_dialog = None;
        let submitting = dialog.submitting;
        Some(super::modal::render(
            super::modal::Spec {
                id: "sound-upload-modal",
                title: if editing {
                    dc_intl::t("HmsZGS").into()
                } else {
                    dc_intl::t("ioD/9I").into()
                },
                subtitle: None,
                body: Some(body),
                buttons: vec![
                    super::modal::button(
                        "sound-cancel",
                        dc_intl::t("Khpixd"),
                        super::modal::Tone::Secondary,
                        move |this, _, _| {
                            if !submitting {
                                close(this);
                            }
                        },
                    ),
                    super::modal::button(
                        "sound-upload",
                        if editing {
                            dc_intl::t("bZY171")
                        } else {
                            dc_intl::t("RGJbYB")
                        },
                        if submitting {
                            super::modal::Tone::PrimaryLoading
                        } else if ready {
                            super::modal::Tone::Primary
                        } else {
                            super::modal::Tone::PrimaryDisabled
                        },
                        move |this, _, cx| this.upload_sound(guild, cx),
                    ),
                ],
                close: Box::new(move |this, _, _| close(this)),
            },
            cx,
        ))
    }

    /// The confirm of a row's remove (module 314116 with `PR/VbI`, `u6+CmN` and Delete), then `ty`.
    fn sound_delete_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (guild, sound, name) = self.soundboard.settings_delete.clone()?;
        let close = |this: &mut Root| this.soundboard.settings_delete = None;
        let runs = dc_intl::format_runs("u6+CmN", &[("soundName", name.as_str().into())]);
        let subtitle = div()
            .flex()
            .flex_wrap()
            .children(runs.into_iter().map(|(text, tag)| {
                div()
                    .when(tag.is_some(), |this| this.font_weight(FontWeight(600.)))
                    .child(text.replace(' ', "\u{a0}"))
            }))
            .into_any_element();
        Some(super::modal::render(
            super::modal::Spec {
                id: "sound-delete-modal",
                title: dc_intl::format("PR/VbI", &[("soundName", name.as_str().into())]).into(),
                subtitle: Some(subtitle),
                body: None,
                buttons: vec![
                    super::modal::button(
                        "sound-delete-cancel",
                        dc_intl::t("Khpixd"),
                        super::modal::Tone::Secondary,
                        move |this, _, _| close(this),
                    ),
                    super::modal::button(
                        "sound-delete-confirm",
                        dc_intl::t("oyYWHE"),
                        super::modal::Tone::Critical,
                        move |this, _, _| {
                            let _ = this.requests.send(Request::Rest {
                                key: Some(format!("{CHANGED_PREFIX}{guild}")),
                                method: reqwest::Method::DELETE,
                                route: format!("/guilds/{guild}/soundboard-sounds/{sound}"),
                                body: None,
                            });
                            close(this);
                        },
                    ),
                ],
                close: Box::new(move |this, _, _| close(this)),
            },
            cx,
        ))
    }

    /// `m` of `fo`: the row's sound plays here, the one before it stops, at `k.A(volume)`.
    fn play_settings_sound(&mut self, id: String, volume: f64) {
        if let Some(previous) = self.soundboard.settings_preview.take() {
            previous.stop();
        }
        if id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_digit()) {
            return;
        }
        let handle = Handle::new();
        self.soundboard.settings_preview = Some(handle.clone());
        let factor = Self::preview_factor(volume);
        let cache = self.soundboard.decoded.clone();
        let _ = std::thread::Builder::new()
            .name("cloudcord-sound-preview".into())
            .spawn(move || {
                let cached = cache.lock().ok().and_then(|known| known.get(&id).cloned());
                let decoded = match cached {
                    Some(decoded) => decoded,
                    None => {
                        let Ok(bytes) =
                            crate::sounds::fetch_url(&format!("{}{id}", super::soundboard::CDN))
                        else {
                            return;
                        };
                        let Ok(decoded) = sound::decode_any(bytes) else {
                            return;
                        };
                        let decoded = Arc::new(decoded);
                        if let Ok(mut known) = cache.lock() {
                            known.insert(id.clone(), decoded.clone());
                        }
                        decoded
                    }
                };
                if !handle.is_stopped() {
                    sound::play(decoded, factor, Output::Default, &handle);
                }
            });
    }

    /// One sound (`fd`, `row_doBhuY`): 60, 328 and 200 wide, 8 apart, the emoji or the image icon, the name (a press
    /// plays it) with its speaker, the uploader (a press opens the profile), and Edit over Remove for those who may
    /// manage the sound.
    fn sound_row(
        &self,
        guild: Id,
        sound: &Value,
        manage: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = sound["sound_id"].as_str().unwrap_or_default().to_owned();
        let picture = sound["emoji_id"]
            .as_str()
            .and_then(|emoji| self.images.get(&format!("custom:{emoji}")))
            .or_else(|| {
                sound["emoji_name"]
                    .as_str()
                    .and_then(|name| self.images.get(&format!("emoji:{name}")))
            })
            .cloned();
        let has_emoji = !sound["emoji_id"].is_null() || !sound["emoji_name"].is_null();
        let user = User::from_value(&sound["user"]);
        let avatar = user
            .as_ref()
            .and_then(|user| self.images.get(&avatar_source(user).0).cloned());
        let edited = sound.clone();
        let menu_sound = sound.clone();
        let played = (id.clone(), sound["volume"].as_f64().unwrap_or(1.));
        let doomed = (
            id.clone(),
            sound["name"].as_str().unwrap_or_default().to_owned(),
        );
        let uploader = user.as_ref().map(|user| user.id);
        let group = SharedString::from(format!("server-sound-{id}"));
        let tool = |key: String, glyph: &'static str, tint: &'static str| {
            div()
                .id(SharedString::from(key))
                .size(px(24.))
                .rounded_full()
                .bg(solid("--background-base-low"))
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .child(icon(glyph, 16., tint))
        };
        div()
            .group(group.clone())
            .w(px(636.))
            .min_h(px(60.))
            .py(px(4.))
            .border_b_1()
            .border_color(color("--border-subtle"))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(div().w(px(60.)).flex_none().child(match picture {
                Some(picture) => img(picture).size(px(24.)).into_any_element(),
                None if has_emoji => div().size(px(24.)).into_any_element(),
                None => icon("sound_no_emoji", 24., "--icon-muted").into_any_element(),
            }))
            .child(
                div()
                    .id(SharedString::from(format!("server-sound-name-{id}")))
                    .w(px(328.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.play_settings_sound(played.0.clone(), played.1);
                        cx.notify();
                    }))
                    // `onContextMenu` of the name (`v` of module 496502 with this server as the call's).
                    .on_mouse_up(
                        MouseButton::Right,
                        cx.listener(move |this, event: &gpui::MouseUpEvent, _, cx| {
                            if let Some(sound) = super::soundboard::Sound::from_value(
                                &menu_sound,
                                &guild.to_string(),
                            ) {
                                this.open_sound_menu(&sound, Some(guild), event.position, cx);
                            }
                            cx.stop_propagation();
                        }),
                    )
                    .child(
                        div()
                            .text_size(px(14.))
                            .line_height(px(18.))
                            .text_color(color("--text-default"))
                            .child(sound["name"].as_str().unwrap_or_default().to_owned()),
                    )
                    .child(
                        div()
                            .ml(px(8.))
                            .opacity(0.)
                            .group_hover(group.clone(), |style| style.opacity(1.))
                            .child(icon("sound_speaker", 16., "--interactive-text-default")),
                    ),
            )
            .child(
                div()
                    .id(SharedString::from(format!("server-sound-uploader-{id}")))
                    .w(px(200.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .when(uploader.is_some(), |this| this.cursor_pointer())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(user) = uploader {
                            this.open_full_profile_modal(user, cx);
                        }
                    }))
                    .child(
                        div().size(px(24.)).flex_none().rounded_full().children(
                            avatar.map(|avatar| img(avatar).size(px(24.)).rounded_full()),
                        ),
                    )
                    .child(
                        div()
                            .min_w(px(0.))
                            .truncate()
                            .text_size(px(14.))
                            .line_height(px(18.))
                            .text_color(color("--text-default"))
                            .child(
                                user.map(|user| user.display_name().to_owned())
                                    .unwrap_or_default(),
                            ),
                    ),
            )
            .when(manage, |this| {
                this.child(
                    div()
                        .w(px(24.))
                        .h(px(52.))
                        .flex_none()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .opacity(0.)
                        .group_hover(group, |style| style.opacity(1.))
                        .child(
                            tool(
                                format!("server-sound-edit-{id}"),
                                "sound_edit",
                                "--interactive-text-default",
                            )
                            .on_click(cx.listener(
                                move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.edit_sound(guild, &edited, window, cx);
                                },
                            )),
                        )
                        .child(
                            tool(
                                format!("server-sound-remove-{id}"),
                                "sound_remove",
                                "--icon-feedback-critical",
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.soundboard.settings_delete =
                                        Some((guild, doomed.0.clone(), doomed.1.clone()));
                                    cx.notify();
                                },
                            )),
                        ),
                )
            })
            .into_any_element()
    }

    /// `j8`: the boost banner once the server is two sounds short of its level's slots (module 989433 `oo`).
    fn sound_upsell(
        &self,
        guild: Id,
        tier: u64,
        sounds: usize,
        out_of_slots: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (level, more) = rules::upsell(tier, sounds)?;
        let text = dc_intl::format(
            "OKqEAU",
            &[
                ("level", dc_intl::Arg::Num(level as f64)),
                ("numAdditional", dc_intl::Arg::Num(more as f64)),
            ],
        );
        let label = if out_of_slots {
            dc_intl::t("cYzxGn")
        } else {
            dc_intl::t("oqweNx")
        };
        let button = super::modal::content_button(
            super::modal::button(
                "server-sound-boost",
                label,
                super::modal::Tone::Expressive,
                move |this, _, cx| this.open_boost_purchase(guild, cx),
            )
            .with_icon("boost_gem", 16., "--white"),
            cx,
        );
        Some(
            div()
                .id("server-sound-upsell")
                .parity("server-sound-upsell")
                .mb(px(23.))
                .max_w(px(660.))
                .h(px(72.))
                .p(px(16.))
                .rounded(px(8.))
                .bg(gpui::linear_gradient(
                    90.,
                    gpui::linear_color_stop(color("--guild-boosting-blue-for-gradients"), 0.),
                    gpui::linear_color_stop(color("--guild-boosting-purple-for-gradients"), 1.),
                ))
                .flex()
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .pl(px(16.))
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .pb(px(4.))
                                .text_size(px(16.))
                                .line_height(px(20.))
                                .font_weight(FontWeight(600.))
                                .text_color(color("--text-strong"))
                                .child(dc_intl::t("zT9SxY")),
                        )
                        .child(
                            div()
                                .text_size(px(14.))
                                .line_height(px(18.))
                                .text_color(color("--text-default"))
                                .child(text),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .h(px(40.))
                        .min_w(px(120.))
                        .flex()
                        .child(button),
                )
                .into_any_element(),
        )
    }

    /// The page: heading, intro, then No Sounds with its button, or the button, the free slots and the list.
    pub(super) fn server_sounds_page(&self, guild: Id, cx: &mut Context<Self>) -> AnyElement {
        let sounds = self.sounds_of(guild);
        let known = self.stores.guild(guild);
        let me = self.stores.current_user.as_ref().map(|user| user.id);
        let (tier, total) = known.map_or((0, 8), |known| {
            (
                known.premium_tier,
                super::soundboard::slots(&known.features, known.additional_sound_slots),
            )
        });
        let can = |permission: u64| {
            matches!((known, self.stores.me()), (Some(known), Some(viewer))
                if permissions::can_in_guild(known, viewer, permission))
        };
        let can_create = can(permissions::CREATE_GUILD_EXPRESSIONS);
        let can_manage_all = can(permissions::MANAGE_GUILD_EXPRESSIONS);
        let free = rules::available(total, sounds.len(), tier);
        // The button is off without a free slot or the right to upload.
        let enabled = free > 0 && can_create;
        let upload = |cx: &mut Context<Self>| {
            super::modal::content_button(
                super::modal::button(
                    "server-sound-upload",
                    dc_intl::t("/uNYPJ"),
                    if enabled {
                        super::modal::Tone::Primary
                    } else {
                        super::modal::Tone::PrimaryDisabled
                    },
                    move |this, window, cx| {
                        if enabled {
                            this.open_sound_dialog(guild, window, cx);
                        }
                    },
                ),
                cx,
            )
        };
        let mut page = div()
            .flex()
            .flex_col()
            .child(
                div()
                    .mb(px(8.))
                    .text_size(px(20.))
                    .line_height(px(24.))
                    .font_weight(FontWeight(600.))
                    .text_color(color("--text-strong"))
                    .child(dc_intl::t("OWQNYr")),
            )
            .child(
                div()
                    .mt(px(8.))
                    .text_size(px(14.))
                    .line_height(px(18.))
                    .text_color(color("--text-default"))
                    .child(dc_intl::t("BohnsE")),
            );
        if sounds.is_empty() {
            page = page.child(
                div()
                    .mt(px(64.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(
                        div()
                            .text_size(px(20.))
                            .line_height(px(24.))
                            .font_weight(FontWeight(600.))
                            .text_color(color("--text-muted"))
                            .child(dc_intl::t("I6P1p7")),
                    )
                    .child(
                        div()
                            .mt(px(8.))
                            .mb(px(40.))
                            .text_size(px(16.))
                            .line_height(px(20.))
                            .text_color(color("--text-muted"))
                            .child(dc_intl::t("ZhoSBI")),
                    )
                    .child(upload(cx)),
            );
        } else {
            let head = |text: &'static str| {
                div()
                    .text_size(px(14.))
                    .line_height(px(18.))
                    .font_weight(FontWeight(600.))
                    .text_color(color("--text-default"))
                    .child(text)
            };
            let rows: Vec<AnyElement> = sounds
                .iter()
                .map(|sound| {
                    let manage = rules::can_manage(sound, me, can_create, can_manage_all);
                    self.sound_row(guild, sound, manage, cx)
                })
                .collect();
            let slots_line = rules::slots_line(free, total, tier);
            let header = div()
                .id("server-sound-slots")
                .parity("server-sound-slots")
                .mb(px(32.))
                .flex()
                .items_center()
                .text_size(px(16.))
                .line_height(px(20.))
                .font_weight(FontWeight(600.))
                .text_color(color("--text-strong"))
                .when(tier > 0, |this| {
                    let tip = dc_intl::format(
                        "tuuJJT",
                        &[("currentBoostLevel", dc_intl::Arg::Num(tier as f64))],
                    );
                    this.child(
                        self.with_tip(
                            "server-sound-boost-level",
                            Tip::body(Body::Text(tip.into()), Side::Top),
                            div()
                                .id("server-sound-gem")
                                .h(px(24.))
                                .mr(px(2.))
                                .cursor_pointer()
                                .child(img(gem()).size(px(24.)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_boost_purchase(guild, cx);
                                })),
                            cx,
                        ),
                    )
                })
                .child(slots_line);
            page = page
                .child(div().mt(px(16.)).flex().child(upload(cx)))
                .child(
                    div()
                        .mt(px(32.))
                        .mb(px(32.))
                        .h(px(1.))
                        .bg(color("--border-subtle")),
                )
                .child(header)
                .children(self.sound_upsell(guild, tier, sounds.len(), free == 0, cx))
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(div().w(px(60.)).flex_none().child(head("Emoji")))
                        .child(div().w(px(328.)).flex_none().child(head("Name")))
                        .child(div().w(px(200.)).flex_none().child(head("Uploaded By"))),
                )
                .children(rows);
        }
        page.into_any_element()
    }
}

/// Where a file's bytes come from: a chosen path, or the CDN for an existing sound.
enum Source {
    Path(PathBuf),
    Url(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_uris_follow_read_as_data_url() {
        assert_eq!(data_uri("audio/ogg", &[0, 1]), "data:audio/ogg;base64,AAE=");
        assert_eq!(data_uri("", &[]), "data:application/octet-stream;base64,");
    }

    #[test]
    fn the_preview_geometry_follows_the_css() {
        assert_eq!(TIMELINE_WIDTH, 372.);
        assert_eq!(TRIMMER_WAVE_WIDTH, 340.);
        assert_eq!(EDIT_WAVE_WIDTH, 372.);
        assert_eq!(EDIT_WAVE_HEIGHT, 76.);
    }

    #[test]
    fn stages_name_the_helper_text() {
        assert_eq!(Stage::Encoding.helper(), Some("Processing Sound..."));
        assert_eq!(Stage::EncodingFailed.helper(), Some("Processing Failed"));
        assert_eq!(Stage::Uploading.helper(), Some("Uploading Sound..."));
        assert_eq!(Stage::Ready.helper(), None);
    }

    #[test]
    fn the_first_channel_is_every_nth_sample() {
        let decoded = Decoded {
            rate: 48_000,
            channels: 2,
            samples: vec![1., 2., 3., 4.],
        };
        assert_eq!(first_channel(&decoded), [1., 3.]);
        assert_eq!(surrogate_name("😀"), Some("grinning"));
    }
}
