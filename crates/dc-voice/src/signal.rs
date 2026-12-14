//! Voice control socket messages: builders for what we send, validated parsers for what the
//! server sends. Op numbers and field names follow `dc_proto::voice_op` and
//! `tools/voice-notes.md` (pinned build 667580).
//!
//! Parsing rules adapted from Serein `crates/discord-voice/src/transport.rs` (`endpoint`,
//! `number`, `id`, `transition`, `acknowledges`), MIT OR Apache-2.0.
use crate::rtp::Mode;
use dc_proto::voice_op::VoiceOp;
use serde_json::{Value, json};
use std::net::IpAddr;

/// Upper bound for one signaling message or binary frame (Serein's `MAX_SIGNAL`).
pub(crate) const MAX_SIGNAL: usize = 64 * 1024;
/// DAVE protocol version this client implements and requires.
pub(crate) const DAVE_PROTOCOL_VERSION: u64 = 1;
/// Discord's documented "disconnected" close code (kicked, moved, channel deleted). Not in
/// the pinned bundle's list in `voice_op::close`; taken from Serein, which stops on it.
pub(crate) const CLOSE_DISCONNECTED: u16 = 4014;

/// The longest stream id path segment accepted (a snowflake has at most 20 digits).
const MAX_STREAM_PATH: usize = 24;

/// The endpoint a gateway dispatch names (voice or stream), split into what the socket connects to and the one path
/// segment a stream server may append (`host:443/<stream id>`).
struct Endpoint {
    host: String,
    port: u16,
    path: Option<String>,
}

/// Splits `raw` into `host[:port]` and an optional path. Surrounding whitespace, a `wss://` or `https://` scheme, a
/// trailing `/` and a trailing dot after the host are not part of the name. The official `RTCConnection.endpoint`
/// setter (module 921747) prefixes `wss://` to whatever the gateway sends and appends `/`, so it keeps a path.
fn split_endpoint(raw: &str) -> (String, &str) {
    let mut text = raw.trim();
    for scheme in ["wss://", "https://"] {
        if text.len() >= scheme.len()
            && text.is_char_boundary(scheme.len())
            && text[..scheme.len()].eq_ignore_ascii_case(scheme)
        {
            text = &text[scheme.len()..];
            break;
        }
    }
    let (authority, path) = text.split_once('/').unwrap_or((text, ""));
    let authority = match authority.rsplit_once(':') {
        Some((host, port)) => format!("{}:{port}", host.strip_suffix('.').unwrap_or(host)),
        None => authority.strip_suffix('.').unwrap_or(authority).to_owned(),
    };
    (authority, path.strip_suffix('/').unwrap_or(path))
}

fn parse_endpoint(raw: &str) -> Result<Endpoint, &'static str> {
    let (authority, path) = split_endpoint(raw);
    let raw = authority.as_str();
    if raw.is_empty() {
        return Err("Voice endpoint is empty");
    }
    if raw.len() > 256 || path.len() > 256 {
        return Err("Voice endpoint is too long");
    }
    if raw.contains(['\\', '?', '#']) || path.contains(['\\', '?', '#']) {
        return Err("Voice endpoint has a query or backslash");
    }
    // One all-digit segment (the stream id) is allowed; nothing else.
    if !path.is_empty()
        && (path.len() > MAX_STREAM_PATH || !path.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err("Voice endpoint has an unexpected path");
    }
    if raw.contains('@') || path.contains('@') {
        return Err("Voice endpoint has credentials");
    }
    if raw.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("Voice endpoint has whitespace");
    }
    let url = url::Url::parse(&format!("wss://{raw}/?v=9"))
        .map_err(|_| "Voice endpoint is not a host and port")?;
    let host = url.host_str().ok_or("Missing Discord voice host")?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err("Voice endpoint is outside Discord media");
    }
    if host.starts_with('[') || host.parse::<IpAddr>().is_ok() {
        return Err("Voice endpoint is outside Discord media");
    }
    if host
        .strip_suffix(".discord.media")
        .is_none_or(|prefix| prefix.is_empty() || prefix.ends_with('.'))
    {
        return Err("Voice endpoint is outside Discord media");
    }
    let port = url.port_or_known_default().unwrap_or(443);
    if port == 0 {
        return Err("Invalid Discord voice endpoint");
    }
    Ok(Endpoint {
        host: host.to_string(),
        port,
        path: (!path.is_empty()).then(|| path.to_owned()),
    })
}

/// Validates a voice gateway endpoint string (`host`, `host:port`, or for a stream `host:port/<stream id>`) and
/// returns `(host, port)`. The call and the stream connection both use it. Only non-empty `*.discord.media`
/// hostnames are accepted so secrets and tokens never leave Discord media hosts. Each rejection names its reason, so a
/// log line says which shape the gateway sent.
pub(crate) fn validate_endpoint_host(raw: &str) -> Result<(String, u16), &'static str> {
    parse_endpoint(raw).map(|endpoint| (endpoint.host, endpoint.port))
}

/// `wss://<host>[:port]/[<stream id>/]?v=9`: the stream id segment stays before the query, as the official client
/// builds `endpoint + "/"` and then `?v=`. Only `*.discord.media` hosts receive the token.
pub(crate) fn endpoint_url(raw: &str) -> Result<String, &'static str> {
    #[cfg(feature = "sim")]
    if crate::sim::active() {
        return crate::sim::endpoint_url(raw);
    }
    let Endpoint { host, port, path } = parse_endpoint(raw)?;
    let authority = if port == 443 {
        host
    } else {
        format!("{host}:{port}")
    };
    Ok(match path {
        Some(id) => format!("wss://{authority}/{id}/?v=9"),
        None => format!("wss://{authority}/?v=9"),
    })
}

fn op(op: VoiceOp, d: Value) -> String {
    json!({"op": op as u8, "d": d}).to_string()
}

pub(crate) struct Ids<'a> {
    pub server_id: u64,
    pub channel_id: u64,
    pub user_id: u64,
    pub session_id: &'a str,
    pub token: &'a str,
}

/// What a voice connection carries; the official client names the one stream it announces in
/// identify after this (`getVideoStreamParameters` in module 754712).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Context {
    /// A call: the camera is a "video" source.
    Call,
    /// A Go Live stream connection: the source is "screen".
    Stream,
}
impl Context {
    fn source(self) -> &'static str {
        match self {
            Self::Call => "video",
            Self::Stream => "screen",
        }
    }
}

/// Op 0 with video support and the single simulcast layer (rid "100", quality 100) the
/// official client announces.
pub(crate) fn identify(ids: &Ids, context: Context) -> String {
    op(
        VoiceOp::Identify,
        json!({
            "server_id": ids.server_id.to_string(),
            "channel_id": ids.channel_id.to_string(),
            "user_id": ids.user_id.to_string(),
            "session_id": ids.session_id,
            "token": ids.token,
            "max_dave_protocol_version": DAVE_PROTOCOL_VERSION,
            "video": true,
            "streams": [{"type": context.source(), "rid": "100", "quality": 100}],
        }),
    )
}

/// Op 7, after a dropped socket.
pub(crate) fn resume(ids: &Ids, seq_ack: i64) -> String {
    op(
        VoiceOp::Resume,
        json!({
            "server_id": ids.server_id.to_string(),
            "channel_id": ids.channel_id.to_string(),
            "session_id": ids.session_id,
            "token": ids.token,
            "seq_ack": seq_ack,
        }),
    )
}

/// Op 3: `{t, seq_ack}` from server version 8; a bare value before that.
pub(crate) fn heartbeat(nonce: u64, seq_ack: i64, server_version: u64) -> String {
    if server_version >= 8 {
        op(VoiceOp::Heartbeat, json!({"t": nonce, "seq_ack": seq_ack}))
    } else {
        op(VoiceOp::Heartbeat, json!(nonce))
    }
}

/// Live video codecs negotiated with Discord's voice / Go Live SFU (ordered by Discord's preference).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VideoCodec {
    Av1,
    H265,
    H264,
}

impl VideoCodec {
    /// Wire name used by Discord voice signaling (`codecs[].name` and `video_codec`).
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::Av1 => "AV1",
            Self::H265 => "H265",
            Self::H264 => "H264",
        }
    }

    /// Parses Discord's `video_codec` field (accepting `"AV1X"` and `"HEVC"` aliases).
    pub fn parse_wire(name: &str) -> Option<Self> {
        if name.eq_ignore_ascii_case("AV1") || name.eq_ignore_ascii_case("AV1X") {
            Some(Self::Av1)
        } else if name.eq_ignore_ascii_case("H265") || name.eq_ignore_ascii_case("HEVC") {
            Some(Self::H265)
        } else if name.eq_ignore_ascii_case("H264") {
            Some(Self::H264)
        } else {
            None
        }
    }

    pub fn to_media(self) -> dc_media::VideoCodec {
        match self {
            Self::Av1 => dc_media::VideoCodec::Av1,
            Self::H265 => dc_media::VideoCodec::Hevc,
            Self::H264 => dc_media::VideoCodec::H264,
        }
    }

    pub fn from_media(codec: dc_media::VideoCodec) -> Option<Self> {
        match codec {
            dc_media::VideoCodec::Av1 => Some(Self::Av1),
            dc_media::VideoCodec::Hevc => Some(Self::H265),
            dc_media::VideoCodec::H264 => Some(Self::H264),
            _ => None,
        }
    }

    pub(crate) fn to_davey(self) -> davey::Codec {
        match self {
            Self::Av1 => davey::Codec::AV1,
            Self::H265 => davey::Codec::H265,
            Self::H264 => davey::Codec::H264,
        }
    }
}

/// Per-codec outbound encode disable flags controlled by `StreamingCodecDisabler`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DisabledCodecs {
    pub av1: bool,
    pub h265: bool,
    pub h264: bool,
}

const DISABLED_H264_BIT: u8 = 1 << 0;
const DISABLED_H265_BIT: u8 = 1 << 1;
const DISABLED_AV1_BIT: u8 = 1 << 2;

static DISABLED_ENCODE_CODECS: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Configures which outbound video codecs are marked `encode: false` in voice/stream signaling.
pub fn set_disabled_encode_codecs(disabled: DisabledCodecs) {
    let mut mask = 0u8;
    if disabled.h264 {
        mask |= DISABLED_H264_BIT;
    }
    if disabled.h265 {
        mask |= DISABLED_H265_BIT;
    }
    if disabled.av1 {
        mask |= DISABLED_AV1_BIT;
    }
    DISABLED_ENCODE_CODECS.store(mask, std::sync::atomic::Ordering::Relaxed);
}

/// Reads the current outbound video codec disable flags.
pub fn disabled_encode_codecs() -> DisabledCodecs {
    let mask = DISABLED_ENCODE_CODECS.load(std::sync::atomic::Ordering::Relaxed);
    DisabledCodecs {
        h264: mask & DISABLED_H264_BIT != 0,
        h265: mask & DISABLED_H265_BIT != 0,
        av1: mask & DISABLED_AV1_BIT != 0,
    }
}

/// Convenience helper for toggling only the H.264 encode disable bit (preserving H.265 and AV1 bits).
pub fn set_h264_encode_disabled(disabled: bool) {
    let mut cur = disabled_encode_codecs();
    cur.h264 = disabled;
    set_disabled_encode_codecs(cur);
}

/// One video codec entry advertised in Op 1 (`SelectProtocol`) and Op 14 (`SessionUpdate`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CodecEntry {
    pub codec: VideoCodec,
    pub priority: u32,
    pub payload_type: u8,
    pub rtx_payload_type: u8,
    pub encode: bool,
    pub decode: bool,
}

/// Negotiated video codec table for one voice or Go Live connection.
///
/// Follows the official client's ordering (`[AV1], [H265], H264`, module 31595 & 921747 `ez`), assigning entry `i`
/// priority `(i + 1) * 1000`, `payload_type = 101 + 2 * i`, and `rtx_payload_type = 102 + 2 * i`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CodecTable {
    entries: Vec<CodecEntry>,
}

impl CodecTable {
    /// Builds the codec table from machine capabilities and plugin disable flags.
    ///
    /// `allow_encode_hevc_av1` is `true` for Go Live streams and `false` for camera calls (which stay H.264 outbound
    /// while still decoding incoming H.265/AV1 if offered).
    pub fn build(
        caps: dc_media::VideoCapabilities,
        disabled: DisabledCodecs,
        allow_encode_hevc_av1: bool,
    ) -> Self {
        let mut entries = Vec::with_capacity(3);
        let mut push = |codec: VideoCodec, encode: bool, decode: bool| {
            let i = entries.len() as u8;
            entries.push(CodecEntry {
                codec,
                priority: u32::from(i + 1) * 1000,
                payload_type: 101 + 2 * i,
                rtx_payload_type: 102 + 2 * i,
                encode,
                decode,
            });
        };
        let av1_encode = allow_encode_hevc_av1 && caps.av1.encode && !disabled.av1;
        if av1_encode || caps.av1.decode {
            push(VideoCodec::Av1, av1_encode, caps.av1.decode);
        }
        let h265_encode = allow_encode_hevc_av1 && caps.hevc.encode && !disabled.h265;
        if h265_encode || caps.hevc.decode {
            push(VideoCodec::H265, h265_encode, caps.hevc.decode);
        }
        let h264_encode = caps.h264.encode && !disabled.h264;
        push(VideoCodec::H264, h264_encode, true);
        Self { entries }
    }

    pub fn h264_only(encode: bool) -> Self {
        Self {
            entries: vec![CodecEntry {
                codec: VideoCodec::H264,
                priority: 1000,
                payload_type: crate::rtp::H264_PAYLOAD_TYPE,
                rtx_payload_type: crate::rtp::H264_RTX_PAYLOAD_TYPE,
                encode,
                decode: true,
            }],
        }
    }

    pub fn entry_for(&self, codec: VideoCodec) -> Option<CodecEntry> {
        self.entries.iter().find(|e| e.codec == codec).copied()
    }

    pub fn lookup_media(&self, payload_type: u8) -> Option<VideoCodec> {
        self.entries
            .iter()
            .find(|e| e.payload_type == payload_type)
            .map(|e| e.codec)
    }

    pub fn lookup_rtx(&self, payload_type: u8) -> Option<VideoCodec> {
        self.entries
            .iter()
            .find(|e| e.rtx_payload_type == payload_type)
            .map(|e| e.codec)
    }

    pub fn accepts_payload_type(&self, payload_type: u8) -> bool {
        self.entries
            .iter()
            .any(|e| e.payload_type == payload_type || e.rtx_payload_type == payload_type)
    }

    pub fn payload_types(&self) -> Vec<u8> {
        let mut pts = Vec::with_capacity(self.entries.len() * 2);
        for e in &self.entries {
            pts.push(e.payload_type);
            pts.push(e.rtx_payload_type);
        }
        pts
    }

    /// Marks `codec` as `encode: false` in place without changing payload types; returns `true` if changed.
    pub fn disable_encode(&mut self, codec: VideoCodec) -> bool {
        if let Some(entry) = self.entries.iter_mut().find(|e| e.codec == codec)
            && entry.encode
        {
            entry.encode = false;
            return true;
        }
        false
    }

    /// Marks `codec` as `decode: false` in place without changing payload types; returns `true` if changed.
    pub fn disable_decode(&mut self, codec: VideoCodec) -> bool {
        if let Some(entry) = self.entries.iter_mut().find(|e| e.codec == codec)
            && entry.decode
        {
            entry.decode = false;
            return true;
        }
        false
    }

    /// Best remaining outbound codec we still advertise `encode: true` for (falling back to H.264).
    pub fn preferred_encode_codec(&self) -> VideoCodec {
        self.entries
            .iter()
            .find(|e| e.encode)
            .map_or(VideoCodec::H264, |e| e.codec)
    }
}

/// The codec list of ops 1 and 14: Opus, followed by negotiated video codecs with official payload types (`101 + 2 * i`
/// and RTX `102 + 2 * i`; priorities `1000 * (i + 1)`, module 921747 `ez`).
fn codecs(table: &CodecTable) -> Value {
    let mut list = Vec::with_capacity(1 + table.entries.len());
    list.push(json!({
        "name": "opus",
        "type": "audio",
        "priority": 1000,
        "payload_type": crate::rtp::OPUS_PAYLOAD_TYPE,
    }));
    for entry in &table.entries {
        list.push(json!({
            "name": entry.codec.wire_name(),
            "type": "video",
            "priority": entry.priority,
            "payload_type": entry.payload_type,
            "rtx_payload_type": entry.rtx_payload_type,
            "encode": entry.encode,
            "decode": entry.decode,
        }));
    }
    Value::Array(list)
}

/// Op 1 with our discovered external address and the negotiated audio/video codecs.
/// `selectProtocol` of module 921747 for UDP: `{protocol, data: {address, port, mode}, ...transport info, codecs,
/// rtc_connection_id, experiments}`. `experiments` is what `_chooseExperiments` adds; every entry there opts into
/// server behaviour behind a flag of the official media engine or an experiment this client has no reading of
/// (`connection_log`, `fixed_keyframe_interval`, `voice_quality_scoring`, ...), so the list is empty.
pub(crate) fn select_protocol(
    address: IpAddr,
    port: u16,
    mode: Mode,
    rtc_connection_id: &str,
    table: &CodecTable,
) -> String {
    let address = address.to_string();
    op(
        VoiceOp::SelectProtocol,
        json!({
            "protocol": "udp",
            "data": {"address": address, "port": port, "mode": mode.as_str()},
            "address": address,
            "port": port,
            "mode": mode.as_str(),
            "codecs": codecs(table),
            "rtc_connection_id": rtc_connection_id,
            "experiments": [],
        }),
    )
}

/// Op 14, `updateSession`: sends the updated codec list after a runtime hardware encoder or decoder fallback,
/// keeping previously advertised payload types stable.
pub(crate) fn session_update(table: &CodecTable) -> String {
    op(VoiceOp::SessionUpdate, json!({"codecs": codecs(table)}))
}

/// The `max_*` quality fields of a Go Live stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Limits {
    pub bitrate: u32,
    pub framerate: u32,
    /// The size the share encodes.
    pub width: u32,
    pub height: u32,
    /// `max_resolution`: the preset's box (`fixed`), or `None` for the source's own size (`source`, 0 x 0), as
    /// `setDesktopEncodingOptions` of module 31595 sets `maxResolution`.
    pub resolution: Option<(u32, u32)>,
}

/// Op 12 announcing our video source: `{audio_ssrc, video_ssrc, rtx_ssrc, streams}` with the
/// official stream fields (`eq` in module 921747). `limits` adds `max_*` for Go Live; the official
/// camera path leaves them out. `None` switches the source off (zero SSRCs, no streams).
pub(crate) fn video(
    audio_ssrc: u32,
    source: Option<(u32, u32, Context, Option<Limits>)>,
) -> String {
    let (video_ssrc, rtx_ssrc, streams) = match source {
        None => (0, 0, json!([])),
        Some((video, rtx, context, limits)) => {
            let mut stream = json!({"type": context.source(), "rid": "100", "ssrc": video,
                "active": true, "quality": 100, "rtx_ssrc": rtx});
            if let Some(limits) = limits {
                stream["max_bitrate"] = limits.bitrate.into();
                stream["max_framerate"] = limits.framerate.into();
                stream["max_resolution"] = match limits.resolution {
                    Some((width, height)) => {
                        json!({"type": "fixed", "width": width, "height": height})
                    }
                    None => json!({"type": "source", "width": 0, "height": 0}),
                };
            }
            (video, rtx, json!([stream]))
        }
    };
    op(
        VoiceOp::Video,
        json!({"audio_ssrc": audio_ssrc, "video_ssrc": video_ssrc, "rtx_ssrc": rtx_ssrc, "streams": streams}),
    )
}

/// Op 15 media sink wants: `{any: 100}` asks for every video source at full quality, `{any: 0}`
/// for none (`e5` and `e7` in module 921747).
pub(crate) fn media_sink_wants(any: u8) -> String {
    op(VoiceOp::MediaSinkWants, json!({"any": any}))
}

/// Op 15 with an explicit watched video SSRC in addition to `"any"`.
/// Some Discord Go Live SFUs require the announced `video_ssrc` key in `MEDIA_SINK_WANTS`
/// before forwarding video packets (otherwise only stream audio is forwarded).
pub(crate) fn media_sink_wants_ssrc(any: u8, video_ssrc: Option<u32>) -> String {
    let mut map = serde_json::Map::new();
    map.insert("any".to_string(), json!(any));
    if let Some(ssrc) = video_ssrc
        && ssrc != 0
    {
        map.insert(ssrc.to_string(), json!(any));
    }
    op(VoiceOp::MediaSinkWants, Value::Object(map))
}

/// Op 5. Flag 1 is microphone speech.
pub(crate) fn speaking(speaking: bool, ssrc: u32) -> String {
    op(
        VoiceOp::Speaking,
        json!({"speaking": u8::from(speaking), "delay": 0, "ssrc": ssrc}),
    )
}

/// Op 5 with explicit flags: 2 is soundshare, the audio of a Go Live stream.
pub(crate) fn speaking_flags(flags: u8, ssrc: u32) -> String {
    op(
        VoiceOp::Speaking,
        json!({"speaking": flags, "delay": 0, "ssrc": ssrc}),
    )
}

/// Op 32, `noRoute`: the media path found no route to the server.
pub(crate) fn no_route() -> String {
    op(VoiceOp::NoRoute, json!({}))
}

/// Op 33, `sfu-update` (servers of version 10): the media server to send to. `Ok(None)` is `primary: null`.
pub(crate) fn sfu_update(data: &Value) -> Result<Option<(IpAddr, u16)>, &'static str> {
    let primary = &data["primary"];
    if primary.is_null() {
        return Ok(None);
    }
    let ip = primary["ip"]
        .as_str()
        .and_then(|ip| ip.parse::<IpAddr>().ok())
        .ok_or("Invalid SFU update address")?;
    let port = primary["port"]
        .as_u64()
        .and_then(|port| u16::try_from(port).ok())
        .filter(|port| *port != 0)
        .ok_or("Invalid SFU update port")?;
    Ok(Some((ip, port)))
}

/// Op 16, sent after READY to servers of version 6 and up.
pub(crate) fn backend_version() -> String {
    op(VoiceOp::VoiceBackendVersion, json!({}))
}

/// Op 23.
pub(crate) fn transition_ready(transition_id: u16) -> String {
    op(
        VoiceOp::DaveTransitionReady,
        json!({"transition_id": transition_id}),
    )
}

/// Op 31.
pub(crate) fn invalid_commit_welcome(transition_id: u16) -> String {
    op(
        VoiceOp::MlsInvalidCommitWelcome,
        json!({"transition_id": transition_id}),
    )
}

/// A parsed text frame: `{op, seq, d}`.
pub(crate) struct Text {
    pub op: Option<VoiceOp>,
    pub raw_op: u64,
    pub seq: Option<i64>,
    pub d: Value,
}
pub(crate) fn parse_text(text: &str) -> Result<Text, &'static str> {
    if text.len() > MAX_SIGNAL {
        return Err("Voice signaling message too large");
    }
    let mut event: Value = serde_json::from_str(text).map_err(|_| "Invalid voice JSON")?;
    let raw_op = event["op"].as_u64().ok_or("Malformed voice signaling op")?;
    Ok(Text {
        op: VoiceOp::from_u64(raw_op),
        raw_op,
        seq: event["seq"].as_i64(),
        d: event["d"].take(),
    })
}

/// A server binary frame: big-endian sequence number, op, payload.
pub(crate) struct Binary<'a> {
    pub seq: u16,
    pub op: u8,
    pub payload: &'a [u8],
}
pub(crate) fn parse_binary(bytes: &[u8]) -> Result<Binary<'_>, &'static str> {
    if bytes.len() < 3 {
        return Err("Truncated DAVE signaling");
    }
    if bytes.len() > MAX_SIGNAL {
        return Err("DAVE signaling frame too large");
    }
    Ok(Binary {
        seq: u16::from_be_bytes([bytes[0], bytes[1]]),
        op: bytes[2],
        payload: &bytes[3..],
    })
}

pub(crate) fn number(data: &Value, key: &str) -> Result<u64, &'static str> {
    data[key].as_u64().ok_or("Malformed voice signaling field")
}
/// Snowflakes travel as strings; zero is never a user.
pub(crate) fn id(data: &Value, key: &str) -> Result<u64, &'static str> {
    parse_id(&data[key])
}
fn parse_id(value: &Value) -> Result<u64, &'static str> {
    value
        .as_str()
        .and_then(|v| v.parse().ok())
        .filter(|v| *v != 0)
        .ok_or("Malformed voice participant")
}
pub(crate) fn transition(data: &Value) -> Result<u16, &'static str> {
    u16::try_from(number(data, "transition_id")?).map_err(|_| "Invalid voice transition")
}

/// Op 8.
pub(crate) struct Hello {
    pub interval_ms: u64,
    pub version: u64,
}
/// `handleHello` of module 921747 on the desktop client (`isPlatformEmbedded`): the server's interval times the
/// modifier (1, `setHeartbeatIntervalModifier` is never called), uncapped; servers of version 3 and older get a
/// quarter of it. The 5 s cap (`eX`) is the web client's only. A missing `v` is 3 (`e.v ?? 3`).
pub(crate) fn hello(data: &Value) -> Result<Hello, &'static str> {
    let interval = data["heartbeat_interval"]
        .as_f64()
        .filter(|v| v.is_finite() && (100.0..=120_000.0).contains(v))
        .ok_or("Invalid voice heartbeat interval")?;
    let version = data["v"].as_u64().unwrap_or(3);
    let interval = if version <= 3 {
        interval * 0.25
    } else {
        interval
    };
    Ok(Hello {
        interval_ms: interval as u64,
        version,
    })
}

/// Op 2.
#[derive(Debug, PartialEq)]
pub(crate) struct Ready {
    pub ssrc: u32,
    /// Our video and RTX sources: from `streams[0]`, else `ssrc + 1` and `ssrc + 2` like the
    /// official `_handleReady`.
    pub video_ssrc: u32,
    pub rtx_ssrc: u32,
    pub ip: IpAddr,
    pub port: u16,
    pub mode: Mode,
}
pub(crate) fn ready(data: &Value) -> Result<Ready, &'static str> {
    let ssrc = u32::try_from(number(data, "ssrc")?).map_err(|_| "Invalid voice SSRC")?;
    let ip = data["ip"]
        .as_str()
        .ok_or("Missing voice server address")?
        .parse()
        .map_err(|_| "Invalid voice server address")?;
    let port = u16::try_from(number(data, "port")?)
        .ok()
        .filter(|p| *p > 0)
        .ok_or("Invalid voice server port")?;
    let modes = data["modes"]
        .as_array()
        .ok_or("Missing voice encryption modes")?;
    let mode = Mode::choose(modes.iter().filter_map(Value::as_str))
        .ok_or("Required voice transport encryption is unavailable")?;
    let first = data["streams"]
        .as_array()
        .and_then(|streams| streams.first());
    let source = |key: &str| {
        first
            .and_then(|stream| stream[key].as_u64())
            .and_then(|v| u32::try_from(v).ok())
            .filter(|v| *v != 0)
    };
    let video_ssrc = source("ssrc").unwrap_or(ssrc.wrapping_add(1));
    let rtx_ssrc = source("rtx_ssrc").unwrap_or(ssrc.wrapping_add(2));
    Ok(Ready {
        ssrc,
        video_ssrc,
        rtx_ssrc,
        ip,
        port,
        mode,
    })
}

/// Where a DAVE protocol version arrived (`er` of module 921747): op 4 (`init`), op 24 (`epoch`) or op 21
/// (`transition`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DaveAt {
    Init,
    Epoch,
    Transition,
}
impl DaveAt {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Init => "init",
            Self::Epoch => "epoch",
            Self::Transition => "transition",
        }
    }
}

/// `ea` of module 921747: a protocol version is an integer from 0 to 65535; anything else is an invalid DAVE
/// message (`disconnectForInvalidDaveMessage`, close 4805).
pub(crate) fn dave_version(value: &Value) -> Option<u16> {
    value.as_u64().and_then(|v| u16::try_from(v).ok())
}

/// `_ensureDaveProtocolVersionAllowed` of module 921747: every version above 0 is taken; version 0 (no end-to-end
/// encryption) only as the first version of a Stage channel (`"init" === i && !0 === a`, `a` the latched
/// `GUILD_STAGE_VOICE` check). Any other 0 is a refused downgrade: the socket closes with 4804.
pub(crate) fn dave_version_allowed(at: DaveAt, version: Option<u16>, stage: bool) -> bool {
    match version {
        None => false,
        Some(0) => at == DaveAt::Init && stage,
        Some(_) => true,
    }
}

/// Op 4: the transport key, checked against the mode we selected. Its `dave_protocol_version` is read apart, with
/// [`dave_version`] and [`dave_version_allowed`].
pub(crate) fn session_description(
    data: &mut Value,
    selected: Mode,
) -> Result<zeroize::Zeroizing<[u8; 32]>, &'static str> {
    if data["mode"].as_str() != Some(selected.as_str()) {
        return Err("Discord negotiated another voice encryption mode");
    }
    let values = data["secret_key"].take();
    let values = values.as_array().ok_or("Missing voice transport key")?;
    if values.len() != 32 {
        return Err("Invalid voice transport key");
    }
    let mut key = zeroize::Zeroizing::new([0; 32]);
    for (out, v) in key.iter_mut().zip(values) {
        *out = v
            .as_u64()
            .and_then(|v| u8::try_from(v).ok())
            .ok_or("Invalid voice transport key")?;
    }
    Ok(key)
}

/// `keyframe_interval` of op 4 or 14, in milliseconds. The official client passes it on only when it is set and not 0
/// (`a.keyframe_interval&&this.emit("keyframe-interval", ...)` in module 921747).
pub(crate) fn keyframe_interval(data: &Value) -> Option<u64> {
    data["keyframe_interval"].as_u64().filter(|ms| *ms > 0)
}

/// `video_codec` of op 4 (`SelectProtocolAck`) or op 14 (`SessionUpdate`): the outbound codec Discord's SFU selected.
pub(crate) fn video_codec(data: &Value) -> Option<VideoCodec> {
    data["video_codec"].as_str().and_then(VideoCodec::parse_wire)
}

/// Op 11: `user_ids`, bounded to the 64-participant limit of an end-to-end encrypted call. A Stage channel at DAVE
/// protocol version 0 has no MLS group and no such limit (the official `client-connect` handler has none); the
/// message size bound still holds.
pub(crate) fn client_connect(data: &Value, unencrypted: bool) -> Result<Vec<u64>, &'static str> {
    let ids = data["user_ids"]
        .as_array()
        .ok_or("Missing voice participants")?;
    if !unencrypted && ids.len() > crate::dave::MAX_PARTICIPANTS {
        return Err("Voice channel exceeds the 64 participant limit");
    }
    ids.iter().map(parse_id).collect()
}

/// Op 12 from another participant: their sources. No stream (SSRC 0) switches the source off.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct RemoteVideo {
    pub user: u64,
    pub audio_ssrc: u32,
    /// Video and RTX SSRC; `None` when the user stopped sending video.
    pub video: Option<(u32, u32)>,
    /// `max_resolution` and `max_framerate` of the source's stream: the height (`None` for the `source` type) and
    /// the frames per second.
    pub quality: Option<(Option<u32>, u32)>,
    /// Every stream the announcement listed, in order, for the receive log.
    pub streams: Vec<AnnouncedStream>,
}

/// One entry of an op 12 `streams` list: its SSRC and RTX SSRC (0 when absent), quality and whether it is active.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AnnouncedStream {
    pub ssrc: u32,
    pub rtx_ssrc: u32,
    pub quality: u32,
    pub active: bool,
}

/// Streams of an op 12 kept for the receive log; the official client sends one per simulcast layer.
const MAX_ANNOUNCED_STREAMS: usize = 8;
pub(crate) fn remote_video(data: &Value) -> Result<RemoteVideo, &'static str> {
    let user = id(data, "user_id")?;
    let ssrc = |value: &Value| {
        value
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .filter(|v| *v != 0)
    };
    let audio_ssrc = ssrc(&data["audio_ssrc"]).unwrap_or(0);
    // The quality 100 stream names the source (`_handleVideo`); without streams, video_ssrc and
    // the SSRC after it.
    let stream = data["streams"].as_array().and_then(|streams| {
        streams
            .iter()
            .find(|s| s["quality"].as_u64().unwrap_or(100) == 100 && s["active"] != false)
    });
    let video = match stream {
        Some(stream) => ssrc(&stream["ssrc"]).map(|video| {
            (
                video,
                ssrc(&stream["rtx_ssrc"]).unwrap_or(video.wrapping_add(1)),
            )
        }),
        None => ssrc(&data["video_ssrc"]).map(|video| {
            (
                video,
                ssrc(&data["rtx_ssrc"]).unwrap_or(video.wrapping_add(1)),
            )
        }),
    };
    let quality = stream.and_then(|stream| {
        let fps = u32::try_from(stream["max_framerate"].as_u64()?).ok()?;
        let resolution = &stream["max_resolution"];
        let height = if resolution["type"] == "source" {
            None
        } else {
            Some(u32::try_from(resolution["height"].as_u64()?).ok()?)
        };
        Some((height, fps))
    });
    let streams = data["streams"]
        .as_array()
        .map(|streams| {
            streams
                .iter()
                .take(MAX_ANNOUNCED_STREAMS)
                .map(|stream| AnnouncedStream {
                    ssrc: ssrc(&stream["ssrc"]).unwrap_or(0),
                    rtx_ssrc: ssrc(&stream["rtx_ssrc"]).unwrap_or(0),
                    quality: stream["quality"]
                        .as_u64()
                        .and_then(|q| u32::try_from(q).ok())
                        .unwrap_or(100),
                    active: stream["active"] != false,
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(RemoteVideo {
        user,
        audio_ssrc,
        video,
        quality,
        streams,
    })
}

/// Whether a heartbeat acknowledgement names the latest outstanding nonce or one of the
/// `missed` heartbeats sent before it; a late acknowledgement still proves liveness.
pub(crate) fn acknowledges(awaiting: Option<u64>, missed: u8, nonce: Option<u64>) -> bool {
    awaiting
        .zip(nonce)
        .is_some_and(|(latest, nonce)| latest.wrapping_sub(nonce) <= u64::from(missed))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids() -> Ids<'static> {
        Ids {
            server_id: 1,
            channel_id: 2,
            user_id: 3,
            session_id: "session",
            token: "token",
        }
    }
    fn parsed(text: &str) -> Value {
        serde_json::from_str(text).unwrap()
    }

    #[test]
    fn endpoint_urls_carry_version_9_and_stay_on_discord_media() {
        // The default wss port is implied.
        assert_eq!(
            endpoint_url("c-ams01-abcd.discord.media:443").unwrap(),
            "wss://c-ams01-abcd.discord.media/?v=9"
        );
        assert_eq!(
            endpoint_url("c-ams01-abcd.discord.media:2096").unwrap(),
            "wss://c-ams01-abcd.discord.media:2096/?v=9"
        );
        assert_eq!(
            endpoint_url("rotterdam1234.discord.media").unwrap(),
            "wss://rotterdam1234.discord.media/?v=9"
        );
        for bad in [
            "",
            "evil.example:443",
            "discord.media.evil.example",
            "discord.media",
            ".discord.media",
            "127.0.0.1:443",
            "x.discord.media:0",
            "x.discord.media/../",
            "user@x.discord.media",
            "x.discord.media?v=1",
            "wss://evil.example",
            "wss://x.discord.media/path",
            "x.discord.media:443/123/456",
            "x.discord.media:443/123?v=1",
            "x.discord.media:443/12a",
            "x.discord.media:443/1234567890123456789012345",
            "evil.example:443/123",
            "x.discord.media:99999",
            "x.discord.media:abc",
            "x.discord.media name",
            "   ",
        ] {
            assert!(endpoint_url(bad).is_err(), "{bad}");
            assert!(validate_endpoint_host(bad).is_err(), "{bad}");
        }
        // The shapes the gateway names for calls and streams; both paths parse them alike.
        for (raw, host, port) in [
            (
                "c-otp01-abcd.discord.media:443",
                "c-otp01-abcd.discord.media",
                443,
            ),
            (
                "c-otp02-abcd.discord.media:2096",
                "c-otp02-abcd.discord.media",
                2096,
            ),
            (
                "c-mxp04-abcd.discord.media",
                "c-mxp04-abcd.discord.media",
                443,
            ),
            (
                "c-lax05-abcd.discord.media:443",
                "c-lax05-abcd.discord.media",
                443,
            ),
            (
                "C-LAX05-ABCD.Discord.Media:443",
                "c-lax05-abcd.discord.media",
                443,
            ),
            (
                "c-lax05-abcd.discord.media.:443",
                "c-lax05-abcd.discord.media",
                443,
            ),
            (
                "c-lax05-abcd.discord.media.",
                "c-lax05-abcd.discord.media",
                443,
            ),
            (
                " c-lax05-abcd.discord.media:443 ",
                "c-lax05-abcd.discord.media",
                443,
            ),
            (
                "wss://c-lax05-abcd.discord.media:443",
                "c-lax05-abcd.discord.media",
                443,
            ),
            (
                "wss://c-lax05-abcd.discord.media/",
                "c-lax05-abcd.discord.media",
                443,
            ),
        ] {
            assert_eq!(
                validate_endpoint_host(raw).unwrap(),
                (host.into(), port),
                "{raw}"
            );
        }
        assert_eq!(
            validate_endpoint_host("").unwrap_err(),
            "Voice endpoint is empty"
        );
        assert_eq!(
            validate_endpoint_host("wss://x.discord.media/p").unwrap_err(),
            "Voice endpoint has an unexpected path"
        );
        // A stream server may name the stream as one numeric path segment; it stays before the query.
        for (raw, url) in [
            (
                "snam.discord.media:443/1234567890123456789",
                "wss://snam.discord.media/1234567890123456789/?v=9",
            ),
            (
                "c-otp01-abcd.discord.media:2096/42/",
                "wss://c-otp01-abcd.discord.media:2096/42/?v=9",
            ),
        ] {
            assert_eq!(endpoint_url(raw).unwrap(), url, "{raw}");
        }
        assert_eq!(
            validate_endpoint_host("snam.discord.media:443/1234567890123456789").unwrap(),
            ("snam.discord.media".into(), 443)
        );
        assert_eq!(
            validate_endpoint_host("c-ams01-abcd.discord.media:443").unwrap(),
            ("c-ams01-abcd.discord.media".into(), 443)
        );
        assert_eq!(
            validate_endpoint_host("c-ams01-abcd.discord.media:2096").unwrap(),
            ("c-ams01-abcd.discord.media".into(), 2096)
        );
        assert_eq!(
            validate_endpoint_host("rotterdam1234.discord.media").unwrap(),
            ("rotterdam1234.discord.media".into(), 443)
        );
    }

    #[test]
    fn identify_and_resume_fields() {
        let identify = parsed(&identify(&ids(), Context::Call));
        assert_eq!(identify["op"], 0);
        let d = &identify["d"];
        assert_eq!(d["server_id"], "1");
        assert_eq!(d["channel_id"], "2");
        assert_eq!(d["user_id"], "3");
        assert_eq!(d["session_id"], "session");
        assert_eq!(d["token"], "token");
        assert_eq!(d["max_dave_protocol_version"], 1);
        assert_eq!(d["video"], true);
        assert_eq!(
            d["streams"],
            json!([{"type": "video", "rid": "100", "quality": 100}])
        );
        let stream = parsed(&super::identify(&ids(), Context::Stream));
        assert_eq!(stream["d"]["streams"][0]["type"], "screen");

        let resume = parsed(&resume(&ids(), 41));
        assert_eq!(resume["op"], 7);
        assert_eq!(resume["d"]["seq_ack"], 41);
        assert_eq!(resume["d"]["channel_id"], "2");
    }

    #[test]
    fn heartbeat_shape_follows_server_version() {
        let modern = parsed(&heartbeat(5, 12, 8));
        assert_eq!(modern, json!({"op": 3, "d": {"t": 5, "seq_ack": 12}}));
        let legacy = parsed(&heartbeat(5, 12, 7));
        assert_eq!(legacy, json!({"op": 3, "d": 5}));
    }

    #[test]
    fn select_protocol_and_speaking() {
        let h264 = CodecTable::h264_only(true);
        let select = parsed(&select_protocol(
            "203.0.113.9".parse().unwrap(),
            50_000,
            Mode::Aes256GcmRtpSize,
            "6c1f0f0e-3b7a-4c55-9a10-2f2b3c4d5e6f",
            &h264,
        ));
        assert_eq!(select["op"], 1);
        assert_eq!(select["d"]["protocol"], "udp");
        assert_eq!(
            select["d"]["data"],
            json!({"address": "203.0.113.9", "port": 50000, "mode": "aead_aes256_gcm_rtpsize"})
        );
        assert_eq!(select["d"]["address"], "203.0.113.9");
        assert_eq!(select["d"]["port"], 50000);
        assert_eq!(select["d"]["mode"], "aead_aes256_gcm_rtpsize");
        assert_eq!(
            select["d"]["rtc_connection_id"],
            "6c1f0f0e-3b7a-4c55-9a10-2f2b3c4d5e6f"
        );
        assert_eq!(select["d"]["experiments"], json!([]));
        assert_eq!(select["d"]["codecs"][0]["payload_type"], 120);
        assert_eq!(
            select["d"]["codecs"][1],
            json!({"name": "H264", "type": "video", "priority": 1000, "payload_type": 101,
                "rtx_payload_type": 102, "encode": true, "decode": true})
        );
        let update = parsed(&session_update(&h264));
        assert_eq!(update["op"], 14);
        assert_eq!(update["d"]["codecs"], select["d"]["codecs"]);

        // Multi-codec table matches official Discord AV1 -> H265 -> H264 priorities and PTs (101/102, 103/104, 105/106).
        let caps = dc_media::VideoCapabilities {
            av1: dc_media::CodecSupport {
                encode: true,
                decode: true,
            },
            hevc: dc_media::CodecSupport {
                encode: true,
                decode: true,
            },
            h264: dc_media::CodecSupport {
                encode: true,
                decode: true,
            },
        };
        let mut multi = CodecTable::build(caps, DisabledCodecs::default(), true);
        let multi_sel = parsed(&select_protocol(
            "203.0.113.9".parse().unwrap(),
            50_000,
            Mode::Aes256GcmRtpSize,
            "6c1f0f0e-3b7a-4c55-9a10-2f2b3c4d5e6f",
            &multi,
        ));
        assert_eq!(
            multi_sel["d"]["codecs"],
            json!([
                {"name": "opus", "type": "audio", "priority": 1000, "payload_type": 120},
                {"name": "AV1", "type": "video", "priority": 1000, "payload_type": 101, "rtx_payload_type": 102, "encode": true, "decode": true},
                {"name": "H265", "type": "video", "priority": 2000, "payload_type": 103, "rtx_payload_type": 104, "encode": true, "decode": true},
                {"name": "H264", "type": "video", "priority": 3000, "payload_type": 105, "rtx_payload_type": 106, "encode": true, "decode": true},
            ])
        );
        assert!(multi.disable_encode(VideoCodec::Av1));
        assert_eq!(multi.entry_for(VideoCodec::Av1).unwrap().payload_type, 101);
        assert!(!multi.entry_for(VideoCodec::Av1).unwrap().encode);
        assert_eq!(
            video_codec(&json!({"video_codec": "AV1X"})),
            Some(VideoCodec::Av1)
        );
        assert_eq!(
            video_codec(&json!({"video_codec": "H265"})),
            Some(VideoCodec::H265)
        );
        assert_eq!(
            video_codec(&json!({"video_codec": "H264"})),
            Some(VideoCodec::H264)
        );
        // `delay` is `getPacketDelay` of module 754712: 0 on the desktop client (`isPlatformEmbedded`).
        assert_eq!(
            parsed(&speaking(true, 9)),
            json!({"op": 5, "d": {"speaking": 1, "delay": 0, "ssrc": 9}})
        );
        assert_eq!(
            parsed(&transition_ready(4)),
            json!({"op": 23, "d": {"transition_id": 4}})
        );
        assert_eq!(
            parsed(&speaking_flags(2, 9)),
            json!({"op": 5, "d": {"speaking": 2, "delay": 0, "ssrc": 9}})
        );
        assert_eq!(parsed(&invalid_commit_welcome(4))["op"], 31);
        assert_eq!(parsed(&backend_version()), json!({"op": 16, "d": {}}));
        assert_eq!(parsed(&no_route()), json!({"op": 32, "d": {}}));
        assert_eq!(sfu_update(&json!({"primary": null})), Ok(None));
        assert_eq!(
            sfu_update(&json!({"primary": {"ip": "203.0.113.4", "port": 50002, "modes": []}})),
            Ok(Some(("203.0.113.4".parse().unwrap(), 50002)))
        );
        assert!(sfu_update(&json!({"primary": {"ip": "nowhere", "port": 1}})).is_err());
    }

    #[test]
    fn text_and_binary_frames() {
        let text =
            parse_text(r#"{"op":8,"seq":3,"d":{"v":8,"heartbeat_interval":13750.25}}"#).unwrap();
        assert_eq!(text.op, Some(VoiceOp::Hello));
        assert_eq!(text.seq, Some(3));
        let hello = hello(&text.d).unwrap();
        assert_eq!(
            (hello.interval_ms, hello.version),
            (13750, 8),
            "the desktop client does not cap the interval"
        );
        let old = super::hello(&json!({"heartbeat_interval": 41250})).unwrap();
        assert_eq!((old.interval_ms, old.version), (10312, 3));
        assert!(super::hello(&json!({"heartbeat_interval": 10})).is_err());
        assert!(super::hello(&json!({"heartbeat_interval": "x"})).is_err());
        let unknown = parse_text(r#"{"op":99,"d":null}"#).unwrap();
        assert_eq!((unknown.op, unknown.raw_op), (None, 99));
        assert!(parse_text(r#"{"d":{}}"#).is_err());
        assert!(parse_text("not json").is_err());

        let frame = parse_binary(&[0x01, 0x02, 25, 9, 8]).unwrap();
        assert_eq!(
            (frame.seq, frame.op, frame.payload),
            (0x0102, 25, &[9u8, 8][..])
        );
        assert!(parse_binary(&[0, 1]).is_err());
        assert!(parse_binary(&vec![0; MAX_SIGNAL + 1]).is_err());
    }

    #[test]
    fn ready_and_session_description() {
        let data = json!({"ssrc": 42, "ip": "203.0.113.9", "port": 50001,
            "modes": ["aead_xchacha20_poly1305_rtpsize", "aead_aes256_gcm_rtpsize", "xsalsa20_poly1305"]});
        let ready = ready(&data).unwrap();
        assert_eq!(ready.ssrc, 42);
        assert_eq!(ready.port, 50001);
        assert_eq!(ready.mode, Mode::Aes256GcmRtpSize);
        let only_chacha = json!({"ssrc": 1, "ip": "203.0.113.9", "port": 1, "modes": ["aead_xchacha20_poly1305_rtpsize"]});
        assert_eq!(
            super::ready(&only_chacha).unwrap().mode,
            Mode::XChaCha20Poly1305RtpSize
        );
        for bad in [
            json!({"ssrc": 1, "ip": "203.0.113.9", "port": 1, "modes": ["xsalsa20_poly1305"]}),
            json!({"ssrc": 1, "ip": "203.0.113.9", "port": 0, "modes": ["aead_aes256_gcm_rtpsize"]}),
            json!({"ssrc": 1u64 << 33, "ip": "203.0.113.9", "port": 1, "modes": ["aead_aes256_gcm_rtpsize"]}),
            json!({"ssrc": 1, "ip": "nowhere", "port": 1, "modes": ["aead_aes256_gcm_rtpsize"]}),
        ] {
            assert!(super::ready(&bad).is_err(), "{bad}");
        }

        let key: Vec<u8> = (0..32).collect();
        let mut description = json!({"mode": "aead_aes256_gcm_rtpsize", "secret_key": key, "dave_protocol_version": 1});
        let parsed = session_description(&mut description, Mode::Aes256GcmRtpSize).unwrap();
        assert_eq!(parsed[31], 31);
        assert!(
            description["secret_key"].is_null(),
            "key moved out of the JSON"
        );
        for (mut bad, mode) in [
            (
                json!({"mode": "aead_aes256_gcm_rtpsize", "secret_key": key, "dave_protocol_version": 1}),
                Mode::XChaCha20Poly1305RtpSize,
            ),
            (
                json!({"mode": "aead_aes256_gcm_rtpsize", "secret_key": [1, 2], "dave_protocol_version": 1}),
                Mode::Aes256GcmRtpSize,
            ),
            (
                json!({"mode": "aead_aes256_gcm_rtpsize", "secret_key": vec![256; 32], "dave_protocol_version": 1}),
                Mode::Aes256GcmRtpSize,
            ),
        ] {
            assert!(session_description(&mut bad, mode).is_err());
        }
    }

    #[test]
    fn dave_version_zero_is_only_a_stage_channels_first_version() {
        use DaveAt::*;
        assert_eq!(dave_version(&json!(0)), Some(0));
        assert_eq!(dave_version(&json!(65535)), Some(65535));
        for bad in [json!(65536), json!(-1), json!(1.5), json!("1"), Value::Null] {
            assert_eq!(dave_version(&bad), None, "{bad}");
        }
        assert!(
            dave_version_allowed(Init, Some(0), true),
            "Stage starts unencrypted"
        );
        assert!(
            !dave_version_allowed(Init, Some(0), false),
            "a voice channel never does"
        );
        for at in [Epoch, Transition] {
            assert!(
                !dave_version_allowed(at, Some(0), true),
                "a downgrade is refused even on Stage"
            );
            assert!(dave_version_allowed(at, Some(1), false));
        }
        assert!(dave_version_allowed(Init, Some(1), false));
        assert!(!dave_version_allowed(Init, None, true));
        assert_eq!(Transition.as_str(), "transition");
    }

    #[test]
    fn video_announcements_and_sink_wants() {
        let on = parsed(&video(7, Some((8, 9, Context::Call, None))));
        assert_eq!(
            on,
            json!({"op": 12, "d": {"audio_ssrc": 7, "video_ssrc": 8, "rtx_ssrc": 9, "streams": [
                {"type": "video", "rid": "100", "ssrc": 8, "active": true, "quality": 100, "rtx_ssrc": 9}]}})
        );
        let limits = Limits {
            bitrate: 2_500_000,
            framerate: 30,
            width: 1280,
            height: 720,
            resolution: Some((1280, 720)),
        };
        let live = parsed(&video(7, Some((8, 9, Context::Stream, Some(limits)))));
        let stream = &live["d"]["streams"][0];
        assert_eq!(stream["type"], "screen");
        assert_eq!(stream["max_bitrate"], 2_500_000);
        assert_eq!(stream["max_framerate"], 30);
        assert_eq!(
            stream["max_resolution"],
            json!({"type": "fixed", "width": 1280, "height": 720})
        );
        // A share of the source's own size names no box, whatever it encodes.
        let source = Limits {
            width: 2560,
            height: 1440,
            resolution: None,
            ..limits
        };
        let live = parsed(&video(7, Some((8, 9, Context::Stream, Some(source)))));
        assert_eq!(
            live["d"]["streams"][0]["max_resolution"],
            json!({"type": "source", "width": 0, "height": 0})
        );
        assert_eq!(
            parsed(&video(7, None)),
            json!({"op": 12, "d": {"audio_ssrc": 7, "video_ssrc": 0, "rtx_ssrc": 0, "streams": []}})
        );
        assert_eq!(
            parsed(&media_sink_wants(100)),
            json!({"op": 15, "d": {"any": 100}})
        );
    }

    #[test]
    fn a_watched_stream_says_what_it_sends_at_most() {
        let fixed = json!({"user_id": "5", "audio_ssrc": 10, "streams": [{"type": "screen", "rid": "100",
            "ssrc": 50, "rtx_ssrc": 51, "quality": 100, "active": true, "max_framerate": 60,
            "max_resolution": {"type": "fixed", "width": 2560, "height": 1440}}]});
        assert_eq!(
            remote_video(&fixed).unwrap().quality,
            Some((Some(1440), 60))
        );
        let source = json!({"user_id": "5", "audio_ssrc": 10, "streams": [{"type": "screen", "rid": "100",
            "ssrc": 50, "rtx_ssrc": 51, "quality": 100, "active": true, "max_framerate": 30,
            "max_resolution": {"type": "source", "width": 0, "height": 0}}]});
        assert_eq!(remote_video(&source).unwrap().quality, Some((None, 30)));
        let silent = json!({"user_id": "5", "audio_ssrc": 10, "video_ssrc": 11, "rtx_ssrc": 12});
        assert_eq!(remote_video(&silent).unwrap().quality, None);
    }

    #[test]
    fn ready_streams_and_remote_video() {
        let base = |streams: Value| {
            let mut data = json!({"ssrc": 42, "ip": "203.0.113.9", "port": 1, "modes": ["aead_aes256_gcm_rtpsize"]});
            data["streams"] = streams;
            data
        };
        let named = ready(&base(
            json!([{"type": "video", "rid": "100", "ssrc": 50, "rtx_ssrc": 60, "quality": 100}]),
        ))
        .unwrap();
        assert_eq!((named.video_ssrc, named.rtx_ssrc), (50, 60));
        let fallback = ready(&base(json!([]))).unwrap();
        assert_eq!((fallback.video_ssrc, fallback.rtx_ssrc), (43, 44));

        let user = json!({"user_id": "5", "audio_ssrc": 10, "video_ssrc": 11, "rtx_ssrc": 12,
            "streams": [{"ssrc": 11, "rtx_ssrc": 12, "quality": 100, "active": true}]});
        assert_eq!(
            remote_video(&user).unwrap(),
            RemoteVideo {
                user: 5,
                audio_ssrc: 10,
                video: Some((11, 12)),
                quality: None,
                streams: vec![AnnouncedStream {
                    ssrc: 11,
                    rtx_ssrc: 12,
                    quality: 100,
                    active: true,
                }],
            }
        );
        let off = json!({"user_id": "5", "audio_ssrc": 10, "video_ssrc": 0, "streams": []});
        assert_eq!(remote_video(&off).unwrap().video, None);
        let bare = json!({"user_id": "5", "audio_ssrc": 10, "video_ssrc": 20});
        assert_eq!(remote_video(&bare).unwrap().video, Some((20, 21)));
        assert!(remote_video(&json!({"audio_ssrc": 1})).is_err());
    }

    #[test]
    fn participants_and_acknowledgements() {
        assert_eq!(
            client_connect(&json!({"user_ids": ["5", "6"]}), false).unwrap(),
            [5, 6]
        );
        assert!(client_connect(&json!({"user_ids": ["0"]}), false).is_err());
        assert!(
            client_connect(&json!({"user_ids": [5]}), false).is_err(),
            "snowflakes are strings"
        );
        let many: Vec<String> = (1..=65).map(|i| i.to_string()).collect();
        assert!(client_connect(&json!({ "user_ids": many }), false).is_err());
        assert_eq!(
            client_connect(&json!({ "user_ids": many }), true).map(|ids| ids.len()),
            Ok(65),
            "a Stage channel at version 0 has no MLS group to bound"
        );
        assert_eq!(id(&json!({"user_id": "77"}), "user_id"), Ok(77));
        assert_eq!(
            transition(&json!({"transition_id": 70000})),
            Err("Invalid voice transition")
        );

        assert!(acknowledges(Some(5), 0, Some(5)));
        assert!(
            acknowledges(Some(5), 1, Some(4)),
            "late ack of the missed one"
        );
        assert!(!acknowledges(Some(5), 0, Some(4)), "stale duplicate");
        assert!(!acknowledges(None, 0, Some(5)));
        assert!(!acknowledges(Some(5), 0, None));
    }
}
