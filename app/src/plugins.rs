//! Built-in plugins: Rust ports of Vencord and Equicord plugins. Not part of the pinned
//! client. Each one is a switchable feature with its own settings, listed under the settings sidebar's CloudCord
//! group (`ui/settings/mods.rs`). Every plugin is off until it is turned on, except the ones whose definition says
//! otherwise, and the master switch on the CloudCord page turns them all off at once.
//!
//! The behaviour follows the original plugins, read in `Vendicated/Vencord` (`src/plugins`) and `Equicord/Equicord`
//! (`src/equicordplugins`), both GPL-3.0-or-later like cloudcord. Each definition names the file it was read from.
//! The code is a native rewrite: there are no webpack patches, so a Discord update cannot break a port the way it
//! breaks a JS patch, and the plugins ship and update with the app.
//!
//! The state is one JSON object in `storage.json` under `plugins`. Code that a plugin changes asks [`on`] at the
//! place it acts, so a switch takes effect on the next frame without a restart.

mod backup;
pub(crate) mod better_audio_player;
pub(crate) mod better_backreading;
pub(crate) mod better_forwards;
pub(crate) mod clear_urls;
pub(crate) mod clip_upload;
pub(crate) mod cursor_buddy;
pub(crate) mod custom_rpc;
pub(crate) mod dearrow;
pub(crate) mod decor;
pub(crate) mod equibop_stream_fixes;
pub(crate) mod experiments;
mod experiments_table;
pub(crate) mod fake_nitro;
pub(crate) mod gif_maker;
pub(crate) mod gif_provider;
pub(crate) mod image_filename;
pub(crate) mod instant_screenshare;
pub(crate) mod keep_current_channel;
pub(crate) mod keyword_notify;
pub(crate) mod limitless_screenshare;
pub(crate) mod message_logger_enhanced;
pub(crate) mod more_user_tags;
pub(crate) mod outgoing_text;
pub(crate) mod questify;
pub(crate) mod quoter;
mod registry;
pub(crate) mod screen_recorder;
pub(crate) mod sed_enhanced;
pub(crate) mod split_large_messages;
mod state;
pub(crate) mod streaks;
mod tags;
pub(crate) mod text_replace;
pub(crate) mod translate_plus;
pub(crate) mod voice_message_transcriber;
pub(crate) mod zip;
pub(crate) mod zip_preview;

pub(crate) mod add_attachments;
pub(crate) mod animalese;
pub(crate) mod at_someone;
pub(crate) mod auto_zipper;
pub(crate) mod banners_everywhere;
pub(crate) mod better_ban_reasons;
pub(crate) mod better_image_editor;
pub(crate) mod better_sessions;
pub(crate) mod channel_badges;
pub(crate) mod channel_tabs;
pub(crate) mod clean_channel_name;
pub(crate) mod client_theme;
pub(crate) mod collapsible_ui;
pub(crate) mod command_palette;
pub(crate) mod content_warning;
pub(crate) mod custom_folder_icons;
pub(crate) mod custom_sounds;
pub(crate) mod custom_status_timeouts;
pub(crate) mod custom_timestamps;
pub(crate) mod custom_user_colors;
pub(crate) mod decode_base64;
pub(crate) mod discord_dev_banner;
pub(crate) mod drag_favorite_emotes;
pub(crate) mod dragify;
pub(crate) mod equi_tweaks;
pub(crate) mod export_messages;
pub(crate) mod fake_profile_themes;
pub(crate) mod fast_delete_channels;
pub(crate) mod favorite_anything;
pub(crate) mod file_upload;
pub(crate) mod fix_file_extensions;
pub(crate) mod fix_spotify_embeds;
pub(crate) mod follow_voice_user;
pub(crate) mod font_loader;
pub(crate) mod friend_tags;
pub(crate) mod friendship_ranks;
pub(crate) mod ghosted;
pub(crate) mod gif_collections;
pub(crate) mod github_repos;
pub(crate) mod google_that;
pub(crate) mod hide_messages;
pub(crate) mod hide_servers;
pub(crate) mod hop_on;
pub(crate) mod husk;
pub(crate) mod i_remember_you;
pub(crate) mod idle_auto_restart;
pub(crate) mod ingtoninator;
pub(crate) mod invisible_chat;
pub(crate) mod irc_colors;
pub(crate) mod keyboard_navigation;
pub(crate) mod keyboard_sounds;
pub(crate) mod loading_quotes;
pub(crate) mod login_with_qr;
pub(crate) mod markdown_tables;
pub(crate) mod message_burst;
pub(crate) mod message_colors;
pub(crate) mod message_latency;
pub(crate) mod message_links;
pub(crate) mod more_stickers;
pub(crate) mod moyai;
pub(crate) mod music_controls;
pub(crate) mod music_rich_presence;
pub(crate) mod new_plugins_manager;
pub(crate) mod party_mode;
pub(crate) mod petpet;
pub(crate) mod picture_in_picture;
pub(crate) mod polish_wording;
pub(crate) mod profile_sets;
pub(crate) mod quick_theme_switcher;
pub(crate) mod random_voice;
pub(crate) mod reaction_timestamps;
pub(crate) mod recent_dm_switcher;
pub(crate) mod remix_revived;
pub(crate) mod replace_google_search;
pub(crate) mod review_db;
pub(crate) mod rich_magnet_links;
pub(crate) mod rich_presence;
pub(crate) mod rpc_editor;
pub(crate) mod save_favorite_gifs;
pub(crate) mod scheduled_messages;
pub(crate) mod sekai_stickers;
pub(crate) mod sekai_stickers_data;
pub(crate) mod shiki_codeblocks;
pub(crate) mod show_me_your_name;
pub(crate) mod show_message_embeds;
pub(crate) mod show_roles_in_chat;
pub(crate) mod show_timeout_duration;
pub(crate) mod sidebar_chat;
pub(crate) mod signature;
pub(crate) mod silence_users;
pub(crate) mod snowfall;
pub(crate) mod song_link;
pub(crate) mod song_spotlight;
pub(crate) mod sort_friends;
pub(crate) mod startup_timings;
pub(crate) mod status_presets;
pub(crate) mod sticker_blocker;
pub(crate) mod talk_in_reverse;
pub(crate) mod timezones;
pub(crate) mod toast_notifications;
pub(crate) mod toggle_video_bind;
pub(crate) mod tone_indicators;
pub(crate) mod translate_ext;
pub(crate) mod unit_converter;
pub(crate) mod unread_count_badge;
pub(crate) mod url_highlighter;
pub(crate) mod vc_narrator;
pub(crate) mod view_raw;
pub(crate) mod voice_channel_log;
pub(crate) mod voice_join_messages;
pub(crate) mod voice_rejoin;
pub(crate) mod whitelisted_emojis;
pub(crate) mod wiggly_text;
pub(crate) mod xs_overlay;

pub(crate) use backup::{Report, export, import};
pub(crate) use registry::{
    DEFS, Def, IDLE_SETTINGS, Kind, ListField, ListFieldKind, Origin, SHOWN_WHEN, Setting, def,
    default_list_row,
};
pub(crate) use state::State;
pub(crate) use tags::{PluginTag, tags_for};

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, OnceLock, RwLock};

/// The `storage.json` key that holds [`State`].
const STORAGE_KEY: &str = "plugins";

struct CachedPlugins {
    rev: u64,
    state: Arc<State>,
    enabled: HashMap<&'static str, bool>,
}

impl CachedPlugins {
    fn from_state(rev: u64, state: State) -> Arc<Self> {
        let mut enabled = HashMap::with_capacity(DEFS.len());
        for def in DEFS {
            // Read without `note` here: `EFFECTS` must only count actual call sites via `on`/`is_on`.
            enabled.insert(def.id, state.master && state.enabled(def.id));
        }
        Arc::new(Self {
            rev,
            state: Arc::new(state),
            enabled,
        })
    }
}

fn cell() -> &'static RwLock<Arc<CachedPlugins>> {
    static CELL: OnceLock<RwLock<Arc<CachedPlugins>>> = OnceLock::new();
    CELL.get_or_init(|| {
        // Unit tests never read the user's storage: they start from the defaults.
        let saved = if cfg!(test) {
            None
        } else {
            crate::storage::get(STORAGE_KEY)
        };
        #[allow(unused_mut)]
        let mut state = saved.map_or_else(State::default, |value| State::from_value(&value));
        // Capture only: `CLOUDCORD_PLUGINS_ALL_ON=1` starts with the master switch and every plugin on (their
        // settings as they are), for `cargo xtask perf` with the plugins on.
        #[cfg(feature = "capture")]
        if std::env::var("CLOUDCORD_PLUGINS_ALL_ON").is_ok_and(|value| value == "1") {
            state.master = true;
            // `CLOUDCORD_PLUGINS_EXCEPT`: comma-separated plugins left off (a perf script that clicks the rail by
            // its position cannot run with ServerListIndicators' extra rail item).
            let except = std::env::var("CLOUDCORD_PLUGINS_EXCEPT").unwrap_or_default();
            for def in DEFS {
                let skipped = except.split(',').any(|id| id.trim() == def.id);
                state.set_enabled(def.id, !skipped);
            }
        }
        // Capture only: `CLOUDCORD_PLUGINS_ALL_OFF=1` starts with the master switch off, for `cargo xtask perf` with
        // every plugin off.
        #[cfg(feature = "capture")]
        if std::env::var("CLOUDCORD_PLUGINS_ALL_OFF").is_ok_and(|value| value == "1") {
            state.master = false;
        }
        sync_globals(&state);
        RwLock::new(CachedPlugins::from_state(0, state))
    })
}

thread_local! {
    static LOCAL_CACHE: RefCell<Option<Arc<CachedPlugins>>> = const { RefCell::new(None) };
}

fn current_cached() -> Arc<CachedPlugins> {
    let rev = REVISION.load(std::sync::atomic::Ordering::Acquire);
    if let Some(cached) = LOCAL_CACHE.with(|cache| {
        cache
            .borrow()
            .as_ref()
            .filter(|cached| cached.rev == rev)
            .cloned()
    }) {
        return cached;
    }
    let cached = cell()
        .read()
        .map(|guard| Arc::clone(&guard))
        .unwrap_or_else(|_| CachedPlugins::from_state(rev, State::default()));
    LOCAL_CACHE.with(|cache| *cache.borrow_mut() = Some(Arc::clone(&cached)));
    cached
}

/// Plugins that change a setting of a library crate rather than a place in the app set it here, at start and after
/// every change: DontRoundMyTimestamps (Vencord `src/plugins/dontRoundMyTimestamps`) is
/// `moment.relativeTimeRounding(Math.floor)` while on, `Math.round` while off.
fn sync_globals(state: &State) {
    dc_intl::set_round_down(!bypassed() && state.is_on("DontRoundMyTimestamps"));
}

/// The reference mode of the plugins-off check (`cargo xtask plugins-off`): with `CLOUDCORD_PLUGINS_BYPASS=1` a
/// capture build takes the pinned client's path at every hook site without reading the plugin state at all, so its
/// frames show what the app draws with the plugin code skipped. Always false outside capture builds.
pub(crate) fn bypassed() -> bool {
    #[cfg(feature = "capture")]
    {
        static BYPASS: OnceLock<bool> = OnceLock::new();
        *BYPASS.get_or_init(|| {
            std::env::var("CLOUDCORD_PLUGINS_BYPASS").is_ok_and(|value| value == "1")
        })
    }
    #[cfg(not(feature = "capture"))]
    false
}

thread_local! {
    /// What the plugins did on this thread: one count per plugin whose gate let it act (`State::is_on` answered yes)
    /// and per write to the plugins' storage. All of it is zero while the plugins are off; the tests and the
    /// `plugin effects` harness verb read it.
    static EFFECTS: RefCell<BTreeMap<String, u64>> = const { RefCell::new(BTreeMap::new()) };
    /// How many plugin gates answered yes on this thread (`acted`).
    static ACTED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How many times a plugin's gate has let it act on this thread. The same number before and after a stretch of code
/// means no plugin did anything in it.
pub(crate) fn acted() -> u64 {
    ACTED.get()
}

/// Counts one effect (see [`EFFECTS`]).
/// Counted in tests and capture builds only; the shipped app has nothing to prove it to.
pub(crate) fn note(what: &str) {
    ACTED.set(ACTED.get().wrapping_add(1));
    if cfg!(any(test, feature = "capture")) {
        EFFECTS.with(|effects| {
            let mut effects = effects.borrow_mut();
            match effects.get_mut(what) {
                Some(count) => *count += 1,
                None => {
                    effects.insert(what.to_owned(), 1);
                }
            }
        });
    }
}

/// The effects counted on this thread since the last [`reset_effects`].
#[cfg_attr(not(any(test, feature = "capture")), allow(dead_code))]
pub(crate) fn effects() -> BTreeMap<String, u64> {
    EFFECTS.with(|effects| effects.borrow().clone())
}

#[cfg_attr(not(any(test, feature = "capture")), allow(dead_code))]
pub(crate) fn reset_effects() {
    EFFECTS.with(|effects| effects.borrow_mut().clear());
}

/// A copy of the current state, for the settings pages.
pub(crate) fn snapshot() -> State {
    (*current_cached().state).clone()
}

/// Reads the state without copying it (the settings pages copy it with [`snapshot`]).
pub(crate) fn with<R>(read: impl FnOnce(&State) -> R) -> R {
    read(&current_cached().state)
}

/// Bumped on every [`update`]: a hook that builds something from the settings each frame builds it again only when
/// this moved.
static REVISION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The settings' revision (see [`REVISION`]).
pub(crate) fn revision() -> u64 {
    REVISION.load(std::sync::atomic::Ordering::Acquire)
}

/// The plugin is turned on and the master switch is on.
pub(crate) fn on(id: &str) -> bool {
    if bypassed() {
        return false;
    }
    let cached = current_cached();
    let is_on = cached
        .enabled
        .get(id)
        .copied()
        .unwrap_or_else(|| cached.state.master && cached.state.enabled(id));
    if is_on {
        note(id);
    }
    is_on
}

/// Changes the state and writes it through to `storage.json` (a harness run keeps it in memory, see `storage`).
pub(crate) fn update(change: impl FnOnce(&mut State)) {
    let Ok(mut guard) = cell().write() else {
        return;
    };
    let mut state = (*guard.state).clone();
    change(&mut state);
    sync_globals(&state);
    let rev = guard.rev.wrapping_add(1);
    let next = CachedPlugins::from_state(rev, state);
    let persisted = (!cfg!(test)).then(|| next.state.to_value());
    *guard = Arc::clone(&next);
    REVISION.store(rev, std::sync::atomic::Ordering::Release);
    drop(guard);
    LOCAL_CACHE.with(|cache| *cache.borrow_mut() = Some(next));
    note("storage:plugins");
    if let Some(value) = persisted {
        crate::storage::set(STORAGE_KEY, value);
    }
}

/// The plugin is on: [`on`] for a plugin known at compile time, named once so a typo cannot pass silently.
#[macro_export]
macro_rules! plugin_on {
    ($id:literal) => {{
        const _: () = assert!($crate::plugins::registry_has($id), "no such plugin");
        $crate::plugins::on($id)
    }};
}

/// Whether a plugin of this id is defined (usable in constant context).
pub(crate) const fn registry_has(id: &str) -> bool {
    let mut index = 0;
    while index < DEFS.len() {
        if const_eq(DEFS[index].id, id) {
            return true;
        }
        index += 1;
    }
    false
}

const fn const_eq(left: &str, right: &str) -> bool {
    let (left, right) = (left.as_bytes(), right.as_bytes());
    if left.len() != right.len() {
        return false;
    }
    let mut index = 0;
    while index < left.len() {
        if left[index] != right[index] {
            return false;
        }
        index += 1;
    }
    true
}

/// The text sent for a message, after the plugins that rewrite outgoing text (`onBeforeMessageSend` and
/// `onBeforeMessageEdit` in Vencord's MessageEvents API).
pub(crate) fn outgoing(content: &str) -> String {
    let mut content = content.to_owned();
    if !bypassed() && on("ClearURLs") {
        content = clear_urls::clean_message(&content);
    }
    // MoreCommands' `uwuEveryMessage` (its pre-send and pre-edit listeners, after ClearURLs').
    if !bypassed() {
        content = crate::ui::more_commands_outgoing(content);
    }
    // Unindent's pre-send and pre-edit listeners.
    if !bypassed() && on("Unindent") {
        content = outgoing_text::unindent_message(&content);
    }
    content
}

/// The text sent for a new message: [`outgoing`], then the plugins that only listen before a send
/// (`onBeforeMessageSend` alone), in their order: TextReplace, SendTimestamps, WriteUpperCase, PolishWording, Signature.
pub(crate) fn outgoing_send(content: &str, channel: Option<dc_state::Id>) -> String {
    let mut content = outgoing(content);
    content = crate::ui::text_replace_send(&content, channel);
    if crate::ui::send_timestamps_on() {
        content = outgoing_text::send_timestamps(&content, chrono::Local::now());
    }
    if let Some(blocked) = crate::ui::write_upper_case_words() {
        content = outgoing_text::write_upper_case(&content, &blocked);
    }
    content = crate::ui::polish_wording_send(&content);
    content = crate::ui::ingtoninator_send(&content);
    content = crate::ui::signature_send(&content);
    crate::ui::talk_in_reverse_send(&content)
}

/// Percent-encode a single URL query component (`application/x-www-form-urlencoded` unreserved bytes).
pub(crate) fn encode_query_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for b in raw.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
pub(crate) use registry::Lit;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_registry_check_finds_known_ids_only() {
        assert!(registry_has("ClearURLs"));
        assert!(!registry_has("ClearURL"));
        assert!(!registry_has(""));
    }

    #[test]
    fn dont_round_my_timestamps_floors_relative_times() {
        // 7.6 years: moment rounds to 8, `Math.floor` keeps 7.
        let ms = (7.6 * 365.2425 * 864e5) as i64;
        assert_eq!(dc_intl::humanize_rounded("en", ms, false, false), "8 years");
        assert_eq!(dc_intl::humanize_rounded("en", ms, false, true), "7 years");
        // The global itself is left alone here: other tests read relative times in parallel.
        let mut state = State::default();
        assert!(!(!bypassed() && state.is_on("DontRoundMyTimestamps")));
        state.set_enabled("DontRoundMyTimestamps", true);
        assert!(!bypassed() && state.is_on("DontRoundMyTimestamps"));
    }

    #[test]
    fn outgoing_text_is_unchanged_while_every_plugin_is_off() {
        let text = "see https://example.com/?utm_source=x";
        assert_eq!(outgoing(text), text);
    }

    #[test]
    fn registry_def_and_cached_plugins_match_state() {
        assert!(def("ClearURLs").is_some());
        assert!(def("MessageClickActions").is_some());
        assert!(def("nonexistent-plugin-id").is_none());

        let mut state = State::default();
        state.set_enabled("ClearURLs", true);
        let cached = CachedPlugins::from_state(1, state.clone());
        assert_eq!(cached.enabled.get("ClearURLs").copied(), Some(true));
        assert_eq!(cached.enabled.get("MessageClickActions").copied(), Some(true));
        assert_eq!(cached.enabled.get("Unindent").copied(), Some(false));

        state.master = false;
        let disabled = CachedPlugins::from_state(2, state);
        assert_eq!(disabled.enabled.get("ClearURLs").copied(), Some(false));
        assert_eq!(disabled.enabled.get("MessageClickActions").copied(), Some(false));
    }
}
