//! Async uploader transport for `FileUpload` across all 17 providers
//! (`Zipline`, `E-Z Host`, `Nest`, `Encrypting.host`, `S3`, `Catbox`, `0x0.st`,
//! `Litterbox`, `GoFile`, `tmpfiles.org`, `buzzheavier.com`, `temp.sh`,
//! `filebin.net`, `PixelVault`, `PixelDrain`, `ShareX`, `WebDAV`),
//! using `dc_http::plain::client()` for third-party hosts and `dc_http::Client::fetch_public`
//! when pulling source media by URL.

use crate::net::Update;
use crate::plugins::encode_query_component;
use crate::plugins::file_upload::{
    FileUploadConfig, ServiceType, build_upload_order, convert_apng_to_gif, extension_from_bytes,
    finalize_uploaded_url, mime_from_extension, parse_sharex_config, resolve_sharex_request_value,
    resolve_sharex_template, sign_s3_put,
};
use base64::Engine as _;
use reqwest::multipart::{Form, Part};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::{Notify, mpsc};

#[derive(Clone, Debug)]
pub enum UploadSource {
    Path(PathBuf),
    Url(String),
}

fn cancels() -> &'static Mutex<HashMap<u64, Arc<Notify>>> {
    static CANCELS: OnceLock<Mutex<HashMap<u64, Arc<Notify>>>> = OnceLock::new();
    CANCELS.get_or_init(Mutex::default)
}

pub fn cancel_batch(batch_id: u64) {
    if let Some(n) = cancels()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&batch_id)
    {
        n.notify_one();
    }
}

#[derive(Default)]
struct ProgressPayload<'a> {
    phase: &'a str,
    file_name: &'a str,
    service_label: &'a str,
    attempt: usize,
    total_attempts: usize,
    percent: u8,
    transferred: u64,
    total_bytes: u64,
    status: &'a str,
    can_cancel: bool,
}

fn emit_progress(
    updates: &mpsc::UnboundedSender<Update>,
    batch_id: u64,
    info: ProgressPayload<'_>,
) {
    let _ = updates.send(Update::Fetched {
        key: format!("file-upload:progress:{batch_id}"),
        body: json!({
            "phase": info.phase,
            "fileName": info.file_name,
            "currentServiceLabel": info.service_label,
            "attempt": info.attempt,
            "totalAttempts": info.total_attempts,
            "percent": info.percent,
            "transferredBytes": info.transferred,
            "totalBytes": info.total_bytes,
            "status": info.status,
            "canCancel": info.can_cancel,
        }),
    });
}

fn timeout_duration(cfg: &FileUploadConfig) -> Duration {
    let ms = if cfg.upload_timeout_ms == 0 {
        300_000
    } else {
        cfg.upload_timeout_ms.max(5_000)
    };
    Duration::from_millis(ms)
}

fn rand_hex(byte_len: usize) -> String {
    use rand::RngCore as _;
    let mut buf = vec![0u8; byte_len];
    rand::rng().fill_bytes(&mut buf);
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

pub async fn run_upload_batch(
    discord_client: Arc<dc_http::Client>,
    updates: mpsc::UnboundedSender<Update>,
    batch_id: u64,
    sources: Vec<UploadSource>,
    cfg: FileUploadConfig,
    force_send: bool,
) {
    let cancel_notify = Arc::new(Notify::new());
    cancels()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(batch_id, cancel_notify.clone());

    let plain = dc_http::plain::client();
    let total_files = sources.len();
    let mut urls = Vec::new();
    let mut error_msg: Option<String> = None;
    let mut cancelled = false;

    for (idx, src) in sources.into_iter().enumerate() {
        let suffix = if total_files > 1 {
            format!(" ({}/{total_files})", idx + 1)
        } else {
            String::new()
        };
        let label_name = match &src {
            UploadSource::Path(p) => p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "upload.bin".to_owned()),
            UploadSource::Url(u) => url::Url::parse(u)
                .ok()
                .and_then(|parsed| {
                    parsed
                        .path_segments()
                        .and_then(|mut s| s.next_back().map(str::to_owned))
                })
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "upload.bin".to_owned()),
        };

        emit_progress(
            &updates,
            batch_id,
            ProgressPayload {
                phase: "preparing",
                file_name: &label_name,
                percent: 2,
                status: &format!("Preparing {label_name}{suffix}..."),
                can_cancel: true,
                ..ProgressPayload::default()
            },
        );

        let prepared = tokio::select! {
            _ = cancel_notify.notified() => {
                cancelled = true;
                break;
            }
            res = prepare_bytes(&discord_client, &src, &cfg) => res,
        };

        let (bytes, filename, mime) = match prepared {
            Ok(v) => v,
            Err(e) => {
                error_msg = Some(e);
                break;
            }
        };

        let order = build_upload_order(&cfg, &filename);
        let total_attempts = order.len();
        let mut attempted = Vec::new();
        let mut uploaded_url: Option<String> = None;
        let mut last_err = "Unknown error".to_owned();

        for (a_idx, service) in order.into_iter().enumerate() {
            let attempt = a_idx + 1;
            let phase = if attempt == 1 {
                "uploading"
            } else {
                "retrying"
            };
            let status = if attempt == 1 {
                format!("Uploading via {}...", service.label())
            } else {
                format!(
                    "Retrying with {} ({attempt}/{total_attempts})...",
                    service.label()
                )
            };
            emit_progress(
                &updates,
                batch_id,
                ProgressPayload {
                    phase,
                    file_name: &filename,
                    service_label: service.label(),
                    attempt,
                    total_attempts,
                    percent: if attempt == 1 {
                        10
                    } else {
                        ((attempt * 80) / total_attempts.max(1)).min(95) as u8
                    },
                    transferred: 0,
                    total_bytes: bytes.len() as u64,
                    status: &status,
                    can_cancel: true,
                },
            );

            let res = tokio::select! {
                _ = cancel_notify.notified() => {
                    cancelled = true;
                    break;
                }
                r = upload_one_service(&plain, service, &cfg, &bytes, &filename, mime) => r,
            };

            match res {
                Ok(u) => {
                    uploaded_url = Some(u);
                    break;
                }
                Err(e) => {
                    attempted.push(service.label());
                    last_err = e.clone();
                    emit_progress(
                        &updates,
                        batch_id,
                        ProgressPayload {
                            phase: "retrying",
                            file_name: &filename,
                            service_label: service.label(),
                            attempt,
                            total_attempts,
                            percent: ((attempt * 80) / total_attempts.max(1)).min(95) as u8,
                            transferred: 0,
                            total_bytes: bytes.len() as u64,
                            status: &format!("{} failed: {e}", service.label()),
                            can_cancel: true,
                        },
                    );
                }
            }
        }

        if cancelled {
            break;
        }
        match uploaded_url {
            Some(raw_url) => {
                let final_url = finalize_uploaded_url(&cfg, &raw_url);
                urls.push(final_url);
            }
            None => {
                error_msg = Some(format!(
                    "All upload services failed. Last error: {last_err}. Tried: {}",
                    attempted.join(", ")
                ));
                break;
            }
        }
    }

    cancels()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .remove(&batch_id);

    if cancelled {
        emit_progress(
            &updates,
            batch_id,
            ProgressPayload {
                phase: "cancelled",
                status: "Upload cancelled.",
                ..ProgressPayload::default()
            },
        );
        let _ = updates.send(Update::Fetched {
            key: format!("file-upload:done:{batch_id}"),
            body: json!({"ok": false, "cancelled": true, "urls": [], "forceSend": force_send}),
        });
        return;
    }

    if let Some(err) = error_msg {
        emit_progress(
            &updates,
            batch_id,
            ProgressPayload {
                phase: "failed",
                status: &format!("Upload failed: {err}"),
                ..ProgressPayload::default()
            },
        );
        let _ = updates.send(Update::Fetched {
            key: format!("file-upload:done:{batch_id}"),
            body: json!({"ok": false, "cancelled": false, "error": err, "urls": urls, "forceSend": force_send}),
        });
        return;
    }

    emit_progress(
        &updates,
        batch_id,
        ProgressPayload {
            phase: "success",
            attempt: 1,
            total_attempts: 1,
            percent: 100,
            status: "Upload successful.",
            ..ProgressPayload::default()
        },
    );
    let _ = updates.send(Update::Fetched {
        key: format!("file-upload:done:{batch_id}"),
        body: json!({"ok": true, "cancelled": false, "urls": urls, "forceSend": force_send}),
    });
}

async fn prepare_bytes(
    discord_client: &dc_http::Client,
    source: &UploadSource,
    cfg: &FileUploadConfig,
) -> Result<(Vec<u8>, String, &'static str), String> {
    let (mut bytes, source_name) = match source {
        UploadSource::Path(path) => {
            let p = path.clone();
            let raw = tokio::task::spawn_blocking(move || std::fs::read(&p))
                .await
                .map_err(|e| format!("read task failed: {e}"))?
                .map_err(|e| format!("failed to read file: {e}"))?;
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            (raw, name)
        }
        UploadSource::Url(raw_url) => {
            let fetch_url =
                if raw_url.contains("/stickers/") && raw_url.contains("passthrough=false") {
                    raw_url.replace("passthrough=false", "passthrough=true")
                } else {
                    raw_url.clone()
                };
            let raw = discord_client
                .fetch_public(&fetch_url)
                .await
                .map_err(|e| format!("failed to fetch file: {e}"))?;
            let name = url::Url::parse(&fetch_url)
                .ok()
                .and_then(|u| {
                    u.path_segments()
                        .and_then(|mut s| s.next_back().map(str::to_owned))
                })
                .unwrap_or_default();
            (raw, name)
        }
    };

    let source_ext = source_name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .filter(|e| !e.is_empty() && e.len() <= 10);
    let mut ext = extension_from_bytes(&bytes)
        .map(str::to_owned)
        .or_else(|| source_ext.clone())
        .unwrap_or_else(|| "bin".to_owned());

    if ext == "apng" && cfg.apng_to_gif {
        let raw_clone = bytes.clone();
        if let Ok(Some(gif)) =
            tokio::task::spawn_blocking(move || convert_apng_to_gif(&raw_clone)).await
        {
            bytes = gif;
            ext = "gif".to_owned();
        }
    }

    let mime = mime_from_extension(&ext);
    let filename = if cfg.preserve_original_filename && !source_name.is_empty() {
        let stem = source_name
            .rsplit_once('.')
            .map(|(s, _)| s)
            .unwrap_or(&source_name);
        format!("{stem}.{ext}")
    } else {
        format!("upload.{ext}")
    };
    Ok((bytes, filename, mime))
}

fn multipart_file_part(bytes: Vec<u8>, filename: &str, mime: &str) -> Result<Part, String> {
    Part::bytes(bytes)
        .file_name(filename.to_owned())
        .mime_str(mime)
        .map_err(|e| format!("invalid mime: {e}"))
}

async fn upload_one_service(
    client: &reqwest::Client,
    service: ServiceType,
    cfg: &FileUploadConfig,
    bytes: &[u8],
    filename: &str,
    mime: &str,
) -> Result<String, String> {
    let timeout = timeout_duration(cfg);
    match service {
        ServiceType::Zipline => upload_zipline(client, cfg, bytes, filename, mime, timeout).await,
        ServiceType::EzHost => upload_ezhost(client, cfg, bytes, filename, mime, timeout).await,
        ServiceType::Nest => upload_nest(client, cfg, bytes, filename, mime, timeout).await,
        ServiceType::EncryptingHost => {
            upload_encrypting_host(client, cfg, bytes, filename, mime, timeout).await
        }
        ServiceType::S3 => upload_s3(client, cfg, bytes, filename, mime, timeout).await,
        ServiceType::Catbox => upload_catbox(client, cfg, bytes, filename, mime, timeout).await,
        ServiceType::ZeroX0 => upload_0x0(client, bytes, filename, mime, timeout).await,
        ServiceType::Litterbox => {
            upload_litterbox(client, cfg, bytes, filename, mime, timeout).await
        }
        ServiceType::GoFile => upload_gofile(client, cfg, bytes, filename, mime, timeout).await,
        ServiceType::Tmpfiles => upload_tmpfiles(client, bytes, filename, mime, timeout).await,
        ServiceType::Buzzheavier => {
            upload_buzzheavier(client, bytes, filename, mime, timeout).await
        }
        ServiceType::TempSh => upload_tempsh(client, bytes, filename, mime, timeout).await,
        ServiceType::Filebin => upload_filebin(client, bytes, filename, mime, timeout).await,
        ServiceType::PixelVault => {
            upload_pixelvault(client, cfg, bytes, filename, mime, timeout).await
        }
        ServiceType::PixelDrain => {
            upload_pixeldrain(client, cfg, bytes, filename, mime, timeout).await
        }
        ServiceType::ShareX => upload_sharex(client, cfg, bytes, filename, mime, timeout).await,
        ServiceType::WebDav => upload_webdav(client, cfg, bytes, filename, mime, timeout).await,
    }
}

async fn upload_zipline(
    client: &reqwest::Client,
    cfg: &FileUploadConfig,
    bytes: &[u8],
    filename: &str,
    mime: &str,
    timeout: Duration,
) -> Result<String, String> {
    let base = cfg.service_url.trim().trim_end_matches('/');
    let token = cfg.secrets.get("ziplineToken").trim();
    if base.is_empty() || token.is_empty() {
        return Err("Service URL and auth token are required".to_owned());
    }
    let part = multipart_file_part(bytes.to_vec(), filename, mime)?;
    let form = Form::new().part("file", part);
    let mut req = client
        .post(format!("{base}/api/upload"))
        .header("Authorization", token)
        .timeout(timeout)
        .multipart(form);
    if !cfg.folder_id.trim().is_empty() {
        req = req.header("x-zipline-folder", cfg.folder_id.trim());
    }
    if cfg.zipline_strip_extension {
        req = req.header("x-zipline-extensionless", "true");
    }
    if cfg.zipline_original_name {
        req = req.header("x-zipline-original-name", "true");
    }
    let resp = req.send().await.map_err(|e| e.to_string())?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!("Upload failed: {status} {text}"));
    }
    let val: Value = serde_json::from_str(&text)
        .map_err(|_| "Server returned invalid response (not JSON)".to_owned())?;
    val["files"][0]["url"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "No URL returned from upload".to_owned())
}

async fn upload_ezhost(
    client: &reqwest::Client,
    cfg: &FileUploadConfig,
    bytes: &[u8],
    filename: &str,
    mime: &str,
    timeout: Duration,
) -> Result<String, String> {
    let key = cfg.secrets.get("ezHostKey").trim();
    if key.is_empty() {
        return Err("E-Z Host API key is required".to_owned());
    }
    let form = Form::new().part("file", multipart_file_part(bytes.to_vec(), filename, mime)?);
    let resp = client
        .post("https://api.e-z.host/files")
        .header("key", key)
        .timeout(timeout)
        .multipart(form)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!("Upload failed: {status} {text}"));
    }
    let val: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if val["success"].as_bool() != Some(true) {
        return Err(val["error"].as_str().unwrap_or("Upload failed").to_owned());
    }
    val["imageUrl"]
        .as_str()
        .or_else(|| val["rawUrl"].as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "No URL returned from upload".to_owned())
}

async fn upload_nest(
    client: &reqwest::Client,
    cfg: &FileUploadConfig,
    bytes: &[u8],
    filename: &str,
    mime: &str,
    timeout: Duration,
) -> Result<String, String> {
    let token = cfg.secrets.get("nestToken").trim();
    if token.is_empty() {
        return Err("Auth token is required".to_owned());
    }
    let form = Form::new().part("file", multipart_file_part(bytes.to_vec(), filename, mime)?);
    let resp = client
        .post("https://nest.rip/api/files/upload")
        .header("Authorization", token)
        .timeout(timeout)
        .multipart(form)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!("Upload failed: {status} {text}"));
    }
    let val: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    val["fileURL"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "No URL returned from upload".to_owned())
}

async fn upload_encrypting_host(
    client: &reqwest::Client,
    cfg: &FileUploadConfig,
    bytes: &[u8],
    filename: &str,
    mime: &str,
    timeout: Duration,
) -> Result<String, String> {
    let key = cfg.secrets.get("encryptingHostKey").trim();
    if key.is_empty() {
        return Err("Encrypting.host API key is required".to_owned());
    }
    let style = match cfg.encrypting_host_url_style.as_str() {
        "query" | "param" | "fakelink" | "embed" => cfg.encrypting_host_url_style.as_str(),
        _ => "query",
    };
    let domains_raw = if cfg.encrypting_host_domains.trim().is_empty() {
        r#"["offensive"]"#.to_owned()
    } else {
        let parsed: Value =
            serde_json::from_str(cfg.encrypting_host_domains.trim()).map_err(|_| {
                "Encrypting.host domains must be a JSON array of non-empty strings".to_owned()
            })?;
        let arr = parsed
            .as_array()
            .filter(|a| {
                a.iter()
                    .all(|v| v.as_str().is_some_and(|s| !s.trim().is_empty()))
            })
            .ok_or_else(|| {
                "Encrypting.host domains must be a JSON array of non-empty strings".to_owned()
            })?;
        let trimmed: Vec<&str> = arr
            .iter()
            .filter_map(|v| v.as_str().map(str::trim))
            .collect();
        serde_json::to_string(&trimmed).unwrap_or_else(|_| r#"["offensive"]"#.to_owned())
    };
    let mut form = Form::new()
        .text("password", rand_hex(16))
        .text("userKey", key.to_owned())
        .text("urlStyle", style.to_owned())
        .text("domains", domains_raw);
    if !cfg.encrypting_host_title.trim().is_empty() {
        form = form.text("title", cfg.encrypting_host_title.trim().to_owned());
    }
    if !cfg.encrypting_host_color.trim().is_empty() {
        form = form.text("color", cfg.encrypting_host_color.trim().to_owned());
    }
    if !cfg.encrypting_host_fakelink.trim().is_empty() {
        form = form.text("fakelink", cfg.encrypting_host_fakelink.trim().to_owned());
    }
    form = form.part("file", multipart_file_part(bytes.to_vec(), filename, mime)?);

    let resp = client
        .post("https://encrypting.host/upload")
        .timeout(timeout)
        .multipart(form)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!("Upload failed: {status} {text}"));
    }
    let parsed_url = serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|v| v["url"].as_str().map(str::trim).map(str::to_owned))
        .filter(|s| !s.is_empty());
    parsed_url
        .or_else(|| {
            text.trim()
                .starts_with("http")
                .then(|| text.trim().to_owned())
        })
        .ok_or_else(|| "No URL returned from upload".to_owned())
}

async fn upload_s3(
    client: &reqwest::Client,
    cfg: &FileUploadConfig,
    bytes: &[u8],
    filename: &str,
    mime: &str,
    timeout: Duration,
) -> Result<String, String> {
    let ext = filename.rfind('.').map(|i| &filename[i..]).unwrap_or("");
    let now = chrono::Utc::now();
    let amz_date = now.format("%Y%m%dT%H%M%SZ").to_string();
    let date_stamp = now.format("%Y%m%d").to_string();
    let ms = now.timestamp_millis().max(0);
    let obj_name = format!("{ms}-{}{ext}", rand_hex(8));
    let signed = sign_s3_put(cfg, &obj_name, mime, bytes, &amz_date, &date_stamp)?;

    let mut req = client.put(&signed.upload_url).timeout(timeout);
    for (k, v) in signed.headers {
        req = req.header(&k, &v);
    }
    let resp = req
        .body(bytes.to_vec())
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = resp.status();
    if !status.is_success() {
        let text = resp.text().await.unwrap_or_default();
        return Err(format!("Upload failed: {status} {text}"));
    }
    Ok(signed.public_url)
}

async fn upload_catbox(
    client: &reqwest::Client,
    cfg: &FileUploadConfig,
    bytes: &[u8],
    filename: &str,
    mime: &str,
    timeout: Duration,
) -> Result<String, String> {
    let mut form = Form::new().text("reqtype", "fileupload");
    let userhash = cfg.secrets.get("catboxUserhash").trim();
    if !userhash.is_empty() {
        form = form.text("userhash", userhash.to_owned());
    }
    form = form.part(
        "fileToUpload",
        multipart_file_part(bytes.to_vec(), filename, mime)?,
    );
    let resp = client
        .post("https://catbox.moe/user/api.php")
        .timeout(timeout)
        .multipart(form)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!("Upload failed: {status} {text}"));
    }
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("No URL returned from upload".to_owned());
    }
    Ok(trimmed.to_owned())
}

async fn upload_0x0(
    client: &reqwest::Client,
    bytes: &[u8],
    filename: &str,
    mime: &str,
    timeout: Duration,
) -> Result<String, String> {
    let form = Form::new().part("file", multipart_file_part(bytes.to_vec(), filename, mime)?);
    let resp = client
        .post("https://0x0.st")
        .timeout(timeout)
        .multipart(form)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!("Upload failed: {status} {text}"));
    }
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("No URL returned from upload".to_owned());
    }
    Ok(trimmed.to_owned())
}

async fn upload_litterbox(
    client: &reqwest::Client,
    cfg: &FileUploadConfig,
    bytes: &[u8],
    filename: &str,
    mime: &str,
    timeout: Duration,
) -> Result<String, String> {
    let expiry = match cfg.litterbox_expiry.as_str() {
        "1h" | "12h" | "24h" | "72h" => cfg.litterbox_expiry.as_str(),
        _ => "24h",
    };
    let form = Form::new()
        .text("reqtype", "fileupload")
        .text("time", expiry.to_owned())
        .part(
            "fileToUpload",
            multipart_file_part(bytes.to_vec(), filename, mime)?,
        );
    let resp = client
        .post("https://litterbox.catbox.moe/resources/internals/api.php")
        .timeout(timeout)
        .multipart(form)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!("Upload failed: {status} {text}"));
    }
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("No URL returned from upload".to_owned());
    }
    Ok(trimmed.to_owned())
}

async fn upload_gofile(
    client: &reqwest::Client,
    cfg: &FileUploadConfig,
    bytes: &[u8],
    filename: &str,
    mime: &str,
    timeout: Duration,
) -> Result<String, String> {
    let mut form = Form::new();
    let token = cfg.secrets.get("gofileToken").trim();
    if !token.is_empty() {
        form = form.text("token", token.to_owned());
    }
    form = form.part("file", multipart_file_part(bytes.to_vec(), filename, mime)?);
    let resp = client
        .post("https://upload.gofile.io/uploadfile")
        .timeout(timeout)
        .multipart(form)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!("Upload failed: {status} {text}"));
    }
    let val: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if val["status"].as_str() != Some("ok") {
        return Err(val["error"].as_str().unwrap_or("Upload failed").to_owned());
    }
    val["data"]["downloadPage"]
        .as_str()
        .map(str::to_owned)
        .or_else(|| {
            val["data"]["code"]
                .as_str()
                .map(|c| format!("https://gofile.io/d/{c}"))
        })
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "No URL returned from upload".to_owned())
}

async fn upload_tmpfiles(
    client: &reqwest::Client,
    bytes: &[u8],
    filename: &str,
    mime: &str,
    timeout: Duration,
) -> Result<String, String> {
    let form = Form::new().part("file", multipart_file_part(bytes.to_vec(), filename, mime)?);
    let resp = client
        .post("https://tmpfiles.org/api/v1/upload")
        .timeout(timeout)
        .multipart(form)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!("Upload failed: {status} {text}"));
    }
    let val: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if val["status"].as_str() != Some("success") {
        return Err("No URL returned from upload".to_owned());
    }
    let raw = val["data"]["url"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "No URL returned from upload".to_owned())?;
    if !raw.contains("/dl/")
        && let Some(pos) = raw.find("tmpfiles.org/")
    {
        let after = &raw[pos + "tmpfiles.org/".len()..];
        if after.chars().next().is_some_and(|c| c.is_ascii_digit()) {
            return Ok(format!("{}tmpfiles.org/dl/{after}", &raw[..pos]));
        }
    }
    Ok(raw.to_owned())
}

async fn upload_buzzheavier(
    client: &reqwest::Client,
    bytes: &[u8],
    filename: &str,
    _mime: &str,
    timeout: Duration,
) -> Result<String, String> {
    let url = format!(
        "https://w.buzzheavier.com/{}",
        encode_query_component(filename)
    );
    let resp = client
        .put(&url)
        .timeout(timeout)
        .body(bytes.to_vec())
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!("Upload failed: {status} {text}"));
    }
    if let Ok(val) = serde_json::from_str::<Value>(&text)
        && val["code"].as_u64() == Some(201)
        && let Some(id) = val["data"]["id"].as_str()
    {
        return Ok(format!("https://buzzheavier.com/{id}"));
    }
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("No URL returned from upload".to_owned());
    }
    Ok(trimmed.to_owned())
}

async fn upload_tempsh(
    client: &reqwest::Client,
    bytes: &[u8],
    filename: &str,
    mime: &str,
    timeout: Duration,
) -> Result<String, String> {
    let form = Form::new().part("file", multipart_file_part(bytes.to_vec(), filename, mime)?);
    let resp = client
        .post("https://temp.sh/upload")
        .timeout(timeout)
        .multipart(form)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!("Upload failed: {status} {text}"));
    }
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("No URL returned from upload".to_owned());
    }
    Ok(trimmed.to_owned())
}

async fn upload_filebin(
    client: &reqwest::Client,
    bytes: &[u8],
    filename: &str,
    mime: &str,
    timeout: Duration,
) -> Result<String, String> {
    let bin_id = rand_hex(6);
    let enc_name = encode_query_component(filename);
    let url = format!("https://filebin.net/{bin_id}/{enc_name}");
    let form = Form::new().part("file", multipart_file_part(bytes.to_vec(), filename, mime)?);
    let resp = client
        .post(&url)
        .timeout(timeout)
        .multipart(form)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!("Upload failed: {status} {text}"));
    }
    Ok(url)
}

async fn upload_pixelvault(
    client: &reqwest::Client,
    cfg: &FileUploadConfig,
    bytes: &[u8],
    filename: &str,
    mime: &str,
    timeout: Duration,
) -> Result<String, String> {
    let key = cfg.secrets.get("pixelVaultKey").trim();
    if key.is_empty() {
        return Err("PixelVault upload key is required".to_owned());
    }
    let form = Form::new().part("file", multipart_file_part(bytes.to_vec(), filename, mime)?);
    let resp = client
        .post("https://pixelvault.co/")
        .header("Authorization", key)
        .timeout(timeout)
        .multipart(form)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!("Upload failed: {status} {text}"));
    }
    if let Ok(val) = serde_json::from_str::<Value>(&text)
        && let Some(url) = val["resource"]
            .as_str()
            .or_else(|| val["url"].as_str())
            .filter(|s| !s.is_empty())
    {
        return Ok(url.to_owned());
    }
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("No URL returned from upload".to_owned());
    }
    Ok(trimmed.to_owned())
}

async fn upload_pixeldrain(
    client: &reqwest::Client,
    cfg: &FileUploadConfig,
    bytes: &[u8],
    filename: &str,
    _mime: &str,
    timeout: Duration,
) -> Result<String, String> {
    let url = format!(
        "https://pixeldrain.com/api/file/{}",
        encode_query_component(filename)
    );
    let mut req = client.put(&url).timeout(timeout);
    let key = cfg.secrets.get("pixelDrainKey").trim();
    if !key.is_empty() {
        let auth = base64::engine::general_purpose::STANDARD.encode(format!(":{key}"));
        req = req.header("Authorization", format!("Basic {auth}"));
    }
    let resp = req
        .body(bytes.to_vec())
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    let val: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if !status.is_success() {
        return Err(val["message"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| format!("Upload failed: {status} {text}")));
    }
    let id = val["id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            val["message"]
                .as_str()
                .unwrap_or("No URL returned from upload")
                .to_owned()
        })?;
    Ok(format!("https://pixeldrain.com/u/{id}"))
}

async fn upload_sharex(
    client: &reqwest::Client,
    cfg: &FileUploadConfig,
    bytes: &[u8],
    filename: &str,
    mime: &str,
    timeout: Duration,
) -> Result<String, String> {
    let raw = cfg.secrets.get("sharexConfig").trim();
    if raw.is_empty() {
        return Err("ShareX config is required".to_owned());
    }
    let sx = parse_sharex_config(raw)?;
    let url = sx
        .request_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "ShareX RequestURL is required".to_owned())?;
    let parsed_url =
        url::Url::parse(url).map_err(|_| "ShareX RequestURL must be valid HTTPS".to_owned())?;
    if parsed_url.scheme() != "https" {
        return Err("Only HTTPS URLs are allowed".to_owned());
    }
    let method_str = sx
        .request_method
        .as_deref()
        .unwrap_or("POST")
        .to_ascii_uppercase();
    let method = reqwest::Method::from_bytes(method_str.as_bytes())
        .map_err(|_| format!("Unsupported request method {method_str}"))?;
    let mut req = client.request(method, parsed_url).timeout(timeout);
    let body_kind = sx
        .body
        .as_deref()
        .unwrap_or("MultipartFormData")
        .to_ascii_lowercase();

    for (k, v) in sx.headers.as_ref().into_iter().flatten() {
        if (body_kind == "multipartformdata" || body_kind == "formdata")
            && k.eq_ignore_ascii_case("content-type")
        {
            continue;
        }
        req = req.header(k.as_str(), resolve_sharex_request_value(v, filename));
    }

    req = match body_kind.as_str() {
        "multipartformdata" | "formdata" => {
            let file_field = sx
                .file_form_name
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or("file")
                .to_owned();
            let mut form = Form::new().part(
                file_field,
                multipart_file_part(bytes.to_vec(), filename, mime)?,
            );
            for (k, v) in sx.arguments.as_ref().into_iter().flatten() {
                form = form.text(k.clone(), resolve_sharex_request_value(v, filename));
            }
            req.multipart(form)
        }
        "binary" => req.header("Content-Type", mime).body(bytes.to_vec()),
        "json" => {
            let mut map = serde_json::Map::new();
            for (k, v) in sx.arguments.as_ref().into_iter().flatten() {
                map.insert(
                    k.clone(),
                    Value::String(resolve_sharex_request_value(v, filename)),
                );
            }
            req.json(&Value::Object(map))
        }
        other => return Err(format!("Unsupported ShareX Body type: {other}")),
    };

    let resp = req.send().await.map_err(|e| e.to_string())?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    let json_val: Option<Value> = serde_json::from_str(&text).ok();
    if !status.is_success() {
        let custom = resolve_sharex_template(sx.error_message.as_deref(), &text, json_val.as_ref());
        return Err(custom.unwrap_or_else(|| format!("Upload failed: {status}")));
    }
    let resolved = resolve_sharex_template(sx.url.as_deref(), &text, json_val.as_ref())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let fallback = json_val
        .as_ref()
        .and_then(|v| v["url"].as_str().map(str::trim).map(str::to_owned))
        .filter(|s| !s.is_empty())
        .or_else(|| {
            let t = text.trim();
            (!t.is_empty()).then(|| t.to_owned())
        });
    resolved
        .or(fallback)
        .ok_or_else(|| "No URL returned from ShareX uploader".to_owned())
}

async fn upload_webdav(
    client: &reqwest::Client,
    cfg: &FileUploadConfig,
    bytes: &[u8],
    filename: &str,
    mime: &str,
    timeout: Duration,
) -> Result<String, String> {
    let base_raw = cfg.webdav_url.trim();
    if base_raw.is_empty() {
        return Err("WebDAV server URL is required".to_owned());
    }
    let base_parsed =
        url::Url::parse(base_raw).map_err(|_| "Invalid WebDAV server URL".to_owned())?;
    if !matches!(base_parsed.scheme(), "http" | "https") {
        return Err("Invalid WebDAV server URL".to_owned());
    }
    let base = base_raw.trim_end_matches('/');
    let dir = cfg.webdav_directory.trim().trim_matches('/');
    let relative_path = if dir.is_empty() {
        filename.to_owned()
    } else {
        format!("{dir}/{filename}")
    };
    let encoded_dir = if dir.is_empty() {
        String::new()
    } else {
        let segs: Vec<String> = dir
            .split('/')
            .filter(|s| !s.is_empty())
            .map(encode_query_component)
            .collect();
        format!("{}/", segs.join("/"))
    };
    let upload_url = format!("{base}/{encoded_dir}{}", encode_query_component(filename));
    let auth_header = {
        let u = cfg.secrets.get("webdavPassword");
        let _ = u;
        let user = cfg.webdav_username.trim();
        let pass = cfg.secrets.get("webdavPassword").trim();
        if !user.is_empty() && !pass.is_empty() {
            let encoded =
                base64::engine::general_purpose::STANDARD.encode(format!("{user}:{pass}"));
            Some(format!("Basic {encoded}"))
        } else {
            None
        }
    };

    let mut req = client
        .put(&upload_url)
        .header("Content-Type", mime)
        .timeout(timeout)
        .body(bytes.to_vec());
    if let Some(ref auth) = auth_header {
        req = req.header("Authorization", auth);
    }
    let resp = req.send().await.map_err(|e| e.to_string())?;
    let status = resp.status();
    if !status.is_success() {
        let text = resp.text().await.unwrap_or_default();
        return Err(format!("Upload failed: {status} {text}"));
    }
    let server_type = if cfg.webdav_server_type.trim().is_empty() {
        "nextcloud"
    } else {
        cfg.webdav_server_type.trim()
    };
    if server_type == "generic" {
        return Ok(upload_url);
    }

    let origin = base_parsed.origin().ascii_serialization();
    let ocs_ver = if server_type == "owncloud" {
        "v1"
    } else {
        "v2"
    };
    let ocs_url =
        format!("{origin}/ocs/{ocs_ver}.php/apps/files_sharing/api/v1/shares?format=json");
    let body_form = format!(
        "path={}&shareType=3&permissions=1",
        encode_query_component(&format!("/{relative_path}"))
    );
    let mut ocs_req = client
        .post(&ocs_url)
        .header("OCS-APIRequest", "true")
        .header("Content-Type", "application/x-www-form-urlencoded")
        .timeout(timeout)
        .body(body_form);
    if let Some(ref auth) = auth_header {
        ocs_req = ocs_req.header("Authorization", auth);
    }
    let ocs_resp = ocs_req.send().await.map_err(|e| e.to_string())?;
    let ocs_status = ocs_resp.status();
    let ocs_text = ocs_resp.text().await.unwrap_or_default();
    if !ocs_status.is_success() {
        return Err(format!(
            "Failed to create public share: {ocs_status} {ocs_text}"
        ));
    }
    let ocs_json: Value = serde_json::from_str(&ocs_text).map_err(|_| {
        format!(
            "Failed to parse share response: {}",
            &ocs_text[..ocs_text.len().min(200)]
        )
    })?;
    let token = ocs_json["ocs"]["data"]["token"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Failed to create public share: no token in response".to_owned())?;
    let direct_url = if server_type == "owncloud" {
        format!("{origin}/remote.php/dav/public-files/{token}")
    } else {
        format!("{origin}/public.php/dav/files/{token}")
    };
    let share_page = ocs_json["ocs"]["data"]["url"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{origin}/s/{token}"));
    match cfg.webdav_share_type.as_str() {
        "direct-download" => Ok(direct_url),
        "markdown" => Ok(format!("[{filename}]({direct_url})")),
        _ => Ok(share_page),
    }
}
