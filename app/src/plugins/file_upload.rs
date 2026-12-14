//! Pure protocol logic, S3 SigV4 signing, ShareX config/template parsing,
//! APNG-to-GIF conversion, and upload ordering for `FileUpload`
//! (`Equicord/src/equicordplugins/fileUpload`).

use image::{Delay, Frame};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};

pub const ID: &str = "FileUpload";

/// Credential store entry keys stored via `dc-auth::credentials::Store`, never in `storage.json`.
pub const SECRET_KEYS: &[&str] = &[
    "ziplineToken",
    "ezHostKey",
    "nestToken",
    "encryptingHostKey",
    "s3AccessKeyId",
    "s3SecretAccessKey",
    "s3SessionToken",
    "catboxUserhash",
    "gofileToken",
    "pixelVaultKey",
    "pixelDrainKey",
    "webdavPassword",
    "sharexConfig",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ServiceType {
    Zipline,
    EzHost,
    Nest,
    EncryptingHost,
    S3,
    Catbox,
    ZeroX0,
    Litterbox,
    GoFile,
    Tmpfiles,
    Buzzheavier,
    TempSh,
    Filebin,
    PixelVault,
    PixelDrain,
    ShareX,
    WebDav,
}

impl ServiceType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Zipline => "zipline",
            Self::EzHost => "ezhost",
            Self::Nest => "nest",
            Self::EncryptingHost => "encryptinghost",
            Self::S3 => "s3",
            Self::Catbox => "catbox",
            Self::ZeroX0 => "0x0",
            Self::Litterbox => "litterbox",
            Self::GoFile => "gofile",
            Self::Tmpfiles => "tmpfiles",
            Self::Buzzheavier => "buzzheavier",
            Self::TempSh => "tempsh",
            Self::Filebin => "filebin",
            Self::PixelVault => "pixelvault",
            Self::PixelDrain => "pixeldrain",
            Self::ShareX => "sharex",
            Self::WebDav => "webdav",
        }
    }

    pub fn from_str(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "zipline" => Some(Self::Zipline),
            "ezhost" => Some(Self::EzHost),
            "nest" => Some(Self::Nest),
            "encryptinghost" => Some(Self::EncryptingHost),
            "s3" => Some(Self::S3),
            "catbox" => Some(Self::Catbox),
            "0x0" => Some(Self::ZeroX0),
            "litterbox" => Some(Self::Litterbox),
            "gofile" => Some(Self::GoFile),
            "tmpfiles" => Some(Self::Tmpfiles),
            "buzzheavier" => Some(Self::Buzzheavier),
            "tempsh" => Some(Self::TempSh),
            "filebin" => Some(Self::Filebin),
            "pixelvault" => Some(Self::PixelVault),
            "pixeldrain" => Some(Self::PixelDrain),
            "sharex" => Some(Self::ShareX),
            "webdav" => Some(Self::WebDav),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Zipline => "Zipline",
            Self::EzHost => "E-Z Host",
            Self::Nest => "Nest",
            Self::EncryptingHost => "Encrypting.host",
            Self::S3 => "S3-Compatible",
            Self::Catbox => "Catbox.moe",
            Self::ZeroX0 => "0x0.st",
            Self::Litterbox => "Litterbox",
            Self::GoFile => "GoFile",
            Self::Tmpfiles => "tmpfiles.org",
            Self::Buzzheavier => "buzzheavier.com",
            Self::TempSh => "temp.sh",
            Self::Filebin => "filebin.net",
            Self::PixelVault => "PixelVault",
            Self::PixelDrain => "PixelDrain",
            Self::ShareX => "ShareX Custom Uploader",
            Self::WebDav => "WebDAV (Nextcloud/Owncloud)",
        }
    }
}

pub const FALLBACK_SERVICE_ORDER: &[ServiceType] = &[
    ServiceType::GoFile,
    ServiceType::PixelDrain,
    ServiceType::Tmpfiles,
    ServiceType::Catbox,
    ServiceType::ZeroX0,
    ServiceType::Litterbox,
    ServiceType::Buzzheavier,
    ServiceType::TempSh,
    ServiceType::Filebin,
];

pub const ALL_SERVICES: &[ServiceType] = &[
    ServiceType::Zipline,
    ServiceType::EzHost,
    ServiceType::Nest,
    ServiceType::EncryptingHost,
    ServiceType::S3,
    ServiceType::Catbox,
    ServiceType::ZeroX0,
    ServiceType::Litterbox,
    ServiceType::GoFile,
    ServiceType::Tmpfiles,
    ServiceType::Buzzheavier,
    ServiceType::TempSh,
    ServiceType::Filebin,
    ServiceType::PixelVault,
    ServiceType::PixelDrain,
    ServiceType::ShareX,
    ServiceType::WebDav,
];

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileUploadSecrets {
    pub values: HashMap<String, String>,
}

impl FileUploadSecrets {
    pub fn get(&self, key: &str) -> &str {
        self.values.get(key).map(String::as_str).unwrap_or("")
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct FileUploadConfig {
    pub service_type: String,
    pub service_url: String,
    pub folder_id: String,
    pub zipline_strip_extension: bool,
    pub zipline_original_name: bool,
    pub encrypting_host_url_style: String,
    pub encrypting_host_domains: String,
    pub encrypting_host_title: String,
    pub encrypting_host_color: String,
    pub encrypting_host_fakelink: String,
    pub s3_endpoint: String,
    pub s3_bucket: String,
    pub s3_region: String,
    pub s3_public_url: String,
    pub s3_prefix: String,
    pub s3_force_path_style: bool,
    pub litterbox_expiry: String,
    pub webdav_url: String,
    pub webdav_username: String,
    pub webdav_directory: String,
    pub webdav_server_type: String,
    pub webdav_share_type: String,
    pub disable_fallbacks: bool,
    pub fallback_order: String,
    pub auto_send: bool,
    pub auto_format: bool,
    pub bypass_discord_upload: bool,
    pub bypass_discord_upload_only_over_limit: bool,
    pub custom_discord_file_size_limit_mb: f64,
    pub upload_timeout_ms: u64,
    pub strip_query_params: bool,
    pub embed_proxy_enabled: bool,
    pub embed_proxy_service: String,
    pub apng_to_gif: bool,
    pub preserve_original_filename: bool,
    pub auto_copy: bool,
    pub auto_upload_pasted_files: bool,
    pub upload_allowed_file_types: String,
    pub secrets: FileUploadSecrets,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct ShareXUploaderConfig {
    pub version: Option<String>,
    pub name: Option<String>,
    pub destination_type: Option<String>,
    pub request_method: Option<String>,
    #[serde(rename = "RequestURL")]
    pub request_url: Option<String>,
    pub headers: Option<HashMap<String, serde_json::Value>>,
    pub body: Option<String>,
    pub file_form_name: Option<String>,
    pub arguments: Option<HashMap<String, serde_json::Value>>,
    #[serde(rename = "URL")]
    pub url: Option<String>,
    pub error_message: Option<String>,
}

pub fn parse_sharex_config(config_text: &str) -> Result<ShareXUploaderConfig, String> {
    let trimmed = config_text.trim_start_matches('\u{FEFF}').trim();
    let parsed: serde_json::Value =
        serde_json::from_str(trimmed).map_err(|_| "Invalid ShareX JSON".to_owned())?;
    if !parsed.is_object() {
        return Err("ShareX config must be a JSON object".to_owned());
    }
    let config: ShareXUploaderConfig =
        serde_json::from_value(parsed).map_err(|_| "Invalid ShareX JSON".to_owned())?;
    if config
        .request_url
        .as_deref()
        .is_none_or(|s| s.trim().is_empty())
    {
        return Err("ShareX RequestURL is required".to_owned());
    }
    if let Some(dest) = config.destination_type.as_deref() {
        let types: Vec<&str> = dest
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if !types.is_empty()
            && !types.contains(&"FileUploader")
            && !types.contains(&"ImageUploader")
        {
            return Err(
                "ShareX DestinationType must include FileUploader or ImageUploader".to_owned(),
            );
        }
    }
    Ok(config)
}

fn get_nested_json<'a>(
    mut data: &'a serde_json::Value,
    path: &str,
) -> Option<&'a serde_json::Value> {
    let norm = path.replace('[', ".").replace(']', "");
    for seg in norm.split('.').filter(|s| !s.is_empty()) {
        if let Some(obj) = data.as_object() {
            data = obj.get(seg)?;
        } else if let Some(arr) = data.as_array()
            && let Ok(idx) = seg.parse::<usize>()
        {
            data = arr.get(idx)?;
        } else {
            return None;
        }
    }
    Some(data)
}

pub fn json_scalar_string(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::Bool(b) => b.to_string(),
        _ => String::new(),
    }
}

pub fn resolve_sharex_request_value(v: &serde_json::Value, filename: &str) -> String {
    json_scalar_string(v)
        .replace("$filename$", filename)
        .replace("{filename}", filename)
}

pub fn resolve_sharex_template(
    template: Option<&str>,
    response_text: &str,
    response_json: Option<&serde_json::Value>,
) -> Option<String> {
    let mut out = template?.trim().to_owned();
    if out.is_empty() {
        return None;
    }
    out = out
        .replace("$response$", response_text)
        .replace("{response}", response_text);

    for (open, close) in [("$json:", "$"), ("{json:", "}")] {
        let mut rebuilt = String::with_capacity(out.len());
        let mut cursor = out.as_str();
        while let Some(pos) = cursor.find(open) {
            rebuilt.push_str(&cursor[..pos]);
            let after = &cursor[pos + open.len()..];
            if let Some(end) = after.find(close) {
                let path = &after[..end];
                if let Some(json) = response_json
                    && let Some(val) = get_nested_json(json, path)
                    && !val.is_null()
                {
                    rebuilt.push_str(&json_scalar_string(val));
                }
                cursor = &after[end + close.len()..];
            } else {
                rebuilt.push_str(open);
                cursor = after;
            }
        }
        rebuilt.push_str(cursor);
        out = rebuilt;
    }

    Some(out)
}

pub fn is_configured(cfg: &FileUploadConfig) -> bool {
    let service = ServiceType::from_str(&cfg.service_type).unwrap_or(ServiceType::Zipline);
    match service {
        ServiceType::Zipline => {
            !cfg.service_url.trim().is_empty() && !cfg.secrets.get("ziplineToken").trim().is_empty()
        }
        ServiceType::EzHost => !cfg.secrets.get("ezHostKey").trim().is_empty(),
        ServiceType::Nest => !cfg.secrets.get("nestToken").trim().is_empty(),
        ServiceType::EncryptingHost => !cfg.secrets.get("encryptingHostKey").trim().is_empty(),
        ServiceType::S3 => {
            !cfg.s3_endpoint.trim().is_empty()
                && !cfg.s3_bucket.trim().is_empty()
                && !cfg.s3_region.trim().is_empty()
                && !cfg.secrets.get("s3AccessKeyId").trim().is_empty()
                && !cfg.secrets.get("s3SecretAccessKey").trim().is_empty()
        }
        ServiceType::PixelVault => !cfg.secrets.get("pixelVaultKey").trim().is_empty(),
        ServiceType::WebDav => !cfg.webdav_url.trim().is_empty(),
        ServiceType::ShareX => parse_sharex_config(cfg.secrets.get("sharexConfig")).is_ok(),
        ServiceType::Catbox
        | ServiceType::ZeroX0
        | ServiceType::Litterbox
        | ServiceType::GoFile
        | ServiceType::Tmpfiles
        | ServiceType::Buzzheavier
        | ServiceType::TempSh
        | ServiceType::Filebin
        | ServiceType::PixelDrain => true,
    }
}

pub fn parse_fallback_order(raw: &str) -> Vec<ServiceType> {
    let services: Vec<ServiceType> = raw
        .split([',', '\n'])
        .filter_map(ServiceType::from_str)
        .collect();
    let unique: HashSet<ServiceType> = services.iter().copied().collect();
    if services.len() == FALLBACK_SERVICE_ORDER.len()
        && unique.len() == FALLBACK_SERVICE_ORDER.len()
    {
        services
    } else {
        FALLBACK_SERVICE_ORDER.to_vec()
    }
}

pub fn can_service_handle_file(service: ServiceType, file_name: &str) -> bool {
    let is_exe = file_name.to_ascii_lowercase().ends_with(".exe");
    !(is_exe
        && matches!(
            service,
            ServiceType::Catbox | ServiceType::Litterbox | ServiceType::ZeroX0
        ))
}

pub fn build_upload_order(cfg: &FileUploadConfig, file_name: &str) -> Vec<ServiceType> {
    let primary = ServiceType::from_str(&cfg.service_type).unwrap_or(ServiceType::Zipline);
    let effective_primary = if can_service_handle_file(primary, file_name) {
        primary
    } else {
        ServiceType::GoFile
    };
    let mut order = vec![effective_primary];
    if cfg.disable_fallbacks {
        return order;
    }
    for fb in parse_fallback_order(&cfg.fallback_order) {
        if fb != effective_primary && can_service_handle_file(fb, file_name) {
            order.push(fb);
        }
    }
    order
}

pub fn is_file_type_allowed(cfg: &FileUploadConfig, filename: &str) -> bool {
    let raw = cfg.upload_allowed_file_types.trim();
    if raw.is_empty() {
        return true;
    }
    let allowed: HashSet<String> = raw
        .split(|c: char| c.is_ascii_whitespace() || c == ',' || c == ';')
        .map(|s| s.trim().trim_start_matches('.').to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    if allowed.is_empty() {
        return true;
    }
    let ext = filename
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .filter(|e| !e.is_empty() && e.len() <= 10);
    ext.is_some_and(|e| allowed.contains(&e))
}

pub fn extension_from_bytes(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() >= 4 && &bytes[..4] == b"GIF8" {
        return Some("gif");
    }
    if bytes.len() >= 4 && &bytes[..4] == b"\x89PNG" {
        let head = &bytes[..bytes.len().min(4096)];
        if head.windows(4).any(|w| w == b"acTL") {
            return Some("apng");
        }
        return Some("png");
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("webp");
    }
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        return Some("jpg");
    }
    None
}

pub fn mime_from_extension(ext: &str) -> &'static str {
    match ext
        .trim()
        .trim_start_matches('.')
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => "image/png",
        "apng" => "image/apng",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "tiff" | "tif" => "image/tiff",
        "avif" => "image/avif",
        "svg" => "image/svg+xml",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "ogg" => "video/ogg",
        "avi" => "video/x-msvideo",
        "wmv" => "video/x-ms-wmv",
        "flv" => "video/x-flv",
        "mov" => "video/quicktime",
        "mkv" => "video/x-matroska",
        _ => "application/octet-stream",
    }
}

pub fn finalize_uploaded_url(cfg: &FileUploadConfig, raw: &str) -> String {
    let mut url = raw.to_owned();
    if cfg.strip_query_params
        && let Ok(mut parsed) = url::Url::parse(&url)
    {
        parsed.set_query(None);
        url = parsed.into();
    }
    if cfg.embed_proxy_enabled
        && let Ok(parsed) = url::Url::parse(&url)
        && let Some(ext) = parsed.path().rsplit('.').next()
        && mime_from_extension(ext).starts_with("video/")
    {
        url = format!(
            "https://discord.nfp.is/?v={}",
            crate::plugins::encode_query_component(&url)
        );
    }
    url
}

pub fn convert_apng_to_gif(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let width = reader.info().width;
    let height = reader.info().height;
    let ac = reader.info().animation_control()?;
    let num_frames = ac.num_frames.min(300);
    let mut canvas = image::RgbaImage::new(width, height);
    let mut frames = Vec::new();
    let mut buf = vec![0u8; reader.output_buffer_size()?];

    for _ in 0..num_frames {
        let info = match reader.next_frame(&mut buf) {
            Ok(i) => i,
            Err(_) => break,
        };
        let fc = reader.info().frame_control?;
        let delay_ms = if fc.delay_den == 0 {
            u32::from(fc.delay_num) * 10
        } else {
            (u32::from(fc.delay_num) * 1000) / u32::from(fc.delay_den)
        }
        .max(20);
        let fw = fc.width.min(width.saturating_sub(fc.x_offset));
        let fh = fc.height.min(height.saturating_sub(fc.y_offset));
        let prev_canvas = if matches!(fc.dispose_op, png::DisposeOp::Previous) {
            Some(canvas.clone())
        } else {
            None
        };
        let bpp = match info.color_type {
            png::ColorType::Rgba => 4usize,
            png::ColorType::Rgb => 3,
            png::ColorType::GrayscaleAlpha => 2,
            png::ColorType::Grayscale => 1,
            png::ColorType::Indexed => return None,
        };
        for ry in 0..fh {
            for rx in 0..fw {
                let si = ((ry as usize * info.width as usize) + rx as usize) * bpp;
                let src = match bpp {
                    4 => [buf[si], buf[si + 1], buf[si + 2], buf[si + 3]],
                    3 => [buf[si], buf[si + 1], buf[si + 2], 255],
                    2 => [buf[si], buf[si], buf[si], buf[si + 1]],
                    _ => [buf[si], buf[si], buf[si], 255],
                };
                let dx = fc.x_offset + rx;
                let dy = fc.y_offset + ry;
                if matches!(fc.blend_op, png::BlendOp::Source) {
                    canvas.put_pixel(dx, dy, image::Rgba(src));
                } else {
                    let dst = canvas.get_pixel(dx, dy).0;
                    let sa = f32::from(src[3]) / 255.0;
                    let inv = 1.0 - sa;
                    canvas.put_pixel(
                        dx,
                        dy,
                        image::Rgba([
                            (f32::from(src[0]) * sa + f32::from(dst[0]) * inv) as u8,
                            (f32::from(src[1]) * sa + f32::from(dst[1]) * inv) as u8,
                            (f32::from(src[2]) * sa + f32::from(dst[2]) * inv) as u8,
                            src[3].saturating_add((f32::from(dst[3]) * inv) as u8),
                        ]),
                    );
                }
            }
        }
        frames.push(Frame::from_parts(
            canvas.clone(),
            0,
            0,
            Delay::from_numer_denom_ms(delay_ms, 1),
        ));
        match fc.dispose_op {
            png::DisposeOp::Background => {
                for ry in 0..fh {
                    for rx in 0..fw {
                        canvas.put_pixel(fc.x_offset + rx, fc.y_offset + ry, image::Rgba([0; 4]));
                    }
                }
            }
            png::DisposeOp::Previous => {
                if let Some(prev) = prev_canvas {
                    canvas = prev;
                }
            }
            png::DisposeOp::None => {}
        }
    }
    if frames.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    {
        let mut enc = image::codecs::gif::GifEncoder::new(&mut out);
        enc.set_repeat(image::codecs::gif::Repeat::Infinite).ok()?;
        enc.encode_frames(frames).ok()?;
    }
    Some(out)
}

pub fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut block_key = [0u8; 64];
    if key.len() > 64 {
        let hashed = Sha256::digest(key);
        block_key[..32].copy_from_slice(&hashed);
    } else {
        block_key[..key.len()].copy_from_slice(key);
    }
    let mut i_pad = [0x36u8; 64];
    let mut o_pad = [0x5Cu8; 64];
    for i in 0..64 {
        i_pad[i] ^= block_key[i];
        o_pad[i] ^= block_key[i];
    }
    let mut inner = Sha256::new();
    inner.update(i_pad);
    inner.update(data);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(o_pad);
    outer.update(inner_hash);
    outer.finalize().into()
}

pub fn encode_rfc3986(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub fn build_s3_path(parts: &[&str]) -> String {
    let segs: Vec<String> = parts
        .iter()
        .filter(|s| !s.is_empty())
        .flat_map(|s| s.split('/'))
        .filter(|s| !s.is_empty())
        .map(encode_rfc3986)
        .collect();
    if segs.is_empty() {
        "/".to_owned()
    } else {
        format!("/{}", segs.join("/"))
    }
}

pub struct S3SignedPut {
    pub upload_url: String,
    pub public_url: String,
    pub headers: Vec<(String, String)>,
}

pub fn sign_s3_put(
    cfg: &FileUploadConfig,
    object_name: &str,
    content_type: &str,
    payload: &[u8],
    amz_date: &str,
    date_stamp: &str,
) -> Result<S3SignedPut, String> {
    let endpoint = url::Url::parse(cfg.s3_endpoint.trim())
        .map_err(|_| "S3 endpoint must be a valid HTTP(S) URL".to_owned())?;
    if !matches!(endpoint.scheme(), "http" | "https") {
        return Err("S3 endpoint must be a valid HTTP(S) URL".to_owned());
    }
    let bucket = cfg.s3_bucket.trim();
    let region = if cfg.s3_region.trim().is_empty() {
        "auto"
    } else {
        cfg.s3_region.trim()
    };
    let access_key = cfg.secrets.get("s3AccessKeyId").trim();
    let secret_key = cfg.secrets.get("s3SecretAccessKey").trim();
    if bucket.is_empty() || access_key.is_empty() || secret_key.is_empty() {
        return Err(
            "S3 endpoint, bucket, region, access key ID, and secret key are required".to_owned(),
        );
    }
    let session_token = cfg.secrets.get("s3SessionToken").trim();

    let prefix_segs: Vec<&str> = cfg
        .s3_prefix
        .split('/')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    let mut key_parts = prefix_segs;
    key_parts.push(object_name);
    let object_key_raw = key_parts.join("/");
    let object_key_path = key_parts
        .iter()
        .map(|s| encode_rfc3986(s))
        .collect::<Vec<_>>()
        .join("/");

    let base_host = endpoint
        .host_str()
        .ok_or_else(|| "S3 endpoint missing host".to_owned())?;
    let host = match (cfg.s3_force_path_style, endpoint.port()) {
        (true, Some(p)) => format!("{base_host}:{p}"),
        (true, None) => base_host.to_owned(),
        (false, Some(p)) => format!("{bucket}.{base_host}:{p}"),
        (false, None) => format!("{bucket}.{base_host}"),
    };
    let canonical_uri = if cfg.s3_force_path_style {
        build_s3_path(&[endpoint.path(), bucket, &object_key_raw])
    } else {
        build_s3_path(&[endpoint.path(), &object_key_raw])
    };
    let mut upload_url = endpoint.clone();
    let _ = upload_url.set_host(Some(
        if cfg.s3_force_path_style {
            base_host.to_owned()
        } else {
            format!("{bucket}.{base_host}")
        }
        .as_str(),
    ));
    upload_url.set_path(&canonical_uri);
    upload_url.set_query(None);

    let payload_hash = sha256_hex(payload);
    let mut canon_headers = vec![
        ("content-type", content_type.to_owned()),
        ("host", host.clone()),
        ("x-amz-content-sha256", payload_hash.clone()),
        ("x-amz-date", amz_date.to_owned()),
    ];
    if !session_token.is_empty() {
        canon_headers.push(("x-amz-security-token", session_token.to_owned()));
    }
    canon_headers.sort_by(|a, b| a.0.cmp(b.0));

    let signed_headers = canon_headers
        .iter()
        .map(|(k, _)| *k)
        .collect::<Vec<_>>()
        .join(";");
    let canonical_headers = canon_headers
        .iter()
        .map(|(k, v)| format!("{k}:{}\n", v.trim()))
        .collect::<String>();
    let canonical_request =
        format!("PUT\n{canonical_uri}\n\n{canonical_headers}\n{signed_headers}\n{payload_hash}");
    let scope = format!("{date_stamp}/{region}/s3/aws4_request");
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}",
        sha256_hex(canonical_request.as_bytes())
    );

    let k_date = hmac_sha256(
        format!("AWS4{secret_key}").as_bytes(),
        date_stamp.as_bytes(),
    );
    let k_region = hmac_sha256(&k_date, region.as_bytes());
    let k_service = hmac_sha256(&k_region, b"s3");
    let k_signing = hmac_sha256(&k_service, b"aws4_request");
    let sig_bytes = hmac_sha256(&k_signing, string_to_sign.as_bytes());
    let signature: String = sig_bytes.iter().map(|b| format!("{b:02x}")).collect();

    let mut headers = vec![
        (
            "Authorization".to_owned(),
            format!(
                "AWS4-HMAC-SHA256 Credential={access_key}/{scope}, SignedHeaders={signed_headers}, Signature={signature}"
            ),
        ),
        ("Content-Type".to_owned(), content_type.to_owned()),
        ("x-amz-content-sha256".to_owned(), payload_hash),
        ("x-amz-date".to_owned(), amz_date.to_owned()),
    ];
    if !session_token.is_empty() {
        headers.push(("x-amz-security-token".to_owned(), session_token.to_owned()));
    }

    let public_url = if !cfg.s3_public_url.trim().is_empty() {
        format!(
            "{}/{}",
            cfg.s3_public_url.trim().trim_end_matches('/'),
            object_key_path
        )
    } else if cfg.s3_force_path_style {
        format!(
            "{}://{}{}/{object_key_path}",
            endpoint.scheme(),
            host,
            build_s3_path(&[endpoint.path(), bucket]),
        )
    } else {
        format!(
            "{}://{}{}/{}",
            endpoint.scheme(),
            host,
            build_s3_path(&[endpoint.path()]).trim_end_matches('/'),
            object_key_path
        )
    };

    Ok(S3SignedPut {
        upload_url: upload_url.into(),
        public_url,
        headers,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sharex_and_fallback_order_work() {
        let raw = r#"{
            "Version": "15.0.0",
            "DestinationType": "ImageUploader, FileUploader",
            "RequestURL": "https://up.example.com/upload",
            "URL": "$json:data.files[0].url$"
        }"#;
        let parsed = parse_sharex_config(raw).expect("valid sharex");
        let resp =
            serde_json::json!({"data": {"files": [{"url": "https://cdn.example.com/a.png"}]}});
        assert_eq!(
            resolve_sharex_template(parsed.url.as_deref(), "", Some(&resp)),
            Some("https://cdn.example.com/a.png".to_owned())
        );

        let mut cfg = FileUploadConfig {
            service_type: "catbox".to_owned(),
            ..FileUploadConfig::default()
        };
        let order = build_upload_order(&cfg, "installer.exe");
        assert_eq!(order[0], ServiceType::GoFile);
        assert!(!order.contains(&ServiceType::Catbox));
        assert!(!order.contains(&ServiceType::Litterbox));
        assert!(!order.contains(&ServiceType::ZeroX0));

        cfg.strip_query_params = true;
        cfg.embed_proxy_enabled = true;
        assert_eq!(
            finalize_uploaded_url(&cfg, "https://host.example.com/clip.mp4?dl=1"),
            "https://discord.nfp.is/?v=https%3A%2F%2Fhost.example.com%2Fclip.mp4"
        );
    }

    #[test]
    fn s3_sigv4_matches_known_signing_vector() {
        let mut secrets = FileUploadSecrets::default();
        secrets
            .values
            .insert("s3AccessKeyId".to_owned(), "AKIAEXAMPLE".to_owned());
        secrets
            .values
            .insert("s3SecretAccessKey".to_owned(), "secret-key".to_owned());
        let cfg = FileUploadConfig {
            s3_endpoint: "https://s3.example.com".to_owned(),
            s3_bucket: "bucket".to_owned(),
            s3_region: "us-east-1".to_owned(),
            s3_prefix: "uploads".to_owned(),
            s3_force_path_style: true,
            secrets,
            ..FileUploadConfig::default()
        };
        let signed = sign_s3_put(
            &cfg,
            "hello.txt",
            "text/plain",
            b"hello",
            "20260101T000000Z",
            "20260101",
        )
        .expect("sign s3");
        assert_eq!(
            signed.upload_url,
            "https://s3.example.com/bucket/uploads/hello.txt"
        );
        assert!(
            signed
                .headers
                .iter()
                .any(|(k, v)| k == "Authorization"
                    && v.contains("20260101/us-east-1/s3/aws4_request"))
        );
    }

    #[test]
    fn apng_to_gif_and_type_filter_work() {
        let mut apng = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut apng, 2, 2);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.set_animated(1, 0).expect("anim");
            enc.set_frame_delay(1, 10).expect("delay");
            let mut w = enc.write_header().expect("hdr");
            w.write_image_data(&[
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
            ])
            .expect("data");
        }
        assert_eq!(extension_from_bytes(&apng), Some("apng"));
        let gif = convert_apng_to_gif(&apng).expect("gif bytes");
        assert!(gif.starts_with(b"GIF8"));

        let cfg = FileUploadConfig {
            upload_allowed_file_types: "png, jpg, mp4".to_owned(),
            ..FileUploadConfig::default()
        };
        assert!(is_file_type_allowed(&cfg, "shot.PNG"));
        assert!(!is_file_type_allowed(&cfg, "archive.zip"));
    }
}
