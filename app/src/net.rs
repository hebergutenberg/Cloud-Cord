//! The network side. Runs on tokio and talks to the UI thread over channels, so gpui never blocks on I/O.

use dc_gateway::{Command, Config, Event, spawn};
use dc_http::Client;
/// Whether an address is on one of Discord's hosts (the pinned client keeps its header set for those only), for code
/// that decides what may be fetched without sending anything itself.
pub(crate) use dc_http::plain::is_discord_url;
use dc_proto::identity::{IdentifyState, Identity};
use dc_proto::op::Op;
use dc_proto::pin;
use dc_proto::secrets::Token;
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::sync::mpsc;
use tracing::{debug, warn};

pub(crate) mod file_upload;
mod song_spotlight;
pub(crate) mod warm_pages;

pub enum Update {
    SpotifyReply {
        request: u64,
        reply: crate::spotify::Reply,
    },
    SpotifySyncConfirmed {
        generation: u64,
        drift_ms: Option<i64>,
    },
    /// A background Listen Along play or seek of `generation` failed.
    SpotifySyncFailed {
        generation: u64,
        reason: crate::spotify::FailureReason,
    },
    GatewayConnected(bool),
    /// Gateway dropped or could not connect and will retry after `delay_ms` (from `Event::Reconnecting`).
    GatewayReconnecting {
        delay_ms: u64,
    },
    /// The network came or went, or the machine woke (`system_events`).
    System(dc_gateway::SystemEvent),
    /// The gateway forgot its session (`CONNECTION_CLOSED` of the official client): the voice connection ends.
    GatewayReset,
    /// The local RPC server: a game connected, set or cleared its activity, or left (`dc-rpc`).
    Rpc(dc_rpc::Event),
    /// One pass of the game scan (`games`).
    Games(Box<crate::games::GameScan>),
    /// The foreground window changed, or a window was moved (`dc_overlay::platform::watch`): the overlay follows the
    /// focused game.
    OverlayFocus(dc_overlay::decision::Watch),
    NotificationClicked(u64),
    Tray(crate::tray::Action),
    /// The updater's state changed (`updater::state`): the title bar button follows it.
    Updater,
    SpotifySocket {
        account: String,
        connected: bool,
    },
    /// The connecting screen's spinner, fetched and decoded.
    Spinner(Arc<crate::spinner::Clip>),
    /// `None` resets from the channel's interval; a value sets the server's remaining cooldown.
    Slowmode {
        channel: u64,
        kind: dc_state::slowmode::Kind,
        millis: Option<u64>,
    },
    SlowmodeRejected {
        channel: u64,
        draft: RejectedDraft,
        reason: Option<String>,
    },
    /// The end of a [`Request::SendLocal`], after the retries: the message the server made, or why it did not.
    SendResult {
        channel: u64,
        nonce: String,
        outcome: crate::send_policy::Outcome,
    },
    /// How much of file `index` of a [`Request::SendLocal`] has gone up (the placeholder row's progress bar).
    SendProgress {
        nonce: String,
        index: usize,
        sent: u64,
        total: u64,
    },
    Dispatch {
        name: String,
        data: Value,
    },
    Messages {
        channel: u64,
        page: Value,
        /// When the request started, in Unix milliseconds: messages that arrived since stay in the window.
        started_ms: u64,
    },
    /// A `before`, `after` or `around` page (`fetchMessages`), with what it was asked for.
    MessagesLoaded {
        spec: dc_state::message_window::FetchSpec,
        page: Value,
    },
    /// `LOAD_MESSAGES_FAILURE`.
    MessagesFailed {
        channel: u64,
    },
    Image {
        key: String,
        bytes: Vec<u8>,
    },
    /// Encoded images in bulk (PNG button sprites, or BMP emoji cells read lazily from `GVCELLS2`).
    Images(Vec<(String, Vec<u8>)>),
    /// Both `GVCELLS2` emoji cell packs are indexed and ready for [`Request::EmojiCells`].
    EmojiSheetReady,
    /// A `GVCELLS2` emoji cell pack vanished or failed validation while reading; rebuild with [`Request::EmojiSheet`].
    EmojiSheetStale,
    /// An event of the voice connection.
    /// An event of the voice connection with this number (`Request::VoiceConnect`): a connection that was replaced
    /// still reports its end, and that must not reach the call that replaced it.
    Voice(u64, dc_voice::Event),
    /// The system-wide push to talk keybind went down or up (the held state is already set).
    PushToTalk(bool),
    /// A global raw mouse button transition observed for active keybind recording.
    RawMouseButton {
        code: u32,
        down: bool,
    },
    /// A global side-specific modifier key transition observed for active keybind recording.
    RawModifierKey {
        code: u32,
        down: bool,
    },
    /// The system-wide `SAVE_CLIP` keybind went down.
    ClipSaveKey,
    /// A custom keybind (`KeybindsStore`) went down or up.
    Keybind {
        id: String,
        down: bool,
    },
    /// An event of a Go Live stream's own voice connection.
    Stream {
        generation: u64,
        key: dc_voice::streams::StreamKey,
        event: dc_voice::StreamEvent,
    },
    /// A `Request::Image` that could not be downloaded, and whether asking again may help.
    ImageFailed {
        key: String,
        failure: crate::ui::image_retry::Failure,
    },
    /// A settings write ended (`PATCH /users/@me/settings-proto/1`), with the whole settings message the server
    /// answered (base64) when it did.
    SettingsWritten(Option<String>),
    /// The body of a `Request::Fetch`. A failed fetch arrives here too, with the body `fetch_failure` builds.
    Fetched {
        key: String,
        body: Value,
    },
    /// The result of a conditional CDN detectable games/non-games fetch.
    DetectablesCdn {
        key: String,
        status: u16,
        etag: Option<String>,
        games: Option<std::sync::Arc<Vec<dc_detect::DetectableGame>>>,
    },
    /// A `Request::Save` (bookmark or reminder PUT/DELETE) returned an HTTP error: revert the optimistic state.
    SaveFailed {
        channel: dc_state::Id,
        message: dc_state::Id,
        save: bool,
    },
    /// A `Request::React` PUT/DELETE returned an HTTP error: revert the optimistic state.
    ReactFailed {
        channel: dc_state::Id,
        message: dc_state::Id,
        emoji: String,
        add: bool,
        burst: bool,
        /// Whose reaction a moderator's removal was taking back (`None`: the account's own).
        user: Option<u64>,
    },
    /// The gateway closed with 4004 or a request came back 401: the stored login is dead.
    AuthFailed,
    /// A request was refused because the account has limited access (module 218642).
    LimitedAccess,
    /// `PATCH /users/@me` answered with a new token (a password change): the shell keeps it where the login is
    /// kept (`UPDATE_TOKEN`, module 631670 `KD`).
    TokenRenewed(Token),
}

/// The key of a message edit's answer: `message-edit:{channel}:{message}`.
pub const EDIT_KEY: &str = "message-edit:";

pub enum Request {
    Spotify(crate::spotify::Command),
    /// A system event for the gateway socket (expedited heartbeat or backoff reset).
    System(dc_gateway::SystemEvent),
    /// Op 3 `PRESENCE_UPDATE` with the account's status and activities (`presenceUpdate` in module 868). Refused in
    /// a harness run (`games::presence_refused`).
    Presence {
        status: String,
        activities: Vec<Value>,
        /// When the account's idle began, zero while it is active (`getIdleSince`, module 885576).
        since: u64,
        afk: bool,
    },
    /// Op 4 `VOICE_STATE_UPDATE`, as the bundle's `voiceStateUpdate` writes it. No channel leaves voice.
    VoiceState {
        guild: u64,
        channel: Option<u64>,
        self_mute: bool,
        self_deaf: bool,
        self_video: bool,
        flags: u64,
    },
    /// A stream op on the main gateway: 18 create, 19 delete, 20 watch, 21 ping, 22 set paused (the payloads come
    /// from `dc_voice::streams`).
    StreamOp {
        op: Op,
        data: Value,
    },
    /// Opens the second voice connection of a stream. Its events come back as `Update::Stream`; a sender's preview
    /// thumbnails are uploaded here (`POST /streams/<key>/preview`).
    StreamConnect {
        join: dc_voice::streams::StreamJoin,
        source: Option<dc_voice::StreamSource>,
        hub: dc_voice::VideoHub,
        controls: dc_voice::StreamControls,
        generation: u64,
    },
    /// Opens the voice connection once the gateway named the server.
    VoiceConnect {
        join: dc_voice::Join,
        controls: dc_voice::Controls,
        generation: u64,
    },
    /// Capture only (`webhook demo`): makes a webhook in the fixture channel, posts the component messages of
    /// `webhook_demo` through it, deletes it, and answers under `webhook-demo` with the message ids. The address of
    /// the webhook never leaves this task.
    #[cfg(feature = "capture")]
    WebhookDemo {
        channel: u64,
    },
    /// POST a form with a file and report like `Rest`.
    RestForm {
        key: String,
        route: String,
        form: dc_http::Form,
    },
    /// Upload Logs (Voice & Video > Advanced): the log files and a `media_engine_state.json` as one multipart body to
    /// `/debug-logs/multi/1` (`uploadDebugFiles`, category RTC). The outcome comes back under `voice-logs-upload` as
    /// `{"ok", "status", "body", "count"}`, `count` being the parts sent.
    UploadLogs {
        files: Vec<std::path::PathBuf>,
        state: Value,
    },
    /// `POST /users/@me/scheduled-messages` (`createScheduledMessage` in module 151282): the message the composer
    /// holds, scheduled instead of sent. Files are uploaded first, as for a sent message. The outcome comes back under
    /// `scheduled-create` shaped like `Rest`'s.
    Schedule {
        channel: u64,
        content: String,
        files: Vec<Upload>,
        reply: Option<(Option<u64>, u64, bool)>,
        sticker_ids: Vec<u64>,
        /// ISO 8601 UTC with milliseconds, as `toISOString()` writes it.
        timestamp: String,
    },
    /// GET a route and hand its JSON back under `key`.
    Fetch {
        key: String,
        route: String,
    },
    /// Not in the pinned client: OpenInApp's short link resolved by HEAD requests (no authorization, five redirects at
    /// most), handed back under `key` as `Update::Fetched` with `{"url": <final address>}`.
    ResolveRedirect {
        key: String,
        url: String,
    },
    /// Probes an address (`fetch_public_limited` with a 0-byte read cap) and hands `{"ok": bool}` back under `key`.
    PluginProbeUrl {
        key: String,
        url: String,
    },
    /// GET a public JSON file (no authorization) and hand it back under `key` as `Update::Fetched`; a failure hands back
    /// `null`.
    FetchPublicJson {
        key: String,
        url: String,
    },
    /// Not in the pinned client: MoreCommands' `/friendcloud` picture. Each avatar is fetched (no authorization) and
    /// drawn round at its place with a grey ring on a transparent `width` by `height` canvas, off the UI thread; the
    /// PNG lands in a temporary `affinities-cloud.png`, handed back under `key` as `{"path": …}` (`null` on failure).
    FriendCloud {
        key: String,
        width: u32,
        height: u32,
        avatars: Vec<CloudAvatar>,
    },
    /// Not in the pinned client: ExpressionManager's Clone Sticker (`doClone`): the sticker's picture from the media proxy
    /// at the largest size under 512 KiB (4096 halving to 16), posted to the server as a new sticker. The answer comes
    /// under `key` as `Update::Fetched` with `{ok, name, message}`.
    /// Not in the pinned client: ClipUpload's `sendClipUpload`: the stamped file at `path` reserved as a clip
    /// (`reserveClipUpload`), put, and sent as a message with the clip fields (and the reply's reference). The answer
    /// comes under `key` as `Update::Fetched` with `{ok, message, path}`.
    PluginClipUpload {
        key: String,
        channel: u64,
        path: std::path::PathBuf,
        options: crate::plugins::clip_upload::Options,
        reply: Option<(Option<u64>, u64)>,
    },
    /// Questify: completes an `ACHIEVEMENT_IN_ACTIVITY` quest via Discord OAuth2 + `<app>.discordsays.com`
    /// (`/.proxy/acf/authorize` and `/.proxy/acf/quest/progress`) through the pinned Chromium client, then
    /// revokes the temporary OAuth2 grant if it did not exist beforehand.
    QuestActivityComplete {
        key: String,
        quest_id: String,
        app_id: String,
        target: u64,
    },
    PluginCloneSticker {
        key: String,
        guild: u64,
        sticker: u64,
        format: u64,
        name: String,
        tags: String,
        description: String,
    },
    /// Not in the pinned client: CustomRPC's `fetchAssetIds`: each picture's application asset id (a link becomes an
    /// external asset, `mp:` and its path; a key the application's asset of that name). The answer comes under `key`
    /// as `Update::Fetched` with an object of key to id (`null` for none).
    PluginRpcAssets {
        key: String,
        app_id: String,
        keys: Vec<String>,
    },
    /// Not in the pinned client: Translate+'s translation of a message's text (`plugins::translate_plus`): Google
    /// Translate, the Toki Pona translator and the two dictionaries, none with authorization. The answer comes under
    /// `key` as `Update::Fetched` (`{src, text}`, or `null` when the Toki Pona call failed, as the original then shows
    /// nothing).
    /// Not in the pinned client: a call to a plugin's own web service (Decor's decorations, Streaks' counts), never to a
    /// Discord host, with the service's own token as the bearer when it has one (never the account's). `exchange`
    /// marks the call that trades an OAuth2 code for that token. The answer comes under `key` as `Update::Fetched`
    /// with `{ok, status, body}`: `body` is the answer's JSON, else its text (`null` when there was none).
    PluginService {
        key: String,
        method: reqwest::Method,
        url: String,
        bearer: Option<String>,
        body: ServiceBody,
        exchange: bool,
    },
    /// Not in the pinned client: a plugin service call whose `Authorization` header carries the raw service token
    /// rather than a Bearer prefix (ReviewDB), or an empty auth header when unauthenticated.
    PluginRawService {
        key: String,
        method: reqwest::Method,
        url: String,
        auth: Option<String>,
        body: Option<Value>,
        exchange: bool,
    },
    /// Not in the pinned client: AddAttachments uploads files and patches a sent message's attachment list.
    PluginAddAttachments {
        key: String,
        channel: u64,
        message: u64,
        existing: Vec<Value>,
        paths: Vec<std::path::PathBuf>,
    },
    /// Not in the pinned client: fetches public image/asset bytes over `fetch_public` (`Update::Fetched` `{ok, b64}`).
    PluginFetchBytes {
        key: String,
        url: String,
    },
    /// Not in the pinned client: FontLoader downloads Google Font CSS & font files off the UI thread and caches `.ttf` faces.
    PluginFontLoad {
        key: String,
        family: String,
    },
    /// Not in the pinned client: RichPresence GET request to a configured local/external media endpoint.
    PluginRichPresenceHttp {
        key: String,
        url: String,
        headers: Vec<(String, String)>,
    },
    /// Not in the pinned client: one-shot JSON read from a local tosu WebSocket endpoint.
    PluginTosuOnce {
        key: String,
        url: String,
    },
    /// Not in the pinned client: MoreStickers fetches LINE Sticker Store HTML via `plain::client`.
    PluginLineStickerFetch {
        key: String,
        url: String,
    },
    /// Not in the pinned client: MusicControls fetches synced lyrics (and optional translation).
    PluginLyricsFetch {
        key: String,
        artist: String,
        title: String,
        translate_to: Option<String>,
    },
    /// Not in the pinned client: MusicControls maintains or commands the local Tidal WebSocket.
    PluginTidalCommand {
        ws_url: String,
        command: Option<String>,
    },
    /// Not in the pinned client: SekaiStickers downloads and WOFF2-decompresses fonts into `.ttf` bytes.
    PluginSekaiFontLoad {
        key: String,
        urls: Vec<String>,
    },
    /// Not in the pinned client: SongSpotlight parses a streaming link via `plain::client`.
    PluginSongSpotlightResolve {
        key: String,
        url: String,
    },
    /// Not in the pinned client: SongSpotlight renders track/playlist metadata via `plain::client`.
    PluginSongSpotlightRender {
        key: String,
        song: crate::plugins::song_spotlight::Song,
    },
    /// Not in the pinned client: SongSpotlight validates imported songs via `plain::client`.
    PluginSongSpotlightValidate {
        key: String,
        songs: Vec<crate::plugins::song_spotlight::Song>,
    },
    /// Not in the pinned client: SongSpotlight backend API call (with automatic token refresh on 401).
    PluginSongSpotlightHttp {
        key: String,
        method: reqwest::Method,
        path: String,
        access: String,
        refresh: String,
        body: Option<Value>,
        if_modified_since: Option<String>,
        exchange: bool,
    },
    /// Not in the pinned client: FileUpload multi-host async upload batch via `plain::client` and `fetch_public`.
    PluginFileUpload {
        batch_id: u64,
        sources: Vec<file_upload::UploadSource>,
        config: Box<crate::plugins::file_upload::FileUploadConfig>,
        force_send: bool,
    },
    /// Not in the pinned client: cancels an in-flight `FileUpload` batch.
    PluginFileUploadCancel {
        batch_id: u64,
    },
    /// Not in the pinned client: XSOverlay VR notification delivery over localhost UDP (`42069`) or WebSocket.
    PluginXSOverlay {
        prefer_udp: bool,
        ws_port: u16,
        payload: String,
    },
    PluginTranslate {
        key: String,
        text: String,
        target: String,
        toki: bool,
        sitelen: bool,
        shavian: bool,
    },
    /// Not in the pinned client: Translate and MessageTranslate external translation calls (`plugins::translate_ext`).
    PluginTranslateExt {
        key: String,
        service: crate::plugins::translate_ext::TranslateService,
        secret: String,
        source: String,
        target: String,
        text: String,
    },
    /// Not in the pinned client: GifProviderSwitcher's GIF calls to Tenor or Giphy (no authorization), their answer
    /// in the shape of Discord's own (`plugins::gif_provider`) under `key` as `Update::Fetched` (`null` on failure).
    GifProvider {
        key: String,
        provider: crate::plugins::gif_provider::Provider,
        ask: crate::plugins::gif_provider::Ask,
        limit: u32,
    },
    /// Not in the pinned client: ZipPreview's archive. `native` is the Discord attachment path its native helper
    /// fetches from `cdn.discordapp.com` (after the user agreed); else `url` is fetched as it is. At most 50 MB is read
    /// and the archive is parsed off the UI thread into `plugins::zip_preview`, then `Update::Fetched` under `key`.
    FetchZip {
        key: String,
        url: String,
        native: Option<String>,
    },
    /// Conditionally GET a public CDN JSON list and parse it off the UI thread.
    FetchCdn {
        key: String,
        url: String,
        etag: Option<String>,
    },
    Typing {
        channel: u64,
    },
    React {
        channel: u64,
        message: u64,
        emoji: String,
        add: bool,
        /// The `location` query: where the reaction was given (`qN` in the bundle), e.g. `Message`.
        location: &'static str,
        /// A Super Reaction: `type=1` instead of `0`.
        burst: bool,
        /// Whose reaction a removal takes back: `None` for the account's own (`@me`), someone else's for a moderator
        /// (MANAGE_MESSAGES) in the Reactions modal.
        user: Option<u64>,
    },
    LoadMessages {
        channel: u64,
    },
    /// The newest page of the channel the app is about to open, asked for the moment the login is known (the start
    /// cache or the saved place names it), before the window and the gateway. Its answer is an ordinary
    /// `Update::Messages`; the view's own `LoadMessages` of that channel before READY is answered by it instead of a
    /// second request (`StartPage`). After READY every load goes to the server again.
    PrefetchMessages {
        channel: u64,
    },
    /// The newest page of a channel about to open, asked for when it is pressed or the pointer rests on it
    /// (`warm_pages`): the open's `LoadMessages` of that channel takes this answer instead of a second request.
    WarmMessages {
        channel: u64,
    },
    /// `fetchMessages` for a page `before` or `after` the window, or `around` a message (`jumpToMessage`).
    FetchMessages {
        spec: dc_state::message_window::FetchSpec,
    },
    Send {
        channel: u64,
        content: String,
        /// Files to upload first, sent with the message.
        files: Vec<Upload>,
        /// Guild, if any, and the message being answered.
        /// The guild, the message, and whether the reply pings its author (the reply bar's @ switch).
        reply: Option<(Option<u64>, u64, bool)>,
        /// The request's context, sent as `X-Context-Properties` (`thread_creation` for a new thread's first message).
        context: Option<Value>,
    },
    /// A message the view already shows (`ui/send_state.rs`): it carries the nonce of that local row, is sent with the
    /// official retries (`send_policy.rs`) and ends as `Update::SendResult`.
    SendLocal {
        nonce: String,
        channel: u64,
        content: String,
        files: Vec<Upload>,
        reply: Option<(Option<u64>, u64, bool)>,
        sticker_ids: Vec<u64>,
        /// Guild, channel and id of the message a forward points at.
        forward: Option<ForwardRef>,
        /// The request's context, sent as `X-Context-Properties` (`chat_input` for a GIF from the picker).
        context: Option<Value>,
    },
    /// A voice message: the recording is uploaded, then a message with an empty content, the voice flag (8192) and the
    /// attachment's `duration_secs` and `waveform` is created (`em` in module 841817). The outcome is
    /// `Update::Fetched { key, body }` with `{"ok", "status", "body"}`.
    SendVoice {
        key: String,
        channel: u64,
        file: Vec<u8>,
        duration_secs: f64,
        waveform: String,
        reply: Option<(Option<u64>, u64, bool)>,
        /// Flags added to the voice flag: SilentMessageToggle's SUPPRESS_NOTIFICATIONS (a plugin), else 0.
        extra_flags: u64,
    },
    /// `PATCH /channels/{channel}/messages/{message}`; the answer comes back as `Update::Fetched` under
    /// [`EDIT_KEY`]`{channel}:{message}`.
    Edit {
        channel: u64,
        message: u64,
        content: String,
    },
    Delete {
        channel: u64,
        message: u64,
    },
    /// `POST /channels/{channel}/messages/{message}/ack`: `{manual, mention_count}` for Mark Unread, else
    /// `{token, last_viewed}` (days since 2015-01-01), as recorded in TRAFFIC/bookmark-unread and mark-read.
    Ack {
        channel: u64,
        message: u64,
        manual: bool,
        mention_count: u64,
        last_viewed: u64,
    },
    /// `PUT`/`DELETE /users/@me/saved-messages/{channel}/{message}`: a bookmark, or a reminder with `due_at`.
    Save {
        channel: u64,
        message: u64,
        due_at: Option<String>,
        save: bool,
    },
    /// `PATCH /users/@me/guilds/settings`: notification levels and mutes.
    GuildSettings {
        body: Value,
    },
    /// `PATCH /users/@me/guilds/@me/settings`: DM channel overrides (pin, mute, notifications; module 931260).
    DmSettings {
        body: Value,
    },
    /// Any other REST call. With a `key`, the outcome comes back as `Update::Fetched { key, body }` where `body`
    /// is `{"ok": bool, "status": u16, "body": <response>}`.
    Rest {
        key: Option<String>,
        method: reqwest::Method,
        route: String,
        body: Option<Value>,
    },
    RestWithCaptcha {
        key: Option<String>,
        method: reqwest::Method,
        route: String,
        body: Option<Value>,
        captcha: dc_http::CaptchaHeaders,
        context: Option<Value>,
    },
    RestWithContext {
        key: Option<String>,
        method: reqwest::Method,
        route: String,
        body: Option<Value>,
        context: Value,
    },
    /// Op 31 `REQUEST_SOUNDBOARD_SOUNDS`: the soundboard sounds of these guilds, answered by `SOUNDBOARD_SOUNDS`
    /// dispatches.
    SoundboardSounds {
        guilds: Vec<u64>,
    },
    /// Op 8 `REQUEST_GUILD_MEMBERS`, answered by `GUILD_MEMBERS_CHUNK` dispatches: members whose name starts with
    /// `query` (at most `limit`), or the members with these ids (`GUILD_MEMBERS_REQUEST` in module 225123 sends ids
    /// in chunks of 100). Presences are asked for as the client does.
    GuildMembers {
        guilds: Vec<u64>,
        query: String,
        limit: u64,
        user_ids: Vec<u64>,
    },
    /// Saves a file (a CDN URL, no authorization) at the path chosen in Save As, replacing a file there (the dialog
    /// asked first). The outcome comes back as `Update::Fetched { key: done, body: {"ok": bool} }`.
    SaveTo {
        url: String,
        path: std::path::PathBuf,
        done: String,
    },
    /// Not in the pinned client: DownloadAllAttachments (`app/src/ui/plugin_hooks/download_all.rs`). Each file is
    /// fetched from its first source that answers (four at a time); one file is saved as it is, several as a stored
    /// ZIP named `archive`, into Downloads under a free name. The outcome comes back as
    /// `Update::Fetched { key, body: {"saved": n, "total": m} }`.
    DownloadAll {
        /// Each file's sources in order, and its (already unique) name.
        files: Vec<(Vec<String>, String)>,
        archive: String,
        key: String,
    },
    /// `GET` with an application's own access token as the bearer (never the account token). The outcome comes
    /// back as `Update::Fetched { key, body }` shaped like `Request::Rest`'s.
    BearerGet {
        key: String,
        route: String,
        bearer: String,
    },
    /// `POST /interactions`: an application command run by hand.
    Interaction {
        body: Value,
    },
    /// `PIN`/unpin: `PUT` or `DELETE /channels/{channel}/messages/pins/{message}`.
    Pin {
        channel: u64,
        message: u64,
        pin: bool,
    },
    /// Op 37 `GUILD_SUBSCRIPTIONS_BULK` (module 868 `updateGuildSubscriptions`): guild id to subscription, as
    /// `dc_state::guild_subscriptions` builds it; split into several sends past the size limit.
    Subscribe {
        subscriptions: serde_json::Map<String, Value>,
    },
    /// Op 28 `REQUEST_FORUM_UNREADS` (module 868 `requestForumUnreads`): the unread counts of a forum's posts, as
    /// (thread, acked message) pairs. The answer is the `FORUM_UNREADS` dispatch.
    ForumUnreads {
        guild: u64,
        channel: u64,
        threads: Vec<(u64, u64)>,
    },
    Image {
        key: String,
        url: String,
    },
    Sprite {
        key: String,
        tint: u32,
    },
    /// Prepares and indexes the picker's `GVCELLS2` emoji cell packs (answers with [`Update::EmojiSheetReady`]).
    EmojiSheet,
    /// Reads only the requested `sprite:<index>` / `dsprite:<index>` cells from the indexed `GVCELLS2` packs.
    EmojiCells(Vec<String>),
    /// The colored sprite the composer's emoji button shows while hovered, cut into 77 cells (keys
    /// `button-sprite:<index>`).
    EmojiButtonSprites,
}

pub(crate) const MESSAGE_PAGE: u32 = dc_state::message_window::INITIAL_PAGE;
/// Held while a settings-proto PATCH is in flight.
/// Pictures downloaded at once. Opening a picker or a shop asks for hundreds together; without a limit they all start
/// at once and the connections, the memory and the CPU are shared out among them.
static IMAGE_FETCHES: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(24);
/// Low-priority background/bulk image fetches share at most 6 slots so chat media retains priority.
static IMAGE_FETCHES_BG: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(6);
/// Dedicated concurrency lane for chrome assets (server icons, badges, role icons) so bulk loads cannot starve them.
static IMAGE_FETCHES_CHROME: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(6);
/// The GIF picker's own lane: a picker opening or scrolling asks for its tiles by the dozen, and on the shared
/// background lane they queued behind the Shop's and every other bulk picture.
static IMAGE_FETCHES_PICKER: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(12);
/// The Shop's own lane. The official client asks for a Shop page's pictures all at once over one HTTP/2 connection;
/// six at a time on the shared background lane, behind avatars and other bulk pictures, a page of fifty filled in for
/// seconds.
static IMAGE_FETCHES_SHOP: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(16);

/// The GIF picker's pictures: result and favourite tiles, category covers and collection covers.
pub(crate) fn is_picker_image(key: &str) -> bool {
    key.starts_with("gif:") || key.starts_with("gif-category:") || key.starts_with("gif-col:")
}

/// Whether a GIF provider's file at `url` never changes once published: Tenor and Giphy media, Klipy's static files,
/// and Discord's signed proxy of them. A copy kept on disk is drawn without asking the provider again, however old.
pub(crate) fn is_immutable_gif_url(url: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(url) else {
        return false;
    };
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let host = host.to_ascii_lowercase();
    let path = parsed.path();
    match host.as_str() {
        "media.tenor.com" | "media1.tenor.com" | "c.tenor.com" | "static.klipy.com" => true,
        _ if host.ends_with(".giphy.com") => path.starts_with("/media/"),
        _ if host.starts_with("images-ext-") && host.ends_with(".discordapp.net") => {
            path.starts_with("/external/")
        }
        _ => false,
    }
}

/// Whether a picture found on disk is drawn without being fetched again.
fn disk_copy_is_final(key: &str, url: &str, stale: bool) -> bool {
    !stale || is_immutable_cdn_url(url) || (is_picker_image(key) && is_immutable_gif_url(url))
}

type InFlightImageResult = Result<Arc<Vec<u8>>, (String, u16)>;
type InFlightImageMap =
    std::collections::HashMap<String, tokio::sync::broadcast::Sender<InFlightImageResult>>;

static IMAGE_INFLIGHT: std::sync::LazyLock<std::sync::Mutex<InFlightImageMap>> =
    std::sync::LazyLock::new(Default::default);

struct InFlightUrlGuard {
    key: String,
}

impl Drop for InFlightUrlGuard {
    fn drop(&mut self) {
        if let Ok(mut map) = IMAGE_INFLIGHT.lock() {
            map.remove(&self.key);
        }
    }
}

/// Coalesces concurrent identical `Request::Fetch` GET routes within one network session so parallel callers
/// (for instance `profile:<id>` + `shop:profile` or duplicate `/games?game_ids=...` batches) share a single HTTP GET
/// while every distinct request key still receives its own `Update::Fetched`.
#[derive(Clone, Default)]
struct InFlightFetches {
    waiters: Arc<std::sync::Mutex<std::collections::HashMap<String, Vec<String>>>>,
}

impl InFlightFetches {
    /// Registers `key` under `route`. Returns `Some(guard)` when this caller owns the HTTP GET, or `None` when
    /// an identical route is already in flight and will deliver to `key` on completion.
    fn join(&self, route: &str, key: String) -> Option<InFlightFetchGuard> {
        let mut map = self.waiters.lock().ok()?;
        match map.get_mut(route) {
            Some(keys) => {
                if !keys.contains(&key) {
                    keys.push(key);
                }
                None
            }
            None => {
                map.insert(route.to_owned(), vec![key]);
                Some(InFlightFetchGuard {
                    waiters: self.waiters.clone(),
                    route: Some(route.to_owned()),
                })
            }
        }
    }
}

struct InFlightFetchGuard {
    waiters: Arc<std::sync::Mutex<std::collections::HashMap<String, Vec<String>>>>,
    route: Option<String>,
}

impl InFlightFetchGuard {
    fn finish(mut self) -> Vec<String> {
        let Some(route) = self.route.take() else {
            return Vec::new();
        };
        self.waiters
            .lock()
            .ok()
            .and_then(|mut map| map.remove(&route))
            .unwrap_or_default()
    }
}

impl Drop for InFlightFetchGuard {
    fn drop(&mut self) {
        if let Some(route) = self.route.take()
            && let Ok(mut map) = self.waiters.lock()
        {
            map.remove(&route);
        }
    }
}

pub(crate) fn is_high_priority_image(key: &str) -> bool {
    key.starts_with("attachment:")
        || key.starts_with("embed:")
        || key.starts_with("gifv:")
        || key.starts_with("lightbox:")
        || key.starts_with("sticker:")
        || key.starts_with("stickeranim:")
        || key.starts_with("giftboxanim:")
        || key.starts_with("custom:")
        || key.starts_with("custom-animated:")
        || key.starts_with("emoji-id:")
        || key.starts_with("avatar:")
        || key.starts_with("avatar-live:")
        || key.starts_with("avatar-full:")
        || key.starts_with("avatar-decoration:")
        || key.starts_with("avatar-decoration-anim:")
        || key.starts_with("decor:")
        || key.starts_with("userpfp:")
        || key.contains("/avatars/")
        || key.starts_with("rail-image:")
        || key.starts_with("full:")
        || key.starts_with("notif-icon:")
}

/// Chrome assets (guild icons, badges, role icons) get their own concurrency lane so Shop/GIF floods never starve them.
pub(crate) fn is_chrome_priority_image(key: &str) -> bool {
    key.starts_with("guild:")
        || key.starts_with("guild-live:")
        || key.starts_with("badge:")
        || key.starts_with("badge-art:")
        || key.starts_with("role-icon:")
}
/// The longest one picture download may take before it counts as failed.
/// How long the open channel's page may go unanswered before it is asked again on a new connection
/// (`Client::get_hedged`). A page answers in a few hundred ms; a connection routed to a dead address hung about 7 s.
const PAGE_HEDGE_AFTER: std::time::Duration = std::time::Duration::from_millis(1500);
const IMAGE_HEADER_HEDGE: std::time::Duration = std::time::Duration::from_secs(2);
const IMAGE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);
/// Shorter per-tile timeout for GIF picker fetches so stalled third-party CDNs do not pin picker slots for a minute.
const IMAGE_PICKER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

pub(crate) fn image_fetch_timeout(key: &str) -> std::time::Duration {
    if is_picker_image(key) {
        IMAGE_PICKER_TIMEOUT
    } else {
        IMAGE_TIMEOUT
    }
}
/// Download slots not in use, for the harness's `badge state` line.
#[cfg(feature = "capture")]
pub(crate) fn image_permits_free() -> usize {
    IMAGE_FETCHES.available_permits()
}
/// The last transport error of each picture that failed, by image key, for the harness's `badge state` line.
#[cfg(feature = "capture")]
pub(crate) static IMAGE_ERRORS: std::sync::Mutex<std::collections::BTreeMap<String, String>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());
/// How each picture's last download went, by image key, for the harness's `image timing` line.
#[cfg(feature = "capture")]
pub(crate) static IMAGE_TIMINGS: std::sync::Mutex<std::collections::BTreeMap<String, ImageTiming>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

#[cfg(feature = "capture")]
#[derive(Clone, Debug)]
pub(crate) struct ImageTiming {
    pub host: String,
    pub discord: bool,
    pub status: String,
    pub version: String,
    pub redirected: bool,
    /// Asked for, to a download slot.
    pub queued_ms: u128,
    pub headers_ms: u128,
    pub total_ms: u128,
    pub bytes: usize,
    pub done_at: std::time::Instant,
}

/// One line per picture of `prefix` in [`IMAGE_TIMINGS`], first finished first, with the times from the first one.
#[cfg(feature = "capture")]
pub(crate) fn image_timing_lines(prefix: &str) -> Vec<String> {
    let Ok(timings) = IMAGE_TIMINGS.lock() else {
        return Vec::new();
    };
    let mut rows: Vec<(&String, &ImageTiming)> = timings
        .iter()
        .filter(|(key, _)| key.starts_with(prefix))
        .collect();
    rows.sort_by_key(|(_, timing)| timing.done_at);
    rows.iter()
        .map(|(key, t)| {
            format!(
                "{} host={} client={} status={} {} redirected={} queued={}ms headers={}ms total={}ms bytes={}",
                key.chars().take(48).collect::<String>(),
                t.host,
                if t.discord { "discord" } else { "plain" },
                t.status,
                t.version,
                t.redirected,
                t.queued_ms,
                t.headers_ms,
                t.total_ms,
                t.bytes
            )
        })
        .collect()
}

#[cfg(feature = "capture")]
fn note_image_timing(
    key: &str,
    url: &str,
    asked: std::time::Instant,
    started: std::time::Instant,
    answer: &Result<Result<dc_http::PublicFetch, dc_http::Error>, tokio::time::error::Elapsed>,
) {
    let host = reqwest::Url::parse(url)
        .ok()
        .and_then(|parsed| parsed.host_str().map(str::to_owned))
        .unwrap_or_default();
    let queued_ms = started.duration_since(asked).as_millis();
    let timing = match answer {
        Ok(Ok(fetched)) => ImageTiming {
            host,
            discord: fetched.discord,
            status: "200".to_owned(),
            version: fetched.version.clone(),
            redirected: fetched.redirected,
            queued_ms,
            headers_ms: fetched.headers_after.as_millis(),
            total_ms: fetched.total.as_millis(),
            bytes: fetched.bytes.len(),
            done_at: std::time::Instant::now(),
        },
        Ok(Err(error)) => ImageTiming {
            host,
            discord: is_discord_url(url),
            status: match http_status(error) {
                0 => dc_http::redact::text(&error.to_string()).into_owned(),
                code => code.to_string(),
            },
            version: String::new(),
            redirected: false,
            queued_ms,
            headers_ms: 0,
            total_ms: started.elapsed().as_millis(),
            bytes: 0,
            done_at: std::time::Instant::now(),
        },
        Err(_) => ImageTiming {
            host,
            discord: is_discord_url(url),
            status: "timeout".to_owned(),
            version: String::new(),
            redirected: false,
            queued_ms,
            headers_ms: 0,
            total_ms: started.elapsed().as_millis(),
            bytes: 0,
            done_at: std::time::Instant::now(),
        },
    };
    if let Ok(mut timings) = IMAGE_TIMINGS.lock() {
        timings.insert(key.to_owned(), timing);
    }
}

/// Capture runs only: `CLOUDCORD_IMAGE_FAIL_FIRST=<key prefix>=<count>` makes the first `count` downloads of each
/// matching picture fail, to reproduce a transport error that the retry has to survive.
#[cfg(feature = "capture")]
fn injected_image_failure(key: &str) -> bool {
    static SEEN: std::sync::Mutex<Option<std::collections::HashMap<String, u32>>> =
        std::sync::Mutex::new(None);
    let Ok(spec) = std::env::var("CLOUDCORD_IMAGE_FAIL_FIRST") else {
        return false;
    };
    let Some((prefix, count)) = spec.rsplit_once('=') else {
        return false;
    };
    let Ok(count) = count.parse::<u32>() else {
        return false;
    };
    if !key.starts_with(prefix) {
        return false;
    }
    let Ok(mut seen) = SEEN.lock() else {
        return false;
    };
    let tries = seen
        .get_or_insert_with(Default::default)
        .entry(key.to_owned())
        .or_insert(0);
    *tries += 1;
    *tries <= count
}
/// A body that failed the end-marker check (`image_retry::complete`) and came back the same length on the next try
/// is the whole file after all (a valid picture with an unusual trailer): it is accepted, so a check that is wrong
/// about one file can only cost one download, never a picture that is fetched for ever and never drawn. Only a body
/// whose end the protocol did not announce gets here.
fn same_length_again(url: &str, length: usize) -> bool {
    let Ok(mut seen) = CUT_LENGTHS.lock() else {
        return true;
    };
    let seen = seen.get_or_insert_with(Default::default);
    if seen.get(url) == Some(&length) {
        seen.remove(url);
        return true;
    }
    seen.insert(url.to_owned(), length);
    false
}

/// The length each address's last body that failed the end-marker check had (`same_length_again`).
static CUT_LENGTHS: std::sync::Mutex<Option<std::collections::HashMap<String, usize>>> =
    std::sync::Mutex::new(None);

/// A whole body arrived for `url`: a length kept from an earlier cut one no longer stands for it.
fn forget_cut_length(url: &str) {
    if let Ok(mut seen) = CUT_LENGTHS.lock()
        && let Some(seen) = seen.as_mut()
    {
        seen.remove(url);
    }
}

/// One download of a picture: its whole body, or why not and the HTTP status (0 when there was no answer). No answer
/// within `image_fetch_timeout`, a transport error and an error status are failures. A body whose end the protocol
/// announced (`PublicFetch::framed`) arrived whole, or it would have been a transport error. One that ran until the
/// connection closed may have been cut there: it is a failure too unless the picture's own ending is there
/// (`image_retry::complete`) or it comes back the same length (`same_length_again`). So nothing partial reaches the
/// memory or disk caches. A signed attachment link that expired is signed again once.
async fn download_image(
    client: &dc_http::Client,
    key: &str,
    url: &str,
    #[cfg(feature = "capture")] asked: std::time::Instant,
) -> Result<Vec<u8>, (String, u16)> {
    #[cfg(feature = "capture")]
    let started = std::time::Instant::now();
    // The client has no timeout of its own: a request that stalls would hold its slot for ever and its picture would
    // never arrive. It fails after `timeout` instead (`IMAGE_PICKER_TIMEOUT` for picker tiles, `IMAGE_TIMEOUT`
    // elsewhere), and the UI asks again.
    let timeout = image_fetch_timeout(key);
    let mut answer =
        tokio::time::timeout(timeout, client.fetch_public_hedged(url, IMAGE_HEADER_HEDGE)).await;
    // Signed Discord CDN attachment URLs (`?ex=...`) expire after hours in a long-running session: refresh via
    // `POST /attachments/refresh-urls` once on 403/404 and retry.
    if let Ok(Err(ref error)) = answer
        && matches!(http_status(error), 403 | 404)
        && is_refreshable_discord_attachment_url(url)
        && let Some(refreshed) = refresh_discord_attachment_url(client, url).await
    {
        answer = tokio::time::timeout(
            timeout,
            client.fetch_public_hedged(&refreshed, IMAGE_HEADER_HEDGE),
        )
        .await;
    }
    #[cfg(feature = "capture")]
    note_image_timing(key, url, asked, started, &answer);
    let fetched = match answer {
        Ok(Ok(fetched)) if fetched.framed => {
            forget_cut_length(url);
            return Ok(fetched.bytes);
        }
        Ok(Ok(fetched)) => fetched.bytes,
        Ok(Err(error)) => return Err((error.to_string(), http_status(&error))),
        Err(_) => {
            if dc_http::plain::is_discord_url(url) {
                client.reset_host_pool(url);
            }
            return Err((format!("no answer in {} s", timeout.as_secs()), 0));
        }
    };
    // A body cut short by the connection closing would be stored and fail to decode for good, or decode as the top
    // of the picture: it is a failure to retry instead.
    if crate::ui::image_retry::complete(&fetched) {
        forget_cut_length(url);
        Ok(fetched)
    } else if same_length_again(url, fetched.len()) {
        Ok(fetched)
    } else {
        Err((format!("body cut short at {} bytes", fetched.len()), 0))
    }
}

/// The HTTP status of a failed download, 0 when there was no answer.
fn http_status(error: &dc_http::Error) -> u16 {
    match error {
        dc_http::Error::Transport(error) => error.status().map_or(0, |status| status.as_u16()),
        dc_http::Error::Status { status, .. } => status.as_u16(),
        dc_http::Error::RateLimited { .. } => 429,
        dc_http::Error::Header => 0,
    }
}

/// Capture runs only: `CLOUDCORD_IMAGE_FAIL_STATUS=<status>` gives the injected failures that HTTP status (0, a
/// transport error, when unset).
#[cfg(feature = "capture")]
fn injected_image_status() -> u16 {
    std::env::var("CLOUDCORD_IMAGE_FAIL_STATUS")
        .ok()
        .and_then(|status| status.parse().ok())
        .unwrap_or(0)
}

#[cfg(not(feature = "capture"))]
fn injected_image_status() -> u16 {
    0
}

/// Pictures drawn from vector files (Lottie, Rive) at once, each on a blocking thread. Without a limit a picker of
/// forty stickers starts forty threads that each render a frame.
static IMAGE_DRAWS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(6);
/// Lottie stills drawn at once. Parsing and preparing one file holds a multi-copy AST (~30x the JSON), and
/// overlapping prepares bloat and fragment the Windows segment heap; serializing stills to one at a time pairs with
/// `lottie`'s prepare lock so at most one AST peak is live at once.
static LOTTIE_STILLS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
/// Reads and writes of the picture cache on disk at once. Each ran on its own blocking thread: a settings page asking
/// for a hundred pictures started a hundred threads (45 to 160), and the heap kept what they had touched.
static DISK_CACHE_IO: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);

/// Runs `work` (a read of the picture cache on disk) on a blocking thread once one of the [`DISK_CACHE_IO`] slots is
/// free.
async fn disk_cache_io<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    #[cfg(feature = "capture")]
    if crate::perf::legacy("diskio") {
        return tokio::task::spawn_blocking(work).await.ok();
    }
    let _slot = DISK_CACHE_IO.acquire().await.ok();
    tokio::task::spawn_blocking(work).await.ok()
}

/// Writes to the picture cache on disk behind the [`DISK_CACHE_IO`] slots, without waiting for the write.
fn save_to_disk_cache(work: impl FnOnce() + Send + 'static) {
    tokio::spawn(disk_cache_io(work));
}
/// Pure classification of whether an asset kind is suitable for `img-cache` raw disk persistence.
pub(crate) fn disk_cacheable_raw_image_kind(key: &str, url: &str) -> bool {
    if url.starts_with("data:")
        || url.starts_with("file:")
        || key == "nitro-art:gift-box-lottie"
        || key.starts_with(crate::ui::GIFT_BOX_KEY)
        || key.starts_with("text:")
        || url
            .split(['?', '#'])
            .next()
            .is_some_and(|p| p.ends_with(".riv"))
        || url.starts_with(crate::ui::cdn::SPOTIFY_IMAGES)
    {
        return false;
    }
    key.starts_with("avatar:")
        || key.starts_with("avatar-live:")
        || key.starts_with("avatar-full:")
        || key.starts_with("userpfp:")
        || key.starts_with("guild:")
        || key.starts_with("guild-live:")
        || key.starts_with("rail-image:")
        || key.starts_with("avatar-decoration:")
        || key.starts_with("avatar-decoration-anim:")
        || key.starts_with("nameplate:")
        || key.starts_with(crate::ui::profile_effects::ART_PREFIX)
        || key.starts_with("gif:")
        || key.starts_with("gif-category:")
        || key.starts_with("gif-col:")
        || key.starts_with("gifv:")
        || key.starts_with("attachment:")
        || key.starts_with("embed:")
        || key.starts_with("lightbox:")
        || key.starts_with("custom:")
        || key.starts_with("custom-animated:")
        || key.starts_with("emoji-id:")
        || key.starts_with("guide-icon:")
        || key.starts_with("badge:")
        || key.starts_with("badge-art:")
        || key.starts_with("nitro")
        || key.starts_with("giftboxanim:")
        || key.starts_with("profile-game:")
        || url.contains("/collectibles-shop/")
        || url.contains("/avatar-decoration-presets/")
        || url.contains("/clan-badges/")
        || url.contains("/app-icons/")
        || url.contains("/app-assets/")
        || url.contains("/banners/")
        || url.contains("/stickers/")
        || url.contains("/role-icons/")
        || url.contains("/assets/")
        || url.contains("/emojis/")
        || url.contains("/attachments/")
        || url.contains("/external/")
        || url.contains("/avatars/")
        || url.contains("/home-headers/")
        || url.contains("/promotions/premium-marketing/")
        || url.contains("/discovery-splashes/")
        || url.contains("/splashes/")
        || url.contains("/icons/")
}

/// Content-addressed CDN assets cached raw on disk under `img-cache` when the start cache is active.
pub(crate) fn disk_cacheable_raw_image(key: &str, url: &str) -> bool {
    crate::ui::start_cache::enabled() && disk_cacheable_raw_image_kind(key, url)
}

/// Whether `url` asks for an animated Collectibles Shop media file.
pub(crate) fn is_shop_animated_url(url: &str) -> bool {
    url.split(['?', '#'])
        .next()
        .is_some_and(|path| path.contains("/collectibles-shop/") && path.ends_with("/animated"))
}

/// Whether `url` points to an immutable content-addressed path on Discord's CDN.
pub(crate) fn is_immutable_cdn_url(url: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(url) else {
        return false;
    };
    let Some(host) = parsed.host_str() else {
        return false;
    };
    if !host.eq_ignore_ascii_case("cdn.discordapp.com")
        && !host.eq_ignore_ascii_case("media.discordapp.net")
    {
        return false;
    }
    let path = parsed.path();
    [
        "/avatars/",
        "/guilds/",
        "/attachments/",
        "/emojis/",
        "/stickers/",
        "/collectibles-shop/",
        "/icons/",
        "/banners/",
        "/splashes/",
        "/discovery-splashes/",
        "/avatar-decoration-presets/",
        "/assets/content/",
        "/badge-icons/",
        "/app-icons/",
        "/app-assets/",
        "/role-icons/",
        "/clan-badges/",
    ]
    .iter()
    .any(|prefix| path.starts_with(prefix))
}

async fn fetch_cached_sheet(
    client: &Arc<Client>,
    url: &str,
) -> Result<Arc<Vec<u8>>, dc_http::Error> {
    if crate::ui::start_cache::enabled() {
        let lookup = url.to_owned();
        if let Some(Some(cached)) =
            disk_cache_io(move || crate::ui::shop::art_cache::read_raw(&lookup)).await
        {
            if cached.stale {
                let refresh_client = Arc::clone(client);
                let refresh_url = url.to_owned();
                tokio::spawn(async move {
                    if let Ok(fresh) = refresh_client.fetch_public(&refresh_url).await {
                        save_to_disk_cache(move || {
                            crate::ui::shop::art_cache::write_raw_if_whole(&refresh_url, &fresh);
                        });
                    }
                });
            }
            return Ok(Arc::new(cached.bytes));
        }
    }
    let bytes = Arc::new(client.fetch_public(url).await?);
    if crate::ui::start_cache::enabled() {
        let save_url = url.to_owned();
        let save_bytes = Arc::clone(&bytes);
        save_to_disk_cache(move || {
            crate::ui::shop::art_cache::write_raw_if_whole(&save_url, &save_bytes);
        });
    }
    Ok(bytes)
}

/// The box a Shop picture is drawn in (logical width, height, and the window's scale), for its name on disk.
fn shop_art_box(key: &str) -> Option<(f32, f32, f32)> {
    let scale = SHOP_SCALE.load(std::sync::atomic::Ordering::Relaxed) as f32 / 100.;
    let boxes = SHOP_FIT.lock().ok()?;
    let (width, height) = *boxes.as_ref()?.get(key)?;
    Some((width, height, scale))
}

/// Shop pictures cut down at once: half the cores (2 to 6). Behind the 3 slots of `IMAGE_DRAWS` a Shop page's fifty
/// pictures queued for seconds.
static SHOP_DRAWS: std::sync::LazyLock<tokio::sync::Semaphore> = std::sync::LazyLock::new(|| {
    let cores = std::thread::available_parallelism().map_or(4, std::num::NonZeroUsize::get);
    tokio::sync::Semaphore::new((cores / 2).clamp(2, 6))
});
/// The longest side, in pixels, a Shop picture is kept at; the main view sets it from the window and its scale.
/// The logical boxes the Shop draws pictures in, by image key, and the window's scale factor times one hundred.
pub(crate) static SHOP_FIT: std::sync::Mutex<
    Option<std::collections::HashMap<String, (f32, f32)>>,
> = std::sync::Mutex::new(None);
pub(crate) static SHOP_SCALE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(100);
pub(crate) static SHOP_IMAGE_SIDE: std::sync::atomic::AtomicU32 =
    std::sync::atomic::AtomicU32::new(1920);

static SETTINGS_PROTO_TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// `PATCH /users/@me/settings-proto/1`: a write of the account's settings.
fn is_settings_write(request: &Request) -> bool {
    matches!(
        request,
        Request::Rest { method, route, .. }
            | Request::RestWithCaptcha { method, route, .. }
            | Request::RestWithContext { method, route, .. }
            if *method == reqwest::Method::PATCH && route == "/users/@me/settings-proto/1"
    )
}

/// Whether the stored login was refused this run (a 401, or the gateway's 4004); the capture harness reports it
/// (`signed-in`), so a check stops instead of signing in again and again with a dead token.
static LOGIN_REFUSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The gateway connection as the health line reports it (`ui::render_health`): 0 not yet connected, 1 connected
/// (READY or RESUMED seen), 2 reconnecting or closed. And how many dispatches it has delivered.
pub static GATEWAY_STATE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
pub static GATEWAY_DISPATCHES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[cfg_attr(not(feature = "capture"), allow(dead_code))]
pub(crate) fn login_refused() -> bool {
    LOGIN_REFUSED.load(std::sync::atomic::Ordering::Relaxed)
}

/// The app's end of the request channel. It counts the settings writes on their way to the server: the server answers
/// every one of them with a `USER_SETTINGS_PROTO_UPDATE`, and writes go one after the other, so the answer to an older
/// write arrives while a newer choice is already on screen. Applied, it put the older choice back for a moment (a
/// theme picked three times in a row walked through all three again). While the count is above zero those answers are
/// left out, and the answer of the last write brings the server's settings in (`Update::SettingsWritten`).
/// The bytes of a base64 `data:` URL, or `None` for anything else.
fn data_url_bytes(url: &str) -> Option<Vec<u8>> {
    use base64::Engine as _;
    let rest = url.strip_prefix("data:")?;
    let (meta, payload) = rest.split_once(',')?;
    if !meta.ends_with(";base64") {
        return None;
    }
    base64::engine::general_purpose::STANDARD
        .decode(payload.trim())
        .ok()
}

/// One avatar of MoreCommands' `/friendcloud`: its picture and its square on the canvas.
#[derive(Clone, Debug, PartialEq)]
pub struct CloudAvatar {
    pub url: String,
    pub x: f64,
    pub y: f64,
    pub size: f64,
}

/// `/friendcloud`'s canvas: each picture clipped to its circle (`arc` + `clip` + `drawImage`), then a 3px `#808080`
/// ring 1px outside it; saved as a PNG in a temporary folder of its own.
fn friend_cloud_png(
    width: u32,
    height: u32,
    pictures: &[(CloudAvatar, Vec<u8>)],
) -> Option<std::path::PathBuf> {
    let mut canvas = tiny_skia::Pixmap::new(width.max(1), height.max(1))?;
    for (avatar, bytes) in pictures {
        let Ok(decoded) = image::load_from_memory(bytes) else {
            continue;
        };
        let side = avatar.size.round().max(1.) as u32;
        let resized = decoded
            .resize_exact(side, side, image::imageops::FilterType::Triangle)
            .to_rgba8();
        let mut data = resized.into_raw();
        // tiny-skia keeps premultiplied colour.
        for pixel in data.as_chunks_mut::<4>().0 {
            let alpha = u16::from(pixel[3]);
            for channel in &mut pixel[..3] {
                *channel = ((u16::from(*channel) * alpha + 127) / 255) as u8;
            }
        }
        let Some(picture) =
            tiny_skia::Pixmap::from_vec(data, tiny_skia::IntSize::from_wh(side, side)?)
        else {
            continue;
        };
        let (cx, cy, radius) = (
            (avatar.x + avatar.size / 2.) as f32,
            (avatar.y + avatar.size / 2.) as f32,
            (avatar.size / 2.) as f32,
        );
        let Some(circle) = tiny_skia::PathBuilder::from_circle(cx, cy, radius) else {
            continue;
        };
        let mut mask = tiny_skia::Mask::new(width.max(1), height.max(1))?;
        mask.fill_path(
            &circle,
            tiny_skia::FillRule::Winding,
            true,
            tiny_skia::Transform::identity(),
        );
        let scale = avatar.size as f32 / side as f32;
        canvas.draw_pixmap(
            0,
            0,
            picture.as_ref(),
            &tiny_skia::PixmapPaint {
                quality: tiny_skia::FilterQuality::Bilinear,
                ..Default::default()
            },
            tiny_skia::Transform::from_row(scale, 0., 0., scale, avatar.x as f32, avatar.y as f32),
            Some(&mask),
        );
        if let Some(ring) = tiny_skia::PathBuilder::from_circle(cx, cy, radius + 1.) {
            let mut paint = tiny_skia::Paint::default();
            paint.set_color_rgba8(0x80, 0x80, 0x80, 0xff);
            paint.anti_alias = true;
            let stroke = tiny_skia::Stroke {
                width: 3.,
                ..Default::default()
            };
            canvas.stroke_path(
                &ring,
                &paint,
                &stroke,
                tiny_skia::Transform::identity(),
                None,
            );
        }
    }
    let png = canvas.encode_png().ok()?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_millis());
    let dir = std::env::temp_dir().join(format!("cloudcord-friendcloud-{stamp}"));
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join("affinities-cloud.png");
    std::fs::write(&path, png).ok()?;
    Some(path)
}

#[derive(Clone)]
pub struct Requests {
    sender: mpsc::UnboundedSender<Request>,
    settings_writes: Arc<std::sync::atomic::AtomicUsize>,
}

/// The network side is gone: the request was not sent.
#[derive(Debug)]
pub struct Closed;

/// The network's end of the request channel.
pub struct RequestQueue {
    receiver: mpsc::UnboundedReceiver<Request>,
    settings_writes: Arc<std::sync::atomic::AtomicUsize>,
}

pub fn request_channel() -> (Requests, RequestQueue) {
    let (sender, receiver) = mpsc::unbounded_channel();
    let settings_writes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    (
        Requests {
            sender,
            settings_writes: settings_writes.clone(),
        },
        RequestQueue {
            receiver,
            settings_writes,
        },
    )
}

#[cfg(all(test, feature = "capture"))]
impl RequestQueue {
    /// The next request sent, if one is waiting.
    pub fn try_recv(&mut self) -> Option<Request> {
        self.receiver.try_recv().ok()
    }
}

impl Requests {
    pub fn send(&self, request: Request) -> Result<(), Closed> {
        use std::sync::atomic::Ordering;
        if crate::latency::enabled() {
            match &request {
                Request::Image { key, .. } => crate::latency::image_requested(key),
                Request::EmojiCells(keys) => keys
                    .iter()
                    .for_each(|key| crate::latency::image_requested(key)),
                _ => {}
            }
        }
        let counted = is_settings_write(&request);
        if counted {
            self.settings_writes.fetch_add(1, Ordering::SeqCst);
        }
        let sent = self.sender.send(request).map_err(|_| Closed);
        if counted && sent.is_err() {
            self.settings_writes.fetch_sub(1, Ordering::SeqCst);
        }
        sent
    }

    /// Whether a settings write is still on its way.
    pub fn settings_writes_pending(&self) -> bool {
        self.settings_writes
            .load(std::sync::atomic::Ordering::SeqCst)
            > 0
    }
}

/// One counted settings write on the network side. However the request ends (answered, failed, refused), dropping
/// this takes it off the count and tells the app, with the settings the server answered if it did.
struct SettingsWrite {
    count: Arc<std::sync::atomic::AtomicUsize>,
    updates: mpsc::UnboundedSender<Update>,
    answer: Option<String>,
}

impl Drop for SettingsWrite {
    fn drop(&mut self) {
        self.count.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        let _ = self
            .updates
            .send(Update::SettingsWritten(self.answer.take()));
    }
}

/// The routes that change the account itself: its settings, its per-server notification settings, its relationships,
/// its profile, its server memberships, and anything that spends or grants.
/// One frame of the Gift Nitro box (module 446263, the Standard Box loop file) as PNG bytes, `side` pixels on the
/// longer side. The renderer has no merge paths (`mm`, the "Zipper" layer): they are left out, which keeps the
/// shapes' own fills and strokes.
pub(crate) fn gift_box_png(json: &[u8], side: u32, frame: f32) -> Option<Vec<u8>> {
    let cleaned = crate::lottie::strip_merge_paths(json)?;
    crate::lottie::frame_png(&cleaned, side, Some(frame))
}

fn account_route(route: &str) -> bool {
    let path = route.split('?').next().unwrap_or(route);
    // Opening a DM channel changes nothing about the account.
    if path == "/users/@me/channels" {
        return false;
    }
    // The username availability check (`attemptUsername`, module 493527) answers `{taken}` and stores nothing.
    if path == "/users/@me/pomelo-attempt" {
        return false;
    }
    // The backup codes key is mailed to the account's address.
    path == "/auth/verify/view-backup-codes-challenge"
        || path == "/users/@me"
        || path.starts_with("/users/@me/")
        || path.ends_with("/members/@me")
        || path.ends_with("/profile/@me")
        || path.starts_with("/oauth2/")
        || path.starts_with("/quests/")
        || path.starts_with("/store/")
        || path.contains("/billing/")
        // Student Hub: the email lookup mails a code and the waitlist signup stores the address.
        || path == "/guilds/automations/email-domain-lookup"
        || path.starts_with("/guilds/automations/email-domain-lookup/")
        || path == "/hub-waitlist/signup"
}

/// What an inert run (`CLOUDCORD_INERT=1`, capture feature) does with a request from the UI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Inert {
    Allow,
    Deny,
}

impl Request {
    /// The variant's name, for the inert log line.
    pub(crate) fn variant(&self) -> &'static str {
        match self {
            Request::Spotify(_) => "Spotify",
            Request::System(_) => "System",
            Request::Presence { .. } => "Presence",
            Request::VoiceState { .. } => "VoiceState",
            Request::StreamOp { .. } => "StreamOp",
            Request::StreamConnect { .. } => "StreamConnect",
            Request::VoiceConnect { .. } => "VoiceConnect",
            #[cfg(feature = "capture")]
            Request::WebhookDemo { .. } => "WebhookDemo",
            Request::RestForm { .. } => "RestForm",
            Request::UploadLogs { .. } => "UploadLogs",
            Request::Schedule { .. } => "Schedule",
            Request::Fetch { .. } => "Fetch",
            Request::FetchCdn { .. } => "FetchCdn",
            Request::FetchPublicJson { .. } => "FetchPublicJson",
            Request::FriendCloud { .. } => "FriendCloud",
            Request::FetchZip { .. } => "FetchZip",
            Request::GifProvider { .. } => "GifProvider",
            Request::PluginTranslate { .. } => "PluginTranslate",
            Request::PluginTranslateExt { .. } => "PluginTranslateExt",
            Request::PluginService { .. } => "PluginService",
            Request::PluginRawService { .. } => "PluginRawService",
            Request::PluginAddAttachments { .. } => "PluginAddAttachments",
            Request::PluginFetchBytes { .. } => "PluginFetchBytes",
            Request::PluginFontLoad { .. } => "PluginFontLoad",
            Request::PluginRichPresenceHttp { .. } => "PluginRichPresenceHttp",
            Request::PluginTosuOnce { .. } => "PluginTosuOnce",
            Request::PluginLineStickerFetch { .. } => "PluginLineStickerFetch",
            Request::PluginLyricsFetch { .. } => "PluginLyricsFetch",
            Request::PluginTidalCommand { .. } => "PluginTidalCommand",
            Request::PluginSekaiFontLoad { .. } => "PluginSekaiFontLoad",
            Request::PluginSongSpotlightResolve { .. } => "PluginSongSpotlightResolve",
            Request::PluginSongSpotlightRender { .. } => "PluginSongSpotlightRender",
            Request::PluginSongSpotlightValidate { .. } => "PluginSongSpotlightValidate",
            Request::PluginSongSpotlightHttp { .. } => "PluginSongSpotlightHttp",
            Request::PluginFileUpload { .. } => "PluginFileUpload",
            Request::PluginFileUploadCancel { .. } => "PluginFileUploadCancel",
            Request::PluginXSOverlay { .. } => "PluginXSOverlay",
            Request::PluginRpcAssets { .. } => "PluginRpcAssets",
            Request::PluginCloneSticker { .. } => "PluginCloneSticker",
            Request::PluginClipUpload { .. } => "PluginClipUpload",
            Request::QuestActivityComplete { .. } => "QuestActivityComplete",
            Request::ResolveRedirect { .. } => "ResolveRedirect",
            Request::PluginProbeUrl { .. } => "PluginProbeUrl",
            Request::Typing { .. } => "Typing",
            Request::React { .. } => "React",
            Request::LoadMessages { .. } => "LoadMessages",
            Request::PrefetchMessages { .. } => "PrefetchMessages",
            Request::WarmMessages { .. } => "WarmMessages",
            Request::FetchMessages { .. } => "FetchMessages",
            Request::Send { .. } => "Send",
            Request::SendLocal { .. } => "SendLocal",
            Request::SendVoice { .. } => "SendVoice",
            Request::Edit { .. } => "Edit",
            Request::Delete { .. } => "Delete",
            Request::Ack { .. } => "Ack",
            Request::Save { .. } => "Save",
            Request::GuildSettings { .. } => "GuildSettings",
            Request::DmSettings { .. } => "DmSettings",
            Request::Rest { .. } => "Rest",
            Request::RestWithCaptcha { .. } => "RestWithCaptcha",
            Request::RestWithContext { .. } => "RestWithContext",
            Request::SoundboardSounds { .. } => "SoundboardSounds",
            Request::GuildMembers { .. } => "GuildMembers",
            Request::SaveTo { .. } => "SaveTo",
            Request::DownloadAll { .. } => "DownloadAll",
            Request::BearerGet { .. } => "BearerGet",
            Request::Interaction { .. } => "Interaction",
            Request::Pin { .. } => "Pin",
            Request::Subscribe { .. } => "Subscribe",
            Request::ForumUnreads { .. } => "ForumUnreads",
            Request::Image { .. } => "Image",
            Request::Sprite { .. } => "Sprite",
            Request::EmojiSheet => "EmojiSheet",
            Request::EmojiCells(_) => "EmojiCells",
            Request::EmojiButtonSprites => "EmojiButtonSprites",
        }
    }

    /// Inert mode is default-deny: only reads and subscriptions pass. No wildcard arm, so a new variant must be
    /// classified here before the crate compiles.
    pub(crate) fn inert(&self) -> Inert {
        match self {
            Request::Fetch { .. }
            | Request::FetchCdn { .. }
            | Request::FetchPublicJson { .. }
            | Request::FriendCloud { .. }
            | Request::FetchZip { .. }
            | Request::GifProvider { .. }
            | Request::PluginFetchBytes { .. }
            | Request::PluginFontLoad { .. }
            | Request::PluginRichPresenceHttp { .. }
            | Request::PluginTosuOnce { .. }
            | Request::PluginLineStickerFetch { .. }
            | Request::PluginLyricsFetch { .. }
            | Request::PluginTidalCommand { .. }
            | Request::PluginSekaiFontLoad { .. }
            | Request::PluginSongSpotlightResolve { .. }
            | Request::PluginSongSpotlightRender { .. }
            | Request::PluginSongSpotlightValidate { .. }
            | Request::PluginTranslate { .. }
            | Request::PluginTranslateExt { .. }
            | Request::ResolveRedirect { .. }
            | Request::PluginProbeUrl { .. }
            | Request::LoadMessages { .. }
            | Request::PrefetchMessages { .. }
            | Request::WarmMessages { .. }
            | Request::FetchMessages { .. }
            | Request::SoundboardSounds { .. }
            | Request::GuildMembers { .. }
            | Request::BearerGet { .. }
            | Request::Subscribe { .. }
            | Request::ForumUnreads { .. }
            | Request::Image { .. }
            | Request::Sprite { .. }
            | Request::EmojiSheet
            | Request::EmojiCells(_)
            | Request::EmojiButtonSprites => Inert::Allow,
            Request::Rest { method, route, .. }
            | Request::RestWithCaptcha { method, route, .. }
            | Request::RestWithContext { method, route, .. } => {
                // `POST /channels/{id}/post-data` is how the official forum list reads post previews; it changes nothing.
                if method == reqwest::Method::GET
                    || (method == reqwest::Method::POST
                        && route.starts_with("/channels/")
                        && route.ends_with("/post-data"))
                {
                    Inert::Allow
                } else {
                    Inert::Deny
                }
            }
            Request::System(_) => Inert::Allow,
            // Not in the pinned client: a plugin service's reads pass; its writes and the token trade do not.
            Request::PluginService {
                method, exchange, ..
            }
            | Request::PluginRawService {
                method, exchange, ..
            }
            | Request::PluginSongSpotlightHttp {
                method, exchange, ..
            } => {
                if *method == reqwest::Method::GET && !exchange {
                    Inert::Allow
                } else {
                    Inert::Deny
                }
            }
            Request::Spotify(
                crate::spotify::Command::SystemWake | crate::spotify::Command::SetSyncing { .. },
            ) => Inert::Allow,
            Request::Spotify(_)
            | Request::Presence { .. }
            | Request::VoiceState { .. }
            | Request::StreamOp { .. }
            | Request::StreamConnect { .. }
            | Request::VoiceConnect { .. }
            | Request::RestForm { .. }
            | Request::UploadLogs { .. }
            | Request::Schedule { .. }
            | Request::Typing { .. }
            | Request::React { .. }
            | Request::Send { .. }
            | Request::SendLocal { .. }
            | Request::SendVoice { .. }
            // Not in the pinned client: plugin writes (ExpressionManager's new sticker, CustomRPC's external assets).
            | Request::PluginCloneSticker { .. }
            | Request::PluginRpcAssets { .. }
            | Request::PluginClipUpload { .. }
            | Request::QuestActivityComplete { .. }
            | Request::PluginAddAttachments { .. }
            | Request::PluginFileUpload { .. }
            | Request::PluginFileUploadCancel { .. }
            | Request::PluginXSOverlay { .. }
            | Request::Edit { .. }
            | Request::Delete { .. }
            | Request::Ack { .. }
            | Request::Save { .. }
            | Request::GuildSettings { .. }
            | Request::DmSettings { .. }
            | Request::SaveTo { .. }
            | Request::DownloadAll { .. }
            | Request::Interaction { .. }
            | Request::Pin { .. } => Inert::Deny,
            #[cfg(feature = "capture")]
            Request::WebhookDemo { .. } => Inert::Deny,
        }
    }

    /// The method and route for the log line, with every number masked.
    fn inert_route(&self) -> String {
        let (method, route) = match self {
            Request::Rest { method, route, .. }
            | Request::RestWithCaptcha { method, route, .. }
            | Request::RestWithContext { method, route, .. } => {
                (method.as_str(), route.as_str())
            }
            Request::RestForm { route, .. } => ("POST", route.as_str()),
            _ => ("-", "-"),
        };
        let mut masked = String::new();
        let mut digits = false;
        for ch in route.split('?').next().unwrap_or("").chars() {
            if ch.is_ascii_digit() {
                if !digits {
                    masked.push_str(":id");
                }
                digits = true;
            } else {
                digits = false;
                masked.push(ch);
            }
        }
        format!("{method} {masked}")
    }
}

/// The account update (`PATCH /users/@me`, module 631670 `KD`) answers a password change with the account's new
/// token: the official client takes it out of the body before the user record is stored (`delete i.token`) and hands
/// it to the token store. The old token is dead from then on. `None` for every other answer.
pub(crate) fn take_renewed_token(method: &str, route: &str, answer: &mut Value) -> Option<Token> {
    // Module 631670 `KD` for the account edit; module 98207 for the authenticator app (`MFA_ENABLE_SUCCESS`,
    // `MFA_DISABLE_SUCCESS`), whose answers renew the token too.
    let renews = matches!(
        (method, route),
        ("PATCH", "/users/@me")
            | ("POST", "/users/@me/mfa/totp/enable")
            | ("POST", "/users/@me/mfa/totp/disable")
    );
    if !renews {
        return None;
    }
    let token = answer.as_object_mut()?.remove("token")?;
    token
        .as_str()
        .filter(|token| !token.is_empty())
        .map(Token::new)
}

/// Applies inert mode to a request taken from the UI: true when it is refused (logged and counted).
pub(crate) fn inert_refuses(request: &Request, updates: &mpsc::UnboundedSender<Update>) -> bool {
    if !crate::inert::on() {
        return false;
    }
    if request.inert() == Inert::Allow {
        crate::inert::request_allowed();
        return false;
    }
    crate::inert::note(&format!(
        "refused {} {}",
        request.variant(),
        request.inert_route()
    ));
    let key = match request {
        Request::Rest { key, .. }
        | Request::RestWithCaptcha { key, .. }
        | Request::RestWithContext { key, .. } => key.clone(),
        Request::RestForm { key, .. } => Some(key.clone()),
        _ => None,
    };
    if let Some(key) = key {
        let body = json!({"ok": false, "status": 0, "body": null, "refused": true});
        let _ = updates.send(Update::Fetched { key, body });
    }
    // Not in the pinned client: a refused plugin write answers as its failure, so the plugin does not wait on it.
    match request {
        Request::PluginCloneSticker { key, name, .. } => {
            let body = json!({"ok": false, "name": name, "message": null, "refused": true});
            let _ = updates.send(Update::Fetched {
                key: key.clone(),
                body,
            });
        }
        Request::PluginClipUpload { key, path, .. } => {
            let body = json!({"ok": false, "message": null, "path": path, "refused": true});
            let _ = updates.send(Update::Fetched {
                key: key.clone(),
                body,
            });
        }
        Request::QuestActivityComplete { key, quest_id, .. } => {
            let body =
                json!({"ok": false, "quest_id": quest_id, "error": "refused", "refused": true});
            let _ = updates.send(Update::Fetched {
                key: key.clone(),
                body,
            });
        }
        Request::PluginService { key, .. }
        | Request::PluginSongSpotlightHttp { key, .. } => {
            let _ = updates.send(Update::Fetched {
                key: key.clone(),
                body: json!({"ok": false, "status": 0, "body": null, "refused": true}),
            });
        }
        Request::PluginFileUpload {
            batch_id,
            force_send,
            ..
        } => {
            let _ = updates.send(Update::Fetched {
                key: format!("file-upload:done:{batch_id}"),
                body: json!({"ok": false, "cancelled": false, "error": "refused in inert mode", "urls": [], "forceSend": force_send}),
            });
        }
        Request::PluginRpcAssets { key, keys, .. } => {
            let body = Value::Object(
                keys.iter()
                    .map(|asset| (asset.clone(), Value::Null))
                    .collect(),
            );
            let _ = updates.send(Update::Fetched {
                key: key.clone(),
                body,
            });
        }
        _ => {}
    }
    if let Request::Spotify(crate::spotify::Command::Perform { request, .. }) = request {
        let _ = updates.send(Update::SpotifyReply {
            request: *request,
            reply: crate::spotify::Reply::Refused,
        });
    }
    // A send the view shows as a row ends as a failed message, as one whose request never got an answer does.
    if let Request::SendLocal { nonce, channel, .. } = request {
        let _ = updates.send(Update::SendResult {
            channel: *channel,
            nonce: nonce.clone(),
            outcome: crate::send_policy::Outcome::Failed(crate::send_policy::Failure::refused()),
        });
    }
    true
}

/// A harness run (the `capture` feature, or `--capture`) never writes to the account by accident: such a request is
/// refused here, whatever the caller checked, unless the run says `CLOUDCORD_ALLOW_ACCOUNT_WRITE=1`. A settings write
/// with no settings in it is refused in every build: the server would replace the whole message with nothing.
fn account_write_refused(
    capture: bool,
    allowed: bool,
    method: &reqwest::Method,
    route: &str,
    body: Option<&Value>,
) -> bool {
    if method == reqwest::Method::GET {
        return false;
    }
    let empty_settings = route.starts_with("/users/@me/settings-proto/")
        && body.is_some_and(|body| body["settings"].as_str().is_some_and(str::is_empty));
    empty_settings || (capture && !allowed && account_route(route))
}

/// A harness run never rings anyone's device: `POST /channels/<id>/call/ring` and `.../call/stop-ringing` are
/// refused here, whatever the caller checked, unless the environment says `CLOUDCORD_ALLOW_RING=1`.
fn ring_refused(capture: bool, allowed: bool, method: &reqwest::Method, route: &str) -> bool {
    if !capture || allowed || method == reqwest::Method::GET {
        return false;
    }
    let path = route.split('?').next().unwrap_or(route);
    path.ends_with("/call/ring") || path.ends_with("/call/stop-ringing")
}

fn refuses_ring(method: &reqwest::Method, route: &str) -> bool {
    let allowed = std::env::var("CLOUDCORD_ALLOW_RING").as_deref() == Ok("1");
    ring_refused(crate::storage::is_capture_run(), allowed, method, route)
}

/// Whether a harness run refuses this request: an account write, with no override.
#[cfg(test)]
pub(crate) fn refuses_in_capture(method: &reqwest::Method, route: &str) -> bool {
    account_write_refused(true, false, method, route, None)
}

fn refuses_account_write(method: &reqwest::Method, route: &str, body: Option<&Value>) -> bool {
    let allowed = std::env::var("CLOUDCORD_ALLOW_ACCOUNT_WRITE").as_deref() == Ok("1");
    account_write_refused(
        crate::storage::is_capture_run(),
        allowed,
        method,
        route,
        body,
    )
}
/// The picker's unicode emoji sheet (module 617057): 40px cells, 42 to a row, drawn at 1680 by 1560.
const EMOJI_SHEET: &str = "https://cdn.discordapp.com/assets/content/c357d57faac49918709981e6fb30e526fa62b6d440f99fd8bd2b88f0542ad6c5.png";
/// Emoji with skin tones come from their own sheet (`spritesheet--40.png`, module 125371), 10 to a row
/// (`DiversityPerRow`, module 307731).
const DIVERSITY_SHEET: &str = "https://cdn.discordapp.com/assets/content/2f1adbbeee210ebdfaf92e6cdb29be32af98df2f576a85c6f18515eecb49a628.png";
const SHEET_COLUMNS: u32 = 42;
const DIVERSITY_COLUMNS: u32 = 10;
const SHEET_CELL: u32 = 40;

fn sheet_cell_size(width: u32, columns: u32) -> u32 {
    let scale = f64::from(width) / f64::from(columns * SHEET_CELL);
    (f64::from(SHEET_CELL) * scale).round() as u32
}

fn sheet_cell_count(width: u32, height: u32, count: u32, columns: u32, size: u32) -> u32 {
    if size == 0 || columns == 0 {
        return 0;
    }
    let mut actual = 0u32;
    for index in 0..count {
        let (column, row) = (index % columns, index / columns);
        let (x, y) = (column * size, row * size);
        if x + size > width || y + size > height {
            break;
        }
        actual += 1;
    }
    actual
}

fn copy_cell_rgba(src: &[u8], src_width: u32, x: u32, y: u32, size: u32, dst: &mut Vec<u8>) {
    dst.clear();
    let stride = src_width as usize * 4;
    let row_bytes = size as usize * 4;
    let col_offset = x as usize * 4;
    for dy in 0..size as usize {
        let start = (y as usize + dy) * stride + col_offset;
        dst.extend_from_slice(&src[start..start + row_bytes]);
    }
}

/// Every cell of a sheet as a PNG under `<prefix>:<index>`, at the sheet's own resolution.
/// Used for the 77-cell colored emoji button sprite and when disk cell packs are disabled.
fn sheet_cells(
    sheet: &[u8],
    count: u32,
    columns: u32,
    prefix: &str,
) -> image::ImageResult<Vec<(String, Vec<u8>)>> {
    let mut out = Vec::with_capacity(count as usize);
    let mut cell_rgba = Vec::new();
    let mut keep = |index: u32, size: u32, rgba: &[u8]| -> image::ImageResult<()> {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::write_buffer_with_format(
            &mut bytes,
            rgba,
            size,
            size,
            image::ExtendedColorType::Rgba8,
            image::ImageFormat::Png,
        )?;
        let mut bytes = bytes.into_inner();
        bytes.shrink_to_fit();
        out.push((format!("{prefix}:{index}"), bytes));
        Ok(())
    };
    if let Some(mut rows) = SheetRows::new(sheet) {
        let (width, height) = (rows.width, rows.height);
        let size = sheet_cell_size(width, columns);
        let actual = sheet_cell_count(width, height, count, columns, size);
        let mut band = Vec::with_capacity(width as usize * size as usize * 4);
        cell_rgba.reserve(size as usize * size as usize * 4);
        let mut loaded_row: Option<u32> = None;
        for index in 0..actual {
            let (column, row) = (index % columns, index / columns);
            let x = column * size;
            if loaded_row != Some(row) {
                rows.fill_next_band(size, &mut band)?;
                loaded_row = Some(row);
            }
            copy_cell_rgba(&band, width, x, 0, size, &mut cell_rgba);
            keep(index, size, &cell_rgba)?;
        }
        return Ok(out);
    }
    let sheet = image::load_from_memory_with_format(sheet, image::ImageFormat::Png)?.to_rgba8();
    let (width, height) = (sheet.width(), sheet.height());
    let size = sheet_cell_size(width, columns);
    let actual = sheet_cell_count(width, height, count, columns, size);
    cell_rgba.reserve(size as usize * size as usize * 4);
    for index in 0..actual {
        let (column, row) = (index % columns, index / columns);
        let (x, y) = (column * size, row * size);
        copy_cell_rgba(sheet.as_raw(), width, x, y, size, &mut cell_rgba);
        keep(index, size, &cell_rgba)?;
    }
    Ok(out)
}

/// A PNG read from the top a band of rows at a time, as RGBA: the pixels `image` decodes it to (`png` with the
/// `EXPAND` transformation, then RGB given an opaque alpha). Only 8-bit RGB and RGBA output that is not interlaced is
/// read this way; anything else is decoded whole.
struct SheetRows<'a> {
    reader: png::Reader<std::io::Cursor<&'a [u8]>>,
    width: u32,
    height: u32,
    alpha: bool,
}

impl<'a> SheetRows<'a> {
    fn new(bytes: &'a [u8]) -> Option<Self> {
        let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
        decoder.set_transformations(png::Transformations::EXPAND);
        let reader = decoder.read_info().ok()?;
        let (width, height) = (reader.info().width, reader.info().height);
        let alpha = match reader.output_color_type() {
            (png::ColorType::Rgba, png::BitDepth::Eight) => true,
            (png::ColorType::Rgb, png::BitDepth::Eight) => false,
            _ => return None,
        };
        if reader.info().interlaced {
            return None;
        }
        Some(Self {
            reader,
            width,
            height,
            alpha,
        })
    }

    /// Reads the next `rows` rows of the picture as RGBA8 into `band`, reusing its allocation.
    fn fill_next_band(&mut self, rows: u32, band: &mut Vec<u8>) -> image::ImageResult<()> {
        fn decoding(
            error: impl Into<Box<dyn std::error::Error + Send + Sync>>,
        ) -> image::ImageError {
            image::ImageError::Decoding(image::error::DecodingError::new(
                image::error::ImageFormatHint::Exact(image::ImageFormat::Png),
                error,
            ))
        }
        let expected_row = self.width as usize * if self.alpha { 4 } else { 3 };
        let expected_band = self.width as usize * rows as usize * 4;
        band.clear();
        if band.capacity() < expected_band {
            band.reserve(expected_band - band.len());
        }
        for _ in 0..rows {
            let row = self
                .reader
                .next_row()
                .map_err(decoding)?
                .ok_or_else(|| decoding("the picture ended before its rows"))?;
            let data = row.data();
            if data.len() != expected_row {
                return Err(decoding("a row is shorter than the picture"));
            }
            if self.alpha {
                band.extend_from_slice(data);
            } else {
                for pixel in data.as_chunks::<3>().0 {
                    band.extend_from_slice(&[pixel[0], pixel[1], pixel[2], 255]);
                }
            }
        }
        if band.len() != expected_band {
            return Err(decoding("a band is shorter than the picture"));
        }
        Ok(())
    }
}

/// Indexed streaming emoji cell pack kept beside the raw sheet in `img-cache`:
/// `[magic: 8 ("GVCELLS2")][cell_w: u32 LE][cell_h: u32 LE][count: u32 LE]`
/// followed by `count` entries `[offset: u64 LE][compressed_len: u32 LE]`
/// followed by contiguous zstd frames, each compressing one raw top-down `RGBA8` cell.
const CELL_PACK_MAGIC: &[u8; 8] = b"GVCELLS2";
const CELL_PACK_HEADER_LEN: usize = 20;
const CELL_PACK_ENTRY_LEN: usize = 12;
const CELL_PACK_MAX_COUNT: u32 = 1 << 16;
const CELL_PACK_MAX_DIM: u32 = 1024;
const CELL_PACK_MAX_RAW_BYTES: usize = 4 * 1024 * 1024;
const CELL_PACK_ZSTD_LEVEL: i32 = 3;
const CELL_PACK_BUF_BYTES: usize = 64 * 1024;

const BMP_FILE_HEADER_LEN: usize = 14;
const BMP_V4_HEADER_LEN: usize = 108;
const BMP_HEADER_LEN: usize = BMP_FILE_HEADER_LEN + BMP_V4_HEADER_LEN;

/// Compact offset table for one `GVCELLS2` file (exact 12 bytes per cell, no struct padding).
#[derive(Clone, Debug, PartialEq, Eq)]
struct CellPackTable {
    cell_w: u32,
    cell_h: u32,
    file_len: u64,
    offsets: Vec<u64>,
    lens: Vec<u32>,
}

impl CellPackTable {
    fn entry(&self, index: u32) -> Option<(u64, u32)> {
        let ix = index as usize;
        Some((*self.offsets.get(ix)?, *self.lens.get(ix)?))
    }

    fn raw_cell_len(&self) -> usize {
        self.cell_w as usize * self.cell_h as usize * 4
    }
}

struct CellPackIndex {
    path: std::path::PathBuf,
    generation: u64,
    table: CellPackTable,
}

struct EmojiCellPacks {
    next_generation: u64,
    sprite: Option<Arc<CellPackIndex>>,
    dsprite: Option<Arc<CellPackIndex>>,
}

impl EmojiCellPacks {
    const fn new() -> Self {
        Self {
            next_generation: 1,
            sprite: None,
            dsprite: None,
        }
    }

    fn slot(&self, diversity: bool) -> &Option<Arc<CellPackIndex>> {
        if diversity {
            &self.dsprite
        } else {
            &self.sprite
        }
    }

    fn slot_mut(&mut self, diversity: bool) -> &mut Option<Arc<CellPackIndex>> {
        if diversity {
            &mut self.dsprite
        } else {
            &mut self.sprite
        }
    }
}

/// Serializes `Request::EmojiSheet` builds so only one sheet streams at a time.
static EMOJI_SHEET_BUILD: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
/// Compact offset tables (~23 KiB total for both sheets) held while packs are indexed.
static EMOJI_CELL_PACKS: std::sync::Mutex<EmojiCellPacks> =
    std::sync::Mutex::new(EmojiCellPacks::new());

fn get_emoji_pack(diversity: bool) -> Option<Arc<CellPackIndex>> {
    EMOJI_CELL_PACKS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .slot(diversity)
        .clone()
}

fn store_emoji_pack(diversity: bool, path: std::path::PathBuf, table: CellPackTable) {
    let mut packs = EMOJI_CELL_PACKS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let generation = packs.next_generation;
    packs.next_generation = packs.next_generation.wrapping_add(1).max(1);
    *packs.slot_mut(diversity) = Some(Arc::new(CellPackIndex {
        path,
        generation,
        table,
    }));
}

/// Clears the cached pack index if it still matches `generation`.
/// Returns `true` if that generation was cleared (or was already absent).
fn invalidate_emoji_pack(diversity: bool, generation: u64) -> bool {
    let mut packs = EMOJI_CELL_PACKS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let slot = packs.slot_mut(diversity);
    match slot {
        Some(existing) if existing.generation == generation => {
            *slot = None;
            true
        }
        None => true,
        Some(_) => false,
    }
}

/// The name the `GVCELLS2` pack of `url`'s cells is kept under in `img-cache`.
fn cell_pack_url(url: &str, count: u32, columns: u32, prefix: &str) -> String {
    format!("{url}?cells2={prefix}-{count}-{columns}")
}

/// Legacy `GVCELLS1` pack URL removed when opening or building a `GVCELLS2` pack.
fn legacy_cell_pack_url(url: &str, count: u32, columns: u32, prefix: &str) -> String {
    format!("{url}?cells={prefix}-{count}-{columns}")
}

fn parse_cell_key(key: &str) -> Option<(bool, u32)> {
    if let Some(rest) = key.strip_prefix("sprite:") {
        Some((false, rest.parse().ok()?))
    } else if let Some(rest) = key.strip_prefix("dsprite:") {
        Some((true, rest.parse().ok()?))
    } else {
        None
    }
}

fn write_pack_header_and_table<W: std::io::Write>(
    out: &mut W,
    cell_w: u32,
    cell_h: u32,
    offsets: &[u64],
    lens: &[u32],
) -> std::io::Result<()> {
    out.write_all(CELL_PACK_MAGIC)?;
    out.write_all(&cell_w.to_le_bytes())?;
    out.write_all(&cell_h.to_le_bytes())?;
    out.write_all(&(offsets.len() as u32).to_le_bytes())?;
    for (&offset, &clen) in offsets.iter().zip(lens.iter()) {
        out.write_all(&offset.to_le_bytes())?;
        out.write_all(&clen.to_le_bytes())?;
    }
    Ok(())
}

/// Streams a PNG sprite sheet one row band at a time directly into a `GVCELLS2` pack, reusing a
/// single band buffer, a single RGBA cell scratch buffer, a single zstd compressor, and a single
/// compressed output buffer (zero PNG re-encodes, zero per-cell reallocations).
fn write_sheet_cell_pack<W: std::io::Write + std::io::Seek>(
    sheet: &[u8],
    count: u32,
    columns: u32,
    writer: &mut W,
) -> image::ImageResult<(u64, CellPackTable)> {
    use std::io::{Seek as _, SeekFrom, Write as _};

    fn write_cells<W: std::io::Write + std::io::Seek>(
        size: u32,
        actual: u32,
        writer: &mut W,
        mut fill_cell: impl FnMut(u32, &mut Vec<u8>) -> image::ImageResult<()>,
    ) -> image::ImageResult<(u64, CellPackTable)> {
        let mut out = std::io::BufWriter::with_capacity(CELL_PACK_BUF_BYTES, writer);
        let data_start =
            CELL_PACK_HEADER_LEN as u64 + u64::from(actual) * CELL_PACK_ENTRY_LEN as u64;
        // Write zeroed header + offset table placeholder so cells stream sequentially.
        out.write_all(&[0u8; CELL_PACK_HEADER_LEN])?;
        let zero_entry = [0u8; CELL_PACK_ENTRY_LEN];
        for _ in 0..actual {
            out.write_all(&zero_entry)?;
        }

        let mut offsets = Vec::with_capacity(actual as usize);
        let mut lens = Vec::with_capacity(actual as usize);
        let mut cursor = data_start;

        if actual > 0 {
            let raw_len = size as usize * size as usize * 4;
            let mut cell_rgba = Vec::with_capacity(raw_len);
            let mut compressed = vec![0u8; zstd::zstd_safe::compress_bound(raw_len)];
            let mut compressor = zstd::bulk::Compressor::new(CELL_PACK_ZSTD_LEVEL)?;
            for index in 0..actual {
                fill_cell(index, &mut cell_rgba)?;
                let written = compressor.compress_to_buffer(&cell_rgba, &mut compressed)?;
                let clen = u32::try_from(written).map_err(|_| {
                    std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "compressed cell too large",
                    )
                })?;
                out.write_all(&compressed[..written])?;
                offsets.push(cursor);
                lens.push(clen);
                cursor += u64::from(clen);
            }
        }

        out.seek(SeekFrom::Start(0))?;
        write_pack_header_and_table(&mut out, size, size, &offsets, &lens)?;
        out.flush()?;
        Ok((
            cursor,
            CellPackTable {
                cell_w: size,
                cell_h: size,
                file_len: cursor,
                offsets,
                lens,
            },
        ))
    }

    if let Some(mut rows) = SheetRows::new(sheet) {
        let (width, height) = (rows.width, rows.height);
        let size = sheet_cell_size(width, columns);
        let actual = sheet_cell_count(width, height, count, columns, size);
        let mut band = if actual > 0 {
            Vec::with_capacity(width as usize * size as usize * 4)
        } else {
            Vec::new()
        };
        let mut loaded_row: Option<u32> = None;
        return write_cells(size, actual, writer, |index, cell_rgba| {
            let (column, row) = (index % columns, index / columns);
            let x = column * size;
            if loaded_row != Some(row) {
                rows.fill_next_band(size, &mut band)?;
                loaded_row = Some(row);
            }
            copy_cell_rgba(&band, width, x, 0, size, cell_rgba);
            Ok(())
        });
    }

    let decoded = image::load_from_memory_with_format(sheet, image::ImageFormat::Png)?.to_rgba8();
    let (width, height) = (decoded.width(), decoded.height());
    let size = sheet_cell_size(width, columns);
    let actual = sheet_cell_count(width, height, count, columns, size);
    write_cells(size, actual, writer, |index, cell_rgba| {
        let (column, row) = (index % columns, index / columns);
        copy_cell_rgba(
            decoded.as_raw(),
            width,
            column * size,
            row * size,
            size,
            cell_rgba,
        );
        Ok(())
    })
}

/// Validates and reads the header and offset table of a `GVCELLS2` pack without reading cell data.
fn read_cell_pack_table<R: std::io::Read + std::io::Seek>(
    reader: &mut R,
    file_len: u64,
) -> Option<CellPackTable> {
    if file_len < CELL_PACK_HEADER_LEN as u64 {
        return None;
    }
    reader.seek(std::io::SeekFrom::Start(0)).ok()?;
    let mut header = [0u8; CELL_PACK_HEADER_LEN];
    reader.read_exact(&mut header).ok()?;
    if &header[..8] != CELL_PACK_MAGIC {
        return None;
    }
    let cell_w = u32::from_le_bytes(header[8..12].try_into().ok()?);
    let cell_h = u32::from_le_bytes(header[12..16].try_into().ok()?);
    let count = u32::from_le_bytes(header[16..20].try_into().ok()?);
    if count > CELL_PACK_MAX_COUNT {
        return None;
    }
    if count > 0 {
        if cell_w == 0 || cell_h == 0 || cell_w > CELL_PACK_MAX_DIM || cell_h > CELL_PACK_MAX_DIM {
            return None;
        }
        let raw_len = (cell_w as usize)
            .checked_mul(cell_h as usize)?
            .checked_mul(4)?;
        if raw_len > CELL_PACK_MAX_RAW_BYTES {
            return None;
        }
    }
    let table_bytes = u64::from(count).checked_mul(CELL_PACK_ENTRY_LEN as u64)?;
    let data_start = (CELL_PACK_HEADER_LEN as u64).checked_add(table_bytes)?;
    if file_len < data_start {
        return None;
    }
    let mut raw_table = vec![0u8; table_bytes as usize];
    reader.read_exact(&mut raw_table).ok()?;
    let mut offsets = Vec::with_capacity(count as usize);
    let mut lens = Vec::with_capacity(count as usize);
    let mut cursor = data_start;
    for chunk in raw_table.as_chunks::<CELL_PACK_ENTRY_LEN>().0 {
        let offset = u64::from_le_bytes(chunk[0..8].try_into().ok()?);
        let clen = u32::from_le_bytes(chunk[8..12].try_into().ok()?);
        if offset != cursor || clen == 0 {
            return None;
        }
        cursor = offset.checked_add(u64::from(clen))?;
        if cursor > file_len {
            return None;
        }
        offsets.push(offset);
        lens.push(clen);
    }
    if cursor != file_len {
        return None;
    }
    Some(CellPackTable {
        cell_w,
        cell_h,
        file_len,
        offsets,
        lens,
    })
}

fn open_cell_pack_table(path: &std::path::Path) -> Option<CellPackTable> {
    let mut file = std::fs::File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    read_cell_pack_table(&mut file, meta.len())
}

/// Wraps row-major top-down `RGBA8` pixels in an uncompressed 32-bit `BITMAPV4HEADER` BGRA BMP
/// with an exact-size allocation (zero encoder state, zero reallocation, full alpha preserved).
fn encode_rgba_bmp(rgba: &[u8], width: u32, height: u32) -> Vec<u8> {
    let pixel_bytes = rgba.len();
    debug_assert_eq!(pixel_bytes, width as usize * height as usize * 4);
    let file_size = (BMP_HEADER_LEN + pixel_bytes) as u32;
    let mut out = Vec::with_capacity(BMP_HEADER_LEN + pixel_bytes);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&file_size.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(BMP_HEADER_LEN as u32).to_le_bytes());
    out.extend_from_slice(&(BMP_V4_HEADER_LEN as u32).to_le_bytes());
    out.extend_from_slice(&(width as i32).to_le_bytes());
    out.extend_from_slice(&(-(height as i32)).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&3u32.to_le_bytes()); // BI_BITFIELDS
    out.extend_from_slice(&(pixel_bytes as u32).to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0x00FF_0000u32.to_le_bytes()); // red
    out.extend_from_slice(&0x0000_FF00u32.to_le_bytes()); // green
    out.extend_from_slice(&0x0000_00FFu32.to_le_bytes()); // blue
    out.extend_from_slice(&0xFF00_0000u32.to_le_bytes()); // alpha
    out.extend_from_slice(&0x7352_4742u32.to_le_bytes()); // LCS_sRGB
    out.extend_from_slice(&[0u8; 48]);
    debug_assert_eq!(out.len(), BMP_HEADER_LEN);
    for px in rgba.as_chunks::<4>().0 {
        out.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PackReadOutcome {
    Ok,
    Stale,
    Corrupt,
}

/// Reads and decompresses only `indices` from an open `GVCELLS2` stream using a single reused
/// zstd decompressor and scratch buffers, emitting exact-size 32-bit BGRA BMP payloads.
fn read_pack_cells_from<R: std::io::Read + std::io::Seek>(
    reader: &mut R,
    table: &CellPackTable,
    indices: &mut Vec<u32>,
    prefix: &str,
    out: &mut Vec<(String, Vec<u8>)>,
) -> PackReadOutcome {
    indices.sort_unstable();
    indices.dedup();
    if indices.is_empty() {
        return PackReadOutcome::Ok;
    }
    let raw_len = table.raw_cell_len();
    let Ok(mut decompressor) = zstd::bulk::Decompressor::new() else {
        return PackReadOutcome::Stale;
    };
    let mut compressed = Vec::new();
    let mut rgba = vec![0u8; raw_len];
    let mut current_pos: Option<u64> = None;
    for &idx in indices.iter() {
        let Some((offset, clen)) = table.entry(idx) else {
            continue;
        };
        if current_pos != Some(offset) && reader.seek(std::io::SeekFrom::Start(offset)).is_err() {
            return PackReadOutcome::Stale;
        }
        compressed.resize(clen as usize, 0);
        if reader.read_exact(&mut compressed).is_err() {
            return PackReadOutcome::Corrupt;
        }
        current_pos = Some(offset + u64::from(clen));
        match decompressor.decompress_to_buffer(&compressed, &mut rgba) {
            Ok(n) if n == raw_len => {
                out.push((
                    format!("{prefix}:{idx}"),
                    encode_rgba_bmp(&rgba, table.cell_w, table.cell_h),
                ));
            }
            _ => return PackReadOutcome::Corrupt,
        }
    }
    PackReadOutcome::Ok
}

fn read_pack_cells_batch(
    diversity: bool,
    prefix: &str,
    indices: &mut Vec<u32>,
    out: &mut Vec<(String, Vec<u8>)>,
) -> bool {
    if indices.is_empty() {
        return false;
    }
    for _ in 0..2 {
        let Some(index) = get_emoji_pack(diversity) else {
            return keeps_cell_packs();
        };
        let outcome = match std::fs::File::open(&index.path) {
            Ok(mut file) => match file.metadata() {
                Ok(meta) if meta.is_file() && meta.len() == index.table.file_len => {
                    read_pack_cells_from(&mut file, &index.table, indices, prefix, out)
                }
                _ => PackReadOutcome::Stale,
            },
            Err(_) => PackReadOutcome::Stale,
        };
        match outcome {
            PackReadOutcome::Ok => return false,
            PackReadOutcome::Corrupt => {
                let _ = std::fs::remove_file(&index.path);
                if invalidate_emoji_pack(diversity, index.generation) {
                    return true;
                }
            }
            PackReadOutcome::Stale => {
                if invalidate_emoji_pack(diversity, index.generation) {
                    return true;
                }
            }
        }
    }
    true
}

/// Whether the sheets' cells are kept as a pack on disk, beside the disk cache the sheets themselves are read from (a
/// perf run can measure without it: `CLOUDCORD_PERF_LEGACY=cells`).
pub(crate) fn keeps_cell_packs() -> bool {
    #[cfg(feature = "capture")]
    if crate::perf::legacy("cells") {
        return false;
    }
    crate::ui::start_cache::enabled()
}

/// The two emoji sheets of the picker: address, cells, cells to a row and key prefix.
fn emoji_sheets() -> [(&'static str, u32, u32, &'static str); 2] {
    let count = |diversity: bool| {
        dc_tokens::emoji_data::EMOJIS
            .iter()
            .filter(|emoji| emoji.has_diversity == diversity)
            .filter_map(|emoji| emoji.sprite)
            .max()
            .map_or(0, |last| u32::from(last) + 1)
    };
    [
        (EMOJI_SHEET, count(false), SHEET_COLUMNS, "sprite"),
        (DIVERSITY_SHEET, count(true), DIVERSITY_COLUMNS, "dsprite"),
    ]
}

fn emoji_cell_packs_present_with(has_file: impl Fn(&str) -> bool) -> bool {
    emoji_sheets()
        .iter()
        .all(|(url, count, columns, prefix)| has_file(&cell_pack_url(url, *count, *columns, prefix)))
}

/// Whether both emoji sheets' `GVCELLS2` packs are currently on disk, so loaded visible cells can be dropped after
/// `CELLS_IDLE_MS` and read back on demand without the network. Checked live against disk (two `stat` calls when idle
/// cells exist) so pruned packs are noticed immediately.
pub(crate) fn emoji_cell_packs_kept() -> bool {
    keeps_cell_packs() && emoji_cell_packs_present_with(crate::ui::shop::art_cache::has_raw)
}

/// The composer's emoji button is one cell of this mask sprite, at -180px -36px in a 360x72 layout, 18px square.
const EMOJI_SPRITE: &str = "https://discordapp.com/assets/decf85f79e02d276.png";
/// `spriteColored_SjG8Ug` (module 346089): the same 20 by 4 layout in color.
const EMOJI_SPRITE_COLORED: &str = "https://discordapp.com/assets/1b05b930a77fbff9.png";

/// A reaction's request (module 649963): `BB` puts the account's own on `REACTION` (`.../reactions/{emoji}/@me`)
/// with `location` and `type`; `et` deletes on `REACTION_WITH_TYPE` (`.../reactions/{emoji}/{type}/{user}`, `@me` for
/// the account's own) with `location` and `burst`.
pub(crate) fn reaction_request(
    channel: u64,
    message: u64,
    emoji: &str,
    add: bool,
    location: &str,
    burst: bool,
    user: Option<u64>,
) -> (reqwest::Method, String) {
    let base = format!(
        "/channels/{channel}/messages/{message}/reactions/{}",
        percent_encode(emoji)
    );
    if add {
        (
            reqwest::Method::PUT,
            format!(
                "{base}/@me?location={}&type={}",
                percent_encode(location),
                u8::from(burst)
            ),
        )
    } else {
        let user = user.map_or_else(|| "@me".to_owned(), |user| user.to_string());
        (
            reqwest::Method::DELETE,
            format!(
                "{base}/{}/{user}?location={}&burst={burst}",
                u8::from(burst),
                percent_encode(location)
            ),
        )
    }
}

pub(crate) const BOOKMARKS_ROUTE: &str = "/users/@me/saved-messages/bookmarks?limit=25";

fn bookmark_cursor(page: &Value) -> Option<String> {
    if page["has_more"] != true {
        return None;
    }
    let last = page["results"].as_array()?.last()?;
    Some(percent_encode(last["save_data"]["saved_at"].as_str()?))
}

fn percent_encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~' | b':') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// The body the official client posts, field for field (`TRAFFIC`).
/// The cloud upload of module 48325: for each file, `POST /channels/{id}/attachments` with
/// `{files: [{filename, file_size, id, is_clip}]}` for a signed URL, then a PUT of the bytes there. The message then
/// names each upload (`OW` in module 292348): `{id, filename, uploaded_filename}`, ids counting from 0.
async fn upload_all(
    client: &dc_http::Client,
    channel: u64,
    files: &[Upload],
) -> Result<Vec<Value>, String> {
    let mut attachments = Vec::new();
    for (index, file) in files.iter().enumerate() {
        let bytes = std::fs::read(&file.path).map_err(|error| error.to_string())?;
        let filename = file.filename();
        let request = json!({"files": [{
            "filename": filename,
            "file_size": bytes.len(),
            "id": (index + 1).to_string(),
            "is_clip": false,
        }]});
        let granted = client
            .post(&format!("/channels/{channel}/attachments"), &request)
            .await
            .map_err(|error| error.to_string())?;
        let slot = &granted["attachments"][0];
        let (Some(url), Some(uploaded)) = (
            slot["upload_url"].as_str(),
            slot["upload_filename"].as_str(),
        ) else {
            return Err("no upload url".to_owned());
        };
        client
            .put_upload(url, bytes)
            .await
            .map_err(|error| error.to_string())?;
        attachments.push(attachment_entry(
            index,
            &filename,
            uploaded,
            file.description.as_deref(),
        ));
    }
    Ok(attachments)
}

/// The request of `Request::Schedule`: the uploads, then the create (`pr`/`_sendMessage` of modules 151282 and 138399).
/// The outcome is `Request::Rest`'s report shape; a harness run refuses it unless the run allows account writes.
async fn schedule_message(
    client: &dc_http::Client,
    channel: u64,
    content: &str,
    files: &[Upload],
    reply: Option<(Option<u64>, u64, bool)>,
    sticker_ids: &[u64],
    timestamp: &str,
) -> Value {
    const ROUTE: &str = "/users/@me/scheduled-messages";
    let (message_reference, allowed_mentions) = match reply {
        Some((guild, message, ping)) => {
            let mut reference =
                json!({"channel_id": channel.to_string(), "message_id": message.to_string()});
            if let Some(guild) = guild {
                reference["guild_id"] = json!(guild.to_string());
            }
            (
                Some(reference),
                Some(json!({"parse": ["users", "roles", "everyone"], "replied_user": ping})),
            )
        }
        None => (None, None),
    };
    // `_sendMessage` takes `@silent` off before it schedules too (module 677413).
    let (silent, content) = dc_state::split_silent_prefix(content);
    let build = |attachments: Vec<Value>| {
        dc_state::scheduled_message::create_body(dc_state::scheduled_message::CreateRequest {
            channel,
            content,
            scheduled_timestamp: timestamp,
            flags: silent.then_some(dc_state::SUPPRESS_NOTIFICATIONS_FLAG),
            message_reference: message_reference.clone(),
            allowed_mentions: allowed_mentions.clone(),
            sticker_ids,
            attachments,
        })
    };
    if refuses_account_write(&reqwest::Method::POST, ROUTE, Some(&build(Vec::new()))) {
        warn!("account write refused in this run");
        return json!({"ok": false, "status": 0, "body": null, "refused": true});
    }
    let attachments = if files.is_empty() {
        Vec::new()
    } else {
        match upload_all(client, channel, files).await {
            Ok(attachments) => attachments,
            Err(error) => {
                warn!("upload failed: {error}");
                return json!({"ok": false, "status": 0, "body": {"message": error}});
            }
        }
    };
    match client.post(ROUTE, &build(attachments)).await {
        Ok(value) => json!({"ok": true, "status": 200, "body": value}),
        Err(dc_http::Error::Status { status, body, .. }) => {
            warn!("{ROUTE} failed: {status}");
            json!({"ok": false, "status": status.as_u16(), "body": body})
        }
        Err(error) => {
            warn!("{ROUTE} failed: {error}");
            json!({"ok": false, "status": 0, "body": null})
        }
    }
}

/// The name a voice message's file goes by. The desktop client's native recorder names its file; the name is not in
/// The type of a voice message's file: the desktop recorder's `.ogg` file is made a `File` of `audio/ogg`
/// (module 198620).
pub(crate) const VOICE_CONTENT_TYPE: &str = "audio/ogg";

/// `POST /channels/{id}/attachments` of a voice message: `getUploadPayload` (module 122924) for the recording, a
/// `File` named [`VOICE_FILENAME`] of type [`VOICE_CONTENT_TYPE`], no clip.
pub(crate) fn voice_upload_request(file_size: usize) -> Value {
    json!({"files": [{
        "filename": VOICE_FILENAME,
        "file_size": file_size,
        "id": "1",
        "is_clip": false,
        "original_content_type": VOICE_CONTENT_TYPE,
    }]})
}

/// The message of a voice message once its file is uploaded: `em` in module 841817 (`content: ""`,
/// `flags: IS_VOICE_MESSAGE`) with the attachment entry of `OW` in module 292348, `duration_secs` and `waveform`
/// included.
pub(crate) fn voice_message_body(
    channel: u64,
    uploaded: &str,
    duration_secs: f64,
    waveform: &str,
    reply: Option<(Option<u64>, u64, bool)>,
    extra_flags: u64,
) -> Value {
    let mut entry = attachment_entry(0, VOICE_FILENAME, uploaded, None);
    entry["duration_secs"] = json!(duration_secs);
    entry["waveform"] = json!(waveform);
    let mut body = send_body(channel, "", reply);
    body["flags"] = json!(dc_state::VOICE_MESSAGE_FLAG | extra_flags);
    body["attachments"] = json!([entry]);
    body
}

/// the snapshot, this is the name the message list shows for the file.
pub(crate) const VOICE_FILENAME: &str = "voice-message.ogg";

/// The upload and the message of `Request::SendVoice`: the cloud upload of module 48325 for one file, then the message
/// the way `em` in module 841817 sends it (`content: ""`, `flags: IS_VOICE_MESSAGE`), its attachment entry from `OW`
/// in module 292348 with `duration_secs` and `waveform`.
async fn send_voice(
    client: &dc_http::Client,
    channel: u64,
    file: Vec<u8>,
    duration_secs: f64,
    waveform: &str,
    reply: Option<(Option<u64>, u64, bool)>,
    extra_flags: u64,
) -> Value {
    let request = voice_upload_request(file.len());
    let granted = match client
        .post(&format!("/channels/{channel}/attachments"), &request)
        .await
    {
        Ok(granted) => granted,
        Err(error) => {
            warn!("voice upload request failed: {error}");
            return json!({"ok": false, "status": 0, "body": {"message": error.to_string()}});
        }
    };
    let slot = &granted["attachments"][0];
    let (Some(url), Some(uploaded)) = (
        slot["upload_url"].as_str(),
        slot["upload_filename"].as_str(),
    ) else {
        return json!({"ok": false, "status": 0, "body": {"message": "no upload url"}});
    };
    if let Err(error) = client.put_upload(url, file).await {
        warn!("voice upload failed: {error}");
        return json!({"ok": false, "status": 0, "body": {"message": error.to_string()}});
    }
    let body = voice_message_body(
        channel,
        uploaded,
        duration_secs,
        waveform,
        reply,
        extra_flags,
    );
    match client
        .post(&format!("/channels/{channel}/messages"), &body)
        .await
    {
        Ok(value) => json!({"ok": true, "status": 200, "body": value}),
        Err(dc_http::Error::Status { status, body, .. }) => {
            warn!("sending a voice message failed: {status}");
            json!({"ok": false, "status": status.as_u16(), "body": body})
        }
        Err(error) => {
            warn!("sending a voice message failed: {error}");
            json!({"ok": false, "status": 0, "body": null})
        }
    }
}

/// The clip fields of a shared clip's attachment, as module 762555 makes them for both the upload request
/// (`getUploadPayload`, module 122924) and the message (`OW`, module 292348).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ClipUploadMeta {
    /// The clip's own name; an unnamed clip sends none.
    pub title: Option<String>,
    pub application_id: Option<String>,
    pub created_at_iso: Option<String>,
    /// At most 100, muted speakers left out (`gD`).
    pub participant_ids: Vec<String>,
    pub remote_clip_id: Option<String>,
    /// Already in the API's shape: `{timestamp_ms, speaking | game | emotion}` (`lz`).
    pub events_timeline: Option<Vec<Value>>,
    pub sync_timestamp_iso: Option<String>,
}

impl ClipUploadMeta {
    /// The fields with a value; an unset one is left out, as `JSON.stringify` drops `undefined`.
    pub(crate) fn fields(&self) -> serde_json::Map<String, Value> {
        let mut fields = serde_json::Map::new();
        fields.insert("is_clip".into(), json!(true));
        let text = |value: &Option<String>| value.clone().filter(|text| !text.trim().is_empty());
        if let Some(title) = text(&self.title) {
            fields.insert("title".into(), json!(title));
        }
        if let Some(application) = text(&self.application_id) {
            fields.insert("application_id".into(), json!(application));
        }
        if let Some(created) = text(&self.created_at_iso) {
            fields.insert("clip_created_at".into(), json!(created));
        }
        let participants: Vec<&str> = self
            .participant_ids
            .iter()
            .take(100)
            .map(String::as_str)
            .collect();
        fields.insert("clip_participant_ids".into(), json!(participants));
        if let Some(remote) = text(&self.remote_clip_id) {
            fields.insert("clip_remote_id".into(), json!(remote));
        }
        if let Some(timeline) = self
            .events_timeline
            .as_ref()
            .filter(|events| !events.is_empty())
        {
            fields.insert("clip_events_timeline".into(), json!(timeline));
        }
        if let Some(synced) = text(&self.sync_timestamp_iso) {
            fields.insert("clip_sync_timestamp".into(), json!(synced));
        }
        fields
    }
}

/// A file to upload with a message: where it is, the name it goes by (the composer's Modify and spoiler actions rename
/// it) and its alt text.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Upload {
    pub path: std::path::PathBuf,
    /// The name the message shows; empty means the file's own.
    pub name: String,
    pub description: Option<String>,
    /// True for Discord Clips uploads (`is_clip: true` in attachment reservation).
    pub is_clip: bool,
    /// Optional Discord Clips attachment metadata (`292348.OW`).
    pub clip: Option<ClipUploadMeta>,
}

pub(crate) struct RejectedDraft {
    pub content: String,
    pub files: Vec<Upload>,
    pub reply: Option<(Option<u64>, u64, bool)>,
}

impl Upload {
    pub fn filename(&self) -> String {
        if !self.name.is_empty() {
            return self.name.clone();
        }
        self.path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file".to_owned())
    }
}

/// One entry of the message's `attachments` (`OW` in module 292348); the description is the image's alt text.
pub(crate) fn attachment_entry(
    index: usize,
    filename: &str,
    uploaded: &str,
    description: Option<&str>,
) -> Value {
    attachment_entry_with_clip(index, filename, uploaded, description, false, None)
}

/// One entry of the message's `attachments` (`OW` in module 292348) with optional Discord Clips metadata.
pub(crate) fn attachment_entry_with_clip(
    index: usize,
    filename: &str,
    uploaded: &str,
    description: Option<&str>,
    is_clip: bool,
    clip: Option<&ClipUploadMeta>,
) -> Value {
    let mut entry = json!({
        "id": index.to_string(),
        "filename": filename,
        "uploaded_filename": uploaded,
    });
    if let Some(description) = description.filter(|text| !text.trim().is_empty()) {
        entry["description"] = json!(description);
    }
    if is_clip || clip.is_some() {
        entry["is_clip"] = json!(true);
    }
    if let (Some(meta), Some(object)) = (clip, entry.as_object_mut()) {
        object.extend(meta.fields());
    }
    entry
}

/// A fresh, strictly monotonic snowflake nonce (`195880.fromTimestampWithSequence`), so rapid multi-recipient
/// forwards and batch clip shares in the same millisecond never collide on `nonce`.
pub(crate) fn nonce() -> String {
    static LAST_NONCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64);
    let base = now.saturating_sub(pin::SNOWFLAKE_EPOCH_MS) << 22;
    let next = LAST_NONCE
        .fetch_update(
            std::sync::atomic::Ordering::Relaxed,
            std::sync::atomic::Ordering::Relaxed,
            |prev| Some(if base > prev { base } else { prev.saturating_add(1) }),
        )
        .map_or(base, |prev| {
            if base > prev {
                base
            } else {
                prev.saturating_add(1)
            }
        });
    next.to_string()
}

pub(crate) fn send_body(
    channel: u64,
    content: &str,
    reply: Option<(Option<u64>, u64, bool)>,
) -> Value {
    // A leading `@silent` is sent as the SUPPRESS_NOTIFICATIONS flag (module 339200's silentPrefix, 677413).
    let (silent, content) = dc_state::split_silent_prefix(content);
    let mut body = json!({
        "mobile_network_type": "unknown",
        "content": content,
        "nonce": nonce(),
        "tts": false,
    });
    if let Some((guild, message, ping)) = reply {
        let mut reference =
            json!({"channel_id": channel.to_string(), "message_id": message.to_string()});
        if let Some(guild) = guild {
            reference["guild_id"] = json!(guild.to_string());
        }
        body["message_reference"] = reference;
        body["allowed_mentions"] =
            json!({"parse": ["users", "roles", "everyone"], "replied_user": ping});
    }
    body["flags"] = json!(if silent {
        dc_state::SUPPRESS_NOTIFICATIONS_FLAG
    } else {
        0
    });
    body
}

/// The guild (if any), channel and id of the message a forward points at.
pub(crate) type ForwardRef = (Option<u64>, u64, u64);

/// The request of [`Request::SendLocal`]: the uploads, then the create, which is sent again after a gateway error or
/// a transport failure (`send_policy`: three more tries, a jittered wait before each, 60 seconds for an attempt).
async fn send_local(
    client: &Client,
    channel: u64,
    (nonce, updates): (&str, &mpsc::UnboundedSender<Update>),
    content: &str,
    files: &[Upload],
    reply: Option<(Option<u64>, u64, bool)>,
    (sticker_ids, forward, context): (&[u64], Option<ForwardRef>, Option<&Value>),
) -> crate::send_policy::Outcome {
    use crate::send_policy::{Backoff, Failure, Outcome, RETRIES, TIMEOUT, status_is_retried};
    let mut body = send_body(channel, content, reply);
    body["nonce"] = json!(nonce);
    if !sticker_ids.is_empty() {
        // `sticker_ids` beside the content, as module 989161 builds the request.
        body["sticker_ids"] = json!(sticker_ids.iter().map(u64::to_string).collect::<Vec<_>>());
    }
    if let Some((guild, source, message)) = forward {
        // `message_reference` of type 1: the forward of module 138399. Its flags are SUPPRESS_NOTIFICATIONS when the
        // note beside it starts with `@silent` (module 92961), which the forward's own content carries.
        body["message_reference"] = json!({
            "guild_id": guild.map(|guild| guild.to_string()),
            "channel_id": source.to_string(),
            "message_id": message.to_string(),
            "type": 1,
        });
        // Not in the pinned client: BetterForwards' choice of attachments and embeds (`forward_only`, which module
        // 138399 sends for `forwardOptions`; `plugins/better_forwards.rs`).
        if let Some((attachment_ids, embed_indices)) = crate::plugins::better_forwards::take(nonce)
        {
            body["message_reference"]["forward_only"] = json!({
                "attachment_ids": attachment_ids,
                "embed_indices": embed_indices,
            });
        }
    }
    if !files.is_empty() {
        let cancel = crate::upload_flow::register(nonce);
        let progress = {
            let (updates, nonce) = (updates.clone(), nonce.to_owned());
            Arc::new(move |index, sent, total| {
                let _ = updates.send(Update::SendProgress {
                    nonce: nonce.clone(),
                    index,
                    sent,
                    total,
                });
            })
        };
        let uploaded =
            crate::upload_flow::upload_files(client, channel, files, progress, cancel).await;
        crate::upload_flow::forget(nonce);
        match uploaded {
            Ok(attachments) => body["attachments"] = Value::Array(attachments),
            Err(ended) => {
                warn!("upload ended: {ended:?}");
                return match ended {
                    crate::upload_flow::End::Failed(failure) if failure.code.is_some() => {
                        Outcome::Failed(failure)
                    }
                    _ => Outcome::Dropped,
                };
            }
        }
    }
    let route = format!("/channels/{channel}/messages");
    let mut backoff = Backoff::default();
    let mut retries = RETRIES;
    loop {
        let mut retry_after_wait = None;
        let post = async {
            match context {
                Some(context) => {
                    client
                        .request_with_context(reqwest::Method::POST, &route, Some(&body), context)
                        .await
                }
                None => client.post(&route, &body).await,
            }
        };
        let failure = match tokio::time::timeout(TIMEOUT, post).await {
            Ok(Ok(sent)) => return Outcome::Sent(sent),
            Ok(Err(dc_http::Error::Status {
                status,
                body: answer,
                ..
            })) => {
                if retries > 0 && status_is_retried(status.as_u16()) {
                    Failure::from_response(status.as_u16(), &answer)
                } else {
                    let failure = Failure::from_response(status.as_u16(), &answer);
                    warn!(code = ?failure.code, "sending failed: {status}");
                    return Outcome::Failed(failure);
                }
            }
            Ok(Err(dc_http::Error::RateLimited { retry_after, .. })) => {
                let failure = Failure {
                    status: Some(429),
                    retry_after,
                    ..Failure::default()
                };
                if retries > 0 {
                    retry_after_wait = retry_after
                        .filter(|seconds| seconds.is_finite() && *seconds > 0.)
                        .map(std::time::Duration::from_secs_f64);
                    failure
                } else {
                    warn!("sending stayed rate limited");
                    return Outcome::Failed(failure);
                }
            }
            // A transport error or a timeout: sent again while the retries last.
            Ok(Err(error)) => {
                warn!("sending failed: {error}");
                Failure::default()
            }
            Err(_) => {
                warn!("sending timed out");
                Failure::default()
            }
        };
        if retries == 0 {
            return Outcome::Failed(failure);
        }
        retries -= 1;
        let jitter = f64::from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.subsec_nanos())
                % 1000,
        ) / 1000.;
        let wait = backoff.fail(jitter, retry_after_wait);
        warn!("sending again in {wait:?} (failure {})", backoff.fails());
        tokio::time::sleep(wait).await;
    }
}

/// Cuts the cell and paints it in `tint` (0xRRGGBBAA), which is what the CSS mask over a colored box does.
fn emoji_cell(sprite: &[u8], tint: u32) -> image::ImageResult<Vec<u8>> {
    let sheet = image::load_from_memory_with_format(sprite, image::ImageFormat::Png)?.to_rgba8();
    // The sheet is drawn at 360px wide but stored larger, by a factor that need not be whole.
    let scale = f64::from(sheet.width()) / 360.;
    let [red, green, blue, _] = tint.to_be_bytes();
    let scaled = |value: f64| (value * scale).round() as u32;
    let cell =
        image::imageops::crop_imm(&sheet, scaled(180.), scaled(36.), scaled(18.), scaled(18.))
            .to_image();
    let painted = image::RgbaImage::from_fn(cell.width(), cell.height(), |x, y| {
        image::Rgba([red, green, blue, cell.get_pixel(x, y)[3]])
    });
    let mut bytes = std::io::Cursor::new(Vec::new());
    painted.write_to(&mut bytes, image::ImageFormat::Png)?;
    Ok(bytes.into_inner())
}

/// The gateway's command channel and whether a voice state put this account in a channel or call, for the exit: the
/// gateway leaves the call itself before it closes (`dc_gateway::voice_leave`), but only when it is told to shut
/// down while the runtime still runs.
static EXIT_GATEWAY: std::sync::Mutex<Option<mpsc::UnboundedSender<Command>>> =
    std::sync::Mutex::new(None);
static VOICE_OPEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Called once when the window has closed, before the runtime is dropped: when a call is open, asks the gateway to
/// leave it and close, and gives it a moment to send the frame.
pub fn close_gateway_at_exit() {
    if !VOICE_OPEN.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let sender = EXIT_GATEWAY.lock().ok().and_then(|mut slot| slot.take());
    if let Some(sender) = sender {
        let _ = sender.send(Command::Shutdown);
        std::thread::sleep(std::time::Duration::from_millis(600));
    }
}

/// The page asked for at the start (`Request::PrefetchMessages`), from the request to its one use.
#[derive(Debug, Default, PartialEq)]
enum StartPage {
    /// Nothing was asked for yet.
    #[default]
    None,
    /// On its way; nobody has asked for it yet.
    InFlight(u64),
    /// On its way, and the view's load of that channel waits for it.
    Claimed(u64),
    /// Arrived (and was delivered) before the view asked: the page, kept for that ask.
    Done {
        channel: u64,
        page: Value,
        started_ms: u64,
    },
    /// Used, failed or superseded: every load goes to the server.
    Spent,
}

/// What a `LoadMessages` of `channel` does with the start page.
#[derive(Debug, PartialEq)]
enum StartPageUse {
    /// The page is on its way and will be delivered: no request.
    Wait,
    /// The page arrived before: deliver it again (the view now has the channel open), no request.
    Deliver { page: Value, started_ms: u64 },
    /// Ask the server.
    Fetch,
    /// After READY, the page that came before it: drawn now, and the server asked as for `Fetch`, its answer
    /// replacing the page (as a live page replaces the start cache's).
    DeliverThenFetch { page: Value, started_ms: u64 },
}

impl StartPage {
    /// A `LoadMessages` of `channel` arrived. Only a load before READY uses the page alone: what was posted between
    /// the page and READY never reaches the gateway's events, so a load after READY always asks the server. A page
    /// that is in by then (a first start opens its channel only at READY) is drawn while that answer comes.
    fn claim(&mut self, channel: u64, ready_seen: bool) -> StartPageUse {
        if ready_seen {
            return match std::mem::take(self) {
                StartPage::None => StartPageUse::Fetch,
                StartPage::Done {
                    channel: asked,
                    page,
                    started_ms,
                } if asked == channel => {
                    *self = StartPage::Spent;
                    StartPageUse::DeliverThenFetch { page, started_ms }
                }
                _ => {
                    *self = StartPage::Spent;
                    StartPageUse::Fetch
                }
            };
        }
        match std::mem::take(self) {
            StartPage::InFlight(asked) if asked == channel => {
                *self = StartPage::Claimed(asked);
                StartPageUse::Wait
            }
            StartPage::Done {
                channel: asked,
                page,
                started_ms,
            } if asked == channel => {
                *self = StartPage::Spent;
                StartPageUse::Deliver { page, started_ms }
            }
            other => {
                *self = other;
                StartPageUse::Fetch
            }
        }
    }

    /// The page came in: whether it is delivered. A page nobody asked for yet is kept for the ask; one a load waits
    /// for goes out; one superseded by a load after READY is dropped, so it can never land after the newer page.
    fn arrived(&mut self, page: &Value, started_ms: u64) -> bool {
        let (next, deliver) = match std::mem::take(self) {
            StartPage::InFlight(channel) => (
                StartPage::Done {
                    channel,
                    page: page.clone(),
                    started_ms,
                },
                true,
            ),
            StartPage::Claimed(_) => (StartPage::Spent, true),
            _ => (StartPage::Spent, false),
        };
        *self = next;
        deliver
    }

    /// The page failed. A load that waited for it must now ask the server: the channel is returned for that.
    fn failed(&mut self) -> Option<u64> {
        match std::mem::replace(self, StartPage::Spent) {
            StartPage::Claimed(channel) => Some(channel),
            _ => None,
        }
    }
}

/// The request an open sends for a channel's newest page (`GET /channels/{id}/messages?limit=50`) and when it was
/// sent (Unix milliseconds). An open and a request ahead of it (`warm_pages`) send exactly this.
pub(crate) async fn newest_page(
    client: &Client,
    channel: u64,
) -> Result<(Value, u64), dc_http::Error> {
    let started_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or_default();
    let route = format!("/channels/{channel}/messages?limit={MESSAGE_PAGE}");
    client
        .get_hedged(&route, PAGE_HEDGE_AFTER)
        .await
        .map(|page| (page, started_ms))
}

/// The pages asked for ahead of their channels' opens.
type SharedWarm = Arc<std::sync::Mutex<warm_pages::WarmPages>>;

/// `Request::WarmMessages`: asks for `channel`'s newest page ahead of its open, unless it is on its way or held. The
/// answer is held for the open, or delivered at once when the open already waits for it.
fn warm_ahead(
    warm: &SharedWarm,
    client: Arc<Client>,
    channel: u64,
    updates: mpsc::UnboundedSender<Update>,
) {
    let start = warm
        .lock()
        .map(|mut warm| warm.warm(channel, std::time::Instant::now()));
    let Ok(warm_pages::Warm::Start { seq }) = start else {
        return;
    };
    let shared = warm.clone();
    let task = tokio::spawn(async move {
        match newest_page(&client, channel).await {
            Ok((page, started_ms)) => {
                let waited = shared.lock().ok().and_then(|mut warm| {
                    warm.arrived(seq, page, started_ms, std::time::Instant::now())
                });
                if let Some(page) = waited {
                    let _ = updates.send(Update::Messages {
                        channel,
                        page,
                        started_ms,
                    });
                } else {
                    // Held: dropped once `HELD_FOR` has passed, even when nothing is hovered or opened after it.
                    drop((client, updates));
                    let expiry = warm_pages::HELD_FOR + std::time::Duration::from_secs(1);
                    tokio::time::sleep(expiry).await;
                    if let Ok(mut warm) = shared.lock() {
                        warm.drop_expired(std::time::Instant::now());
                    }
                }
            }
            Err(error) => {
                debug!(
                    rate_limited = matches!(error, dc_http::Error::RateLimited { .. }),
                    "a page asked for ahead did not load"
                );
                let waited = shared.lock().is_ok_and(|mut warm| {
                    warm.failed(
                        seq,
                        warm_pages::rate_limit_wait(&error),
                        std::time::Instant::now(),
                    )
                });
                if waited {
                    load_messages(&client, channel, &updates).await;
                }
            }
        }
    });
    if let Ok(mut warm) = warm.lock() {
        warm.started(seq, task.abort_handle());
    }
}

/// `Request::LoadMessages` of `channel` (its open) takes what was asked ahead: waits for the request on its way, or
/// delivers the held page (and asks again behind one that may miss changes). Returns `false` when nothing was asked
/// ahead and the load goes on as usual.
fn claim_ahead(
    warm: &SharedWarm,
    client: &Arc<Client>,
    channel: u64,
    updates: &mpsc::UnboundedSender<Update>,
) -> bool {
    let claim = warm
        .lock()
        .map(|mut warm| warm.claim(channel, std::time::Instant::now()))
        .unwrap_or(warm_pages::Claim::Fetch);
    match claim {
        warm_pages::Claim::Fetch => false,
        warm_pages::Claim::Wait => true,
        warm_pages::Claim::Deliver { page, started_ms } => {
            let _ = updates.send(Update::Messages {
                channel,
                page,
                started_ms,
            });
            true
        }
        warm_pages::Claim::DeliverThenFetch { page, started_ms } => {
            let _ = updates.send(Update::Messages {
                channel,
                page,
                started_ms,
            });
            let (client, updates) = (client.clone(), updates.clone());
            tokio::spawn(async move {
                load_messages(&client, channel, &updates).await;
            });
            true
        }
    }
}

/// `GET /channels/{id}/messages`, the newest page, delivered as `Update::Messages` (or `MessagesFailed`).
async fn load_messages(
    client: &Client,
    channel: u64,
    updates: &mpsc::UnboundedSender<Update>,
) -> bool {
    crate::start_trace::mark("msgs_req");
    match newest_page(client, channel).await {
        Ok((page, started_ms)) => {
            crate::start_trace::mark("msgs_recv");
            let _ = updates.send(Update::Messages {
                channel,
                page,
                started_ms,
            });
            true
        }
        Err(error) => {
            warn!("loading messages failed: {error}");
            // The channel the app reopened may be one this account lost access to: the loading
            // screen must not wait for a page that will never come.
            let _ = updates.send(Update::MessagesFailed { channel });
            false
        }
    }
}

/// The network session of one login, started as soon as the login is known: before the window exists at a start
/// with a stored login, so the gateway and the first requests do not wait for the window and the fonts.
pub struct Session {
    pub updates: mpsc::UnboundedSender<Update>,
    pub update_rx: mpsc::UnboundedReceiver<Update>,
    pub requests: Requests,
    pub task: tokio::task::JoinHandle<()>,
}

impl Session {
    pub fn start(handle: &tokio::runtime::Handle, token: Token) -> Self {
        let (updates, update_rx) = mpsc::unbounded_channel();
        let (requests, queue) = request_channel();
        let task = handle.spawn(run(token, updates.clone(), queue));
        Self {
            updates,
            update_rx,
            requests,
            task,
        }
    }
}

struct Shutdown(mpsc::UnboundedSender<Command>);

impl Drop for Shutdown {
    fn drop(&mut self) {
        let _ = self.0.send(Command::Shutdown);
    }
}

/// Where `AuthenticationStore` (module 46653) keeps the installation id.
const INSTALLATION_KEY: &str = "installation_id_v3";

/// Keeps `id` as the installation id unless one is known (`INSTALLATION_ID`: the first one stays), in storage too.
fn keep_installation_id(id: &str) {
    dc_http::set_installation_id(id);
    if let Some(known) = dc_http::installation_id()
        && crate::storage::get(INSTALLATION_KEY)
            .and_then(|v| v.as_str().map(str::to_owned))
            .as_deref()
            != Some(known.as_str())
    {
        crate::storage::set(INSTALLATION_KEY, json!(known));
    }
}

/// Puts the stored installation id in place before anything is sent, so the logged-out page's requests carry it too
/// (`getInstallationForTracking`, module 46653).
pub fn load_installation_id() {
    if let Some(stored) = crate::storage::get(INSTALLATION_KEY)
        .and_then(|value| value.as_str().map(str::to_owned))
        .filter(|stored| !stored.is_empty())
    {
        dc_http::set_installation_id(&stored);
    }
}

/// The installation id every API request carries as `X-Installation-ID` and IDENTIFY as `installation_id`: the stored
/// one, the one a login of this run was handed, or, for an install that has none, the one the logged-out page asks for
/// (`GET /experiments`, then `GET /apex/experiments`). Not asked for in a replay run.
async fn installation_id(identity: &Identity) -> Option<String> {
    if let Some(stored) = crate::storage::get(INSTALLATION_KEY)
        .and_then(|value| value.as_str().map(str::to_owned))
        .filter(|stored| !stored.is_empty())
    {
        dc_http::set_installation_id(&stored);
    }
    let replay = dc_proto::replay::rewrite(pin::API_BASE) != pin::API_BASE;
    if dc_http::installation_id().is_none()
        && !replay
        && let Ok(api) = dc_auth::api::AuthApi::pinned(identity.clone())
    {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), api.installation()).await;
    }
    let known = dc_http::installation_id()?;
    keep_installation_id(&known);
    Some(known)
}

/// First schema key path and error code inside Discord's `50035` `errors` tree (no user values).
fn first_form_error_location(errors: &Value, prefix: &mut Vec<String>) -> Option<(String, String)> {
    let obj = errors.as_object()?;
    if let Some(first) = obj
        .get("_errors")
        .and_then(Value::as_array)
        .and_then(|list| list.first())
    {
        let path = if prefix.is_empty() {
            "_root".to_owned()
        } else {
            prefix.join(".")
        };
        let code = first["code"].as_str().unwrap_or("UNKNOWN").to_owned();
        return Some((path, code));
    }
    for (key, value) in obj {
        if key != "_errors" && value.is_object() {
            prefix.push(key.clone());
            if let Some(found) = first_form_error_location(value, prefix) {
                return Some(found);
            }
            prefix.pop();
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn dispatch_rest_request(
    client: &Arc<Client>,
    commands: &mpsc::UnboundedSender<Command>,
    updates: &mpsc::UnboundedSender<Update>,
    mut settings_write: Option<SettingsWrite>,
    key: Option<String>,
    method: reqwest::Method,
    route: String,
    body: Option<Value>,
    captcha: Option<dc_http::CaptchaHeaders>,
    context: Option<Value>,
) {
    let updates = updates.clone();
    if refuses_ring(&method, &route) {
        warn!("call ring refused in this run");
        if let Some(key) = key {
            let body = json!({"ok": false, "status": 0, "body": null, "refused": true});
            let _ = updates.send(Update::Fetched { key, body });
        }
        return;
    }
    if refuses_account_write(&method, &route, body.as_ref()) {
        warn!("account write refused in this run");
        if let Some(key) = key {
            let body = json!({"ok": false, "status": 0, "body": null, "refused": true});
            let _ = updates.send(Update::Fetched { key, body });
        }
        return;
    }
    let client = Arc::clone(client);
    let gateway = commands.clone();
    tokio::spawn(async move {
        // The server merges a settings PATCH into what it read a moment before, so two sent at once lose
        // one of them: they go one after the other.
        let _turn = if route.starts_with("/users/@me/settings-proto/") {
            Some(SETTINGS_PROTO_TURN.lock().await)
        } else {
            None
        };
        let method_name = method.to_string();
        let expected_method = method.clone();
        let outcome = match (captcha.as_ref(), context.as_ref()) {
            (Some(headers), Some(ctx)) => {
                client
                    .request_with_context_and_captcha(method, &route, body.as_ref(), ctx, headers)
                    .await
            }
            (Some(headers), None) => {
                client
                    .request_with_captcha(method, &route, body.as_ref(), headers)
                    .await
            }
            (None, Some(ctx)) => {
                client
                    .request_with_context(method, &route, body.as_ref(), ctx)
                    .await
            }
            (None, None) => client.request(method, &route, body.as_ref()).await,
        };
        if let (Some(write), Ok(value)) = (settings_write.as_mut(), outcome.as_ref()) {
            write.answer = value["settings"].as_str().map(str::to_owned);
        }
        // The count goes down before the answer reaches the app, so the app sees "none pending" with it.
        drop(settings_write);
        let report = match outcome {
            Ok(mut value) => {
                if let Some(token) = take_renewed_token(&method_name, &route, &mut value) {
                    client.set_token(token.clone());
                    let _ = gateway.send(Command::SetToken(token.clone()));
                    let _ = updates.send(Update::TokenRenewed(token));
                }
                json!({"ok": true, "status": 200, "body": value})
            }
            Err(dc_http::Error::Status { status, body, .. }) => {
                let safe_msg = body["message"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(|s| s.chars().take(160).collect::<String>());
                let captcha_keys: Option<Vec<&str>> = body["captcha_key"]
                    .as_array()
                    .map(|arr| arr.iter().filter_map(Value::as_str).collect());
                if expected_empty_reply(&expected_method, &route, status.as_u16()) {
                    debug!("{} found nothing: {status}", dc_http::redact::url(&route));
                } else if let Some(code) = body["code"].as_u64() {
                    if code == 50035
                        && let Some((field, err_code)) =
                            first_form_error_location(&body["errors"], &mut Vec::new())
                    {
                        warn!(
                            "{} failed: {status} (code {code}, field={field}, err_code={err_code}, msg={safe_msg:?})",
                            dc_http::redact::url(&route)
                        );
                    } else {
                        warn!(
                            "{} failed: {status} (code {code}, msg={safe_msg:?})",
                            dc_http::redact::url(&route)
                        );
                    }
                } else if body.get("captcha_key").is_some() {
                    let service = body["captcha_service"].as_str().unwrap_or("unknown");
                    let has_sitekey = body["captcha_sitekey"]
                        .as_str()
                        .is_some_and(|s| !s.is_empty());
                    warn!(
                        "{} failed: {status} (captcha service={service} sitekey={has_sitekey} keys={captcha_keys:?} msg={safe_msg:?})",
                        dc_http::redact::url(&route)
                    );
                } else if let Some(obj) = body.as_object() {
                    let mut keys: Vec<&str> = obj.keys().map(String::as_str).collect();
                    keys.sort_unstable();
                    warn!(
                        "{} failed: {status} (keys={keys:?} msg={safe_msg:?})",
                        dc_http::redact::url(&route)
                    );
                } else {
                    warn!(
                        "{} failed: {status} (non-object body)",
                        dc_http::redact::url(&route)
                    );
                }
                json!({"ok": false, "status": status.as_u16(), "body": body})
            }
            Err(error) => {
                warn!("{} failed: {error}", dc_http::redact::url(&route));
                rest_failure_report(&error)
            }
        };
        if let Some(key) = key {
            let _ = updates.send(Update::Fetched { key, body: report });
        }
    });
}

/// The envelope of a request that got no usable answer: status 0, and `rate_limited` with the last wait asked for
/// when every attempt (or the only one, for a request sent once) was answered 429.
fn rest_failure_report(error: &dc_http::Error) -> Value {
    match error {
        dc_http::Error::RateLimited { retry_after, .. } => json!({
            "ok": false,
            "status": 0,
            "body": null,
            "rate_limited": true,
            "retry_after": retry_after,
        }),
        _ => json!({"ok": false, "status": 0, "body": null}),
    }
}

pub async fn run(token: Token, updates: mpsc::UnboundedSender<Update>, requests: RequestQueue) {
    crate::start_trace::mark("net_run");
    let RequestQueue {
        receiver: mut requests,
        settings_writes,
    } = requests;
    let identity = Identity::new();
    let dead = updates.clone();
    let limited = updates.clone();
    let client = match Client::new(token.clone(), identity.clone()).map(|client| {
        client
            .on_unauthorized(move || {
                LOGIN_REFUSED.store(true, std::sync::atomic::Ordering::Relaxed);
                let _ = dead.send(Update::AuthFailed);
            })
            .on_limited_access(move || {
                let _ = limited.send(Update::LimitedAccess);
            })
    }) {
        Ok(client) => Arc::new(client),
        Err(error) => {
            warn!("http client failed: {error}");
            return;
        }
    };
    let installation_id = installation_id(&identity).await;
    let (commands, mut events) = spawn(Config {
        token,
        identity,
        state: IdentifyState {
            installation_id,
            ..IdentifyState::default()
        },
    });
    // The RPC pipe and Spotify worker start while the gateway handshake is already in flight.
    let _rpc = crate::rpc::start(client.clone(), updates.clone());
    let spotify = crate::spotify::Worker::start(client.clone(), updates.clone());
    let spotify_observer = spotify.as_ref().map(crate::spotify::Worker::observer);
    // Network and power events, for as long as this login (`system_events`).
    let (system_send, mut system_events) = mpsc::unbounded_channel();
    let _system_watch = crate::system_events::start(system_send);
    let system_updates = updates.clone();
    tokio::spawn(async move {
        while let Some(event) = system_events.recv().await {
            if system_updates.send(Update::System(event)).is_err() {
                break;
            }
        }
    });

    if let Ok(mut slot) = EXIT_GATEWAY.lock() {
        *slot = Some(commands.clone());
    }
    // Dropping this future (logging out) closes the gateway.
    let _gateway = Shutdown(commands.clone());
    let forward = updates.clone();
    let gw_client = client.clone();
    let start_page = Arc::new(std::sync::Mutex::new(StartPage::None));
    let warm: SharedWarm = Arc::new(std::sync::Mutex::new(warm_pages::WarmPages::default()));
    let gw_warm = warm.clone();
    let in_flight_fetches = InFlightFetches::default();
    let ready_seen = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let saw_ready = ready_seen.clone();
    tokio::spawn(async move {
        let mut disconnected = false;
        let mut ever_ready = false;
        while let Some(event) = events.recv().await {
            match event {
                Event::Dispatch { name, data } => {
                    if let Some(observer) = &spotify_observer {
                        observer.event(&name, &data);
                    }
                    match name.as_str() {
                        "READY" => {
                            crate::start_trace::mark("gw_ready_recv");
                            // `CONNECTION_OPEN`: an installation id in `apex_experiments` is kept when none is
                            // known yet (`INSTALLATION_ID`, module 46653).
                            if let Some(id) = data["apex_experiments"]["installation"].as_str() {
                                keep_installation_id(id);
                            }
                        }
                        "READY_SUPPLEMENTAL" => crate::start_trace::mark("gw_supp_recv"),
                        _ => {}
                    }
                    let connected = matches!(name.as_str(), "READY" | "RESUMED");
                    if name == "READY" {
                        if let Ok(mut warm) = gw_warm.lock() {
                            warm.all_stale();
                        }
                    } else if warm_pages::makes_page_stale(&name)
                        && let Some(channel) =
                            data["channel_id"].as_str().and_then(|id| id.parse().ok())
                        && let Ok(mut warm) = gw_warm.lock()
                    {
                        warm.stale(channel);
                    }
                    if connected {
                        saw_ready.store(true, std::sync::atomic::Ordering::SeqCst);
                        if disconnected && ever_ready {
                            gw_client.reset_pool();
                        }
                        disconnected = false;
                        ever_ready = true;
                    }
                    GATEWAY_DISPATCHES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let _ = forward.send(Update::Dispatch { name, data });
                    if connected {
                        GATEWAY_STATE.store(1, std::sync::atomic::Ordering::Relaxed);
                        let _ = forward.send(Update::GatewayConnected(true));
                    }
                }
                Event::AuthenticationFailed => {
                    warn!("gateway rejected the token");
                    LOGIN_REFUSED.store(true, std::sync::atomic::Ordering::Relaxed);
                    let _ = forward.send(Update::AuthFailed);
                }
                Event::Reconnecting { delay } => {
                    warn!("gateway reconnecting in {delay:?}");
                    disconnected = true;
                    if let Ok(mut warm) = gw_warm.lock() {
                        warm.all_stale();
                    }
                    GATEWAY_STATE.store(2, std::sync::atomic::Ordering::Relaxed);
                    let _ = forward.send(Update::GatewayConnected(false));
                    let _ = forward.send(Update::GatewayReconnecting {
                        delay_ms: delay.as_millis() as u64,
                    });
                }
                Event::Connected => crate::start_trace::mark("gw_hello"),
                Event::Reset => {
                    let _ = forward.send(Update::GatewayReset);
                }
                Event::Closed { .. } => {
                    disconnected = true;
                    if let Ok(mut warm) = gw_warm.lock() {
                        warm.all_stale();
                    }
                    GATEWAY_STATE.store(2, std::sync::atomic::Ordering::Relaxed);
                    let _ = forward.send(Update::GatewayConnected(false));
                }
            }
        }
    });

    while let Some(request) = requests.recv().await {
        let settings_write = is_settings_write(&request).then(|| SettingsWrite {
            count: settings_writes.clone(),
            updates: updates.clone(),
            answer: None,
        });
        // A simulated call answers its own voice requests (`ui/callsim.rs`); nothing of them goes further.
        #[cfg(feature = "capture")]
        let Some(request) = crate::ui::callsim::intercept(request, &updates) else {
            continue;
        };
        if inert_refuses(&request, &updates) {
            continue;
        }
        let client = client.clone();
        let updates = updates.clone();
        match request {
            Request::Spotify(command) => {
                if let Some(worker) = &spotify {
                    worker.request(command);
                } else if let crate::spotify::Command::Perform { request, .. } = command {
                    let _ = updates.send(Update::SpotifyReply {
                        request,
                        reply: crate::spotify::Reply::Refused,
                    });
                }
            }
            Request::LoadMessages { channel } => {
                if claim_ahead(&warm, &client, channel, &updates) {
                    continue;
                }
                let ready = ready_seen.load(std::sync::atomic::Ordering::SeqCst);
                let used = start_page
                    .lock()
                    .map(|mut page| page.claim(channel, ready))
                    .unwrap_or(StartPageUse::Fetch);
                match used {
                    StartPageUse::Wait => {}
                    StartPageUse::Deliver { page, started_ms } => {
                        let _ = updates.send(Update::Messages {
                            channel,
                            page,
                            started_ms,
                        });
                    }
                    StartPageUse::Fetch => {
                        tokio::spawn(async move {
                            load_messages(&client, channel, &updates).await;
                        });
                    }
                    StartPageUse::DeliverThenFetch { page, started_ms } => {
                        crate::start_trace::mark("start_page_after_ready");
                        let _ = updates.send(Update::Messages {
                            channel,
                            page,
                            started_ms,
                        });
                        tokio::spawn(async move {
                            load_messages(&client, channel, &updates).await;
                        });
                    }
                }
            }
            Request::PrefetchMessages { channel } => {
                let first = start_page.lock().is_ok_and(|mut page| {
                    let first = *page == StartPage::None;
                    if first {
                        *page = StartPage::InFlight(channel);
                    }
                    first
                });
                if first {
                    crate::start_trace::mark("msgs_prefetch");
                    let start_page = start_page.clone();
                    tokio::spawn(async move {
                        let started_ms = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|elapsed| elapsed.as_millis() as u64)
                            .unwrap_or_default();
                        let route = format!("/channels/{channel}/messages?limit={MESSAGE_PAGE}");
                        match client.get_hedged(&route, PAGE_HEDGE_AFTER).await {
                            Ok(page) => {
                                crate::start_trace::mark("msgs_recv");
                                let deliver = start_page
                                    .lock()
                                    .is_ok_and(|mut slot| slot.arrived(&page, started_ms));
                                if deliver {
                                    let _ = updates.send(Update::Messages {
                                        channel,
                                        page,
                                        started_ms,
                                    });
                                }
                            }
                            Err(error) => {
                                debug!("the start page did not load: {error}");
                                let waiting =
                                    start_page.lock().ok().and_then(|mut slot| slot.failed());
                                if let Some(channel) = waiting {
                                    load_messages(&client, channel, &updates).await;
                                }
                            }
                        }
                    });
                }
            }
            Request::WarmMessages { channel } => {
                // Before READY the start page (`StartPage`) owns the first loads.
                if ready_seen.load(std::sync::atomic::Ordering::SeqCst) {
                    warm_ahead(&warm, client, channel, updates);
                }
            }
            Request::FetchMessages { spec } => {
                tokio::spawn(async move {
                    match client.get_hedged(&spec.route(), PAGE_HEDGE_AFTER).await {
                        Ok(page) => {
                            let _ = updates.send(Update::MessagesLoaded { spec, page });
                        }
                        Err(error) => {
                            warn!("loading messages failed: {error}");
                            let _ = updates.send(Update::MessagesFailed {
                                channel: spec.channel,
                            });
                        }
                    }
                });
            }
            Request::SendLocal {
                nonce,
                channel,
                content,
                files,
                reply,
                sticker_ids,
                forward,
                context,
            } => {
                tokio::spawn(async move {
                    let outcome = send_local(
                        &client,
                        channel,
                        (&nonce, &updates),
                        &content,
                        &files,
                        reply,
                        (&sticker_ids, forward, context.as_ref()),
                    )
                    .await;
                    let _ = updates.send(Update::SendResult {
                        channel,
                        nonce,
                        outcome,
                    });
                });
            }
            Request::Send {
                channel,
                content,
                files,
                reply,
                context,
            } => {
                tokio::spawn(async move {
                    let mut body = send_body(channel, &content, reply);
                    if !files.is_empty() {
                        let _ = updates.send(Update::Slowmode {
                            channel,
                            kind: dc_state::slowmode::Kind::SendMessage,
                            millis: None,
                        });
                        match upload_all(&client, channel, &files).await {
                            Ok(attachments) => body["attachments"] = Value::Array(attachments),
                            Err(error) => {
                                let _ = updates.send(Update::Slowmode {
                                    channel,
                                    kind: dc_state::slowmode::Kind::SendMessage,
                                    millis: Some(0),
                                });
                                warn!("upload failed: {error}");
                                return;
                            }
                        }
                    }
                    let route = format!("/channels/{channel}/messages");
                    let sent = match &context {
                        Some(context) => {
                            client
                                .request_with_context(
                                    reqwest::Method::POST,
                                    &route,
                                    Some(&body),
                                    context,
                                )
                                .await
                        }
                        None => client.post(&route, &body).await,
                    };
                    match sent {
                        Ok(_) => {
                            let _ = updates.send(Update::Slowmode {
                                channel,
                                kind: dc_state::slowmode::Kind::SendMessage,
                                millis: None,
                            });
                        }
                        Err(error) => {
                            if let dc_http::Error::Status { body, .. } = &error
                                && body["code"].as_u64() == Some(20016)
                                && let Some(seconds) = body["retry_after"]
                                    .as_f64()
                                    .filter(|value| value.is_finite() && *value > 0.)
                            {
                                let _ = updates.send(Update::Slowmode {
                                    channel,
                                    kind: dc_state::slowmode::Kind::SendMessage,
                                    millis: Some((seconds * 1000.) as u64),
                                });
                                let _ = updates.send(Update::SlowmodeRejected {
                                    channel,
                                    draft: RejectedDraft {
                                        content,
                                        files,
                                        reply,
                                    },
                                    reason: body["message"].as_str().map(str::to_owned),
                                });
                            }
                            warn!("sending failed: {error}");
                        }
                    }
                });
            }
            Request::SendVoice {
                key,
                channel,
                file,
                duration_secs,
                waveform,
                reply,
                extra_flags,
            } => {
                tokio::spawn(async move {
                    let body = send_voice(
                        &client,
                        channel,
                        file,
                        duration_secs,
                        &waveform,
                        reply,
                        extra_flags,
                    )
                    .await;
                    let _ = updates.send(Update::Fetched { key, body });
                });
            }
            Request::Edit {
                channel,
                message,
                content,
            } => {
                // The answer comes back (`MESSAGE_END_EDIT {response}` and `MESSAGE_EDIT_FAILED_AUTOMOD` of
                // `editMessage`, module 138399) under `message-edit:{channel}:{message}`, shaped like `Request::Rest`'s.
                tokio::spawn(async move {
                    let route = format!("/channels/{channel}/messages/{message}");
                    let body = json!({"content": content});
                    let report = match client
                        .request(reqwest::Method::PATCH, &route, Some(&body))
                        .await
                    {
                        Ok(value) => json!({"ok": true, "status": 200, "body": value}),
                        Err(dc_http::Error::Status { status, body, .. }) => {
                            warn!("editing failed: {status}");
                            json!({"ok": false, "status": status.as_u16(), "body": body})
                        }
                        Err(error) => {
                            warn!("editing failed: {error}");
                            json!({"ok": false, "status": 0, "body": null})
                        }
                    };
                    let _ = updates.send(Update::Fetched {
                        key: format!("{EDIT_KEY}{channel}:{message}"),
                        body: report,
                    });
                });
            }
            Request::Delete { channel, message } => {
                tokio::spawn(async move {
                    let route = format!("/channels/{channel}/messages/{message}");
                    if let Err(error) = client.request(reqwest::Method::DELETE, &route, None).await
                    {
                        warn!("deleting failed: {error}");
                    }
                });
            }
            Request::Ack {
                channel,
                message,
                manual,
                mention_count,
                last_viewed,
            } => {
                tokio::spawn(async move {
                    let route = format!("/channels/{channel}/messages/{message}/ack");
                    let body = if manual {
                        json!({"manual": true, "mention_count": mention_count})
                    } else {
                        json!({"token": null, "last_viewed": last_viewed})
                    };
                    if let Err(error) = client
                        .request(reqwest::Method::POST, &route, Some(&body))
                        .await
                    {
                        warn!("ack failed: {error}");
                    }
                });
            }
            Request::Save {
                channel,
                message,
                due_at,
                save,
            } => {
                tokio::spawn(async move {
                    let route = format!("/users/@me/saved-messages/{channel}/{message}");
                    let result = if save {
                        let mut body = json!({"source": "context_menu"});
                        if let Some(due_at) = due_at {
                            body["due_at"] = json!(due_at);
                        }
                        client
                            .request(reqwest::Method::PUT, &route, Some(&body))
                            .await
                    } else {
                        client.request(reqwest::Method::DELETE, &route, None).await
                    };
                    if let Err(error) = result {
                        warn!("saving failed: {error}");
                        let _ = updates.send(Update::SaveFailed {
                            channel,
                            message,
                            save,
                        });
                    }
                });
            }
            Request::GuildSettings { body } => {
                if refuses_account_write(
                    &reqwest::Method::PATCH,
                    "/users/@me/guilds/settings",
                    Some(&body),
                ) {
                    warn!("guild settings write refused in this run");
                    continue;
                }
                tokio::spawn(async move {
                    if let Err(error) = client
                        .request(
                            reqwest::Method::PATCH,
                            "/users/@me/guilds/settings",
                            Some(&body),
                        )
                        .await
                    {
                        warn!("guild settings failed: {error}");
                    }
                });
            }
            Request::DmSettings { body } => {
                if refuses_account_write(
                    &reqwest::Method::PATCH,
                    "/users/@me/guilds/@me/settings",
                    Some(&body),
                ) {
                    warn!("dm settings write refused in this run");
                    continue;
                }
                tokio::spawn(async move {
                    if let Err(error) = client
                        .request(
                            reqwest::Method::PATCH,
                            "/users/@me/guilds/@me/settings",
                            Some(&body),
                        )
                        .await
                    {
                        warn!("dm settings failed: {error}");
                    }
                });
            }
            Request::Schedule {
                channel,
                content,
                files,
                reply,
                sticker_ids,
                timestamp,
            } => {
                tokio::spawn(async move {
                    let report = schedule_message(
                        &client,
                        channel,
                        &content,
                        &files,
                        reply,
                        &sticker_ids,
                        &timestamp,
                    )
                    .await;
                    let _ = updates.send(Update::Fetched {
                        key: "scheduled-create".to_owned(),
                        body: report,
                    });
                });
            }
            Request::Rest {
                key,
                method,
                route,
                body,
            } => {
                dispatch_rest_request(
                    &client,
                    &commands,
                    &updates,
                    settings_write,
                    key,
                    method,
                    route,
                    body,
                    None,
                    None,
                );
            }
            Request::RestWithCaptcha {
                key,
                method,
                route,
                body,
                captcha,
                context,
            } => {
                dispatch_rest_request(
                    &client,
                    &commands,
                    &updates,
                    settings_write,
                    key,
                    method,
                    route,
                    body,
                    Some(captcha),
                    context,
                );
            }
            Request::RestWithContext {
                key,
                method,
                route,
                body,
                context,
            } => {
                dispatch_rest_request(
                    &client,
                    &commands,
                    &updates,
                    settings_write,
                    key,
                    method,
                    route,
                    body,
                    None,
                    Some(context),
                );
            }
            #[cfg(feature = "capture")]
            Request::WebhookDemo { channel } => {
                let updates = updates.clone();
                tokio::spawn(async move {
                    let report = webhook_demo(&client, channel).await;
                    let _ = updates.send(Update::Fetched {
                        key: "webhook-demo".to_owned(),
                        body: report,
                    });
                });
            }
            Request::UploadLogs { files, state } => {
                let updates = updates.clone();
                tokio::spawn(async move {
                    let mut parts: Vec<(String, Vec<u8>)> = Vec::new();
                    for path in &files {
                        let Some(name) = path
                            .file_name()
                            .map(|name| name.to_string_lossy().into_owned())
                        else {
                            continue;
                        };
                        if let Ok(bytes) = std::fs::read(path) {
                            parts.push((name, bytes));
                        }
                    }
                    let count = parts.len() + 1;
                    parts.push((
                        "media_engine_state.json".to_owned(),
                        serde_json::to_vec_pretty(&state).unwrap_or_default(),
                    ));
                    let report = if parts.len() == 1 {
                        // `UploadErrorCodes.NO_FILE`: nothing to send.
                        json!({"ok": false, "status": 0, "body": null, "count": 0})
                    } else {
                        match client.post_files("/debug-logs/multi/1", &parts).await {
                            Ok(value) => {
                                json!({"ok": true, "status": 200, "body": value, "count": count})
                            }
                            Err(dc_http::Error::Status { status, body, .. }) => {
                                warn!("debug log upload failed: {status}");
                                json!({"ok": false, "status": status.as_u16(), "body": body, "count": count})
                            }
                            Err(error) => {
                                warn!("debug log upload failed: {error}");
                                json!({"ok": false, "status": 0, "body": null, "count": count})
                            }
                        }
                    };
                    let _ = updates.send(Update::Fetched {
                        key: "voice-logs-upload".to_owned(),
                        body: report,
                    });
                });
            }
            Request::RestForm { key, route, form } => {
                let updates = updates.clone();
                tokio::spawn(async move {
                    let report = match client.post_form(&route, &form).await {
                        Ok(value) => json!({"ok": true, "status": 200, "body": value}),
                        Err(dc_http::Error::Status { status, body, .. }) => {
                            warn!("{} failed: {status}", dc_http::redact::url(&route));
                            json!({"ok": false, "status": status.as_u16(), "body": body})
                        }
                        Err(error) => {
                            warn!("{} failed: {error}", dc_http::redact::url(&route));
                            json!({"ok": false, "status": 0, "body": null})
                        }
                    };
                    let _ = updates.send(Update::Fetched { key, body: report });
                });
            }
            Request::SaveTo { url, path, done } => {
                let updates = updates.clone();
                tokio::spawn(async move {
                    let fetched = dc_http::download::get(&url, dc_http::download::Fetch::default())
                        .await
                        .map(|file| file.bytes)
                        .map_err(|error| error.to_string());
                    let saved = write_saved(&path, fetched);
                    if let Err(error) = &saved {
                        warn!("save failed: {error}");
                    }
                    let _ = updates.send(Update::Fetched {
                        key: done,
                        body: json!({"ok": saved.is_ok()}),
                    });
                });
            }
            Request::DownloadAll {
                files,
                archive,
                key,
            } => {
                let updates = updates.clone();
                tokio::spawn(async move {
                    let total = files.len();
                    let saved = save_all(files, &archive).await;
                    let _ = updates.send(Update::Fetched {
                        key,
                        body: json!({"saved": saved, "total": total}),
                    });
                });
            }
            Request::BearerGet { key, route, bearer } => {
                let updates = updates.clone();
                tokio::spawn(async move {
                    let report = match client.get_as_bearer(&route, &bearer).await {
                        Ok(value) => json!({"ok": true, "status": 200, "body": value}),
                        Err(dc_http::Error::Status { status, body, .. }) => {
                            warn!("{} failed: {status}", dc_http::redact::url(&route));
                            json!({"ok": false, "status": status.as_u16(), "body": body})
                        }
                        Err(error) => {
                            warn!("{} failed: {error}", dc_http::redact::url(&route));
                            json!({"ok": false, "status": 0, "body": null})
                        }
                    };
                    let _ = updates.send(Update::Fetched { key, body: report });
                });
            }
            Request::Interaction { body } => {
                tokio::spawn(async move {
                    if let Err(error) = client
                        .request(reqwest::Method::POST, "/interactions", Some(&body))
                        .await
                    {
                        warn!("interaction failed: {error}");
                    }
                });
            }
            Request::Pin {
                channel,
                message,
                pin,
            } => {
                tokio::spawn(async move {
                    let route = format!("/channels/{channel}/messages/pins/{message}");
                    let method = if pin {
                        reqwest::Method::PUT
                    } else {
                        reqwest::Method::DELETE
                    };
                    if let Err(error) = client.request(method, &route, None).await {
                        warn!("pinning failed: {error}");
                    }
                });
            }
            Request::React {
                channel,
                message,
                emoji,
                add,
                location,
                burst,
                user,
            } => {
                tokio::spawn(async move {
                    let (method, route) =
                        reaction_request(channel, message, &emoji, add, location, burst, user);
                    if let Err(error) = client.request(method, &route, None).await {
                        warn!("reaction failed: {error}");
                        let _ = updates.send(Update::ReactFailed {
                            channel,
                            message,
                            emoji,
                            add,
                            burst,
                            user,
                        });
                    }
                });
            }
            Request::Typing { channel } => {
                tokio::spawn(async move {
                    let route = format!("/channels/{channel}/typing");
                    match client.request(reqwest::Method::POST, &route, None).await {
                        Ok(body) => {
                            for (field, kind) in [
                                (
                                    "message_send_cooldown_ms",
                                    dc_state::slowmode::Kind::SendMessage,
                                ),
                                (
                                    "thread_create_cooldown_ms",
                                    dc_state::slowmode::Kind::CreateThread,
                                ),
                            ] {
                                if let Some(millis) =
                                    body[field].as_u64().filter(|millis| *millis > 0)
                                {
                                    let _ = updates.send(Update::Slowmode {
                                        channel,
                                        kind,
                                        millis: Some(millis),
                                    });
                                }
                            }
                        }
                        Err(error) => warn!("typing notice failed: {error}"),
                    }
                });
            }
            Request::Fetch { key, route } => {
                let Some(fetch_guard) = in_flight_fetches.join(&route, key) else {
                    continue;
                };
                let flight = InFlight::start();
                tokio::spawn(async move {
                    let _flight = flight;
                    match client.get(&route).await {
                        Ok(mut body) => {
                            if route == BOOKMARKS_ROUTE {
                                let mut seen = std::collections::HashSet::new();
                                let mut next = bookmark_cursor(&body);
                                while let Some(before) = next {
                                    if !seen.insert(before.clone()) {
                                        break;
                                    }
                                    let Ok(page) = client
                                        .get(&format!("{BOOKMARKS_ROUTE}&before={before}"))
                                        .await
                                    else {
                                        break;
                                    };
                                    next = bookmark_cursor(&page);
                                    if let (Some(rows), Some(more)) =
                                        (body["results"].as_array_mut(), page["results"].as_array())
                                    {
                                        rows.extend_from_slice(more);
                                    }
                                }
                            }
                            let mut keys = fetch_guard.finish();
                            let last = keys.pop();
                            for waiter_key in keys {
                                let _ = updates.send(Update::Fetched {
                                    key: waiter_key,
                                    body: body.clone(),
                                });
                            }
                            if let Some(waiter_key) = last {
                                let _ = updates.send(Update::Fetched {
                                    key: waiter_key,
                                    body,
                                });
                            }
                        }
                        Err(error) => {
                            let empty = matches!(
                                &error,
                                dc_http::Error::Status { status, .. }
                                    if expected_empty_reply(
                                        &reqwest::Method::GET,
                                        &route,
                                        status.as_u16(),
                                    )
                            );
                            if empty {
                                debug!("fetch found nothing: {error}");
                            } else {
                                warn!("fetch failed: {error}");
                            }
                            let (status, err_body) = fetch_error_parts(&error);
                            let mut keys = fetch_guard.finish();
                            let last = keys.pop();
                            for waiter_key in keys {
                                let body =
                                    fetch_failure_from_parts(&waiter_key, status, err_body.clone());
                                let _ = updates.send(Update::Fetched {
                                    key: waiter_key,
                                    body,
                                });
                            }
                            if let Some(waiter_key) = last {
                                let body = fetch_failure_from_parts(&waiter_key, status, err_body);
                                let _ = updates.send(Update::Fetched {
                                    key: waiter_key,
                                    body,
                                });
                            }
                        }
                    }
                });
            }
            Request::ResolveRedirect { key, url } => {
                tokio::spawn(async move {
                    let resolved = resolve_redirect(&url).await;
                    let _ = updates.send(Update::Fetched {
                        key,
                        body: json!({"url": resolved}),
                    });
                });
            }
            Request::PluginProbeUrl { key, url } => {
                tokio::spawn(async move {
                    let ok = matches!(
                        client.fetch_public_limited(&url, 0).await,
                        Ok(dc_http::LimitedGet::Body(_) | dc_http::LimitedGet::TooLarge)
                    );
                    let _ = updates.send(Update::Fetched {
                        key,
                        body: json!({"ok": ok}),
                    });
                });
            }
            Request::FetchPublicJson { key, url } => {
                tokio::spawn(async move {
                    let streaming = crate::ui::is_streaming_public_dataset(&key);
                    let body = match client.fetch_public(&url).await {
                        Ok(bytes) if streaming => {
                            let key_bg = key.clone();
                            let url_bg = url.clone();
                            let ok = tokio::task::spawn_blocking(move || {
                                let ok = crate::ui::ingest_public_dataset(&key_bg, &url_bg, &bytes);
                                drop(bytes);
                                crate::heap_trim::wake();
                                ok
                            })
                            .await
                            .unwrap_or(false);
                            json!({ "streamed": ok })
                        }
                        Ok(bytes) => {
                            serde_json::from_slice::<Value>(&bytes).unwrap_or_else(|error| {
                                warn!("public json not parsed: {error}");
                                Value::Null
                            })
                        }
                        Err(error) => {
                            warn!("public json fetch failed: {error}");
                            if streaming {
                                json!({ "streamed": false })
                            } else {
                                Value::Null
                            }
                        }
                    };
                    let _ = updates.send(Update::Fetched { key, body });
                });
            }
            Request::FriendCloud {
                key,
                width,
                height,
                avatars,
            } => {
                tokio::spawn(async move {
                    let mut pictures = Vec::new();
                    for avatar in avatars {
                        // `loadFriendImage`: a picture that fails is left out.
                        if let Ok(bytes) = client.fetch_public(&avatar.url).await {
                            pictures.push((avatar, bytes));
                        }
                    }
                    let path = tokio::task::spawn_blocking(move || {
                        friend_cloud_png(width, height, &pictures)
                    })
                    .await
                    .ok()
                    .flatten();
                    let _ = updates.send(Update::Fetched {
                        key,
                        body: json!({"path": path.map(|path| path.display().to_string())}),
                    });
                });
            }
            Request::PluginClipUpload {
                key,
                channel,
                path,
                options,
                reply,
            } => {
                tokio::spawn(async move {
                    let mut body = clip_upload(&client, channel, &path, &options, reply).await;
                    body["path"] = json!(path);
                    let _ = updates.send(Update::Fetched { key, body });
                });
            }
            Request::QuestActivityComplete {
                key,
                quest_id,
                app_id,
                target,
            } => {
                if crate::inert::on()
                    || refuses_account_write(&reqwest::Method::POST, "/oauth2/authorize", None)
                {
                    warn!("quest activity auto-complete refused in this run");
                    let _ = updates.send(Update::Fetched {
                        key,
                        body: json!({
                            "ok": false,
                            "quest_id": quest_id,
                            "error": "refused",
                            "refused": true,
                        }),
                    });
                    continue;
                }
                tokio::spawn(async move {
                    let body =
                        quest_activity_complete_flow(&client, &quest_id, &app_id, target, None)
                            .await;
                    let _ = updates.send(Update::Fetched { key, body });
                });
            }
            Request::PluginCloneSticker {
                key,
                guild,
                sticker,
                format,
                name,
                tags,
                description,
            } => {
                tokio::spawn(async move {
                    let body =
                        clone_sticker(&client, guild, sticker, format, &name, &tags, &description)
                            .await;
                    let _ = updates.send(Update::Fetched { key, body });
                });
            }
            Request::PluginRpcAssets { key, app_id, keys } => {
                tokio::spawn(async move {
                    let mut out = serde_json::Map::new();
                    let (links, names): (Vec<String>, Vec<String>) = keys
                        .into_iter()
                        .partition(|key| key.starts_with("http://") || key.starts_with("https://"));
                    if !names.is_empty() {
                        let listed = client
                            .get(&format!("/oauth2/applications/{app_id}/assets"))
                            .await
                            .unwrap_or(Value::Null);
                        for name in names {
                            let id = listed
                                .as_array()
                                .into_iter()
                                .flatten()
                                .find(|asset| asset["name"].as_str() == Some(name.as_str()))
                                .and_then(|asset| asset["id"].as_str().map(str::to_owned));
                            out.insert(name, id.map_or(Value::Null, Value::from));
                        }
                    }
                    if !links.is_empty() {
                        let answer = client
                            .post(
                                &format!("/applications/{app_id}/external-assets"),
                                &json!({"urls": links}),
                            )
                            .await
                            .unwrap_or(Value::Null);
                        for (index, link) in links.into_iter().enumerate() {
                            let path = answer[index]["external_asset_path"].as_str();
                            out.insert(
                                link,
                                path.map_or(Value::Null, |path| Value::from(format!("mp:{path}"))),
                            );
                        }
                    }
                    let _ = updates.send(Update::Fetched {
                        key,
                        body: Value::Object(out),
                    });
                });
            }
            Request::PluginService {
                key,
                method,
                url,
                bearer,
                body,
                ..
            } => {
                tokio::spawn(async move {
                    let body = plugin_service(method, &url, bearer, body).await;
                    let _ = updates.send(Update::Fetched { key, body });
                });
            }
            Request::PluginRawService {
                key,
                method,
                url,
                auth,
                body,
                ..
            } => {
                tokio::spawn(async move {
                    let body = plugin_raw_service(method, &url, auth, body).await;
                    let _ = updates.send(Update::Fetched { key, body });
                });
            }
            Request::PluginAddAttachments {
                key,
                channel,
                message,
                existing,
                paths,
            } => {
                tokio::spawn(async move {
                    let body = add_attachments(&client, channel, message, existing, paths).await;
                    let _ = updates.send(Update::Fetched { key, body });
                });
            }
            Request::PluginFetchBytes { key, url } => {
                tokio::spawn(async move {
                    let body = match client.fetch_public(&url).await {
                        Ok(bytes) => {
                            use base64::Engine as _;
                            json!({
                                "ok": true,
                                "b64": base64::engine::general_purpose::STANDARD.encode(&bytes),
                            })
                        }
                        Err(error) => {
                            warn!("plugin fetch bytes failed: {error}");
                            json!({"ok": false})
                        }
                    };
                    let _ = updates.send(Update::Fetched { key, body });
                });
            }
            Request::PluginFontLoad { key, family } => {
                tokio::spawn(async move {
                    let body = load_google_font(&client, &family).await;
                    let _ = updates.send(Update::Fetched { key, body });
                });
            }
            Request::PluginRichPresenceHttp { key, url, headers } => {
                tokio::spawn(async move {
                    let body = fetch_rich_presence_json(&url, &headers).await;
                    let _ = updates.send(Update::Fetched { key, body });
                });
            }
            Request::PluginTosuOnce { key, url } => {
                tokio::spawn(async move {
                    let body = fetch_tosu_once(&url).await;
                    let _ = updates.send(Update::Fetched { key, body });
                });
            }
            Request::PluginLineStickerFetch { key, url } => {
                tokio::spawn(async move {
                    let body = fetch_line_sticker_page(&url).await;
                    let _ = updates.send(Update::Fetched { key, body });
                });
            }
            Request::PluginSekaiFontLoad { key, urls } => {
                tokio::spawn(async move {
                    let body = fetch_sekai_fonts(&urls).await;
                    let _ = updates.send(Update::Fetched { key, body });
                });
            }
            Request::PluginSongSpotlightResolve { key, url } => {
                tokio::spawn(async move {
                    let song =
                        song_spotlight::parse_link_async(&dc_http::plain::client(), &url).await;
                    let _ = updates.send(Update::Fetched {
                        key,
                        body: json!({"ok": song.is_some(), "song": song}),
                    });
                });
            }
            Request::PluginSongSpotlightRender { key, song } => {
                tokio::spawn(async move {
                    let render =
                        song_spotlight::render_song_async(&dc_http::plain::client(), &song).await;
                    let _ = updates.send(Update::Fetched {
                        key,
                        body: json!({"ok": render.is_some(), "render": render}),
                    });
                });
            }
            Request::PluginSongSpotlightValidate { key, songs } => {
                tokio::spawn(async move {
                    let ok =
                        song_spotlight::validate_many_async(&dc_http::plain::client(), &songs)
                            .await;
                    let _ = updates.send(Update::Fetched {
                        key,
                        body: json!({"ok": ok}),
                    });
                });
            }
            Request::PluginSongSpotlightHttp {
                key,
                method,
                path,
                access,
                refresh,
                body,
                if_modified_since,
                ..
            } => {
                tokio::spawn(async move {
                    let resp = song_spotlight_http(
                        method,
                        &path,
                        &access,
                        &refresh,
                        body,
                        if_modified_since.as_deref(),
                    )
                    .await;
                    let _ = updates.send(Update::Fetched { key, body: resp });
                });
            }
            Request::PluginFileUpload {
                batch_id,
                sources,
                config,
                force_send,
            } => {
                let client = client.clone();
                let updates = updates.clone();
                tokio::spawn(async move {
                    file_upload::run_upload_batch(
                        client,
                        updates,
                        batch_id,
                        sources,
                        *config,
                        force_send,
                    )
                    .await;
                });
            }
            Request::PluginFileUploadCancel { batch_id } => {
                file_upload::cancel_batch(batch_id);
            }
            Request::PluginLyricsFetch {
                key,
                artist,
                title,
                translate_to,
            } => {
                tokio::spawn(async move {
                    let body =
                        fetch_music_lyrics(&artist, &title, translate_to.as_deref()).await;
                    let _ = updates.send(Update::Fetched { key, body });
                });
            }
            Request::PluginTidalCommand { ws_url, command } => {
                tidal_ws_dispatch(&updates, ws_url, command);
            }
            Request::PluginXSOverlay {
                prefer_udp,
                ws_port,
                payload,
            } => {
                tokio::spawn(async move {
                    send_xsoverlay(prefer_udp, ws_port, payload).await;
                });
            }
            Request::PluginTranslate {
                key,
                text,
                target,
                toki,
                sitelen,
                shavian,
            } => {
                tokio::spawn(async move {
                    let body = translate_plus(&client, text, &target, toki, sitelen, shavian)
                        .await
                        .unwrap_or(Value::Null);
                    let _ = updates.send(Update::Fetched { key, body });
                });
            }
            Request::PluginTranslateExt {
                key,
                service,
                secret,
                source,
                target,
                text,
            } => {
                tokio::spawn(async move {
                    let body = translate_ext(&client, service, &secret, &source, &target, &text)
                        .await
                        .unwrap_or(Value::Null);
                    let _ = updates.send(Update::Fetched { key, body });
                });
            }
            Request::GifProvider {
                key,
                provider,
                ask,
                limit,
            } => {
                tokio::spawn(async move {
                    use crate::plugins::gif_provider::{self as gif, Ask, Provider};
                    let json = |url: String| {
                        let client = client.clone();
                        async move {
                            let bytes = client.fetch_public(&url).await.ok()?;
                            serde_json::from_slice::<Value>(&bytes).ok()
                        }
                    };
                    let body = match &ask {
                        Ask::Share { .. } => {
                            if let Some(url) = gif::address(provider, &ask, 0, "", 0) {
                                let _ = json(url).await;
                            }
                            return;
                        }
                        Ask::Categories => match gif::address(provider, &ask, 0, "", 0) {
                            Some(url) => json(url)
                                .await
                                .map_or(Value::Null, |body| gif::categories(provider, &body)),
                            None => Value::Null,
                        },
                        Ask::Trending | Ask::Search(_) => {
                            // `fetchTenorResults` follows `next` until the limit; Giphy pages by offset.
                            let mut items: Vec<Value> = Vec::new();
                            let mut pos = String::new();
                            let mut offset = 0;
                            let mut failed = false;
                            while (items.len() as u32) < limit {
                                let size = (limit - items.len() as u32).min(gif::PAGE);
                                let Some(url) = gif::address(provider, &ask, size, &pos, offset)
                                else {
                                    break;
                                };
                                let Some(body) = json(url).await else {
                                    failed = items.is_empty();
                                    break;
                                };
                                let (page, next) = gif::page(provider, &body);
                                if page.is_empty() {
                                    break;
                                }
                                let before = items.len();
                                items.extend(page);
                                offset += size;
                                match (provider, next) {
                                    (Provider::Tenor, Some(next))
                                        if next != pos && items.len() > before =>
                                    {
                                        pos = next
                                    }
                                    (Provider::Giphy, _) if items.len() > before => {}
                                    _ => break,
                                }
                            }
                            if failed {
                                Value::Null
                            } else {
                                gif::results(provider, &items, limit as usize)
                            }
                        }
                    };
                    let _ = updates.send(Update::Fetched { key, body });
                });
            }
            Request::FetchZip { key, url, native } => {
                tokio::spawn(async move {
                    use crate::plugins::zip_preview as zip;
                    let fetch_url = native.as_ref().map_or_else(
                        || url.clone(),
                        |path| format!("https://cdn.discordapp.com/attachments/{path}"),
                    );
                    // Only Discord's hosts are fetched for a preview, whoever asked (`zip::load`).
                    if native.is_none() && zip::load(&url) != zip::Load::Discord {
                        zip::reject(&url, zip::NOT_FETCHED.to_owned());
                        let _ = updates.send(Update::Fetched {
                            key,
                            body: Value::Null,
                        });
                        return;
                    }
                    let fetched = client
                        .fetch_public_limited(&fetch_url, zip::MAX_ZIP_BYTES)
                        .await;
                    let bytes = match (fetched, native.is_some()) {
                        (Ok(dc_http::LimitedGet::Body(bytes)), _) => Ok(bytes),
                        (Ok(dc_http::LimitedGet::TooLarge), _) => Err(zip::TOO_LARGE.to_owned()),
                        (Ok(dc_http::LimitedGet::Status(status, reason)), true) => {
                            Err(format!("Fetch failed: {status} {reason}"))
                        }
                        (Ok(dc_http::LimitedGet::Status(..)), false) => {
                            Err("Could not fetch ZIP.".to_owned())
                        }
                        (Err(error), _) => Err(error.to_string()),
                    };
                    let parsed = match bytes {
                        Ok(bytes) => tokio::task::spawn_blocking(move || zip::parse(&bytes))
                            .await
                            .unwrap_or_else(|_| Err("Failed to preview ZIP.".to_owned())),
                        Err(message) => Err(message),
                    };
                    match parsed {
                        Ok(archive) => {
                            zip::set_state(&url, zip::State::Resolved(std::sync::Arc::new(archive)))
                        }
                        Err(message) => zip::reject(&url, message),
                    }
                    let _ = updates.send(Update::Fetched {
                        key,
                        body: Value::Null,
                    });
                });
            }
            Request::FetchCdn { key, url, etag } => {
                tokio::spawn(async move {
                    let update = match client.fetch_public_conditional(&url, etag.as_deref()).await
                    {
                        Ok(dc_http::ConditionalGet::NotModified { etag }) => {
                            Update::DetectablesCdn {
                                key,
                                status: 304,
                                etag,
                                games: None,
                            }
                        }
                        Ok(dc_http::ConditionalGet::Ok { etag, bytes }) => {
                            let parse_key = key.clone();
                            let parse_etag = etag.clone();
                            let games = tokio::task::spawn_blocking(move || {
                                crate::games::parse_and_cache_cdn(
                                    &parse_key,
                                    parse_etag.as_deref(),
                                    &bytes,
                                )
                            })
                            .await
                            .ok()
                            .flatten();
                            Update::DetectablesCdn {
                                key,
                                status: 200,
                                etag,
                                games,
                            }
                        }
                        Err(error) => {
                            warn!("cdn fetch failed for {key}: {error}");
                            Update::DetectablesCdn {
                                key,
                                status: 0,
                                etag: None,
                                games: None,
                            }
                        }
                    };
                    let _ = updates.send(update);
                });
            }
            Request::VoiceState {
                guild,
                channel,
                self_mute,
                self_deaf,
                self_video,
                flags,
            } => {
                let data = json!({
                    // A DM or group DM call has no guild: `guildId` is `null` in `voiceStateUpdate` (module 868).
                    "guild_id": (guild != 0).then(|| guild.to_string()),
                    "channel_id": channel.map(|channel| channel.to_string()),
                    "self_mute": self_mute,
                    "self_deaf": self_deaf,
                    "self_video": self_video,
                    "flags": flags,
                });
                VOICE_OPEN.store(channel.is_some(), std::sync::atomic::Ordering::Relaxed);
                let _ = commands.send(Command::Send {
                    op: Op::VoiceStateUpdate,
                    data,
                });
            }
            Request::System(event) => {
                let _ = commands.send(Command::System(event));
            }
            Request::Presence {
                status,
                activities,
                since,
                afk,
            } => {
                if !crate::games::presence_refused(crate::storage::is_capture_run()) {
                    let data = crate::games::presence_body_idle(&status, &activities, since, afk);
                    let _ = commands.send(Command::Send {
                        op: Op::PresenceUpdate,
                        data,
                    });
                }
            }
            Request::StreamOp { op, data } => {
                let _ = commands.send(Command::Send { op, data });
            }
            Request::StreamConnect {
                join,
                source,
                hub,
                controls,
                generation,
            } => {
                let key = join.key;
                let (task, mut events) = dc_voice::connect_stream(join, source, &hub, &controls);
                let updates = updates.clone();
                tokio::spawn(async move {
                    while let Some(event) = events.recv().await {
                        if let dc_voice::StreamEvent::Preview { jpeg } = &event {
                            let client = client.clone();
                            let body = preview_body(jpeg);
                            tokio::spawn(async move {
                                let route = format!("/streams/{key}/preview");
                                if let Err(error) = client.post(&route, &body).await {
                                    warn!("stream preview failed: {error}");
                                }
                            });
                            continue;
                        }
                        if updates
                            .send(Update::Stream {
                                generation,
                                key,
                                event,
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                    let _ = task.await;
                });
            }
            Request::VoiceConnect {
                join,
                controls,
                generation,
            } => {
                let (task, mut events) = dc_voice::connect(join, &controls);
                let updates = updates.clone();
                tokio::spawn(async move {
                    while let Some(event) = events.recv().await {
                        if updates.send(Update::Voice(generation, event)).is_err() {
                            break;
                        }
                    }
                    let _ = task.await;
                });
            }
            Request::SoundboardSounds { guilds } => {
                let ids: Vec<String> = guilds.iter().map(u64::to_string).collect();
                let _ = commands.send(Command::Send {
                    op: Op::RequestSoundboardSounds,
                    data: json!({"guild_ids": ids}),
                });
            }
            Request::GuildMembers {
                guilds,
                query,
                limit,
                user_ids,
            } => {
                for data in guild_member_requests(&guilds, &query, limit, &user_ids) {
                    let _ = commands.send(Command::Send {
                        op: Op::RequestGuildMembers,
                        data,
                    });
                }
            }
            Request::Subscribe { subscriptions } => {
                for data in dc_state::guild_subscriptions::bulk_payloads(&subscriptions) {
                    debug!("guild subscriptions sent: {data}");
                    let _ = commands.send(Command::Send {
                        op: Op::GuildSubscriptionsBulk,
                        data,
                    });
                }
            }
            Request::ForumUnreads {
                guild,
                channel,
                threads,
            } => {
                let threads: Vec<Value> = threads
                    .iter()
                    .map(|(thread, ack)| {
                        json!({"thread_id": thread.to_string(), "ack_message_id": ack.to_string()})
                    })
                    .collect();
                let _ = commands.send(Command::Send {
                    op: Op::RequestForumUnreads,
                    data: json!({"guild_id": guild.to_string(), "channel_id": channel.to_string(), "threads": threads}),
                });
            }
            Request::Sprite { key, tint } => {
                tokio::spawn(async move {
                    match fetch_cached_sheet(&client, EMOJI_SPRITE)
                        .await
                        .map(|bytes| emoji_cell(&bytes, tint))
                    {
                        Ok(Ok(bytes)) => {
                            let _ = updates.send(Update::Image { key, bytes });
                        }
                        Ok(Err(error)) => warn!("sprite failed: {error}"),
                        Err(error) => warn!("sprite failed: {error}"),
                    }
                });
            }
            Request::EmojiButtonSprites => {
                tokio::spawn(async move {
                    match fetch_cached_sheet(&client, EMOJI_SPRITE_COLORED).await {
                        Ok(bytes) => {
                            let cut = tokio::task::spawn_blocking(move || {
                                sheet_cells(&bytes, 77, 20, "button-sprite")
                            })
                            .await;
                            match cut {
                                Ok(Ok(cells)) => {
                                    let _ = updates.send(Update::Images(cells));
                                }
                                Ok(Err(error)) => warn!("emoji button sprite failed: {error}"),
                                Err(error) => warn!("emoji button sprite failed: {error}"),
                            }
                        }
                        Err(error) => warn!("emoji button sprite failed: {error}"),
                    }
                });
            }
            Request::EmojiSheet => {
                tokio::spawn(async move {
                    let _build = EMOJI_SHEET_BUILD.lock().await;
                    let fail = |updates: &mpsc::UnboundedSender<Update>| {
                        let _ = updates.send(Update::ImageFailed {
                            key: "emoji-sheet".to_owned(),
                            failure: crate::ui::image_retry::Failure::Transient,
                        });
                    };
                    // Process EMOJI_SHEET and DIVERSITY_SHEET sequentially so only one sheet PNG
                    // and one streaming row band live on the heap at a time.
                    for (url, count, columns, prefix) in emoji_sheets() {
                        let diversity = prefix == "dsprite";
                        if keeps_cell_packs() {
                            let pack = cell_pack_url(url, count, columns, prefix);
                            let legacy = legacy_cell_pack_url(url, count, columns, prefix);
                            let pack_for_open = pack.clone();
                            let indexed = disk_cache_io(move || {
                                crate::ui::shop::art_cache::remove_raw(&legacy);
                                if let Some(existing) = get_emoji_pack(diversity) {
                                    let valid = std::fs::metadata(&existing.path).is_ok_and(|m| {
                                        m.is_file() && m.len() == existing.table.file_len
                                    });
                                    if valid {
                                        return true;
                                    }
                                    invalidate_emoji_pack(diversity, existing.generation);
                                }
                                let Some(path) =
                                    crate::ui::shop::art_cache::raw_path(&pack_for_open)
                                else {
                                    return false;
                                };
                                let Some(table) = open_cell_pack_table(&path) else {
                                    return false;
                                };
                                store_emoji_pack(diversity, path, table);
                                true
                            })
                            .await
                            .unwrap_or(false);
                            if indexed {
                                continue;
                            }
                            let bytes = match fetch_cached_sheet(&client, url).await {
                                Ok(bytes) => bytes,
                                Err(error) => {
                                    warn!("emoji sheet failed: {error}");
                                    fail(&updates);
                                    return;
                                }
                            };
                            let built = disk_cache_io(move || {
                                crate::ui::shop::art_cache::write_raw_stream(&pack, |file| {
                                    write_sheet_cell_pack(&bytes, count, columns, file)
                                })
                            })
                            .await;
                            match built {
                                Some(Ok(Ok((path, table)))) => {
                                    store_emoji_pack(diversity, path, table);
                                }
                                Some(Ok(Err(error))) => {
                                    warn!("emoji sheet pack failed: {error}");
                                    fail(&updates);
                                    return;
                                }
                                Some(Err(error)) => {
                                    warn!("emoji sheet pack write failed: {error}");
                                    fail(&updates);
                                    return;
                                }
                                None => {
                                    warn!("emoji sheet pack task cancelled");
                                    fail(&updates);
                                    return;
                                }
                            }
                        } else {
                            let bytes = match fetch_cached_sheet(&client, url).await {
                                Ok(bytes) => bytes,
                                Err(error) => {
                                    warn!("emoji sheet failed: {error}");
                                    fail(&updates);
                                    return;
                                }
                            };
                            let cut = tokio::task::spawn_blocking(move || {
                                sheet_cells(&bytes, count, columns, prefix)
                            })
                            .await;
                            match cut {
                                Ok(Ok(cells)) => {
                                    let _ = updates.send(Update::Images(cells));
                                }
                                Ok(Err(error)) => {
                                    warn!("emoji sheet failed: {error}");
                                    fail(&updates);
                                    return;
                                }
                                Err(error) => {
                                    warn!("emoji sheet failed: {error}");
                                    fail(&updates);
                                    return;
                                }
                            }
                        }
                    }
                    let _ = updates.send(Update::EmojiSheetReady);
                });
            }
            Request::EmojiCells(keys) => {
                let mut sprite = Vec::new();
                let mut dsprite = Vec::new();
                for key in &keys {
                    if let Some((diversity, index)) = parse_cell_key(key) {
                        if diversity {
                            dsprite.push(index);
                        } else {
                            sprite.push(index);
                        }
                    }
                }
                if !sprite.is_empty() || !dsprite.is_empty() {
                    tokio::spawn(async move {
                        let result = disk_cache_io(move || {
                            let mut loaded = Vec::with_capacity(sprite.len() + dsprite.len());
                            let stale_sprite =
                                read_pack_cells_batch(false, "sprite", &mut sprite, &mut loaded);
                            let stale_dsprite =
                                read_pack_cells_batch(true, "dsprite", &mut dsprite, &mut loaded);
                            (loaded, stale_sprite || stale_dsprite)
                        })
                        .await;
                        if let Some((loaded, stale)) = result {
                            if !loaded.is_empty() {
                                let _ = updates.send(Update::Images(loaded));
                            }
                            if stale {
                                let _ = updates.send(Update::EmojiSheetStale);
                            }
                        }
                    });
                }
            }
            Request::Image { key, url } => {
                let flight = InFlight::start();
                crate::start_trace::mark("img_first_req");
                tokio::spawn(async move {
                    let _flight = flight;
                    // A `data:` picture (UserPFP's uploaded avatars) is decoded here, never fetched.
                    if let Some(bytes) = data_url_bytes(&url) {
                        crate::latency::image_bytes(&key, crate::latency::Source::Inline);
                        let _ = updates.send(Update::Image { key, bytes });
                        return;
                    }
                    // Not in the pinned client: a picture MessageLoggerEnhanced saved, read from its file.
                    if let Some(bytes) =
                        crate::plugins::message_logger_enhanced::saved_image_bytes(&url)
                    {
                        crate::latency::image_bytes(&key, crate::latency::Source::Inline);
                        let _ = updates.send(Update::Image { key, bytes });
                        return;
                    }
                    // A Shop or CDN picture kept on disk is drawn at once; a stale one is fetched again behind it.
                    let shop_box = shop_art_box(&key);
                    let cache_raw =
                        !key.starts_with("shop:img:") && disk_cacheable_raw_image(&key, &url);
                    if key.starts_with("shop:img:") {
                        let (at, drawn_in) = (url.clone(), shop_box);
                        let cached = disk_cache_io(move || {
                            crate::ui::shop::art_cache::read(&at, drawn_in)
                        })
                        .await
                        .flatten();
                        if let Some(cached) = cached {
                            let flattened_anim = is_shop_animated_url(&url)
                                && !crate::ui::gif_tiles::animated(&cached.bytes);
                            if !flattened_anim {
                                crate::latency::image_bytes(&key, crate::latency::Source::Disk);
                                let _ = updates.send(Update::Image {
                                    key: key.clone(),
                                    bytes: cached.bytes,
                                });
                                if disk_copy_is_final(&key, &url, cached.stale) {
                                    return;
                                }
                            }
                        }
                    } else if cache_raw {
                        let at = url.clone();
                        let lottie_still = is_lottie_still(&key, &at);
                        let mut served_lottie_still = false;
                        if lottie_still {
                            let still_at = at.clone();
                            let still = disk_cache_io(move || {
                                crate::ui::shop::art_cache::read_lottie_still(&still_at)
                            })
                            .await
                            .flatten();
                            if let Some(still) = still {
                                crate::latency::image_bytes(&key, crate::latency::Source::Disk);
                                let _ = updates.send(Update::Image {
                                    key: key.clone(),
                                    bytes: still.bytes,
                                });
                                if disk_copy_is_final(&key, &url, still.stale) {
                                    return;
                                }
                                served_lottie_still = true;
                            }
                        }
                        let cached = if served_lottie_still {
                            None
                        } else {
                            disk_cache_io(move || crate::ui::shop::art_cache::read_raw(&at))
                                .await
                                .flatten()
                        };
                        if let Some(cached) = cached {
                            let needs_mp4_decode =
                                is_picker_image(&key) && cached.bytes.get(4..8) == Some(b"ftyp");
                            let decoded = if lottie_still || needs_mp4_decode {
                                let image_key = key.clone();
                                let pool = if lottie_still {
                                    &LOTTIE_STILLS
                                } else {
                                    &IMAGE_DRAWS
                                };
                                let _slot = pool.acquire().await;
                                tokio::task::spawn_blocking(move || {
                                    cached_image_bytes(&image_key, lottie_still, cached.bytes)
                                })
                                .await
                                .ok()
                                .flatten()
                            } else {
                                cached_image_bytes(&key, false, cached.bytes)
                            };
                            if let Some(bytes) = decoded {
                                if lottie_still {
                                    let still_at = url.clone();
                                    let png_for_cache = bytes.clone();
                                    save_to_disk_cache(move || {
                                        crate::ui::shop::art_cache::write_lottie_still(
                                            &still_at,
                                            &png_for_cache,
                                        );
                                    });
                                }
                                crate::latency::image_bytes(&key, crate::latency::Source::Disk);
                                let _ = updates.send(Update::Image {
                                    key: key.clone(),
                                    bytes,
                                });
                                if disk_copy_is_final(&key, &url, cached.stale) {
                                    return;
                                }
                            }
                        }
                    }
                    #[cfg(feature = "capture")]
                    let asked = std::time::Instant::now();
                    #[cfg(feature = "capture")]
                    let injected = injected_image_failure(&key);
                    #[cfg(not(feature = "capture"))]
                    let injected = false;
                    let fetched = if injected {
                        Err(("injected failure".to_owned(), injected_image_status()))
                    } else {
                        // Acquire background/chrome concurrency budget before entering IMAGE_INFLIGHT so high-priority
                        // chat media and server/badge chrome assets never stall behind bulk Shop/GIF fetches.
                        let _bg_slot = if is_high_priority_image(&key) {
                            None
                        } else if is_chrome_priority_image(&key) {
                            Some(IMAGE_FETCHES_CHROME.acquire().await)
                        } else if is_picker_image(&key) {
                            Some(IMAGE_FETCHES_PICKER.acquire().await)
                        } else if key.starts_with("shop:img:") {
                            Some(IMAGE_FETCHES_SHOP.acquire().await)
                        } else {
                            Some(IMAGE_FETCHES_BG.acquire().await)
                        };
                        let dedup_key = url.clone();
                        let existing_rx = {
                            IMAGE_INFLIGHT
                                .lock()
                                .ok()
                                .and_then(|map| map.get(&dedup_key).map(|tx| tx.subscribe()))
                        };
                        let waited = if let Some(mut rx) = existing_rx {
                            rx.recv()
                                .await
                                .ok()
                                .map(|res| res.map(|bytes| (*bytes).clone()))
                        } else {
                            None
                        };
                        if let Some(res) = waited {
                            res
                        } else {
                            let (tx, _guard) = {
                                let (tx, _) = tokio::sync::broadcast::channel(8);
                                let inserted = if let Ok(mut map) = IMAGE_INFLIGHT.lock() {
                                    map.insert(dedup_key.clone(), tx.clone());
                                    true
                                } else {
                                    false
                                };
                                (
                                    tx,
                                    inserted.then(|| InFlightUrlGuard { key: dedup_key }),
                                )
                            };
                            let _slot = IMAGE_FETCHES.acquire().await;
                            #[cfg(feature = "capture")]
                            let checked = download_image(&client, &key, &url, asked).await;
                            #[cfg(not(feature = "capture"))]
                            let checked = download_image(&client, &key, &url).await;
                            let shared = checked
                                .as_ref()
                                .map(|b| Arc::new(b.clone()))
                                .map_err(Clone::clone);
                            let _ = tx.send(shared);
                            checked
                        }
                    };
                    if fetched.is_ok() {
                        crate::latency::image_bytes(&key, crate::latency::Source::Network);
                    }
                    match fetched {
                        // (`nitro-art:gift-box` is the Gift Inventory's PNG, a different picture.)
                        Ok(bytes)
                            if key == "nitro-art:gift-box-lottie"
                                || key.starts_with(crate::ui::GIFT_BOX_KEY) =>
                        {
                            // The Gift Nitro box (module 446263, the Standard Box loop file): one frame at twice its
                            // 435px width, drawn off the UI thread. A gift card's box (`gift-box:{style}:{state}`)
                            // is drawn once at the file's own 900px width, which covers its 234px at any scale the
                            // card is shown at, and the first frame (what the component shows without motion).
                            let _slot = IMAGE_DRAWS.acquire().await;
                            let side = if key.starts_with(crate::ui::GIFT_BOX_KEY) {
                                900
                            } else {
                                870
                            };
                            // Frames 0 to 8 and 60 to 71 are the resting pose the capture shows.
                            match tokio::task::spawn_blocking(move || {
                                gift_box_png(&bytes, side, 0.)
                            })
                            .await
                            {
                                Ok(Some(bytes)) => {
                                    let _ = updates.send(Update::Image { key, bytes });
                                }
                                _ => {
                                    warn!("lottie failed");
                                    let _ = updates.send(Update::ImageFailed {
                                        key,
                                        failure: crate::ui::image_retry::Failure::Transient,
                                    });
                                }
                            }
                        }
                        Ok(bytes)
                            if url
                                .split(['?', '#'])
                                .next()
                                .is_some_and(|path| path.ends_with(".riv")) =>
                        {
                            // Rive art (the Shop's Nitro credit coins): the first frame of the artboard named after
                            // the `#`, its spaces written as underscores, drawn off the UI thread.
                            let artboard = url
                                .split_once('#')
                                .map_or(String::new(), |(_, name)| name.replace('_', " "));
                            let _slot = IMAGE_DRAWS.acquire().await;
                            match tokio::task::spawn_blocking(move || {
                                crate::rive::first_frame_png(&bytes, &artboard, 512)
                            })
                            .await
                            {
                                Ok(Some(bytes)) => {
                                    let _ = updates.send(Update::Image { key, bytes });
                                }
                                _ => {
                                    warn!("rive failed");
                                    let _ = updates.send(Update::ImageFailed {
                                        key,
                                        failure: crate::ui::image_retry::Failure::Transient,
                                    });
                                }
                            }
                        }
                        Ok(bytes) if is_lottie_still(&key, &url) => {
                            // Lottie sticker art: one frame at twice the picker's cell, drawn off the UI thread.
                            let raw_for_cache = cache_raw.then(|| bytes.clone());
                            let _slot = LOTTIE_STILLS.acquire().await;
                            match tokio::task::spawn_blocking(move || {
                                crate::lottie::first_frame_png(&bytes, 192)
                            })
                            .await
                            {
                                Ok(Some(bytes)) => {
                                    if let Some(raw) = raw_for_cache {
                                        let at = url.clone();
                                        let png_for_cache = bytes.clone();
                                        save_to_disk_cache(move || {
                                            crate::ui::shop::art_cache::write_raw(&at, &raw);
                                            crate::ui::shop::art_cache::write_lottie_still(
                                                &at,
                                                &png_for_cache,
                                            );
                                        });
                                    }
                                    let _ = updates.send(Update::Image { key, bytes });
                                }
                                _ => {
                                    warn!("lottie failed");
                                    let _ = updates.send(Update::ImageFailed {
                                        key,
                                        failure: crate::ui::image_retry::Failure::Transient,
                                    });
                                }
                            }
                        }
                        Ok(bytes) if key.starts_with("shop:img:") => {
                            // The Shop's pictures come at the size of the artwork (a banner can be 3000 pixels
                            // wide); decoded for the screen they would hold hundreds of megabytes. They are cut down
                            // here, off the UI thread, to what the window can show.
                            let side = SHOP_IMAGE_SIDE.load(std::sync::atomic::Ordering::Relaxed);
                            let scale =
                                SHOP_SCALE.load(std::sync::atomic::Ordering::Relaxed) as f32 / 100.;
                            let drawn_in = SHOP_FIT
                                .lock()
                                .ok()
                                .and_then(|mut boxes| boxes.as_mut()?.remove(&key));
                            let _slot = SHOP_DRAWS.acquire().await;
                            let fitted = tokio::task::spawn_blocking(move || {
                                match drawn_in {
                                    Some((width, height)) => crate::ui::image_fit::fit_box(
                                        &bytes,
                                        width * scale,
                                        height * scale,
                                        side,
                                    ),
                                    None => crate::ui::image_fit::fit(&bytes, side),
                                }
                                .unwrap_or(bytes)
                            })
                            .await;
                            match fitted {
                                Ok(bytes) => {
                                    let (at, written) = (url.clone(), bytes.clone());
                                    save_to_disk_cache(move || {
                                        crate::ui::shop::art_cache::write(&at, shop_box, &written)
                                    });
                                    let _ = updates.send(Update::Image { key, bytes });
                                }
                                Err(_) => {
                                    let _ = updates.send(Update::ImageFailed {
                                        key,
                                        failure: crate::ui::image_retry::Failure::Transient,
                                    });
                                }
                            }
                        }
                        Ok(bytes)
                            if is_picker_image(&key)
                                && bytes.len() >= 12
                                && &bytes[4..8] == b"ftyp" =>
                        {
                            if cache_raw {
                                let (at, written) = (url.clone(), bytes.clone());
                                save_to_disk_cache(move || {
                                    crate::ui::shop::art_cache::write_raw(&at, &written);
                                });
                            }
                            let _decode = IMAGE_DRAWS.acquire().await;
                            let png = tokio::task::spawn_blocking(move || {
                                crate::video_clip::mp4_first_frame_png(&bytes)
                            })
                            .await
                            .ok()
                            .flatten();
                            match png {
                                Some(png) => {
                                    let _ = updates.send(Update::Image { key, bytes: png });
                                }
                                None => {
                                    let _ = updates.send(Update::ImageFailed {
                                        key,
                                        failure: crate::ui::image_retry::Failure::Transient,
                                    });
                                }
                            }
                        }
                        Ok(bytes) if url.starts_with(crate::ui::cdn::SPOTIFY_IMAGES) => {
                            // Spotify's album art is 640px; a card draws it at 100px at most. Drawn from the whole
                            // file the GPU would sample it down five times and more, which aliases (the official
                            // client's Chromium filters it), and the decoded copy would hold 1.6 MB. It is cut to the
                            // card's size times the window scale here, off the UI thread, with a proper filter.
                            let scale =
                                SHOP_SCALE.load(std::sync::atomic::Ordering::Relaxed) as f32 / 100.;
                            let side =
                                crate::ui::cdn::side_for(crate::ui::cdn::ACTIVITY_ART_DRAWN, scale);
                            let _slot = IMAGE_DRAWS.acquire().await;
                            let fitted = tokio::task::spawn_blocking(move || {
                                crate::ui::image_fit::fit(&bytes, side).unwrap_or(bytes)
                            })
                            .await;
                            match fitted {
                                Ok(bytes) => {
                                    let _ = updates.send(Update::Image { key, bytes });
                                }
                                Err(_) => {
                                    let _ = updates.send(Update::ImageFailed {
                                        key,
                                        failure: crate::ui::image_retry::Failure::Transient,
                                    });
                                }
                            }
                        }
                        Ok(bytes) => {
                            if cache_raw {
                                let (at, written) = (url.clone(), bytes.clone());
                                save_to_disk_cache(move || {
                                    crate::ui::shop::art_cache::write_raw(&at, &written);
                                });
                            }
                            let _ = updates.send(Update::Image { key, bytes });
                        }
                        Err((error, status)) => {
                            warn!("image failed: {error}");
                            #[cfg(feature = "capture")]
                            if let Ok(mut errors) = IMAGE_ERRORS.lock() {
                                errors.insert(key.clone(), error.clone());
                            }
                            let _ = updates.send(Update::ImageFailed {
                                key,
                                failure: crate::ui::image_retry::Failure::of_status(status),
                            });
                        }
                    }
                });
            }
        }
    }
}

/// Whether `url` is a Discord signed CDN attachment URL that `POST /attachments/refresh-urls` can re-sign
/// when its `ex=` token expires during a long-running session.
pub(crate) fn is_refreshable_discord_attachment_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.starts_with("https://cdn.discordapp.com/attachments/")
        || lower.starts_with("https://media.discordapp.net/attachments/")
        || lower.starts_with("https://cdn.discordapp.com/ephemeral-attachments/")
        || lower.starts_with("https://media.discordapp.net/ephemeral-attachments/")
}

/// Applies refreshed `ex`/`is`/`hm` signature params from `POST /attachments/refresh-urls` while preserving
/// any `media.discordapp.net` proxy host and resize/format query parameters from `original`.
pub(crate) fn apply_refreshed_attachment_url(original: &str, refreshed: &str) -> String {
    let orig_no_frag = original.split('#').next().unwrap_or(original);
    let orig_query = orig_no_frag.split('?').nth(1).unwrap_or("");
    let extra_params: Vec<&str> = orig_query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .filter(|pair| {
            let key = pair.split('=').next().unwrap_or("");
            matches!(key, "width" | "height" | "format" | "quality" | "animated")
        })
        .collect();
    let mut out = refreshed.trim_end_matches('&').to_owned();
    if original
        .to_ascii_lowercase()
        .starts_with("https://media.discordapp.net/")
        && !extra_params.is_empty()
        && let Some(rest) = out.strip_prefix("https://cdn.discordapp.com/")
    {
        out = format!("https://media.discordapp.net/{rest}");
    }
    let existing_query = out.split('?').nth(1).unwrap_or("").to_owned();
    for pair in extra_params {
        let key = pair.split('=').next().unwrap_or("");
        let has_key = existing_query
            .split('&')
            .any(|p| p.split('=').next() == Some(key));
        if !has_key {
            out.push(if out.contains('?') { '&' } else { '?' });
            out.push_str(pair);
        }
    }
    out
}

async fn refresh_discord_attachment_url(client: &dc_http::Client, url: &str) -> Option<String> {
    let body = serde_json::json!({ "attachment_urls": [url] });
    let reply = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        client.post("/attachments/refresh-urls", &body),
    )
    .await
    .ok()?
    .ok()?;
    let refreshed = reply["refreshed_urls"]
        .as_array()?
        .iter()
        .find_map(|entry| entry["refreshed"].as_str().filter(|s| !s.is_empty()))?;
    Some(apply_refreshed_attachment_url(url, refreshed))
}

/// The body of an `Update::Fetched` for a failed `Request::Fetch`, one shape for every key: `fetch_failed` marks
/// it, `status` is the HTTP status (0 for a transport error), `body` the response. The invite lookup and the two
/// feeds that read their own flags keep them beside it.
/// A 404 the official client takes as an empty result and does not report: a user with no note
/// (`USER_NOTE_UPDATE` with no note), a guild with no welcome screen, an application command index that is not
/// there, and the saved messages of an account without them (`SAVED_MESSAGES_UPDATE` with nothing).
pub(crate) fn expected_empty_reply(method: &reqwest::Method, route: &str, status: u16) -> bool {
    if status != 404 || method != reqwest::Method::GET {
        return false;
    }
    let path = route.split('?').next().unwrap_or(route);
    let segments: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    matches!(
        segments.as_slice(),
        ["users", "@me", "notes", _]
            | ["users", "@me", "saved-messages"]
            | ["users", "@me", "application-command-index"]
            | ["guilds", _, "welcome-screen"]
            | [
                "guilds" | "channels" | "applications",
                _,
                "application-command-index"
            ]
    )
}

fn fetch_error_parts(error: &dc_http::Error) -> (u16, Value) {
    match error {
        dc_http::Error::Status { status, body, .. } => (status.as_u16(), body.clone()),
        // The wait the last 429 asked for stays where readers of a 429 body look (`body.retry_after`, seconds).
        dc_http::Error::RateLimited { retry_after, .. } => (
            429,
            retry_after.map_or(Value::Null, |seconds| json!({"retry_after": seconds})),
        ),
        _ => (0, Value::Null),
    }
}

fn fetch_failure_from_parts(key: &str, status: u16, body: Value) -> Value {
    let mut out = json!({"ok": false, "fetch_failed": true, "status": status, "body": body});
    if key.starts_with("invite:") {
        // 970163 resolves failures to an absent invite, with a separate USER_BANNED marker; the error body is not
        // kept.
        out["invite_resolve_failed"] = json!(true);
        out["banned"] = json!(out["body"]["code"] == 40007);
        out["body"] = Value::Null;
    } else if key.starts_with("activity-shelf:") || key == "content-inventory:feed" {
        out["error"] = json!(true);
    }
    out
}

#[cfg(test)]
pub(crate) fn fetch_failure(key: &str, error: &dc_http::Error) -> Value {
    let (status, body) = fetch_error_parts(error);
    fetch_failure_from_parts(key, status, body)
}

/// What a plugin service call sends (`Request::PluginService`).
pub enum ServiceBody {
    None,
    Json(Value),
    /// `multipart/form-data`: text fields, and files read from disk at send time.
    Form(Vec<(String, ServicePart)>),
}

pub enum ServicePart {
    Text(String),
    File {
        path: std::path::PathBuf,
        name: String,
        mime: String,
    },
}

/// Not in the pinned client: a plugin service call (`Request::PluginService`). A Discord address is refused, so a
/// service token never reaches Discord and the account's never leaves for the service.
async fn plugin_service(
    method: reqwest::Method,
    url: &str,
    bearer: Option<String>,
    body: ServiceBody,
) -> Value {
    if is_discord_url(url) || !url.starts_with("https://") {
        warn!("plugin service call refused: not a service address");
        return json!({"ok": false, "status": 0, "body": null});
    }
    let mut request = dc_http::plain::client()
        .request(method, dc_proto::replay::rewrite(url).as_ref())
        .header(reqwest::header::ACCEPT, "application/json, text/plain");
    if let Some(bearer) = bearer {
        request = request.bearer_auth(bearer);
    }
    request = match body {
        ServiceBody::None => request,
        ServiceBody::Json(value) => request.json(&value),
        ServiceBody::Form(parts) => {
            let mut form = reqwest::multipart::Form::new();
            for (name, part) in parts {
                form = match part {
                    ServicePart::Text(text) => form.text(name, text),
                    ServicePart::File {
                        path,
                        name: file,
                        mime,
                    } => {
                        let Ok(Ok(bytes)) =
                            tokio::task::spawn_blocking(move || std::fs::read(path)).await
                        else {
                            warn!("plugin service file not read");
                            return json!({"ok": false, "status": 0, "body": null});
                        };
                        let Ok(part) = reqwest::multipart::Part::bytes(bytes)
                            .file_name(file)
                            .mime_str(&mime)
                        else {
                            return json!({"ok": false, "status": 0, "body": null});
                        };
                        form.part(name, part)
                    }
                };
            }
            request.multipart(form)
        }
    };
    match request.send().await {
        Ok(response) => {
            let status = response.status();
            let bytes = response
                .bytes()
                .await
                .map(|bytes| bytes.to_vec())
                .unwrap_or_default();
            let body = serde_json::from_slice::<Value>(&bytes).unwrap_or_else(|_| {
                if bytes.is_empty() {
                    Value::Null
                } else {
                    Value::from(String::from_utf8_lossy(&bytes).into_owned())
                }
            });
            if !status.is_success() {
                warn!("plugin service call failed: {}", status.as_u16());
            }
            json!({"ok": status.is_success(), "status": status.as_u16(), "body": body})
        }
        Err(error) => {
            warn!(
                "plugin service call failed: {}",
                dc_http::redact::url(&error.to_string())
            );
            json!({"ok": false, "status": 0, "body": null})
        }
    }
}

/// Whether a fetched body is the failure `fetch_failure` builds.
pub fn is_fetch_failure(body: &Value) -> bool {
    body["fetch_failed"] == true
}

/// Writes a fetched body at the path Save As returned, replacing what is there.
fn write_saved(path: &std::path::Path, fetched: Result<Vec<u8>, String>) -> Result<(), String> {
    let bytes = fetched?;
    std::fs::write(path, bytes).map_err(|error| error.to_string())
}

/// The first source of a file that answers with success.
async fn fetch_first(sources: &[String]) -> Option<Vec<u8>> {
    for source in sources {
        match dc_http::download::get(source, dc_http::download::Fetch::default()).await {
            Ok(file) => return Some(file.bytes),
            Err(error) => warn!("attachment download failed: {error}"),
        }
    }
    None
}

/// `downloadAll` of DownloadAllAttachments after its size check: the files four at a time (`pLimit(4)`), then one
/// file or the stored ZIP into Downloads. The number saved; 0 when nothing could be fetched or written.
async fn save_all(files: Vec<(Vec<String>, String)>, archive: &str) -> usize {
    let Some(folder) = crate::storage::home_dir().map(|home| home.join("Downloads")) else {
        return 0;
    };
    save_all_into(&folder, files, archive).await
}

/// [`save_all`] into `folder`.
async fn save_all_into(
    folder: &std::path::Path,
    files: Vec<(Vec<String>, String)>,
    archive: &str,
) -> usize {
    let limit = std::sync::Arc::new(tokio::sync::Semaphore::new(4));
    let mut set = tokio::task::JoinSet::new();
    for (index, (sources, name)) in files.into_iter().enumerate() {
        let limit = limit.clone();
        set.spawn(async move {
            let _permit = limit.acquire_owned().await.ok()?;
            fetch_first(&sources)
                .await
                .map(|bytes| (index, name, bytes))
        });
    }
    let mut fetched = Vec::new();
    while let Some(done) = set.join_next().await {
        if let Ok(Some(file)) = done {
            fetched.push(file);
        }
    }
    fetched.sort_by_key(|(index, ..)| *index);
    let (name, bytes) = match fetched.as_slice() {
        [] => return 0,
        [(_, name, bytes)] => (name.clone(), bytes.clone()),
        _ => {
            let files: Vec<(String, Vec<u8>)> = fetched
                .iter()
                .map(|(_, name, bytes)| (name.clone(), bytes.clone()))
                .collect();
            (archive.to_owned(), crate::plugins::zip::stored(&files))
        }
    };
    let target = free_name(folder, &name, |path| path.exists());
    match std::fs::write(&target, &bytes) {
        Ok(()) => fetched.len(),
        Err(error) => {
            warn!("attachments not saved: {error}");
            0
        }
    }
}

/// Image and fetch requests whose task has not ended yet (`settle` in the capture harness waits for none).
static IN_FLIGHT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// One request counted in [`IN_FLIGHT`] from its start until its task ends (the guard is dropped with it).
struct InFlight;

impl InFlight {
    fn start() -> Self {
        IN_FLIGHT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Self
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        IN_FLIGHT.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// How many image and fetch requests are still on their way.
#[cfg(feature = "capture")]
pub(crate) fn in_flight() -> usize {
    IN_FLIGHT.load(std::sync::atomic::Ordering::SeqCst)
}

pub(crate) fn is_lottie_still(key: &str, url: &str) -> bool {
    !key.starts_with("stickeranim:")
        && !key.starts_with("giftboxanim:")
        && url
            .split('?')
            .next()
            .is_some_and(|path| path.ends_with(".json"))
}

/// What a picture read from the disk cache is drawn from. The cache itself discards a copy cut short
/// (`art_cache::read_from`).
fn cached_image_bytes(key: &str, lottie_still: bool, bytes: Vec<u8>) -> Option<Vec<u8>> {
    if lottie_still {
        return crate::lottie::first_frame_png(&bytes, 192);
    }
    if is_picker_image(key) && bytes.get(4..8) == Some(b"ftyp") {
        // The raw disk cache keeps the source MP4, just as it arrived over HTTP. A cache hit must use the
        // same poster decoder as a download; feeding MP4 bytes to an image marks an undrawable tile as loaded.
        crate::video_clip::mp4_first_frame_png(&bytes)
    } else {
        Some(bytes)
    }
}

/// `name`, or `name (1)`, `name (2)` ... until `taken` says the path is free.
fn free_name(
    folder: &std::path::Path,
    filename: &str,
    taken: impl Fn(&std::path::Path) -> bool,
) -> std::path::PathBuf {
    let (stem, extension) = match filename.rsplit_once('.') {
        Some((stem, extension)) => (stem.to_owned(), format!(".{extension}")),
        None => (filename.to_owned(), String::new()),
    };
    let mut target = folder.join(filename);
    let mut copy = 1;
    while taken(&target) {
        target = folder.join(format!("{stem} ({copy}){extension}"));
        copy += 1;
    }
    target
}

/// The payloads of op 8 for a query, or for a list of ids (100 per request): `{guild_id, query, limit, user_ids,
/// presences}` as `requestGuildMembers` in module 868 writes it.
fn guild_member_requests(guilds: &[u64], query: &str, limit: u64, user_ids: &[u64]) -> Vec<Value> {
    let ids: Vec<String> = guilds.iter().map(u64::to_string).collect();
    if user_ids.is_empty() {
        return vec![json!({"guild_id": ids, "query": query, "limit": limit, "presences": true})];
    }
    user_ids
        .chunks(100)
        .map(|chunk| {
            let users: Vec<String> = chunk.iter().map(u64::to_string).collect();
            json!({"guild_id": ids, "user_ids": users, "presences": true})
        })
        .collect()
}

/// Not in the pinned client: ExpressionManager's `doClone` (`plugin_hooks/expression_manager.rs`).
/// Not in the pinned client: ClipUpload's `sendClipUpload` (see `Request::PluginClipUpload`). `{ok, message}`; the
/// message is the one the original's toast shows (`getErrorMessage`), or none for its generic text.
async fn clip_upload(
    client: &Client,
    channel: u64,
    path: &std::path::Path,
    options: &crate::plugins::clip_upload::Options,
    reply: Option<(Option<u64>, u64)>,
) -> Value {
    let failed = |message: Option<&str>| json!({"ok": false, "message": message});
    let reading = path.to_owned();
    let bytes = match tokio::task::spawn_blocking(move || std::fs::read(reading)).await {
        Ok(Ok(bytes)) => bytes,
        _ => return failed(Some("Couldn't read the selected file.")),
    };
    let size = bytes.len() as u64;
    let granted = match client
        .post(
            &format!("/channels/{channel}/attachments"),
            &options.reserve_body(size),
        )
        .await
    {
        Ok(granted) => granted,
        Err(error) => {
            warn!("clip upload slot failed: {error}");
            return failed(None);
        }
    };
    let slot = &granted["attachments"][0];
    let (Some(url), Some(uploaded)) = (
        slot["upload_url"].as_str(),
        slot["upload_filename"].as_str(),
    ) else {
        return failed(Some("Discord did not return an upload slot."));
    };
    if let Err(error) = client.put_upload(url, bytes).await {
        warn!("clip upload failed: {error}");
        return failed(Some("Upload failed."));
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64);
    let reference = reply.map(|(guild, message)| {
        let mut reference =
            json!({"message_id": message.to_string(), "channel_id": channel.to_string()});
        if let Some(guild) = guild {
            reference["guild_id"] = json!(guild.to_string());
        }
        reference
    });
    let body = options.message_body(channel, size, uploaded, &pin::nonce_at(now), reference);
    match client
        .post(&format!("/channels/{channel}/messages"), &body)
        .await
    {
        Ok(_) => json!({"ok": true, "message": null}),
        Err(dc_http::Error::Status { status, body, .. }) => {
            warn!("sending a clip failed: {status}");
            // GAP: the original converts the file with FFmpeg and tries again on "not a valid clip"; there is no
            // FFmpeg here, so that answer ends with the original's own word for a file it cannot use.
            if crate::plugins::clip_upload::not_a_valid_clip(&body) {
                failed(Some(
                    "This file is not compatible. Use an MP4 clip with H.264 video and AAC audio.",
                ))
            } else {
                failed(None)
            }
        }
        Err(error) => {
            warn!("sending a clip failed: {error}");
            failed(None)
        }
    }
}

async fn clone_sticker(
    client: &Client,
    guild: u64,
    sticker: u64,
    format: u64,
    name: &str,
    tags: &str,
    description: &str,
) -> Value {
    const MAX_BYTES: usize = 512 * 1024;
    let failed = |message: String| json!({"ok": false, "name": name, "message": message});
    // `fetchSticker`: what the store did not have.
    let (mut tags, mut description) = (tags.to_owned(), description.to_owned());
    if tags.is_empty()
        && let Ok(known) = client.get(&format!("/stickers/{sticker}")).await
    {
        tags = known["tags"].as_str().unwrap_or_default().to_owned();
        if description.is_empty() {
            description = known["description"].as_str().unwrap_or_default().to_owned();
        }
    }
    // `fetchBlob`: the largest size within the limit.
    let mut file = None;
    let mut size = 4096;
    while size >= 16 {
        let url = crate::ui::expression_sticker_url(sticker, format, size);
        match client.fetch_public_limited(&url, MAX_BYTES).await {
            Ok(dc_http::LimitedGet::Body(bytes)) => {
                file = Some(bytes);
                break;
            }
            Ok(dc_http::LimitedGet::TooLarge) => size /= 2,
            Ok(dc_http::LimitedGet::Status(status, _)) => {
                return failed(format!("Failed to fetch {url}: {status}"));
            }
            Err(error) => return failed(error.to_string()),
        }
    }
    let Some(file) = file else {
        return failed(format!(
            "Failed to fetch sticker within size limit of {}KiB",
            MAX_BYTES / 1024
        ));
    };
    let file_type = match format {
        4 => "image/gif",
        3 => "application/json",
        _ => "image/png",
    };
    let form = dc_http::Form {
        fields: vec![
            ("name".to_owned(), name.to_owned()),
            (
                "tags".to_owned(),
                if tags.is_empty() {
                    "\u{1f47b}".to_owned()
                } else {
                    tags
                },
            ),
            ("description".to_owned(), description),
        ],
        file_field: "file".to_owned(),
        file_name: "blob".to_owned(),
        file_type: file_type.to_owned(),
        file,
        headers: Vec::new(),
    };
    match client
        .post_form(&format!("/guilds/{guild}/stickers"), &form)
        .await
    {
        Ok(_) => json!({"ok": true, "name": name}),
        Err(dc_http::Error::Status { body, .. }) => failed(
            body["message"]
                .as_str()
                .unwrap_or("Something went wrong (check console!)")
                .to_owned(),
        ),
        Err(error) => failed(error.to_string()),
    }
}

/// Not in the pinned client: Translate+'s `translate` (`plugins::translate_plus`). The dictionaries are kept once
/// fetched (the original fetches them again each time).
async fn translate_plus(
    client: &Client,
    text: String,
    target: &str,
    toki: bool,
    sitelen: bool,
    shavian: bool,
) -> Option<Value> {
    use crate::plugins::translate_plus::{self as tp, Route};
    static DICTIONARIES: std::sync::Mutex<Vec<(&'static str, Value)>> =
        std::sync::Mutex::new(Vec::new());
    let dictionary = |url: &'static str| async move {
        let kept = DICTIONARIES
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|(at, _)| *at == url)
            .map(|(_, value)| value.clone());
        if let Some(kept) = kept {
            return Some(kept);
        }
        let bytes = client.fetch_public(url).await.ok()?;
        let value: Value = serde_json::from_slice(&bytes).ok()?;
        DICTIONARIES
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((url, value.clone()));
        Some(value)
    };
    // `google`: an empty text stays empty, a failure is the original's notice.
    let google = |text: String| async move {
        if text.is_empty() {
            return (String::new(), String::new());
        }
        match client.fetch_public(&tp::google_url(target, &text)).await {
            Ok(bytes) => match serde_json::from_slice::<Value>(&bytes) {
                Ok(body) => tp::google_answer(&body),
                Err(_) => ("en".to_owned(), tp::FAILED.to_owned()),
            },
            Err(_) => ("en".to_owned(), tp::FAILED.to_owned()),
        }
    };
    let (src, out) = match tp::route(&text, toki, sitelen, shavian) {
        Route::Toki { sitelen } => {
            let text = if sitelen {
                tp::translate_sitelen(&text, &dictionary(tp::SITELEN_URL).await?)
            } else {
                text
            };
            let bytes = client
                .post_public_json(
                    tp::TOKI_URL,
                    &json!({"text": text, "src": "tl", "target": "en"}),
                )
                .await
                .ok()?;
            let answer: Value = serde_json::from_slice(&bytes).ok()?;
            let english = answer["translation"][0].as_str()?.to_owned();
            let out = if target == "en" {
                english
            } else {
                google(english).await.1
            };
            ("tp".to_owned(), out)
        }
        Route::Shavian => {
            let english = tp::translate_shavian(&text, &dictionary(tp::SHAVIAN_URL).await?);
            let out = if target == "en" {
                english
            } else {
                google(english).await.1
            };
            ("sh".to_owned(), out)
        }
        Route::Google => google(text).await,
    };
    Some(json!({"src": src, "text": out}))
}

/// Finds an existing OAuth2 grant ID for `app_id` via `GET /oauth2/tokens`.
async fn find_oauth2_grant_id(client: &Client, app_id: &str) -> Result<Option<String>, String> {
    let body = client
        .get("/oauth2/tokens")
        .await
        .map_err(|e| format!("failed to read oauth2 grants: {e}"))?;
    let Some(grants) = body.as_array() else {
        return Err("invalid application authorization response".to_owned());
    };
    for grant in grants {
        let Some(id) = grant["id"].as_str().filter(|s| !s.is_empty()) else {
            return Err("invalid application authorization entry".to_owned());
        };
        let Some(grant_app) = grant["application"]["id"].as_str() else {
            return Err("invalid application authorization entry".to_owned());
        };
        if grant_app == app_id {
            return Ok(Some(id.to_owned()));
        }
    }
    Ok(None)
}

/// Questify: runs the full `ACHIEVEMENT_IN_ACTIVITY` flow through `client`:
/// 1. Check existing grant via `GET /oauth2/tokens`.
/// 2. Authorize via `POST /oauth2/authorize?client_id={app_id}&response_type=code&scope=identify%20applications.entitlements&state=`.
/// 3. Best-effort proxy ticket via `POST /applications/{app_id}/proxy-ticket`.
/// 4. Exchange code & submit progress on `<app_id>.discordsays.com` (or `activity_origin` in tests).
/// 5. Revoke temporary grant via `DELETE /oauth2/tokens/{grant_id}` if it was newly created.
async fn quest_activity_complete_flow(
    client: &Client,
    quest_id: &str,
    app_id: &str,
    target: u64,
    activity_origin: Option<&str>,
) -> Value {
    let had_authorization = match find_oauth2_grant_id(client, app_id).await {
        Ok(grant) => grant.is_some(),
        Err(error) => {
            return json!({"ok": false, "quest_id": quest_id, "error": error});
        }
    };

    let mut authorization_succeeded = false;
    let outcome: Result<(), String> = async {
        let route = format!(
            "/oauth2/authorize?client_id={app_id}&response_type=code&scope=identify%20applications.entitlements&state="
        );
        let auth_resp = client
            .post(&route, &json!({"authorize": true}))
            .await
            .map_err(|e| format!("oauth2 authorize failed: {e}"))?;
        let location = auth_resp["location"]
            .as_str()
            .ok_or_else(|| "oauth2 authorize returned no redirect location".to_owned())?;
        let auth_code = reqwest::Url::parse(location)
            .ok()
            .and_then(|url| {
                url.query_pairs()
                    .find(|(k, _)| k == "code")
                    .map(|(_, v)| v.into_owned())
            })
            .filter(|c| !c.is_empty())
            .ok_or_else(|| "oauth2 authorize returned no code".to_owned())?;
        authorization_succeeded = true;

        let proxy_ticket = client
            .post(&format!("/applications/{app_id}/proxy-ticket"), &json!({}))
            .await
            .ok()
            .and_then(|v| v["ticket"].as_str().map(str::to_owned));

        match activity_origin {
            Some(origin) => {
                client
                    .quest_activity_complete_at(
                        origin,
                        app_id,
                        quest_id,
                        &auth_code,
                        target,
                        proxy_ticket.as_deref(),
                    )
                    .await?;
            }
            None => {
                client
                    .quest_activity_complete(
                        app_id,
                        quest_id,
                        &auth_code,
                        target,
                        proxy_ticket.as_deref(),
                    )
                    .await?;
            }
        }
        Ok(())
    }
    .await;

    if authorization_succeeded
        && !had_authorization
        && let Ok(Some(grant_id)) = find_oauth2_grant_id(client, app_id).await
    {
        let _ = client
            .request(
                reqwest::Method::DELETE,
                &format!("/oauth2/tokens/{grant_id}"),
                None,
            )
            .await;
    }

    match outcome {
        Ok(()) => json!({"ok": true, "quest_id": quest_id}),
        Err(error) => json!({"ok": false, "quest_id": quest_id, "error": error}),
    }
}

async fn translate_ext(
    client: &Client,
    service: crate::plugins::translate_ext::TranslateService,
    secret: &str,
    source: &str,
    target: &str,
    text: &str,
) -> Option<Value> {
    use crate::plugins::translate_ext::{
        self as te, TranslateService, deepl_request, google_translate_url, kagi_request,
        parse_deepl_answer, parse_google_gtx_answer, parse_kagi_answer,
    };
    let google = |src: String, tgt: String, msg: String| async move {
        let bytes = client
            .fetch_public(&google_translate_url(&src, &tgt, &msg))
            .await
            .ok()?;
        let body: Value = serde_json::from_slice(&bytes).ok()?;
        let (detected, out, confidence) = parse_google_gtx_answer(&body)?;
        Some(json!({"ok": true, "src": detected, "text": out, "confidence": confidence}))
    };
    match service {
        TranslateService::Google => {
            google(source.to_owned(), target.to_owned(), text.to_owned()).await
        }
        TranslateService::DeeplFree | TranslateService::DeeplPro => {
            if secret.trim().is_empty() {
                return google(source.to_owned(), target.to_owned(), text.to_owned()).await;
            }
            let (url, payload) =
                deepl_request(service == TranslateService::DeeplPro, source, target, text);
            let req = dc_http::plain::client()
                .post(dc_proto::replay::rewrite(url).as_ref())
                .header(reqwest::header::ACCEPT, "application/json")
                .header(
                    reqwest::header::AUTHORIZATION,
                    format!("DeepL-Auth-Key {}", secret.trim()),
                )
                .json(&payload);
            let Ok(resp) = req.send().await else {
                return google(source.to_owned(), target.to_owned(), text.to_owned()).await;
            };
            let status = resp.status().as_u16();
            if status == 456 {
                return google(source.to_owned(), target.to_owned(), text.to_owned()).await;
            }
            if !resp.status().is_success() {
                return Some(
                    json!({"ok": false, "status": status, "error": "DeepL request failed"}),
                );
            }
            let bytes = resp.bytes().await.ok()?;
            let body: Value = serde_json::from_slice(&bytes).ok()?;
            let (src, out) = parse_deepl_answer(&body)?;
            let _ = te::normalize_lang(&src);
            Some(json!({"ok": true, "src": src, "text": out, "confidence": 1.0}))
        }
        TranslateService::Kagi => {
            if secret.trim().is_empty() {
                return Some(
                    json!({"ok": false, "status": 401, "error": "Missing Kagi session token"}),
                );
            }
            let (url, payload) = kagi_request(source, target, text);
            let req = dc_http::plain::client()
                .post(dc_proto::replay::rewrite(url).as_ref())
                .header(reqwest::header::ACCEPT, "application/json")
                .header(
                    reqwest::header::COOKIE,
                    format!("kagi_session={}", secret.trim()),
                )
                .json(&payload);
            let Ok(resp) = req.send().await else {
                return Some(
                    json!({"ok": false, "status": 0, "error": "Failed to connect to Kagi Translate"}),
                );
            };
            if !resp.status().is_success() {
                return Some(
                    json!({"ok": false, "status": resp.status().as_u16(), "error": "Kagi Translate request failed"}),
                );
            }
            let bytes = resp.bytes().await.ok()?;
            let body: Value = serde_json::from_slice(&bytes).ok()?;
            let (src, out) = parse_kagi_answer(&body)?;
            Some(json!({"ok": true, "src": src, "text": out, "confidence": 1.0}))
        }
    }
}

async fn plugin_raw_service(
    method: reqwest::Method,
    url: &str,
    auth: Option<String>,
    body: Option<Value>,
) -> Value {
    if is_discord_url(url) || !url.starts_with("https://") {
        warn!("plugin raw service call refused: not a service address");
        return json!({"ok": false, "status": 0, "body": null});
    }
    let mut request = dc_http::plain::client()
        .request(method, dc_proto::replay::rewrite(url).as_ref())
        .header(reqwest::header::ACCEPT, "application/json, text/plain");
    if let Some(auth) = auth
        && !auth.is_empty()
    {
        request = request.header(reqwest::header::AUTHORIZATION, auth);
    }
    if let Some(body) = body {
        request = request.json(&body);
    }
    match request.send().await {
        Ok(response) => {
            let status = response.status().as_u16();
            let ok = response.status().is_success();
            let text = response.text().await.unwrap_or_default();
            let parsed = serde_json::from_str::<Value>(&text).unwrap_or_else(|_| {
                if text.is_empty() {
                    Value::Null
                } else {
                    Value::String(text)
                }
            });
            json!({"ok": ok, "status": status, "body": parsed})
        }
        Err(error) => {
            warn!("plugin raw service call failed: {error}");
            json!({"ok": false, "status": 0, "body": null})
        }
    }
}

async fn add_attachments(
    client: &Client,
    channel: u64,
    message: u64,
    existing: Vec<Value>,
    paths: Vec<std::path::PathBuf>,
) -> Value {
    let uploads: Vec<Upload> = paths
        .into_iter()
        .map(|path| Upload {
            path,
            name: String::new(),
            description: None,
            is_clip: false,
            clip: None,
        })
        .collect();
    if uploads.is_empty() {
        return json!({"ok": false, "message": "No files selected."});
    }
    let cancel = Arc::new(tokio::sync::Notify::new());
    let report: crate::upload_flow::Report = Arc::new(|_, _, _| {});
    let mut uploaded =
        match crate::upload_flow::upload_files(client, channel, &uploads, report, cancel).await {
            Ok(entries) => entries,
            Err(_) => {
                return json!({"ok": false, "message": "Failed to upload one or more attachments."});
            }
        };
    let offset = existing.len();
    for (idx, entry) in uploaded.iter_mut().enumerate() {
        entry["id"] = json!((offset + idx).to_string());
    }
    let mut all = existing;
    all.extend(uploaded);
    let route = format!("/channels/{channel}/messages/{message}");
    match client
        .request(
            reqwest::Method::PATCH,
            &route,
            Some(&json!({"attachments": all})),
        )
        .await
    {
        Ok(value) => json!({"ok": true, "body": value}),
        Err(dc_http::Error::Status { status, body, .. }) => {
            warn!("adding attachments failed: {status}");
            let msg = body["message"]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| format!("Failed to update message attachments ({status})."));
            json!({"ok": false, "message": msg})
        }
        Err(error) => {
            warn!("adding attachments failed: {error}");
            json!({"ok": false, "message": "Failed to update message attachments."})
        }
    }
}

async fn send_xsoverlay(prefer_udp: bool, ws_port: u16, payload: String) {
    if prefer_udp {
        if let Ok(socket) = tokio::net::UdpSocket::bind("127.0.0.1:0").await {
            let _ = socket.send_to(payload.as_bytes(), "127.0.0.1:42069").await;
        }
        return;
    }
    let url = format!("ws://127.0.0.1:{ws_port}/?client=cloudcord");
    let _ = tokio::time::timeout(std::time::Duration::from_secs(2), async move {
        use futures_util::SinkExt as _;
        if let Ok((mut stream, _)) = tokio_tungstenite::connect_async(&url).await {
            let _ = stream
                .send(tokio_tungstenite::tungstenite::Message::Text(
                    payload.into(),
                ))
                .await;
            let _ = stream.close(None).await;
        }
    })
    .await;
}

async fn load_google_font(client: &dc_http::Client, family: &str) -> Value {
    use crate::plugins::font_loader;
    let primary = font_loader::css2_url(family);
    let fallback = font_loader::css2_fallback_url(family);
    let mut urls = Vec::new();
    for css_url in [primary, fallback] {
        if let Ok(bytes) = client.fetch_public(&css_url).await
            && let Ok(css) = std::str::from_utf8(&bytes)
        {
            urls = font_loader::extract_font_urls(css);
            if !urls.is_empty() {
                break;
            }
        }
    }
    if urls.is_empty() {
        return json!({
            "ok": false,
            "family": family,
            "error": "No font files returned by Google Fonts CSS."
        });
    }
    let mut faces = Vec::new();
    for file_url in urls.into_iter().take(4) {
        if let Ok(raw) = client.fetch_public(&file_url).await
            && let Some(decoded) = font_loader::decode_font_bytes(&raw)
        {
            faces.push(decoded);
        }
    }
    if faces.is_empty() {
        return json!({
            "ok": false,
            "family": family,
            "error": "Failed to decode Google Font data."
        });
    }
    font_loader::save_cached_faces(family, &faces);
    json!({
        "ok": true,
        "family": family,
        "count": faces.len()
    })
}

async fn fetch_rich_presence_json(url: &str, headers: &[(String, String)]) -> Value {
    let rewritten = dc_proto::replay::rewrite(url);
    let mut req = dc_http::plain::client()
        .get(rewritten.as_ref())
        .header(reqwest::header::ACCEPT, "application/json");
    for (k, v) in headers {
        if !k.trim().is_empty() && !v.trim().is_empty() {
            req = req.header(k.as_str(), v.as_str());
        }
    }
    let res = match req.send().await {
        Ok(res) => res,
        Err(err) => {
            return json!({"ok": false, "error": err.to_string()});
        }
    };
    let status = res.status().as_u16();
    let bytes = match res.bytes().await {
        Ok(b) => b,
        Err(err) => return json!({"ok": false, "status": status, "error": err.to_string()}),
    };
    if status >= 400 {
        return json!({"ok": false, "status": status, "error": format!("HTTP {status}")});
    }
    match serde_json::from_slice::<Value>(&bytes) {
        Ok(parsed) => json!({"ok": true, "status": status, "data": parsed}),
        Err(err) => json!({"ok": false, "status": status, "error": err.to_string()}),
    }
}

async fn fetch_tosu_once(url: &str) -> Value {
    let target = if url.trim().is_empty() {
        "ws://127.0.0.1:24050/ws"
    } else {
        url.trim()
    };
    let result = tokio::time::timeout(std::time::Duration::from_secs(2), async move {
        use futures_util::StreamExt as _;
        let (mut stream, _) = tokio_tungstenite::connect_async(target)
            .await
            .map_err(|e| e.to_string())?;
        let mut parsed = Value::Null;
        if let Some(Ok(msg)) = stream.next().await
            && let tokio_tungstenite::tungstenite::Message::Text(text) = msg
        {
            parsed = serde_json::from_str::<Value>(&text).unwrap_or(Value::Null);
        }
        let _ = stream.close(None).await;
        Ok::<Value, String>(parsed)
    })
    .await;
    match result {
        Ok(Ok(data)) if !data.is_null() => json!({"ok": true, "data": data}),
        Ok(Ok(_)) => json!({"ok": false, "error": "No JSON frame received from tosu."}),
        Ok(Err(err)) => json!({"ok": false, "error": err}),
        Err(_) => json!({"ok": false, "error": "Timed out connecting to tosu WebSocket."}),
    }
}

async fn fetch_line_sticker_page(url: &str) -> Value {
    let rewritten = dc_proto::replay::rewrite(url);
    let res = match dc_http::plain::client()
        .get(rewritten.as_ref())
        .header(
            reqwest::header::USER_AGENT,
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36",
        )
        .send()
        .await
    {
        Ok(res) => res,
        Err(err) => return json!({"ok": false, "error": err.to_string()}),
    };
    let status = res.status().as_u16();
    if status >= 400 {
        return json!({"ok": false, "status": status, "error": format!("HTTP {status}")});
    }
    match res.text().await {
        Ok(html) => json!({"ok": true, "html": html}),
        Err(err) => json!({"ok": false, "error": err.to_string()}),
    }
}

async fn fetch_music_lyrics(artist: &str, title: &str, translate_to: Option<&str>) -> Value {
    let rewritten = dc_proto::replay::rewrite("https://lyrica.thororen.com/lyrics/");
    let res = match dc_http::plain::client()
        .get(rewritten.as_ref())
        .query(&[
            ("artist", artist),
            ("song", title),
            ("timestamps", "true"),
        ])
        .send()
        .await
    {
        Ok(res) => res,
        Err(err) => return json!({"ok": false, "error": err.to_string()}),
    };
    let status = res.status().as_u16();
    if status >= 400 {
        return json!({"ok": false, "status": status, "error": format!("HTTP {status}")});
    }
    let body: Value = match res.json().await {
        Ok(v) => v,
        Err(err) => return json!({"ok": false, "error": err.to_string()}),
    };
    let Some(lines) = crate::plugins::music_controls::parse_lyrica_response(&body) else {
        return json!({"ok": false, "error": "No synced lyrics found."});
    };
    let mut translated: Option<Vec<Value>> = None;
    if let Some(target_lang) = translate_to
        .map(str::trim)
        .filter(|l| !l.is_empty() && *l != "auto")
    {
        let mut translated_lines = Vec::with_capacity(lines.len());
        let gtx_url = dc_proto::replay::rewrite("https://translate.googleapis.com/translate_a/single");
        let joined: String = lines
            .iter()
            .map(|l| l.text.as_deref().unwrap_or(""))
            .collect::<Vec<_>>()
            .join("\n");
        if !joined.trim().is_empty()
            && let Ok(tr_res) = dc_http::plain::client()
                .get(gtx_url.as_ref())
                .query(&[
                    ("client", "gtx"),
                    ("sl", "auto"),
                    ("tl", target_lang),
                    ("dt", "t"),
                    ("q", &joined),
                ])
                .send()
                .await
            && tr_res.status().is_success()
            && let Ok(tr_json) = tr_res.json::<Value>().await
            && let Some(chunks) = tr_json.get(0).and_then(Value::as_array)
        {
            let full_tr: String = chunks
                .iter()
                .filter_map(|part| part.get(0).and_then(Value::as_str))
                .collect();
            let split_tr: Vec<&str> = full_tr.split('\n').collect();
            for (idx, line) in lines.iter().enumerate() {
                let tr_text = if line.text.is_some() {
                    split_tr
                        .get(idx)
                        .map(|s| s.trim().to_owned())
                        .filter(|s| !s.is_empty())
                        .or_else(|| line.text.clone())
                } else {
                    None
                };
                translated_lines.push(json!({
                    "time_secs": line.time_secs,
                    "text": tr_text,
                }));
            }
            translated = Some(translated_lines);
        }
    }
    json!({
        "ok": true,
        "lines": lines,
        "translated_lang": translate_to,
        "translated": translated,
    })
}

type TidalSessionSlot =
    std::sync::OnceLock<std::sync::Mutex<Option<(String, tokio::sync::mpsc::UnboundedSender<String>)>>>;

fn tidal_ws_dispatch(
    updates: &tokio::sync::mpsc::UnboundedSender<Update>,
    ws_url: String,
    command: Option<String>,
) {
    static SESSION: TidalSessionSlot = std::sync::OnceLock::new();
    let slot = SESSION.get_or_init(|| std::sync::Mutex::new(None));
    let Ok(mut guard) = slot.lock() else {
        return;
    };
    let trimmed = if ws_url.trim().is_empty() {
        "ws://localhost:24123".to_owned()
    } else {
        ws_url.trim().to_owned()
    };
    if let Some((active_url, tx)) = guard.as_ref()
        && active_url == &trimmed
        && !tx.is_closed()
    {
        if let Some(cmd) = command {
            let _ = tx.send(cmd);
        }
        return;
    }
    let (cmd_tx, mut cmd_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    if let Some(cmd) = command {
        let _ = cmd_tx.send(cmd);
    }
    *guard = Some((trimmed.clone(), cmd_tx));
    let updates = updates.clone();
    tokio::spawn(async move {
        use futures_util::{SinkExt as _, StreamExt as _};
        use tokio_tungstenite::tungstenite::Message;
        let mut backoff = std::time::Duration::from_secs(2);
        loop {
            if !crate::ui::plugin_hooks::music_controls_tidal_active() {
                break;
            }
            match tokio_tungstenite::connect_async(&trimmed).await {
                Ok((mut ws, _)) => {
                    backoff = std::time::Duration::from_secs(2);
                    let sub = serde_json::json!({
                        "action": "subscribe",
                        "all": true,
                        "fields": ["currentTime"]
                    })
                    .to_string();
                    if ws.send(Message::Text(sub.into())).await.is_err() {
                        continue;
                    }
                    loop {
                        if !crate::ui::plugin_hooks::music_controls_tidal_active() {
                            let _ = ws.close(None).await;
                            return;
                        }
                        tokio::select! {
                            msg = ws.next() => match msg {
                                Some(Ok(Message::Text(text))) => {
                                    if let Ok(parsed) = serde_json::from_str::<Value>(&text)
                                        && parsed["type"].as_str() == Some("update")
                                    {
                                        let _ = updates.send(Update::Fetched {
                                            key: "music-controls:tidal".into(),
                                            body: parsed,
                                        });
                                    }
                                }
                                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                                _ => {}
                            },
                            cmd = cmd_rx.recv() => match cmd {
                                Some(payload) => {
                                    if ws.send(Message::Text(payload.into())).await.is_err() {
                                        break;
                                    }
                                }
                                None => return,
                            }
                        }
                    }
                    let _ = updates.send(Update::Fetched {
                        key: "music-controls:tidal-disconnected".into(),
                        body: json!({"disconnected": true}),
                    });
                }
                Err(_) => {
                    let _ = updates.send(Update::Fetched {
                        key: "music-controls:tidal-disconnected".into(),
                        body: json!({"disconnected": true}),
                    });
                }
            }
            tokio::time::sleep(backoff).await;
            backoff = (backoff * 2).min(std::time::Duration::from_secs(60));
        }
    });
}

async fn fetch_sekai_fonts(urls: &[String]) -> Value {
    use base64::Engine as _;
    let client = dc_http::plain::client();
    let cache = crate::plugins::sekai_stickers::cache_dir();
    let _ = std::fs::create_dir_all(&cache);
    let mut encoded = Vec::new();
    for (idx, url) in urls.iter().enumerate() {
        let cached_path = cache.join(format!("font_{idx}.ttf"));
        if let Ok(bytes) = std::fs::read(&cached_path)
            && !bytes.is_empty()
        {
            encoded.push(base64::engine::general_purpose::STANDARD.encode(&bytes));
            continue;
        }
        let Ok(res) = client.get(url).send().await else {
            continue;
        };
        if !res.status().is_success() {
            continue;
        }
        let Ok(raw) = res.bytes().await else {
            continue;
        };
        if let Some(ttf) = crate::plugins::font_loader::decode_font_bytes(&raw) {
            let _ = std::fs::write(&cached_path, &ttf);
            encoded.push(base64::engine::general_purpose::STANDARD.encode(&ttf));
        }
    }
    json!({"ok": !encoded.is_empty(), "fonts": encoded})
}

async fn song_spotlight_send_once(
    client: &reqwest::Client,
    method: reqwest::Method,
    url: &str,
    access: &str,
    body: Option<&Value>,
    if_modified_since: Option<&str>,
) -> Result<(u16, Option<String>, Option<String>, String), String> {
    let mut req = client.request(method, url);
    if !access.is_empty() {
        req = req.header("Authorization", access);
    }
    if let Some(ims) = if_modified_since {
        req = req.header("If-Modified-Since", ims);
    }
    if let Some(b) = body {
        req = req.json(b);
    }
    let res = req.send().await.map_err(|e| e.to_string())?;
    let status = res.status().as_u16();
    let refresh_hdr = res
        .headers()
        .get("X-Refresh-Token")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_owned());
    let last_mod = res
        .headers()
        .get(reqwest::header::LAST_MODIFIED)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_owned());
    let text = res.text().await.map_err(|e| e.to_string())?;
    Ok((status, refresh_hdr, last_mod, text))
}

async fn song_spotlight_http(
    method: reqwest::Method,
    path: &str,
    access: &str,
    refresh: &str,
    body: Option<Value>,
    if_modified_since: Option<&str>,
) -> Value {
    let client = dc_http::plain::client();
    let base = crate::plugins::song_spotlight::API_BASE;
    let url = format!("{base}{}", path.trim_start_matches('/'));
    let (mut status, mut refresh_hdr, mut last_mod, mut text) = match song_spotlight_send_once(
        &client,
        method.clone(),
        &url,
        access,
        body.as_ref(),
        if_modified_since,
    )
    .await
    {
        Ok(v) => v,
        Err(err) => return json!({"ok": false, "status": 0, "error": err}),
    };

    let mut new_access: Option<String> = None;
    let mut new_refresh: Option<String> = None;

    if status == 401 && !refresh.is_empty() {
        let refresh_url = format!("{base}api/auth/refresh");
        if let Ok(res) = client
            .post(&refresh_url)
            .header("X-Refresh-Token", refresh)
            .body(access.to_owned())
            .send()
            .await
            && res.status().is_success()
            && let Ok(refreshed_access) = res.text().await
            && !refreshed_access.is_empty()
        {
            new_access = Some(refreshed_access.clone());
            new_refresh = Some(refresh.to_owned());
            if let Ok(retried) = song_spotlight_send_once(
                &client,
                method,
                &url,
                &refreshed_access,
                body.as_ref(),
                if_modified_since,
            )
            .await
            {
                status = retried.0;
                refresh_hdr = retried.1;
                last_mod = retried.2;
                text = retried.3;
            }
        }
    }

    let parsed = serde_json::from_str::<Value>(&text).ok();
    json!({
        "ok": (200..300).contains(&status),
        "status": status,
        "body": parsed,
        "text": text,
        "refresh_header": refresh_hdr,
        "last_modified": last_mod,
        "new_access": new_access,
        "new_refresh": new_refresh,
    })
}

#[cfg(test)]
mod reaction_request_tests {
    use super::reaction_request;

    #[test]
    fn adding_puts_the_account_s_own_reaction() {
        let (method, route) = reaction_request(1, 2, "blob:9", true, "Message", false, None);
        assert_eq!(method, reqwest::Method::PUT);
        assert_eq!(
            route,
            "/channels/1/messages/2/reactions/blob:9/@me?location=Message&type=0"
        );
    }

    #[test]
    fn removing_deletes_on_the_typed_route() {
        let (method, route) = reaction_request(1, 2, "\u{1f602}", false, "Message", true, None);
        assert_eq!(method, reqwest::Method::DELETE);
        assert_eq!(
            route,
            "/channels/1/messages/2/reactions/%F0%9F%98%82/1/@me?location=Message&burst=true"
        );
        let (_, route) = reaction_request(1, 2, "x", false, "Message", false, Some(77));
        assert_eq!(
            route,
            "/channels/1/messages/2/reactions/x/0/77?location=Message&burst=false"
        );
    }

    /// A moderator's removal of someone else's reaction reaches a local server as the official client sends it.
    #[test]
    fn a_removal_of_someone_else_s_reaction_reaches_a_mock_server() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let seen = runtime.block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let host = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut seen = Vec::new();
                let mut buffer = [0_u8; 2048];
                while !seen.windows(4).any(|window| window == b"\r\n\r\n") {
                    match stream.read(&mut buffer).await {
                        Ok(0) | Err(_) => break,
                        Ok(read) => seen.extend_from_slice(&buffer[..read]),
                    }
                }
                let _ = stream
                    .write_all(b"HTTP/1.1 204 No Content\r\nconnection: close\r\n\r\n")
                    .await;
                let _ = stream.shutdown().await;
                String::from_utf8_lossy(&seen).into_owned()
            });
            let client = dc_http::Client::new(
                dc_proto::secrets::Token::new("fixture"),
                dc_proto::identity::Identity::new(),
            )
            .unwrap()
            .with_api_base(format!("http://{address}/api/v9"));
            let (method, route) =
                reaction_request(10, 20, "blob:9", false, "Message", false, Some(30));
            client
                .request(method, &route, None)
                .await
                .expect("the mock server takes it");
            host.await.unwrap()
        });
        let line = seen.lines().next().unwrap_or_default();
        assert_eq!(
            line,
            "DELETE /api/v9/channels/10/messages/20/reactions/blob:9/0/30?location=Message&burst=false HTTP/1.1"
        );
    }
}

#[cfg(test)]
mod tests {
    /// A voice message goes out in the official shape: the upload request of `getUploadPayload` (module 122924) and
    /// the message of `em` (module 841817) with the attachment entry of `OW` (module 292348).
    #[test]
    fn a_voice_message_is_uploaded_and_sent_in_the_official_shape() {
        let request = super::voice_upload_request(12_345);
        assert_eq!(
            request,
            serde_json::json!({"files": [{
                "filename": "voice-message.ogg",
                "file_size": 12_345,
                "id": "1",
                "is_clip": false,
                "original_content_type": "audio/ogg",
            }]})
        );
        let body = super::voice_message_body(7, "abc/voice-message.ogg", 27.5, "AAEC", None, 0);
        assert_eq!(body["content"], "");
        assert_eq!(body["flags"], 8192);
        assert_eq!(
            body["attachments"],
            serde_json::json!([{
                "id": "0",
                "filename": "voice-message.ogg",
                "uploaded_filename": "abc/voice-message.ogg",
                "duration_secs": 27.5,
                "waveform": "AAEC",
            }])
        );
        assert!(body.get("message_reference").is_none());
        // SilentMessageToggle's flag is added to the voice flag; a reply names its message.
        let body = super::voice_message_body(7, "u", 1., "", Some((Some(3), 9, false)), 4096);
        assert_eq!(body["flags"], 8192 | 4096);
        assert_eq!(body["message_reference"]["message_id"], "9");
    }

    /// A picture host that misbehaves the way a very bad connection does, then recovers: by `phase`, it announces the
    /// whole picture and drops the connection half-way, twice sends part of it as a body that ends with the connection
    /// (no length announced, so only the picture's own segments tell), drops the connection before answering, answers
    /// 503, and finally sends the picture. A JPEG cut short still decodes, as its top part.
    #[test]
    fn a_picture_cut_short_or_refused_is_a_failure_and_arrives_whole_once_the_host_recovers() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut whole = Vec::new();
        image::RgbImage::from_fn(120, 120, |x, y| {
            image::Rgb([x as u8 * 2, y as u8 * 2, (x ^ y) as u8])
        })
        .write_to(
            &mut std::io::Cursor::new(&mut whole),
            image::ImageFormat::Jpeg,
        )
        .unwrap();
        assert!(crate::ui::image_retry::complete(&whole));
        let picture = std::sync::Arc::new(whole);
        let phase = std::sync::Arc::new(AtomicUsize::new(0));
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let (served, picture_for_host) = (phase.clone(), picture.clone());
            let host = tokio::spawn(async move {
                while let Ok((mut stream, _)) = listener.accept().await {
                    let (phase, picture) = (served.clone(), picture_for_host.clone());
                    tokio::spawn(async move {
                        let mut seen = Vec::new();
                        let mut buffer = [0_u8; 2048];
                        while !seen.windows(4).any(|window| window == b"\r\n\r\n") {
                            match stream.read(&mut buffer).await {
                                Ok(0) | Err(_) => return,
                                Ok(read) => seen.extend_from_slice(&buffer[..read]),
                            }
                        }
                        let step = phase.load(Ordering::SeqCst);
                        // Each cut falls somewhere else, as on a real connection.
                        let half = &picture[..picture.len() / 2 + step * 97];
                        match step {
                            0 => {
                                let head = format!(
                                    "HTTP/1.1 200 OK\r\ncontent-type: image/jpeg\r\ncontent-length: {}\r\n\r\n",
                                    picture.len()
                                );
                                let _ = stream.write_all(head.as_bytes()).await;
                                let _ = stream.write_all(half).await;
                            }
                            1 | 2 => {
                                let _ = stream
                                    .write_all(
                                        b"HTTP/1.1 200 OK\r\ncontent-type: image/jpeg\r\nconnection: close\r\n\r\n",
                                    )
                                    .await;
                                let _ = stream.write_all(half).await;
                            }
                            3 => {}
                            4 => {
                                let _ = stream
                                    .write_all(
                                        b"HTTP/1.1 503 Service Unavailable\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                                    )
                                    .await;
                            }
                            _ => {
                                let head = format!(
                                    "HTTP/1.1 200 OK\r\ncontent-type: image/jpeg\r\ncontent-length: {}\r\n\r\n",
                                    picture.len()
                                );
                                let _ = stream.write_all(head.as_bytes()).await;
                                let _ = stream.write_all(&picture).await;
                            }
                        }
                        let _ = stream.shutdown().await;
                    });
                }
            });
            let client = std::sync::Arc::new(
                dc_http::Client::new(
                    dc_proto::secrets::Token::new("fixture"),
                    dc_proto::identity::Identity::new(),
                )
                .unwrap(),
            );
            let url = format!("http://{address}/image/album-art.jpg");
            let fetch = |url: String| {
                let client = client.clone();
                async move {
                    #[cfg(feature = "capture")]
                    let answer = super::download_image(
                        &client,
                        "spotify-art",
                        &url,
                        std::time::Instant::now(),
                    )
                    .await;
                    #[cfg(not(feature = "capture"))]
                    let answer = super::download_image(&client, "spotify-art", &url).await;
                    answer
                }
            };
            // Cut short with its length announced, cut short twice where the body ends with the connection, dropped,
            // refused: all failures worth asking again, and never a body.
            for expected in ["cut short", "cut short", "cut short elsewhere", "dropped", "refused"] {
                let answer = fetch(url.clone()).await;
                let failure = answer.as_ref().map(Vec::len).expect_err(expected);
                assert_eq!(
                    crate::ui::image_retry::Failure::of_status(failure.1),
                    crate::ui::image_retry::Failure::Transient,
                    "{expected}: {failure:?}"
                );
                phase.fetch_add(1, Ordering::SeqCst);
            }
            // The host recovered: the whole picture arrives.
            let answer = fetch(url.clone()).await.expect("the picture after recovery");
            assert_eq!(answer, *picture);
            host.abort();
        });
    }

    /// A JPEG without its end marker (decoders draw it whole) served with a `Content-Length` it meets is taken on the
    /// first try, kept on disk, and read back from there by the next run.
    #[test]
    fn a_jpeg_without_its_end_marker_served_whole_is_taken_and_kept_across_a_restart() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut jpeg = Vec::new();
        image::RgbImage::from_fn(64, 64, |x, y| image::Rgb([x as u8 * 4, y as u8 * 4, 5]))
            .write_to(
                &mut std::io::Cursor::new(&mut jpeg),
                image::ImageFormat::Jpeg,
            )
            .unwrap();
        jpeg.truncate(jpeg.len() - 2);
        assert!(!crate::ui::image_retry::complete(&jpeg));
        assert!(image::load_from_memory(&jpeg).is_ok());
        let picture = std::sync::Arc::new(jpeg);
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let fetched = runtime.block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let served = picture.clone();
            let host = tokio::spawn(async move {
                while let Ok((mut stream, _)) = listener.accept().await {
                    let picture = served.clone();
                    tokio::spawn(async move {
                        let mut seen = Vec::new();
                        let mut buffer = [0_u8; 2048];
                        while !seen.windows(4).any(|window| window == b"\r\n\r\n") {
                            match stream.read(&mut buffer).await {
                                Ok(0) | Err(_) => return,
                                Ok(read) => seen.extend_from_slice(&buffer[..read]),
                            }
                        }
                        let head = format!(
                            "HTTP/1.1 200 OK\r\ncontent-type: image/jpeg\r\ncontent-length: {}\r\n\r\n",
                            picture.len()
                        );
                        let _ = stream.write_all(head.as_bytes()).await;
                        let _ = stream.write_all(&picture).await;
                        let _ = stream.shutdown().await;
                    });
                }
            });
            let client = dc_http::Client::new(
                dc_proto::secrets::Token::new("fixture"),
                dc_proto::identity::Identity::new(),
            )
            .unwrap();
            let url = format!("http://{address}/image/no-end-marker.jpg");
            #[cfg(feature = "capture")]
            let answer =
                super::download_image(&client, "spotify-art", &url, std::time::Instant::now())
                    .await;
            #[cfg(not(feature = "capture"))]
            let answer = super::download_image(&client, "spotify-art", &url).await;
            host.abort();
            answer.expect("taken on the first try")
        });
        assert_eq!(fetched, *picture);

        let dir = std::env::temp_dir().join(format!(
            "cloudcord-net-no-eoi-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::SystemTime::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let url = "https://i.scdn.co/image/no-end-marker";
        // Written the way the image download writes what it took, then read as the next run reads it.
        assert!(crate::ui::shop::art_cache::write_to(
            &dir, url, None, &fetched, true
        ));
        let next_run = crate::ui::shop::art_cache::read_from(&dir, url, None).map(|hit| hit.bytes);
        assert_eq!(next_run, Some(fetched));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_notes_screens_and_indexes_are_not_failures() {
        use super::expected_empty_reply as empty;
        let get = reqwest::Method::GET;
        assert!(empty(&get, "/users/@me/notes/1", 404));
        assert!(empty(&get, "/guilds/1/welcome-screen", 404));
        assert!(empty(&get, "/channels/1/application-command-index", 404));
        assert!(empty(&get, "/guilds/1/application-command-index", 404));
        assert!(empty(
            &get,
            "/users/@me/saved-messages?bookmark_ids=true",
            404
        ));
        assert!(!empty(&get, "/users/@me/notes/1", 500));
        assert!(!empty(&get, "/users/@me/notes/1", 403));
        assert!(!empty(&get, "/channels/1/messages", 404));
        assert!(!empty(
            &reqwest::Method::PATCH,
            "/guilds/1/welcome-screen",
            404
        ));
    }

    /// Save As writes the body at the chosen path, replacing an older file, and writes nothing when the fetch failed.
    #[test]
    fn save_to_writes_the_chosen_path_only_after_a_fetch() {
        let dir = std::env::temp_dir().join(format!("gv-save-to-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("notes.txt");
        std::fs::write(&path, b"old").unwrap();
        super::write_saved(&path, Ok(b"new body".to_vec())).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new body");

        let missing = dir.join("never.txt");
        assert!(super::write_saved(&missing, Err("404".into())).is_err());
        assert!(!missing.exists());

        let unwritable = dir.join("no-such-folder").join("a.txt");
        assert!(super::write_saved(&unwritable, Ok(vec![1])).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// DownloadAllAttachments' path: first source that answers, the stored ZIP of what came, one file alone.
    #[test]
    fn download_all_saves_what_answered_as_a_zip_or_one_file() {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut stream = stream;
                let mut request = [0u8; 1024];
                let read = stream.read(&mut request).unwrap_or(0);
                let line = String::from_utf8_lossy(&request[..read]).to_string();
                let path = line.split_whitespace().nth(1).unwrap_or("").to_owned();
                let (status, body) = match path.as_str() {
                    "/a" => ("200 OK", "AAA"),
                    "/b" => ("200 OK", "BB"),
                    _ => ("404 Not Found", ""),
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}
Content-Length: {}
Connection: close

{body}",
                    body.len()
                );
            }
        });
        let folder = std::env::temp_dir().join(format!("gc-download-all-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let url = |path: &str| format!("{base}{path}");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let saved = runtime.block_on(super::save_all_into(
            &folder,
            vec![
                (vec![url("/missing"), url("/a")], "a.txt".to_owned()),
                (vec![url("/b")], "b.txt".to_owned()),
                (vec![url("/missing")], "c.txt".to_owned()),
            ],
            "attachments-1.zip",
        ));
        assert_eq!(saved, 2);
        let zip = std::fs::read(folder.join("attachments-1.zip")).unwrap();
        assert_eq!(
            zip,
            crate::plugins::zip::stored(&[
                ("a.txt".to_owned(), b"AAA".to_vec()),
                ("b.txt".to_owned(), b"BB".to_vec()),
            ])
        );
        let one = runtime.block_on(super::save_all_into(
            &folder,
            vec![(vec![url("/b")], "b.txt".to_owned())],
            "attachments-2.zip",
        ));
        assert_eq!(one, 1);
        assert_eq!(std::fs::read(folder.join("b.txt")).unwrap(), b"BB");
        assert!(!folder.join("attachments-2.zip").exists());
        let none = runtime.block_on(super::save_all_into(
            &folder,
            vec![(vec![url("/missing")], "c.txt".to_owned())],
            "attachments-3.zip",
        ));
        assert_eq!(none, 0);
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_body_failing_the_end_check_twice_at_the_same_length_is_accepted() {
        let url = "https://cdn.example/odd-trailer.jpg";
        assert!(!super::same_length_again(url, 100));
        // Cut short at another length: still a failure.
        assert!(!super::same_length_again(url, 90));
        assert!(super::same_length_again(url, 90));
        // Accepted once; a later cut body is checked afresh.
        assert!(!super::same_length_again(url, 90));
    }

    #[test]
    fn cached_sticker_draws_a_still_and_keeps_the_animation_source() {
        let url = "https://discord.com/stickers/42.json";
        let json = include_bytes!("../../tests/fixtures/sticker_square.json");
        let still = super::cached_image_bytes(
            "sticker:42",
            super::is_lottie_still("sticker:42", url),
            json.to_vec(),
        )
        .unwrap();
        let image = image::load_from_memory(&still).unwrap().to_rgba8();
        assert!(image.pixels().any(|p| p[3] != 0));
        assert_eq!(
            super::cached_image_bytes(
                "stickeranim:42",
                super::is_lottie_still("stickeranim:42", url),
                json.to_vec()
            )
            .unwrap(),
            json
        );
    }

    #[test]
    fn cached_gif_video_is_decoded_before_it_becomes_an_image() {
        let video = crate::video_vod::synthetic_mp4(32, 32, 30, &[[220, 40, 20]], 1).unwrap();
        let poster = super::cached_image_bytes("gif:favorite", false, video).unwrap();
        assert!(poster.starts_with(b"\x89PNG"));
        let image = image::load_from_memory(&poster).unwrap();
        assert_eq!((image.width(), image.height()), (32, 32));
        assert!(
            super::cached_image_bytes("gif:broken", false, b"0000ftypbroken".to_vec()).is_none()
        );
        assert_eq!(
            super::cached_image_bytes("gif:still", false, b"GIF89a;".to_vec()).unwrap(),
            b"GIF89a;"
        );
    }

    #[test]
    fn gif_picker_pictures_have_their_own_lane_and_stay_on_disk() {
        for key in ["gif:abc", "gif-category:cats", "gif-col:Saved"] {
            assert!(super::is_picker_image(key));
            assert!(!super::is_high_priority_image(key));
            assert!(!super::is_chrome_priority_image(key));
            assert!(super::disk_cacheable_raw_image_kind(
                key,
                "https://static.klipy.com/ii/abc/def.webp"
            ));
        }
        assert!(!super::is_picker_image("gifv:1"));
        assert!(!super::is_picker_image("shop:img:1"));
        // Provider files are content-addressed: a copy on disk is final, however old.
        for url in [
            "https://media.tenor.com/-Qe8uSRn7lUAAAAM/dance.gif",
            "https://media1.tenor.com/m/a/meme.gif",
            "https://c.tenor.com/x/y.gif",
            "https://media1.giphy.com/media/v1.x/XYZ/200w.gif",
            "https://media.giphy.com/media/1TOSaJsWtnhe0/giphy.gif",
            "https://static.klipy.com/ii/abc/def/ghi.webp",
            "https://images-ext-1.discordapp.net/external/sig/https/media.tenor.com/a/b.mp4",
        ] {
            assert!(super::is_immutable_gif_url(url), "{url}");
            assert!(super::disk_copy_is_final("gif:1", url, true), "{url}");
        }
        for url in [
            "https://klipy.com/gifs/life-saturday",
            "https://giphy.com/gifs/abc",
            "https://example.com/media/a.gif",
            "not a url",
        ] {
            assert!(!super::is_immutable_gif_url(url), "{url}");
        }
        // Only the picker's own keys are trusted this way; a fresh copy is final for everything.
        let tenor = "https://media.tenor.com/a/b.gif";
        assert!(!super::disk_copy_is_final("embed:1", tenor, true));
        assert!(super::disk_copy_is_final("embed:1", tenor, false));
        assert!(!super::disk_copy_is_final(
            "gif:1",
            "https://example.com/a.gif",
            true
        ));
    }

    #[test]
    fn raw_disk_cache_classification_and_priority_lanes() {
        assert!(super::disk_cacheable_raw_image_kind(
            "attachment:1",
            "https://cdn.discordapp.com/attachments/1/2/a.png?ex=1&is=2&hm=3"
        ));
        assert!(super::disk_cacheable_raw_image_kind(
            "embed:1",
            "https://images-ext-1.discordapp.net/external/abc/https/example.com/a.jpg"
        ));
        assert!(super::disk_cacheable_raw_image_kind(
            "gifv:1",
            "https://media.tenor.com/abc/clip.mp4"
        ));
        assert!(super::disk_cacheable_raw_image_kind(
            "emoji-id:42",
            "https://cdn.discordapp.com/emojis/42.webp?size=48"
        ));
        assert!(super::disk_cacheable_raw_image_kind(
            "guide-icon:7",
            "https://cdn.discordapp.com/home-headers/7/a.png"
        ));
        assert!(super::disk_cacheable_raw_image_kind(
            "https://cdn.discordapp.com/promotions/premium-marketing/1/2.png",
            "https://cdn.discordapp.com/promotions/premium-marketing/1/2.png"
        ));
        assert!(super::disk_cacheable_raw_image_kind(
            "discover:img:splash",
            "https://cdn.discordapp.com/discovery-splashes/1/abc.jpg?size=600"
        ));
        assert!(super::disk_cacheable_raw_image_kind(
            "discover:img:icon",
            "https://cdn.discordapp.com/icons/1/abc.webp?size=96"
        ));
        assert!(!super::disk_cacheable_raw_image_kind(
            "nitro-art:gift-box-lottie",
            "https://discord.com/assets/box.json"
        ));
        assert!(!super::disk_cacheable_raw_image_kind(
            "gift-box:1:idle",
            "https://discord.com/assets/box.json"
        ));
        assert!(!super::disk_cacheable_raw_image_kind(
            "shop:riv:1",
            "https://cdn.discordapp.com/assets/coin.riv#Artboard"
        ));
        assert!(!super::disk_cacheable_raw_image_kind(
            "spotify:1",
            "https://i.scdn.co/image/ab67616d"
        ));
        assert!(!super::disk_cacheable_raw_image_kind(
            "userpfp:1",
            "data:image/png;base64,AAAA"
        ));

        assert!(super::is_high_priority_image("attachment:123"));
        assert!(super::is_high_priority_image("embed:123"));
        assert!(super::is_high_priority_image("gifv:123"));
        assert!(super::is_high_priority_image("sticker:123"));
        assert!(super::is_high_priority_image("avatar:123"));
        assert!(!super::is_high_priority_image("guild:123"));
        assert!(!super::is_high_priority_image("shop:img:123"));
        assert!(!super::is_high_priority_image("gif:fav:123"));
        assert!(super::is_high_priority_image("avatar-decoration:123"));
        assert!(super::is_high_priority_image("avatar-decoration-anim:123"));
        assert!(super::is_high_priority_image("decor:abc"));
        assert!(super::disk_cacheable_raw_image_kind(
            "avatar-decoration-anim:123",
            "https://cdn.discordapp.com/media/v1/collectibles-shop/123/animated"
        ));
        assert!(super::disk_cacheable_raw_image_kind(
            "avatar-decoration:123",
            "https://cdn.discordapp.com/avatar-decoration-presets/a_1.png?size=96&passthrough=false"
        ));
    }
    #[test]
    fn a_password_change_answer_gives_up_its_token() {
        use super::take_renewed_token;
        use serde_json::json;
        let mut answer = json!({"id": "1", "username": "x", "token": "fixture-token-value"});
        let token = take_renewed_token("PATCH", "/users/@me", &mut answer).expect("token");
        assert_eq!(token.expose(), "fixture-token-value");
        // Like the official `delete i.token`: the user record never keeps it.
        assert!(answer.get("token").is_none());
        assert_eq!(answer["username"], "x");
        // Other answers, routes and methods carry none; an empty one is no token.
        let mut plain = json!({"id": "1"});
        assert!(take_renewed_token("PATCH", "/users/@me", &mut plain).is_none());
        let mut other = json!({"token": "fixture-token-value"});
        assert!(take_renewed_token("POST", "/users/@me", &mut other).is_none());
        assert!(take_renewed_token("PATCH", "/users/@me/profile", &mut other).is_none());
        let mut empty = json!({"token": ""});
        assert!(take_renewed_token("PATCH", "/users/@me", &mut empty).is_none());
        // Module 98207: turning the authenticator app on or off renews the token too.
        for route in ["/users/@me/mfa/totp/enable", "/users/@me/mfa/totp/disable"] {
            let mut answer = json!({"token": "fixture-token-value", "backup_codes": [{"code": "abcd1234", "consumed": false}]});
            let token = take_renewed_token("POST", route, &mut answer).expect("token");
            assert_eq!(token.expose(), "fixture-token-value");
            assert!(answer.get("token").is_none());
            assert!(answer["backup_codes"].is_array());
        }
        let mut sms = json!({"token": "fixture-token-value"});
        assert!(take_renewed_token("POST", "/users/@me/mfa/sms/enable", &mut sms).is_none());
    }

    use super::{
        account_write_refused, fetch_failure, guild_member_requests, is_fetch_failure,
        percent_encode, send_body,
    };
    use reqwest::Method;
    use serde_json::json;

    #[test]
    fn every_failed_fetch_has_one_shape_and_keeps_the_flags_old_readers_use() {
        let status = |code: u16, body| dc_http::Error::Status {
            route: "/x".into(),
            status: reqwest::StatusCode::from_u16(code).unwrap(),
            body,
        };
        let plain = fetch_failure("guild-nav:events:1", &status(403, json!({"message":"no"})));
        assert!(is_fetch_failure(&plain));
        assert_eq!(plain["ok"], false);
        assert_eq!(plain["status"], 403);
        assert_eq!(plain["body"]["message"], "no");
        let limited = fetch_failure(
            "presence-app:1",
            &dc_http::Error::RateLimited {
                route: "/x".into(),
                retry_after: Some(2.5),
            },
        );
        assert_eq!(limited["status"], 429);
        assert_eq!(limited["body"]["retry_after"], 2.5);
        assert_eq!(
            fetch_failure("content-inventory:feed", &status(500, json!(null)))["error"],
            true
        );
        assert_eq!(
            fetch_failure("activity-shelf:1", &status(500, json!(null)))["error"],
            true
        );
        assert!(!is_fetch_failure(&json!([])));
        assert!(!is_fetch_failure(&json!({"ok": false})));
    }

    #[test]
    fn a_rate_limited_request_says_so_in_its_envelope() {
        let limited = crate::net::rest_failure_report(&dc_http::Error::RateLimited {
            route: "/users/@me/relationships".to_owned(),
            retry_after: Some(2.5),
        });
        assert_eq!(limited["status"], 0);
        assert_eq!(limited["rate_limited"], true);
        assert_eq!(limited["retry_after"], 2.5);
    }

    #[test]
    fn a_harness_run_cannot_write_to_the_account_unless_it_says_so() {
        let refused = |capture, allowed, method: Method, route: &str| {
            account_write_refused(capture, allowed, &method, route, None)
        };
        for route in [
            "/users/@me/settings-proto/1",
            "/users/@me/settings-proto/2",
            "/users/@me/guilds/settings",
            "/users/@me/relationships/7",
            "/users/@me/guilds/9",
            "/users/@me",
            "/guilds/9/members/@me",
            "/oauth2/authorize?client_id=1",
            "/users/@me/billing/subscriptions",
        ] {
            assert!(refused(true, false, Method::PATCH, route), "{route}");
            assert!(refused(true, false, Method::DELETE, route), "{route}");
            // The run that says so, and every normal build, may.
            assert!(!refused(true, true, Method::PATCH, route), "{route}");
            assert!(!refused(false, false, Method::PATCH, route), "{route}");
            // Reading is never refused.
            assert!(!refused(true, false, Method::GET, route), "{route}");
        }
        // Fixture work stays possible: messages, channels, opening a DM.
        for route in [
            "/channels/5/messages",
            "/guilds/9/channels",
            "/users/@me/channels",
            "/channels/5/messages/6/ack",
        ] {
            assert!(!refused(true, false, Method::POST, route), "{route}");
        }
    }

    #[test]
    fn a_settings_write_with_nothing_in_it_is_refused_everywhere() {
        let empty = json!({"settings": ""});
        let filled = json!({"settings": "CgIIAQ=="});
        let route = "/users/@me/settings-proto/1";
        assert!(account_write_refused(
            false,
            false,
            &Method::PATCH,
            route,
            Some(&empty)
        ));
        assert!(account_write_refused(
            true,
            true,
            &Method::PATCH,
            route,
            Some(&empty)
        ));
        assert!(!account_write_refused(
            false,
            false,
            &Method::PATCH,
            route,
            Some(&filled)
        ));
    }

    #[test]
    fn member_requests_carry_a_query_or_ids_in_chunks_of_a_hundred() {
        let query = guild_member_requests(&[9], "lor", 10, &[]);
        assert_eq!(query.len(), 1);
        assert_eq!(query[0]["guild_id"], json!(["9"]));
        assert_eq!(query[0]["query"], "lor");
        assert_eq!(query[0]["limit"], 10);
        assert_eq!(query[0]["presences"], true);
        let ids: Vec<u64> = (1..=250).collect();
        let requests = guild_member_requests(&[9], "", 0, &ids);
        assert_eq!(requests.len(), 3);
        assert_eq!(requests[2]["user_ids"].as_array().unwrap().len(), 50);
        assert!(requests[0].get("query").is_none());
    }

    #[test]
    fn emoji_encode_as_in_the_recorded_route() {
        assert_eq!(percent_encode("\u{1f44d}"), "%F0%9F%91%8D");
        assert_eq!(percent_encode("name:123"), "name:123");
    }

    #[test]
    fn plain_send_matches_the_recorded_fields() {
        let body = send_body(5, "hi", None);
        let keys: Vec<&str> = body
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            keys,
            ["mobile_network_type", "content", "nonce", "tts", "flags"]
        );
    }

    #[test]
    fn a_reply_adds_the_reference_and_pings_by_the_switch() {
        let body = send_body(5, "hi", Some((Some(9), 7, false)));
        assert_eq!(body["message_reference"]["guild_id"], "9");
        assert_eq!(body["message_reference"]["message_id"], "7");
        assert_eq!(body["allowed_mentions"]["replied_user"], false);
        let pinging = send_body(5, "hi", Some((Some(9), 7, true)));
        assert_eq!(pinging["allowed_mentions"]["replied_user"], true);
    }

    #[test]
    fn a_dm_reply_has_no_guild() {
        let body = send_body(5, "hi", Some((None, 7, true)));
        assert!(body["message_reference"].get("guild_id").is_none());
    }

    /// Module 339200's silentPrefix: `@silent` goes out as flag 4096, without the prefix.
    #[test]
    fn a_silent_prefix_becomes_the_suppress_notifications_flag() {
        let body = send_body(5, "@silent  hush", None);
        assert_eq!(body["content"], "hush");
        assert_eq!(body["flags"], 4096);
        let plain = send_body(5, "@silently", None);
        assert_eq!(plain["content"], "@silently");
        assert_eq!(plain["flags"], 0);
    }

    #[test]
    fn rapid_nonces_are_strictly_increasing_and_unique() {
        let mut prev = 0u64;
        for _ in 0..32 {
            let n: u64 = super::nonce().parse().expect("numeric snowflake nonce");
            assert!(n > prev, "nonces must never collide within the same ms");
            prev = n;
        }
    }

    #[test]
    fn clip_attachment_entry_carries_official_clip_fields() {
        let meta = super::ClipUploadMeta {
            title: Some("Clutch".to_owned()),
            application_id: Some("123456".to_owned()),
            created_at_iso: Some("2026-12-09T14:00:00Z".to_owned()),
            participant_ids: vec!["111".to_owned(), "222".to_owned()],
            events_timeline: Some(vec![serde_json::json!({
                "timestamp_ms": 0,
                "speaking": {"user_id": "111", "speaking_flags": 1}
            })]),
            ..Default::default()
        };
        let entry = super::attachment_entry_with_clip(
            0,
            "Clutch.mp4",
            "abc/Clutch.mp4",
            None,
            true,
            Some(&meta),
        );
        assert_eq!(entry["is_clip"], true);
        assert_eq!(entry["title"], "Clutch");
        assert_eq!(entry["application_id"], "123456");
        assert_eq!(entry["clip_created_at"], "2026-12-09T14:00:00Z");
        assert_eq!(entry["clip_participant_ids"], serde_json::json!(["111", "222"]));
        assert_eq!(entry["clip_events_timeline"].as_array().unwrap().len(), 1);
    }
}

/// The preview upload's body: `{thumbnail: "data:image/jpeg;base64,..."}`.
fn preview_body(jpeg: &[u8]) -> Value {
    use base64::Engine;
    let encoded = base64::engine::general_purpose::STANDARD.encode(jpeg);
    json!({"thumbnail": format!("data:image/jpeg;base64,{encoded}")})
}

#[cfg(test)]
mod start_page_tests {
    use super::{StartPage, StartPageUse};
    use serde_json::json;

    #[test]
    fn a_load_before_ready_waits_for_the_page_on_its_way() {
        let mut page = StartPage::InFlight(7);
        assert_eq!(page.claim(7, false), StartPageUse::Wait);
        // The page arrives: it goes out once, to the load that waited, and is not kept.
        assert!(page.arrived(&json!([{"id": "1"}]), 5));
        assert_eq!(page, StartPage::Spent);
        assert_eq!(page.claim(7, false), StartPageUse::Fetch);
    }

    #[test]
    fn a_page_that_came_first_is_handed_to_the_load_once() {
        let mut page = StartPage::InFlight(7);
        assert!(page.arrived(&json!([{"id": "1"}]), 5));
        assert_eq!(
            page.claim(7, false),
            StartPageUse::Deliver {
                page: json!([{"id": "1"}]),
                started_ms: 5
            }
        );
        assert_eq!(page.claim(7, false), StartPageUse::Fetch);
    }

    #[test]
    fn another_channel_and_any_load_after_ready_ask_the_server() {
        let mut page = StartPage::InFlight(7);
        assert_eq!(page.claim(8, false), StartPageUse::Fetch);
        assert_eq!(page, StartPage::InFlight(7), "another channel leaves it");
        // After READY the page could miss what was posted before the gateway's events began.
        assert_eq!(page.claim(7, true), StartPageUse::Fetch);
        assert_eq!(page, StartPage::Spent);
        // A page superseded that way is dropped when it lands, never shown over the newer one.
        assert!(!page.arrived(&json!([]), 5));
        // A page in before READY is drawn after it too, while the server is asked again; only once.
        let mut kept = StartPage::InFlight(7);
        assert!(kept.arrived(&json!([]), 5));
        assert_eq!(
            kept.claim(8, true),
            StartPageUse::Fetch,
            "not for another channel"
        );
        assert_eq!(kept, StartPage::Spent);
        let mut kept = StartPage::InFlight(7);
        assert!(kept.arrived(&json!([]), 5));
        assert_eq!(
            kept.claim(7, true),
            StartPageUse::DeliverThenFetch {
                page: json!([]),
                started_ms: 5
            }
        );
        assert_eq!(kept, StartPage::Spent);
        assert_eq!(kept.claim(7, true), StartPageUse::Fetch);
    }

    #[test]
    fn a_failed_page_sends_the_waiting_load_to_the_server() {
        let mut waited = StartPage::InFlight(7);
        assert_eq!(waited.claim(7, false), StartPageUse::Wait);
        assert_eq!(waited.failed(), Some(7));
        let mut unasked = StartPage::InFlight(7);
        assert_eq!(unasked.failed(), None);
        assert_eq!(unasked.claim(7, false), StartPageUse::Fetch);
        // Nothing asked for at all: loads go to the server.
        assert_eq!(StartPage::None.claim(7, false), StartPageUse::Fetch);
    }
}

#[cfg(test)]
mod preview_tests {
    use super::{Upload, attachment_entry};
    #[test]
    fn the_preview_body_is_a_jpeg_data_uri() {
        let body = super::preview_body(&[0xff, 0xd8, 0xff]);
        assert_eq!(body["thumbnail"], "data:image/jpeg;base64,/9j/");
    }

    #[test]
    fn a_renamed_upload_goes_by_its_new_name_with_its_alt_text() {
        let upload = Upload {
            path: "cat.png".into(),
            name: "SPOILER_cat.png".to_owned(),
            description: Some("a cat".to_owned()),
            is_clip: false,
            clip: None,
        };
        assert_eq!(upload.filename(), "SPOILER_cat.png");
        let plain = Upload {
            path: "cat.png".into(),
            name: String::new(),
            description: None,
            is_clip: false,
            clip: None,
        };
        assert_eq!(plain.filename(), "cat.png");
        let entry = attachment_entry(0, &upload.filename(), "up/1", upload.description.as_deref());
        assert_eq!(entry["description"], "a cat");
        assert_eq!(entry["filename"], "SPOILER_cat.png");
        assert!(
            attachment_entry(1, "a", "b", Some("  "))
                .get("description")
                .is_none()
        );
    }
}

#[cfg(test)]
mod send_local_tests {
    use super::{Upload, send_local};
    use crate::send_policy::{ChannelFacts, Followup, Outcome, clyde_notice, followup};
    use crate::upload_flow::test_server::{Put, client, fixture, serve_with_messages};
    use serde_json::{Value, json};

    /// Sends `files` to channel 77 through a local server that answers the message create with `messages`, and
    /// returns the outcome and the body of the create.
    async fn send(files: &[Upload], messages: (u16, Value)) -> (Outcome, Value) {
        let (origin, seen, server) = serve_with_messages(200, Put::Ok, messages).await;
        let (updates, _keep) = tokio::sync::mpsc::unbounded_channel();
        let outcome = send_local(
            &client(&origin),
            77,
            ("1450000000000000000", &updates),
            "",
            files,
            None,
            (&[], None, None),
        )
        .await;
        server.abort();
        let seen = seen.lock().unwrap().clone();
        let created = seen
            .iter()
            .find(|request| request.method == "POST" && request.path == "/channels/77/messages")
            .expect("the message create");
        (outcome, serde_json::from_slice(&created.body).unwrap())
    }

    #[tokio::test]
    async fn a_plain_video_is_created_with_the_bare_attachment_entry() {
        let path = fixture("send-plain.mp4", &[1; 512]);
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let file = Upload {
            path: path.clone(),
            ..Upload::default()
        };
        let (outcome, created) = send(&[file], (200, json!({"id": "9"}))).await;
        assert!(matches!(outcome, Outcome::Sent(_)));
        assert_eq!(
            created["attachments"],
            json!([{"id": "0", "filename": name, "uploaded_filename": "up/abc/notes.txt"}])
        );
        assert_eq!(created["nonce"], "1450000000000000000");
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn a_shared_clip_is_created_with_its_clip_fields() {
        let path = fixture("send-clip.mp4", &[2; 512]);
        let file = Upload {
            path: path.clone(),
            name: "Clip from Jan 2, 3_04 PM.mp4".to_owned(),
            description: None,
            is_clip: true,
            clip: Some(super::ClipUploadMeta {
                created_at_iso: Some("2023-11-14T22:13:20.000Z".to_owned()),
                participant_ids: vec!["1001".to_owned()],
                ..Default::default()
            }),
        };
        let (outcome, created) = send(&[file], (200, json!({"id": "9"}))).await;
        assert!(matches!(outcome, Outcome::Sent(_)));
        assert_eq!(
            created["attachments"],
            json!([{
                "id": "0",
                "filename": "Clip from Jan 2, 3_04 PM.mp4",
                "uploaded_filename": "up/abc/notes.txt",
                "is_clip": true,
                "clip_created_at": "2023-11-14T22:13:20.000Z",
                "clip_participant_ids": ["1001"],
            }])
        );
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn a_refused_create_keeps_the_code_and_gets_the_default_notice() {
        let path = fixture("send-refused.mp4", &[3; 512]);
        let file = Upload {
            path: path.clone(),
            ..Upload::default()
        };
        let refusal = json!({"code": 50035, "message": "Invalid Form Body"});
        let (outcome, _) = send(&[file], (400, refusal)).await;
        let Outcome::Failed(failure) = outcome else {
            panic!("a refused create fails the message");
        };
        assert_eq!((failure.status, failure.code), (Some(400), Some(50035)));
        // `sendClydeError` of module 138399 with a code its table lacks: the default text.
        assert_eq!(followup(&failure, false), Followup::Clyde(50035));
        assert_eq!(
            clyde_notice(50035, ChannelFacts::default()).name,
            "SEND_FAILED (50035)"
        );
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(test)]
mod fetch_failure_tests {
    use super::fetch_failure;
    use dc_http::Error;
    use serde_json::json;

    #[test]
    fn invite_failure_keeps_ban_reason_without_leaking_the_error_body() {
        let error = |code| Error::Status {
            route: "/invites/fixture".into(),
            status: reqwest::StatusCode::FORBIDDEN,
            body: json!({"code": code, "message": "not rendered"}),
        };
        let kept = |key, error| {
            let out = fetch_failure(key, &error);
            (
                out["invite_resolve_failed"].clone(),
                out["banned"].clone(),
                out["body"].clone(),
            )
        };
        assert_eq!(
            kept("invite:fixture", error(40007)),
            (json!(true), json!(true), json!(null))
        );
        assert_eq!(
            kept("invite:fixture", error(10006)),
            (json!(true), json!(false), json!(null))
        );
        assert_eq!(
            kept(
                "invite:fixture",
                Error::RateLimited {
                    route: "/invites/fixture".into(),
                    retry_after: None,
                }
            ),
            (json!(true), json!(false), json!(null))
        );
        // Other keys have no invite flags; the shelf and the feed keep `error`.
        assert!(fetch_failure("profile:fixture", &error(40007))["invite_resolve_failed"].is_null());
        assert_eq!(
            fetch_failure("activity-shelf:fixture", &error(40007))["error"],
            true
        );
        assert_eq!(
            fetch_failure("profile:fixture", &error(40007))["status"],
            403
        );
    }
}

#[cfg(test)]
mod download_tests {
    use super::free_name;
    use std::path::{Path, PathBuf};

    #[test]
    fn a_taken_name_gets_a_counter_before_the_extension() {
        let taken: Vec<PathBuf> = ["a/cat.png", "a/cat (1).png"]
            .iter()
            .map(PathBuf::from)
            .collect();
        let free = |path: &Path| taken.iter().any(|known| known == path);
        assert_eq!(
            free_name(Path::new("a"), "dog.png", free),
            PathBuf::from("a/dog.png")
        );
        assert_eq!(
            free_name(Path::new("a"), "cat.png", free),
            PathBuf::from("a/cat (2).png")
        );
        assert_eq!(
            free_name(Path::new("a"), "cat", |_| false),
            PathBuf::from("a/cat")
        );
    }
}

#[cfg(test)]
mod ring_tests {
    use super::ring_refused;
    use reqwest::Method;

    #[test]
    fn a_harness_run_never_rings_unless_the_environment_allows_it() {
        let ring = "/channels/1568693333864480939/call/ring";
        let stop = "/channels/1568693333864480939/call/stop-ringing";
        assert!(ring_refused(true, false, &Method::POST, ring));
        assert!(ring_refused(true, false, &Method::POST, stop));
        assert!(ring_refused(
            true,
            false,
            &Method::POST,
            &format!("{ring}?x=1")
        ));
        assert!(!ring_refused(true, true, &Method::POST, ring));
        assert!(!ring_refused(false, false, &Method::POST, ring));
        // Reading the call is not a ring (`GET /channels/<id>/call`).
        assert!(!ring_refused(true, false, &Method::GET, "/channels/1/call"));
        assert!(!ring_refused(
            true,
            false,
            &Method::POST,
            "/channels/1/messages"
        ));
    }
}

#[cfg(feature = "capture")]
/// The body of `Request::WebhookDemo`: only the fixture channel is written to, and only ids are reported.
async fn webhook_demo(client: &dc_http::Client, channel: u64) -> Value {
    if channel != crate::webhook_demo::FIXTURE_CHANNEL {
        return json!({"ok": false, "error": "not the fixture channel"});
    }
    let made = client
        .request(
            reqwest::Method::POST,
            &format!("/channels/{channel}/webhooks"),
            Some(&json!({"name": "Components fixture"})),
        )
        .await;
    let Ok(made) = made else {
        return json!({"ok": false, "error": "webhook not created"});
    };
    let (Some(id), Some(secret)) = (made["id"].as_str(), made["token"].as_str()) else {
        return json!({"ok": false, "error": "webhook answer had no address"});
    };
    let mut ids = Vec::new();
    for (index, payload) in crate::webhook_demo::payloads().iter().enumerate() {
        let file = (index > 0).then(|| {
            (
                crate::webhook_demo::FILE_NAME,
                b"Components fixture report\nline two\n".to_vec(),
            )
        });
        match client.post_webhook(id, secret, payload, file).await {
            Ok(message) => ids.push(message["id"].clone()),
            Err(dc_http::Error::Status { status, body, .. }) => {
                warn!("webhook demo message {index} failed: {status}");
                ids.push(json!({"failed": status.as_u16(), "body": body}));
            }
            Err(_) => ids.push(json!({"failed": 0})),
        }
    }
    let _ = client
        .request(reqwest::Method::DELETE, &format!("/webhooks/{id}"), None)
        .await;
    json!({"ok": true, "ids": ids})
}

/// OpenInApp's `getRedirect`: HEAD requests that follow `Location` five times at most; the last address reached, or
/// the one given when a request fails.
async fn resolve_redirect(url: &str) -> String {
    let Ok(client) = dc_http::plain::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
    else {
        return url.to_owned();
    };
    let mut current = url.to_owned();
    for _ in 0..5 {
        let Ok(response) = client.head(&current).send().await else {
            break;
        };
        let Some(next) = response
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|value| value.to_str().ok())
        else {
            break;
        };
        current = match reqwest::Url::parse(&current).and_then(|base| base.join(next)) {
            Ok(joined) => joined.to_string(),
            Err(_) => break,
        };
    }
    current
}

#[cfg(test)]
mod sheet_tests {
    use super::{
        PackReadOutcome, SHEET_CELL, encode_rgba_bmp, legacy_cell_pack_url, parse_cell_key,
        read_cell_pack_table, read_pack_cells_from, sheet_cells, write_sheet_cell_pack,
    };
    use std::io::Cursor;

    fn decoded_bmp(bmp: &[u8]) -> image::RgbaImage {
        image::load_from_memory_with_format(bmp, image::ImageFormat::Bmp)
            .expect("valid 32-bit BGRA BMP")
            .to_rgba8()
    }

    #[test]
    fn gvcells2_round_trips_random_access_cells_with_exact_rgba_and_alpha_parity() {
        for (color, trns) in [
            (png::ColorType::Indexed, true),
            (png::ColorType::Indexed, false),
            (png::ColorType::Rgb, false),
            (png::ColorType::Rgba, false),
        ] {
            for cell in [80, 40] {
                let bytes = sheet(3, 2, cell, color, trns);
                let expected = cut_whole(&bytes, 8, 3);
                assert_eq!(expected.len(), 6, "{color:?} {cell}");

                let mut pack_bytes = Cursor::new(Vec::new());
                let (written, written_table) =
                    write_sheet_cell_pack(&bytes, 8, 3, &mut pack_bytes).unwrap();
                let raw = pack_bytes.into_inner();
                assert_eq!(written, raw.len() as u64);
                assert_eq!(&raw[..8], b"GVCELLS2");
                assert_eq!(written_table.cell_w, cell);
                assert_eq!(written_table.cell_h, cell);
                assert_eq!(written_table.offsets.len(), 6);
                assert_eq!(written_table.lens.len(), 6);

                let mut reader = Cursor::new(raw.as_slice());
                let table = read_cell_pack_table(&mut reader, raw.len() as u64)
                    .expect("valid GVCELLS2 table");
                assert_eq!(table, written_table);

                // Random-access unsorted + duplicated + out-of-range request.
                let mut req = vec![5, 0, 3, 5, 99];
                let mut loaded = Vec::new();
                assert_eq!(
                    read_pack_cells_from(&mut reader, &table, &mut req, "sprite", &mut loaded),
                    PackReadOutcome::Ok
                );
                assert_eq!(
                    loaded.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(),
                    vec!["sprite:0", "sprite:3", "sprite:5"]
                );
                for (ix, (_, bmp)) in [0usize, 3, 5].into_iter().zip(loaded.iter()) {
                    assert_eq!(bmp.capacity(), bmp.len(), "exact-sized BMP allocation");
                    assert_eq!(decoded_bmp(bmp), expected[ix], "{color:?} {cell} cell {ix}");
                }
            }
        }
    }

    #[test]
    fn gvcells2_rejects_wrong_magic_truncation_trailing_bytes_and_corrupt_payloads() {
        let bytes = sheet(2, 1, 40, png::ColorType::Rgba, false);
        let mut pack_bytes = Cursor::new(Vec::new());
        write_sheet_cell_pack(&bytes, 2, 2, &mut pack_bytes).unwrap();
        let raw = pack_bytes.into_inner();

        // Wrong magic (including legacy GVCELLS1).
        let mut bad_magic = raw.clone();
        bad_magic[7] = b'1';
        assert_eq!(
            read_cell_pack_table(&mut Cursor::new(&bad_magic), bad_magic.len() as u64),
            None
        );

        // Short header, truncated body, and trailing byte.
        assert_eq!(read_cell_pack_table(&mut Cursor::new(&raw[..19]), 19), None);
        assert_eq!(
            read_cell_pack_table(&mut Cursor::new(&raw[..raw.len() - 1]), (raw.len() - 1) as u64),
            None
        );
        let with_trailing = [raw.as_slice(), &[0]].concat();
        assert_eq!(
            read_cell_pack_table(&mut Cursor::new(&with_trailing), with_trailing.len() as u64),
            None
        );

        // Tampered offset entry.
        let mut bad_offset = raw.clone();
        bad_offset[20] ^= 1;
        assert_eq!(
            read_cell_pack_table(&mut Cursor::new(&bad_offset), bad_offset.len() as u64),
            None
        );

        // Zero compressed length entry.
        let mut zero_len = raw.clone();
        zero_len[28..32].fill(0);
        assert_eq!(
            read_cell_pack_table(&mut Cursor::new(&zero_len), zero_len.len() as u64),
            None
        );

        // Corrupt zstd frame fails on random-access read with PackReadOutcome::Corrupt.
        let mut bad_zstd = raw.clone();
        let table = read_cell_pack_table(&mut Cursor::new(&bad_zstd), bad_zstd.len() as u64)
            .expect("header still valid");
        let (offset, _) = table.entry(1).unwrap();
        bad_zstd[offset as usize] ^= 0xFF;
        let mut req = vec![1];
        let mut loaded = Vec::new();
        assert_eq!(
            read_pack_cells_from(
                &mut Cursor::new(&bad_zstd),
                &table,
                &mut req,
                "dsprite",
                &mut loaded
            ),
            PackReadOutcome::Corrupt
        );

        // Empty pack round-trips cleanly.
        let mut empty = Cursor::new(Vec::new());
        let (len, empty_table) = write_sheet_cell_pack(&bytes, 0, 2, &mut empty).unwrap();
        let empty_raw = empty.into_inner();
        assert_eq!(len, 20);
        assert_eq!(
            read_cell_pack_table(&mut Cursor::new(&empty_raw), empty_raw.len() as u64),
            Some(empty_table)
        );
    }

    #[test]
    fn bmp_cell_matches_gpui_png_render_image_byte_for_byte() {
        let rgba: Vec<u8> = vec![
            0, 0, 0, 0, // fully transparent
            255, 10, 20, 1, // near-transparent, R != B
            12, 128, 240, 127, // half-transparent
            200, 100, 50, 255, // opaque
        ];
        let bmp = encode_rgba_bmp(&rgba, 2, 2);
        let mut png = Cursor::new(Vec::new());
        image::write_buffer_with_format(
            &mut png,
            &rgba,
            2,
            2,
            image::ExtendedColorType::Rgba8,
            image::ImageFormat::Png,
        )
        .unwrap();
        let bmp_decoded = image::load_from_memory_with_format(&bmp, image::ImageFormat::Bmp)
            .unwrap()
            .to_rgba8();
        let png_decoded = image::load_from_memory_with_format(&png.into_inner(), image::ImageFormat::Png)
            .unwrap()
            .to_rgba8();
        assert_eq!(bmp_decoded.as_raw(), &rgba);
        assert_eq!(bmp_decoded.as_raw(), png_decoded.as_raw());

        // Key parser covers sprite/dsprite and rejects non-cell keys.
        assert_eq!(parse_cell_key("sprite:42"), Some((false, 42)));
        assert_eq!(parse_cell_key("dsprite:7"), Some((true, 7)));
        assert_eq!(parse_cell_key("button-sprite:1"), None);
        assert_eq!(parse_cell_key("emoji:😀"), None);
        assert_eq!(parse_cell_key("sprite:bad"), None);
    }

    /// The cells as they were cut before the sheets were read in bands: the whole sheet decoded, then cropped.
    fn cut_whole(sheet: &[u8], count: u32, columns: u32) -> Vec<image::RgbaImage> {
        let sheet = image::load_from_memory_with_format(sheet, image::ImageFormat::Png)
            .unwrap()
            .to_rgba8();
        let scale = f64::from(sheet.width()) / f64::from(columns * SHEET_CELL);
        let size = (f64::from(SHEET_CELL) * scale).round() as u32;
        let mut out = Vec::new();
        for index in 0..count {
            let (column, row) = (index % columns, index / columns);
            let (x, y) = (column * size, row * size);
            if x + size > sheet.width() || y + size > sheet.height() {
                break;
            }
            out.push(image::imageops::crop_imm(&sheet, x, y, size, size).to_image());
        }
        out
    }

    fn decoded(cells: &[(String, Vec<u8>)]) -> Vec<image::RgbaImage> {
        cells
            .iter()
            .map(|(_, png)| {
                image::load_from_memory_with_format(png, image::ImageFormat::Png)
                    .unwrap()
                    .to_rgba8()
            })
            .collect()
    }

    /// A sheet of `columns` by `rows` cells of `cell` pixels in the given PNG color type, with varied pixels.
    fn sheet(columns: u32, rows: u32, cell: u32, color: png::ColorType, trns: bool) -> Vec<u8> {
        let (width, height) = (columns * cell, rows * cell);
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, width, height);
            encoder.set_color(color);
            encoder.set_depth(png::BitDepth::Eight);
            let channels = match color {
                png::ColorType::Indexed => {
                    let palette: Vec<u8> = (0..=255u8)
                        .flat_map(|i| [i, i.wrapping_mul(7), 255 - i])
                        .collect();
                    encoder.set_palette(palette);
                    if trns {
                        let alpha: Vec<u8> = (0..=255u8).map(|i| i.wrapping_mul(13)).collect();
                        encoder.set_trns(alpha);
                    }
                    1
                }
                png::ColorType::Rgb => 3,
                _ => 4,
            };
            let mut writer = encoder.write_header().unwrap();
            let data: Vec<u8> = (0..width * height * channels)
                .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
                .collect();
            writer.write_image_data(&data).unwrap();
        }
        bytes
    }

    #[test]
    fn cells_read_in_bands_are_the_cells_of_the_whole_sheet() {
        for (color, trns) in [
            (png::ColorType::Indexed, true),
            (png::ColorType::Indexed, false),
            (png::ColorType::Rgb, false),
            (png::ColorType::Rgba, false),
        ] {
            // Stored at twice the drawn size, as the emoji sheet is, and at the drawn size; more cells asked for than
            // the sheet holds, so the cut stops where it ends.
            for cell in [80, 40] {
                let bytes = sheet(3, 2, cell, color, trns);
                let cells = sheet_cells(&bytes, 8, 3, "sprite").unwrap();
                assert_eq!(cells.len(), 6, "{color:?} {cell}");
                // Kept at the sheet's resolution, not shrunk to the drawn 40px.
                assert!(decoded(&cells).iter().all(|image| image.width() == cell));
                assert_eq!(cells[5].0, "sprite:5");
                assert_eq!(decoded(&cells), cut_whole(&bytes, 8, 3), "{color:?} {cell}");
                assert!(cells.iter().all(|(_, png)| png.capacity() == png.len()));
            }
        }
    }

    /// The real sheets, when `CLOUDCORD_TEST_SHEETS` names their files (`;` between them, each `path,count,columns`).
    #[test]
    fn the_emoji_sheets_cut_as_before() {
        let Ok(list) = std::env::var("CLOUDCORD_TEST_SHEETS") else {
            return;
        };
        for item in list.split(';').filter(|item| !item.is_empty()) {
            let mut parts = item.rsplitn(3, ',');
            let columns: u32 = parts.next().unwrap().parse().unwrap();
            let count: u32 = parts.next().unwrap().parse().unwrap();
            let bytes = std::fs::read(parts.next().unwrap()).unwrap();
            let cells = sheet_cells(&bytes, count, columns, "sprite").unwrap();
            assert_eq!(decoded(&cells), cut_whole(&bytes, count, columns), "{item}");
        }
    }

    #[test]
    fn emoji_cell_packs_check_requires_both_packs_and_reflects_removals() {
        let mut legacy = std::collections::HashSet::new();
        let mut present = std::collections::HashSet::new();
        for (url, count, columns, prefix) in super::emoji_sheets() {
            let v2 = super::cell_pack_url(url, count, columns, prefix);
            let v1 = legacy_cell_pack_url(url, count, columns, prefix);
            assert_ne!(v2, v1);
            legacy.insert(v1);
            present.insert(v2);
        }
        assert!(!super::emoji_cell_packs_present_with(|u| legacy.contains(u)));
        assert_eq!(present.len(), 2);
        assert!(super::emoji_cell_packs_present_with(|u| present.contains(u)));
        let removed = present.iter().next().cloned().unwrap();
        present.remove(&removed);
        assert!(
            !super::emoji_cell_packs_present_with(|u| present.contains(u)),
            "pruning either pack must stop cell eviction immediately"
        );
    }

    #[test]
    fn quest_activity_complete_flow_authorizes_completes_and_cleans_up_grant() {
        use super::{Client, Identity, Token, quest_activity_complete_flow};
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let base = format!("http://{address}");
            let seen = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
            let granted = Arc::new(AtomicBool::new(false));
            let seen_srv = seen.clone();
            let granted_srv = granted.clone();

            let server = tokio::spawn(async move {
                while let Ok((mut stream, _)) = listener.accept().await {
                    let seen_conn = seen_srv.clone();
                    let granted_conn = granted_srv.clone();
                    tokio::spawn(async move {
                        loop {
                            let mut raw = Vec::new();
                            let mut buf = [0_u8; 4096];
                            let header_end = loop {
                                let Ok(n) = stream.read(&mut buf).await else {
                                    return;
                                };
                                if n == 0 {
                                    return;
                                }
                                raw.extend_from_slice(&buf[..n]);
                                if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                                    break pos + 4;
                                }
                            };
                            let head = String::from_utf8_lossy(&raw[..header_end]).to_string();
                            let content_length: usize = head
                                .lines()
                                .find_map(|line| {
                                    let (k, v) = line.split_once(':')?;
                                    k.eq_ignore_ascii_case("content-length")
                                        .then(|| v.trim().parse().ok())?
                                })
                                .unwrap_or(0);
                            while raw.len() < header_end + content_length {
                                let Ok(n) = stream.read(&mut buf).await else {
                                    return;
                                };
                                if n == 0 {
                                    break;
                                }
                                raw.extend_from_slice(&buf[..n]);
                            }
                            let first_line = head.lines().next().unwrap_or("").to_owned();
                            seen_conn.lock().unwrap().push(first_line.clone());

                            let (status, body) = if first_line.starts_with("GET /oauth2/tokens ") {
                                if granted_conn.load(Ordering::SeqCst) {
                                    (
                                        "200 OK",
                                        r#"[{"id":"grant-99","application":{"id":"123456789012345678"}}]"#,
                                    )
                                } else {
                                    ("200 OK", "[]")
                                }
                            } else if first_line.starts_with("POST /oauth2/authorize?") {
                                granted_conn.store(true, Ordering::SeqCst);
                                (
                                    "200 OK",
                                    r#"{"location":"https://123456789012345678.discordsays.com/?code=code_abc"}"#,
                                )
                            } else if first_line
                                .starts_with("POST /applications/123456789012345678/proxy-ticket ")
                            {
                                ("200 OK", r#"{"ticket":"ticket_xyz"}"#)
                            } else if first_line.starts_with("POST /.proxy/acf/authorize ") {
                                ("200 OK", r#"{"token":"jwt.tok.ok"}"#)
                            } else if first_line.starts_with("POST /.proxy/acf/quest/progress ") {
                                ("200 OK", r#"{"status":"ok"}"#)
                            } else if first_line.starts_with("DELETE /oauth2/tokens/grant-99 ") {
                                ("204 No Content", "")
                            } else {
                                ("404 Not Found", r#"{"error":"unexpected"}"#)
                            };
                            let reply = format!(
                                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
                                body.len()
                            );
                            if stream.write_all(reply.as_bytes()).await.is_err() {
                                return;
                            }
                        }
                    });
                }
            });

            let client = Client::new(Token::new("fixture"), Identity::new())
                .unwrap()
                .with_api_base(base.clone());
            let result = quest_activity_complete_flow(
                &client,
                "987654321098765432",
                "123456789012345678",
                10,
                Some(&base),
            )
            .await;
            assert_eq!(result["ok"], true, "{result}");
            server.abort();

            let calls = seen.lock().unwrap();
            assert_eq!(calls.len(), 7, "{calls:?}");
            assert!(calls[0].starts_with("GET /oauth2/tokens "));
            assert!(calls[1].starts_with("POST /oauth2/authorize?"));
            assert!(calls[2].starts_with("POST /applications/123456789012345678/proxy-ticket "));
            assert!(calls[3].starts_with("POST /.proxy/acf/authorize "));
            assert!(calls[4].starts_with("POST /.proxy/acf/quest/progress "));
            assert!(calls[5].starts_with("GET /oauth2/tokens "));
            assert!(calls[6].starts_with("DELETE /oauth2/tokens/grant-99 "));
        });
    }

    #[test]
    fn high_priority_and_immutable_cdn_classification_match_expected_assets() {
        use super::{
            disk_cacheable_raw_image_kind, is_chrome_priority_image, is_high_priority_image,
            is_immutable_cdn_url, is_shop_animated_url,
        };
        assert!(is_high_priority_image(
            "avatar-full:https://cdn.discordapp.com/avatars/1/abc.webp?size=1024"
        ));
        assert!(is_high_priority_image("userpfp:123"));
        assert!(is_high_priority_image(
            "custom:https://cdn.discordapp.com/avatars/5/h.png"
        ));
        assert!(!is_high_priority_image("shop:img:https://cdn.discordapp.com/collectibles-shop/1/static"));
        assert!(is_chrome_priority_image("guild:123"));
        assert!(is_chrome_priority_image("badge:staff"));
        assert!(is_chrome_priority_image("badge-art:staff"));
        assert!(is_chrome_priority_image("role-icon:42"));
        assert!(!is_chrome_priority_image("shop:img:123"));

        assert!(disk_cacheable_raw_image_kind(
            "avatar-full:1",
            "https://cdn.discordapp.com/avatars/1/abc.webp?size=1024"
        ));
        assert!(disk_cacheable_raw_image_kind(
            "userpfp:1",
            "https://cdn.discordapp.com/avatars/1/abc.webp"
        ));
        assert!(is_high_priority_image("lightbox:stage:attachment:1"));
        assert!(is_high_priority_image("lightbox:original:attachment:1"));
        assert!(disk_cacheable_raw_image_kind(
            "lightbox:stage:attachment:1",
            "https://example.com/a.jpg"
        ));

        assert!(is_immutable_cdn_url(
            "https://cdn.discordapp.com/avatars/1/abc.webp?size=1024"
        ));
        assert!(is_immutable_cdn_url(
            "https://media.discordapp.net/attachments/1/2/a.png?ex=1&is=2&hm=3"
        ));
        assert!(is_immutable_cdn_url(
            "https://cdn.discordapp.com/badge-icons/staff.png"
        ));
        assert!(is_immutable_cdn_url(
            "https://cdn.discordapp.com/app-icons/1/abc.webp"
        ));
        assert!(is_immutable_cdn_url(
            "https://cdn.discordapp.com/app-assets/1/xyz.png"
        ));
        assert!(is_immutable_cdn_url(
            "https://cdn.discordapp.com/role-icons/1/r.webp"
        ));
        assert!(is_immutable_cdn_url(
            "https://cdn.discordapp.com/clan-badges/1/c.png"
        ));
        assert!(!is_immutable_cdn_url("https://example.com/avatars/1/abc.png"));
        assert!(!is_immutable_cdn_url("https://cdn.discordapp.com/api/v9/users/@me"));
        assert!(is_shop_animated_url(
            "https://cdn.discordapp.com/media/v1/collectibles-shop/12345/animated?size=256"
        ));
        assert!(!is_shop_animated_url(
            "https://cdn.discordapp.com/media/v1/collectibles-shop/12345/static"
        ));
    }

    #[test]
    fn picker_images_use_shorter_timeout_and_stay_disk_cacheable() {
        use crate::net::{
            IMAGE_PICKER_TIMEOUT, IMAGE_TIMEOUT, disk_cacheable_raw_image_kind,
            image_fetch_timeout, is_picker_image,
        };
        for key in ["gif:123", "gif-category:happy", "gif-col:Favorites"] {
            assert!(is_picker_image(key));
            assert_eq!(image_fetch_timeout(key), IMAGE_PICKER_TIMEOUT);
            assert!(disk_cacheable_raw_image_kind(
                key,
                "https://static.klipy.com/ii/abc/tiny.webp"
            ));
        }
        assert_eq!(image_fetch_timeout("attachment:1"), IMAGE_TIMEOUT);
        assert_eq!(image_fetch_timeout("avatar:1"), IMAGE_TIMEOUT);
        assert_eq!(image_fetch_timeout("shop:img:1"), IMAGE_TIMEOUT);
    }

    #[test]
    fn in_flight_fetches_coalesce_identical_routes_and_clean_up_on_drop() {
        let inflight = super::InFlightFetches::default();
        let route = "/users/42/profile?with_mutual_guilds=true";
        let owner = inflight
            .join(route, "profile:42".to_owned())
            .expect("first caller owns the GET");
        assert!(inflight.join(route, "profile:42".to_owned()).is_none());
        assert!(inflight.join(route, "shop:profile".to_owned()).is_none());
        let other = inflight
            .join("/games?game_ids=1", "game-profile-batch:1".to_owned())
            .expect("distinct route starts immediately");
        assert_eq!(
            owner.finish(),
            vec!["profile:42".to_owned(), "shop:profile".to_owned()]
        );
        // After completion, a new request for the same route owns a fresh GET.
        assert!(inflight.join(route, "profile:42".to_owned()).is_some());
        // Dropping without finish cleans up so aborted tasks never wedge a route.
        drop(other);
        assert!(
            inflight
                .join("/games?game_ids=1", "game-profile-batch:2".to_owned())
                .is_some()
        );
    }
}

#[cfg(test)]
pub(crate) mod warm_page_replay_tests {
    use super::{SharedWarm, Update, claim_ahead, newest_page, warm_ahead, warm_pages};
    use dc_http::Client;
    use dc_proto::identity::Identity;
    use dc_proto::secrets::Token;
    use serde_json::{Value, json};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::sync::mpsc;

    /// A server that answers every `GET /channels/<id>/messages?limit=50` with `page` after `delay`, as a recording is
    /// replayed, and counts the requests (with the paths it saw).
    pub(crate) async fn serve_page(
        page: Value,
        delay: Duration,
    ) -> (String, Arc<AtomicUsize>, Arc<std::sync::Mutex<Vec<String>>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let count = Arc::new(AtomicUsize::new(0));
        let paths = Arc::new(std::sync::Mutex::new(Vec::new()));
        let (counted, seen) = (count.clone(), paths.clone());
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let (page, counted, seen) = (page.clone(), counted.clone(), seen.clone());
                tokio::spawn(async move {
                    let mut buffer = [0_u8; 4096];
                    loop {
                        let mut head = Vec::new();
                        while !head.windows(4).any(|window| window == b"\r\n\r\n") {
                            match stream.read(&mut buffer).await {
                                Ok(0) | Err(_) => return,
                                Ok(read) => head.extend_from_slice(&buffer[..read]),
                            }
                        }
                        let line = String::from_utf8_lossy(&head)
                            .lines()
                            .next()
                            .unwrap_or_default()
                            .to_owned();
                        let path = line.split(' ').nth(1).unwrap_or_default().to_owned();
                        if path.contains("/messages") {
                            counted.fetch_add(1, Ordering::SeqCst);
                        }
                        seen.lock().unwrap().push(path);
                        tokio::time::sleep(delay).await;
                        let body = page.to_string();
                        let answer = format!(
                            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
                            body.len()
                        );
                        if stream.write_all(answer.as_bytes()).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
        (origin, count, paths)
    }

    pub(crate) fn client(origin: &str) -> Arc<Client> {
        Arc::new(
            Client::new(Token::new("fixture"), Identity::new())
                .unwrap()
                .with_api_base(origin.to_owned()),
        )
    }

    #[tokio::test]
    async fn a_press_and_the_open_after_it_send_one_request() {
        let page = json!([{"id": "101", "channel_id": "10", "content": "newest"}]);
        let (origin, count, paths) = serve_page(page.clone(), Duration::from_millis(250)).await;
        let client = client(&origin);
        let warm: SharedWarm = Arc::default();
        let (updates, mut received) = mpsc::unbounded_channel();
        // The row is pressed: the page is asked for.
        warm_ahead(&warm, client.clone(), 10, updates.clone());
        // A second press (or the pointer resting on the row) asks nothing more.
        warm_ahead(&warm, client.clone(), 10, updates.clone());
        tokio::time::sleep(Duration::from_millis(60)).await;
        // The click lands: the open's load waits for the answer on its way.
        assert!(claim_ahead(&warm, &client, 10, &updates));
        let update = tokio::time::timeout(Duration::from_secs(5), received.recv())
            .await
            .expect("the page lands")
            .unwrap();
        let Update::Messages {
            channel,
            page: landed,
            started_ms,
        } = update
        else {
            panic!("a page of messages");
        };
        assert_eq!((channel, &landed), (10, &page));
        assert!(started_ms > 0);
        assert_eq!(count.load(Ordering::SeqCst), 1);
        // The same request an open sends.
        assert_eq!(
            paths.lock().unwrap().as_slice(),
            ["/channels/10/messages?limit=50"]
        );
        // Delivered once: the next load of the channel asks the server.
        assert!(!claim_ahead(&warm, &client, 10, &updates));
    }

    #[tokio::test]
    async fn a_page_that_landed_before_the_click_is_drawn_without_a_request() {
        let page = json!([{"id": "7", "channel_id": "20"}]);
        let (origin, count, _) = serve_page(page.clone(), Duration::from_millis(10)).await;
        let client = client(&origin);
        let warm: SharedWarm = Arc::default();
        let (updates, mut received) = mpsc::unbounded_channel();
        warm_ahead(&warm, client.clone(), 20, updates.clone());
        tokio::time::sleep(Duration::from_millis(300)).await;
        // Nothing reached the view while the channel was only hovered.
        assert!(received.try_recv().is_err());
        assert!(claim_ahead(&warm, &client, 20, &updates));
        let Ok(Update::Messages { page: landed, .. }) = received.try_recv() else {
            panic!("delivered at the click");
        };
        assert_eq!(landed, page);
        assert_eq!(count.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_page_held_through_an_edit_is_not_drawn_and_the_open_asks_the_server() {
        let page = json!([{"id": "7", "channel_id": "30"}]);
        let (origin, count, _) = serve_page(page, Duration::from_millis(10)).await;
        let client = client(&origin);
        let warm: SharedWarm = Arc::default();
        let (updates, mut received) = mpsc::unbounded_channel();
        warm_ahead(&warm, client.clone(), 30, updates.clone());
        tokio::time::sleep(Duration::from_millis(300)).await;
        warm.lock().unwrap().stale(30);
        // The open's own request goes out (`LoadMessages`), and the held page is never delivered.
        assert!(!claim_ahead(&warm, &client, 30, &updates));
        assert!(received.try_recv().is_err());
        let (page, _) = newest_page(&client, 30).await.expect("the open's page");
        assert_eq!(page, json!([{"id": "7", "channel_id": "30"}]));
        assert!(received.try_recv().is_err());
        assert_eq!(count.load(Ordering::SeqCst), 2);
        assert!(warm_pages::makes_page_stale("MESSAGE_UPDATE"));
    }
}
