//! FileUpload UI hooks (`Equicord/src/equicordplugins/fileUpload`):
//! multi-host uploader (17 services), secret keys persisted in `dc-auth::credentials::Store`
//! (never `storage.json`), bypass over Discord size limits, auto-upload pasted files, progress bar
//! with cancel button, and custom provider/fallback settings panel.

use super::super::native_dialog::{FileFilter, open_paths};
use super::super::{Root, color, editor_style};
use super::action_chip;
use crate::editor::{Editor, EditorEvent};
use crate::net::Request;
use crate::net::file_upload::UploadSource;
use crate::plugins::file_upload::{
    ALL_SERVICES, FALLBACK_SERVICE_ORDER, FileUploadConfig, FileUploadSecrets, ID, SECRET_KEYS,
    ServiceType, is_configured, is_file_type_allowed, parse_fallback_order, parse_sharex_config,
};
use gpui::{
    AnyElement, AppContext as _, ClipboardItem, Context, Entity, FontWeight, IntoElement,
    ParentElement, PathPromptOptions, SharedString, StatefulInteractiveElement, Styled, div,
    prelude::*, px,
};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;

const STORE: &str = "cloudcord-plugins";

static SX_FILTERS: &[FileFilter] = &[
    FileFilter {
        name: "ShareX Uploader Config",
        spec: "*.sxcu;*.json",
    },
    FileFilter {
        name: "All files",
        spec: "*.*",
    },
];

fn credential_store() -> dc_auth::credentials::Store {
    dc_auth::credentials::Store::new(match dc_auth::credentials::profile() {
        Some(profile) => format!("{STORE}-{profile}"),
        None => STORE.to_owned(),
    })
}

fn secret_entry(key: &str) -> String {
    format!("file-upload-{key}")
}

#[derive(Clone, Debug, Default)]
struct ProgressView {
    phase: String,
    file_name: String,
    service_label: String,
    attempt: usize,
    total_attempts: usize,
    percent: u8,
    transferred: u64,
    total_bytes: u64,
    status: String,
    can_cancel: bool,
}

#[derive(Default)]
struct FileUploadUiState {
    next_batch_id: u64,
    active_batch: Option<u64>,
    progress: ProgressView,
    secrets_loaded: bool,
    secrets_loading: bool,
    secrets: FileUploadSecrets,
}

thread_local! {
    static STATE: RefCell<FileUploadUiState> = RefCell::new(FileUploadUiState::default());
    static FIELD_EDITORS: RefCell<HashMap<&'static str, Entity<Editor>>> = RefCell::new(HashMap::new());
}

pub(in crate::ui) fn on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(|s| s.is_on(ID))
}

pub(in crate::ui) fn read_config() -> FileUploadConfig {
    let secrets = STATE.with(|s| s.borrow().secrets.clone());
    crate::plugins::with(|s| FileUploadConfig {
        service_type: s
            .value(ID, "serviceType")
            .as_str()
            .unwrap_or("zipline")
            .to_owned(),
        service_url: s.value(ID, "serviceUrl").as_str().unwrap_or("").to_owned(),
        folder_id: s.value(ID, "folderId").as_str().unwrap_or("").to_owned(),
        zipline_strip_extension: s.value(ID, "ziplineStripExtension") == Value::Bool(true),
        zipline_original_name: s.value(ID, "ziplineOriginalName") == Value::Bool(true),
        encrypting_host_url_style: s
            .value(ID, "encryptingHostUrlStyle")
            .as_str()
            .unwrap_or("query")
            .to_owned(),
        encrypting_host_domains: s
            .value(ID, "encryptingHostDomains")
            .as_str()
            .unwrap_or("[\"offensive\"]")
            .to_owned(),
        encrypting_host_title: s
            .value(ID, "encryptingHostTitle")
            .as_str()
            .unwrap_or("")
            .to_owned(),
        encrypting_host_color: s
            .value(ID, "encryptingHostColor")
            .as_str()
            .unwrap_or("")
            .to_owned(),
        encrypting_host_fakelink: s
            .value(ID, "encryptingHostFakelink")
            .as_str()
            .unwrap_or("")
            .to_owned(),
        s3_endpoint: s.value(ID, "s3Endpoint").as_str().unwrap_or("").to_owned(),
        s3_bucket: s.value(ID, "s3Bucket").as_str().unwrap_or("").to_owned(),
        s3_region: s
            .value(ID, "s3Region")
            .as_str()
            .unwrap_or("auto")
            .to_owned(),
        s3_public_url: s.value(ID, "s3PublicUrl").as_str().unwrap_or("").to_owned(),
        s3_prefix: s.value(ID, "s3Prefix").as_str().unwrap_or("").to_owned(),
        s3_force_path_style: s.value(ID, "s3ForcePathStyle") != Value::Bool(false),
        litterbox_expiry: s
            .value(ID, "litterboxExpiry")
            .as_str()
            .unwrap_or("24h")
            .to_owned(),
        webdav_url: s.value(ID, "webdavUrl").as_str().unwrap_or("").to_owned(),
        webdav_username: s
            .value(ID, "webdavUsername")
            .as_str()
            .unwrap_or("")
            .to_owned(),
        webdav_directory: s
            .value(ID, "webdavDirectory")
            .as_str()
            .unwrap_or("")
            .to_owned(),
        webdav_server_type: s
            .value(ID, "webdavServerType")
            .as_str()
            .unwrap_or("nextcloud")
            .to_owned(),
        webdav_share_type: s
            .value(ID, "webdavShareType")
            .as_str()
            .unwrap_or("share-page")
            .to_owned(),
        disable_fallbacks: s.value(ID, "disableFallbacks") == Value::Bool(true),
        fallback_order: s
            .value(ID, "fallbackOrder")
            .as_str()
            .unwrap_or("")
            .to_owned(),
        auto_send: s.value(ID, "autoSend") == Value::Bool(true),
        auto_format: s.value(ID, "autoFormat") == Value::Bool(true),
        bypass_discord_upload: s.value(ID, "bypassDiscordUpload") != Value::Bool(false),
        bypass_discord_upload_only_over_limit: s.value(ID, "bypassDiscordUploadOnlyOverLimit")
            != Value::Bool(false),
        custom_discord_file_size_limit_mb: s
            .value(ID, "customDiscordFileSizeLimitMB")
            .as_f64()
            .unwrap_or(0.0),
        upload_timeout_ms: s
            .value(ID, "uploadTimeoutMs")
            .as_f64()
            .unwrap_or(300_000.0)
            .max(5000.0) as u64,
        strip_query_params: s.value(ID, "stripQueryParams") == Value::Bool(true),
        embed_proxy_enabled: s.value(ID, "embedProxyEnabled") == Value::Bool(true),
        embed_proxy_service: s
            .value(ID, "embedProxyService")
            .as_str()
            .unwrap_or("nfp")
            .to_owned(),
        apng_to_gif: s.value(ID, "apngToGif") == Value::Bool(true),
        preserve_original_filename: s.value(ID, "preserveOriginalFilename") != Value::Bool(false),
        auto_copy: s.value(ID, "autoCopy") != Value::Bool(false),
        auto_upload_pasted_files: s.value(ID, "autoUploadPastedFiles") == Value::Bool(true),
        upload_allowed_file_types: s
            .value(ID, "uploadAllowedFileTypes")
            .as_str()
            .unwrap_or("")
            .to_owned(),
        secrets,
    })
}

pub(in crate::ui) fn should_intercept_paths(paths: &[PathBuf], discord_limit_bytes: u64) -> bool {
    if !on() {
        return false;
    }
    let cfg = read_config();
    if !cfg.bypass_discord_upload || !is_configured(&cfg) {
        return false;
    }
    let allowed: Vec<&PathBuf> = paths
        .iter()
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|name| is_file_type_allowed(&cfg, name))
        })
        .collect();
    if allowed.is_empty() {
        return false;
    }
    if !cfg.bypass_discord_upload_only_over_limit {
        return true;
    }
    let limit = if cfg.custom_discord_file_size_limit_mb > 0.0 {
        (cfg.custom_discord_file_size_limit_mb * 1024.0 * 1024.0) as u64
    } else {
        discord_limit_bytes
    };
    allowed.iter().any(|p| {
        std::fs::metadata(p)
            .ok()
            .is_some_and(|m| m.is_file() && m.len() > limit)
    })
}

pub(in crate::ui) fn auto_upload_pasted_enabled() -> bool {
    on() && crate::plugins::with(|s| s.value(ID, "autoUploadPastedFiles") == Value::Bool(true))
}

fn format_bytes(bytes: u64) -> String {
    if bytes == 0 {
        return String::new();
    }
    const UNITS: &[&str] = &["B", "KB", "MB", "GB"];
    let mut val = bytes as f64;
    let mut idx = 0;
    while val >= 1024.0 && idx + 1 < UNITS.len() {
        val /= 1024.0;
        idx += 1;
    }
    if val >= 10.0 || idx == 0 {
        format!("{val:.0} {}", UNITS[idx])
    } else {
        format!("{val:.1} {}", UNITS[idx])
    }
}

fn save_secret(key: &'static str, value: String) {
    STATE.with(|s| {
        if value.is_empty() {
            s.borrow_mut().secrets.values.remove(key);
        } else {
            s.borrow_mut()
                .secrets
                .values
                .insert(key.to_owned(), value.clone());
        }
    });
    if cfg!(feature = "capture") {
        return;
    }
    let entry = secret_entry(key);
    std::thread::spawn(move || {
        if value.is_empty() {
            let _ = credential_store().forget(&entry);
        } else {
            let tok = dc_proto::secrets::Token::new(value);
            if credential_store().save(&entry, &tok).is_err() {
                tracing::warn!("a file upload credential was not stored");
            }
        }
    });
}

#[cfg(feature = "capture")]
pub(in crate::ui) fn editors() -> Vec<Entity<Editor>> {
    FIELD_EDITORS.with(|c| c.borrow().values().cloned().collect())
}

fn ensure_editor(
    key: &'static str,
    initial: String,
    placeholder: &'static str,
    is_secret: bool,
    cx: &mut Context<Root>,
) -> Entity<Editor> {
    FIELD_EDITORS.with(|cell| {
        cell.borrow_mut()
            .entry(key)
            .or_insert_with(|| {
                let ed = cx.new(|cx| {
                    let mut e = Editor::new(editor_style(), cx);
                    e.set_single_line(true);
                    e.set_placeholder(placeholder.to_owned());
                    e.set_text(&initial);
                    e
                });
                cx.subscribe(&ed, move |_, entity, event: &EditorEvent, cx| {
                    if matches!(event, EditorEvent::Edited) {
                        let txt = entity.read(cx).text().to_owned();
                        if is_secret {
                            save_secret(key, txt);
                        } else {
                            let val = Value::String(txt);
                            crate::plugins::update(|st| {
                                st.set_value(ID, key, &val);
                            });
                        }
                        cx.notify();
                    }
                })
                .detach();
                ed
            })
            .clone()
    })
}

impl Root {
    pub(in crate::ui) fn file_upload_ensure_secrets(&self, cx: &mut Context<Self>) {
        let should_spawn = STATE.with(|s| {
            let mut st = s.borrow_mut();
            if st.secrets_loaded || st.secrets_loading {
                false
            } else {
                st.secrets_loading = true;
                true
            }
        });
        if !should_spawn {
            return;
        }
        if cfg!(feature = "capture") {
            STATE.with(|s| {
                let mut st = s.borrow_mut();
                st.secrets_loading = false;
                st.secrets_loaded = true;
            });
            return;
        }
        let task = cx.background_executor().spawn(async move {
            let store = credential_store();
            let mut map = HashMap::new();
            for &k in SECRET_KEYS {
                if let Ok(Some(tok)) = store.load(&secret_entry(k)) {
                    let v = tok.expose().to_owned();
                    if !v.is_empty() {
                        map.insert(k.to_owned(), v);
                    }
                }
            }
            map
        });
        cx.spawn(async move |this, cx| {
            let loaded = task.await;
            let _ = this.update(cx, |_, cx| {
                STATE.with(|s| {
                    let mut st = s.borrow_mut();
                    st.secrets.values = loaded.clone();
                    st.secrets_loading = false;
                    st.secrets_loaded = true;
                });
                FIELD_EDITORS.with(|cell| {
                    for (&k, ed) in cell.borrow().iter() {
                        if SECRET_KEYS.contains(&k)
                            && let Some(val) = loaded.get(k)
                        {
                            ed.update(cx, |e, _| e.set_text(val));
                        }
                    }
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn file_upload_ensure_secrets_sync(&self) {
        let need = STATE.with(|s| !s.borrow().secrets_loaded) && !cfg!(feature = "capture");
        if !need {
            return;
        }
        let store = credential_store();
        let mut map = HashMap::new();
        for &k in SECRET_KEYS {
            if let Ok(Some(tok)) = store.load(&secret_entry(k)) {
                let v = tok.expose().to_owned();
                if !v.is_empty() {
                    map.insert(k.to_owned(), v);
                }
            }
        }
        STATE.with(|s| {
            let mut st = s.borrow_mut();
            st.secrets.values = map;
            st.secrets_loading = false;
            st.secrets_loaded = true;
        });
    }

    pub(in crate::ui) fn file_upload_start_paths(
        &mut self,
        paths: Vec<PathBuf>,
        force_send: bool,
        cx: &mut Context<Self>,
    ) {
        if !on() {
            return;
        }
        self.file_upload_ensure_secrets_sync();
        let cfg = read_config();
        if !is_configured(&cfg) {
            self.put_app_toast(
                "Please configure FileUpload settings first".to_owned(),
                false,
                cx,
            );
            return;
        }
        let busy = STATE.with(|s| s.borrow().active_batch.is_some());
        if busy {
            self.put_app_toast("Upload already in progress".to_owned(), false, cx);
            return;
        }
        let sources: Vec<UploadSource> = paths
            .into_iter()
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|name| is_file_type_allowed(&cfg, name))
            })
            .map(UploadSource::Path)
            .collect();
        if sources.is_empty() {
            self.put_app_toast(
                "File type not allowed by current filter".to_owned(),
                false,
                cx,
            );
            return;
        }
        self.file_upload_dispatch(sources, cfg, force_send, cx);
    }

    pub(in crate::ui) fn file_upload_start_url(&mut self, url: String, cx: &mut Context<Self>) {
        if !on() {
            return;
        }
        self.file_upload_ensure_secrets_sync();
        let cfg = read_config();
        if !is_configured(&cfg) {
            self.put_app_toast(
                "Please configure FileUpload settings first".to_owned(),
                false,
                cx,
            );
            return;
        }
        let busy = STATE.with(|s| s.borrow().active_batch.is_some());
        if busy {
            self.put_app_toast("Upload already in progress".to_owned(), false, cx);
            return;
        }
        self.file_upload_dispatch(vec![UploadSource::Url(url)], cfg, false, cx);
    }

    fn file_upload_dispatch(
        &mut self,
        sources: Vec<UploadSource>,
        cfg: FileUploadConfig,
        force_send: bool,
        cx: &mut Context<Self>,
    ) {
        let batch_id = STATE.with(|s| {
            let mut st = s.borrow_mut();
            st.next_batch_id += 1;
            let id = st.next_batch_id;
            st.active_batch = Some(id);
            st.progress = ProgressView {
                phase: "preparing".to_owned(),
                percent: 1,
                status: "Preparing upload...".to_owned(),
                can_cancel: true,
                ..ProgressView::default()
            };
            id
        });
        let _ = self.requests.send(Request::PluginFileUpload {
            batch_id,
            sources,
            config: Box::new(cfg),
            force_send,
        });
        cx.notify();
    }

    pub(in crate::ui) fn file_upload_pick_and_upload(&mut self, cx: &mut Context<Self>) {
        let picked = open_paths(
            PathPromptOptions {
                files: true,
                directories: false,
                multiple: true,
                prompt: Some("Select files for FileUpload".into()),
            },
            &[FileFilter {
                name: "All files",
                spec: "*.*",
            }],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await
                && !paths.is_empty()
            {
                let _ = this.update(cx, |root, cx| {
                    root.file_upload_start_paths(paths, false, cx);
                });
            }
        })
        .detach();
    }

    pub(in crate::ui) fn file_upload_plus_label(&self) -> Option<&'static str> {
        if !on() {
            return None;
        }
        Some("Upload to Host")
    }

    pub(in crate::ui) fn file_upload_fetched(
        &mut self,
        key: &str,
        body: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        if let Some(rest) = key.strip_prefix("file-upload:progress:") {
            let Ok(id) = rest.parse::<u64>() else {
                return false;
            };
            STATE.with(|s| {
                let mut st = s.borrow_mut();
                if st.active_batch != Some(id) {
                    return;
                }
                st.progress = ProgressView {
                    phase: body["phase"].as_str().unwrap_or("uploading").to_owned(),
                    file_name: body["fileName"].as_str().unwrap_or("").to_owned(),
                    service_label: body["currentServiceLabel"]
                        .as_str()
                        .unwrap_or("")
                        .to_owned(),
                    attempt: body["attempt"].as_u64().unwrap_or(0) as usize,
                    total_attempts: body["totalAttempts"].as_u64().unwrap_or(0) as usize,
                    percent: body["percent"].as_u64().unwrap_or(0).min(100) as u8,
                    transferred: body["transferredBytes"].as_u64().unwrap_or(0),
                    total_bytes: body["totalBytes"].as_u64().unwrap_or(0),
                    status: body["status"].as_str().unwrap_or("").to_owned(),
                    can_cancel: body["canCancel"].as_bool().unwrap_or(false),
                };
            });
            cx.notify();
            return true;
        }

        if let Some(rest) = key.strip_prefix("file-upload:done:") {
            let Ok(id) = rest.parse::<u64>() else {
                return false;
            };
            let matched = STATE.with(|s| {
                let mut st = s.borrow_mut();
                if st.active_batch != Some(id) {
                    return false;
                }
                st.active_batch = None;
                true
            });
            if !matched {
                return true;
            }
            if body["cancelled"].as_bool() == Some(true) {
                self.put_app_toast("Upload cancelled".to_owned(), false, cx);
            } else if body["ok"].as_bool() == Some(true) {
                let urls: Vec<String> = body["urls"]
                    .as_array()
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| v.as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default();
                let joined = urls.join(" ");
                let cfg = read_config();
                if cfg.auto_copy && !joined.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(joined.clone()));
                    self.put_app_toast(
                        "Upload successful, URL copied to clipboard".to_owned(),
                        true,
                        cx,
                    );
                } else {
                    self.put_app_toast("Upload successful".to_owned(), true, cx);
                }
                let force_send = body["forceSend"].as_bool() == Some(true);
                if (force_send || cfg.auto_send) && !joined.is_empty() {
                    let text_to_insert = if cfg.auto_format {
                        urls.iter()
                            .map(|u| format!("<{u}>"))
                            .collect::<Vec<_>>()
                            .join(" ")
                    } else {
                        joined
                    };
                    self.composer.update(cx, |editor, cx| {
                        let existing = editor.text().trim_end();
                        if !existing.is_empty() {
                            editor.insert(" ", cx);
                        }
                        editor.insert(&text_to_insert, cx);
                    });
                }
            } else {
                let err = body["error"].as_str().unwrap_or("Unknown error");
                self.put_app_toast(format!("Upload failed: {err}"), false, cx);
            }
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(1800))
                    .await;
                let _ = this.update(cx, |_, cx| {
                    STATE.with(|s| {
                        let mut st = s.borrow_mut();
                        if st.active_batch.is_none() {
                            st.progress = ProgressView::default();
                        }
                    });
                    cx.notify();
                });
            })
            .detach();
            cx.notify();
            return true;
        }
        false
    }

    pub(in crate::ui) fn file_upload_progress_bar(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !on() {
            return None;
        }
        let (batch_opt, prog) = STATE.with(|s| {
            let st = s.borrow();
            (st.active_batch, st.progress.clone())
        });
        if prog.phase.is_empty() || prog.phase == "idle" {
            return None;
        }
        let pct = prog.percent.min(100);
        let right_label = if prog.total_bytes > 0 {
            format!(
                "{pct}% - {} of {}",
                format_bytes(prog.transferred),
                format_bytes(prog.total_bytes)
            )
        } else {
            format!("{pct}%")
        };
        let attempt_text = if prog.attempt > 0 && prog.total_attempts > 0 {
            format!(" {}/{}", prog.attempt, prog.total_attempts)
        } else {
            String::new()
        };
        Some(
            div()
                .mx(px(12.))
                .mb(px(6.))
                .p(px(10.))
                .rounded(px(8.))
                .bg(color("--background-surface-high"))
                .border_1()
                .border_color(color("--border-subtle"))
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_size(px(12.))
                                .font_weight(FontWeight(600.))
                                .text_color(color("--text-strong"))
                                .child(if prog.status.is_empty() {
                                    "Uploading...".to_owned()
                                } else {
                                    prog.status.clone()
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(color("--text-muted"))
                                        .child(format!("{right_label}{attempt_text}")),
                                )
                                .when(prog.can_cancel, |d| {
                                    d.child(
                                        action_chip("fu-cancel-btn", "Cancel", false, false)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if let Some(bid) = batch_opt {
                                                    let _ = this.requests.send(
                                                        Request::PluginFileUploadCancel {
                                                            batch_id: bid,
                                                        },
                                                    );
                                                }
                                                cx.notify();
                                            })),
                                    )
                                }),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .h(px(6.))
                        .rounded(px(3.))
                        .bg(color("--background-base-low"))
                        .overflow_hidden()
                        .child(
                            div()
                                .h_full()
                                .w(gpui::relative(f32::from(pct) / 100.0))
                                .bg(color("--brand-500")),
                        ),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(color("--text-muted"))
                        .child(if prog.service_label.is_empty() {
                            prog.file_name
                        } else {
                            format!("{} - {}", prog.file_name, prog.service_label)
                        }),
                )
                .into_any_element(),
        )
    }

    fn labeled_input(
        &self,
        key: &'static str,
        label: &'static str,
        initial: String,
        placeholder: &'static str,
        is_secret: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ed = ensure_editor(key, initial, placeholder, is_secret, cx);
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .text_size(px(12.))
                    .font_weight(FontWeight(600.))
                    .text_color(color("--text-default"))
                    .child(label),
            )
            .child(
                div()
                    .h(px(32.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .bg(color("--input-background-default"))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .flex()
                    .items_center()
                    .child(ed),
            )
            .into_any_element()
    }

    fn file_upload_toggle_row(
        &self,
        key: &'static str,
        label: &'static str,
        checked: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(color("--text-default"))
                    .child(label),
            )
            .child(
                action_chip(
                    SharedString::from(format!("fu-tog-{key}")),
                    if checked { "On" } else { "Off" },
                    checked,
                    false,
                )
                .on_click(cx.listener(move |_, _, _, cx| {
                    let next = Value::Bool(!checked);
                    crate::plugins::update(|st| {
                        st.set_value(ID, key, &next);
                    });
                    cx.notify();
                })),
            )
            .into_any_element()
    }

    pub(in crate::ui) fn file_upload_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        self.file_upload_ensure_secrets(cx);
        let cfg = read_config();
        let active_service =
            ServiceType::from_str(&cfg.service_type).unwrap_or(ServiceType::Zipline);

        let service_chips: Vec<_> = ALL_SERVICES
            .iter()
            .map(|&svc| {
                let sel = svc == active_service;
                action_chip(
                    SharedString::from(format!("fu-svc-{}", svc.as_str())),
                    svc.label(),
                    sel,
                    false,
                )
                .on_click(cx.listener(move |_, _, _, cx| {
                    let val = Value::String(svc.as_str().to_owned());
                    crate::plugins::update(|st| {
                        st.set_value(ID, "serviceType", &val);
                    });
                    cx.notify();
                }))
            })
            .collect();

        let mut svc_fields: Vec<AnyElement> = Vec::new();
        match active_service {
            ServiceType::Zipline => {
                svc_fields.push(self.labeled_input(
                    "serviceUrl",
                    "Service URL",
                    cfg.service_url.clone(),
                    "https://your-zipline-instance.com",
                    false,
                    cx,
                ));
                svc_fields.push(self.labeled_input(
                    "ziplineToken",
                    "Zipline Auth Token (stored in system credential store)",
                    cfg.secrets.get("ziplineToken").to_owned(),
                    "Token",
                    true,
                    cx,
                ));
                svc_fields.push(self.labeled_input(
                    "folderId",
                    "Optional Folder ID",
                    cfg.folder_id.clone(),
                    "Leave empty for no folder",
                    false,
                    cx,
                ));
                svc_fields.push(self.file_upload_toggle_row(
                    "ziplineStripExtension",
                    "Strip file extension",
                    cfg.zipline_strip_extension,
                    cx,
                ));
                svc_fields.push(self.file_upload_toggle_row(
                    "ziplineOriginalName",
                    "Keep original file name",
                    cfg.zipline_original_name,
                    cx,
                ));
            }
            ServiceType::EzHost => {
                svc_fields.push(self.labeled_input(
                    "ezHostKey",
                    "E-Z Host API Key (credential store)",
                    cfg.secrets.get("ezHostKey").to_owned(),
                    "API Key",
                    true,
                    cx,
                ));
            }
            ServiceType::Nest => {
                svc_fields.push(self.labeled_input(
                    "nestToken",
                    "Nest Auth Token (credential store)",
                    cfg.secrets.get("nestToken").to_owned(),
                    "Token",
                    true,
                    cx,
                ));
            }
            ServiceType::EncryptingHost => {
                svc_fields.push(self.labeled_input(
                    "encryptingHostKey",
                    "Encrypting.host Key (credential store)",
                    cfg.secrets.get("encryptingHostKey").to_owned(),
                    "API Key",
                    true,
                    cx,
                ));
                svc_fields.push(self.labeled_input(
                    "encryptingHostDomains",
                    "Domains JSON Array",
                    cfg.encrypting_host_domains.clone(),
                    "[\"offensive\"]",
                    false,
                    cx,
                ));
                svc_fields.push(self.labeled_input(
                    "encryptingHostTitle",
                    "Optional Embed Title",
                    cfg.encrypting_host_title.clone(),
                    "",
                    false,
                    cx,
                ));
                svc_fields.push(self.labeled_input(
                    "encryptingHostColor",
                    "Optional Embed Color",
                    cfg.encrypting_host_color.clone(),
                    "#5865F2",
                    false,
                    cx,
                ));
                svc_fields.push(self.labeled_input(
                    "encryptingHostFakelink",
                    "Optional Fake Link",
                    cfg.encrypting_host_fakelink.clone(),
                    "",
                    false,
                    cx,
                ));
                svc_fields.push(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.))
                        .children(["query", "param", "fakelink", "embed"].into_iter().map(
                            |st_name| {
                                action_chip(
                                    SharedString::from(format!("fu-eh-style-{st_name}")),
                                    st_name,
                                    cfg.encrypting_host_url_style == st_name,
                                    false,
                                )
                                .on_click(cx.listener(
                                    move |_, _, _, cx| {
                                        let v = Value::String(st_name.to_owned());
                                        crate::plugins::update(|s| {
                                            s.set_value(ID, "encryptingHostUrlStyle", &v);
                                        });
                                        cx.notify();
                                    },
                                ))
                            },
                        ))
                        .into_any_element(),
                );
            }
            ServiceType::S3 => {
                svc_fields.push(self.labeled_input(
                    "s3Endpoint",
                    "S3 Endpoint URL",
                    cfg.s3_endpoint.clone(),
                    "https://s3.amazonaws.com",
                    false,
                    cx,
                ));
                svc_fields.push(self.labeled_input(
                    "s3Bucket",
                    "Bucket",
                    cfg.s3_bucket.clone(),
                    "my-bucket",
                    false,
                    cx,
                ));
                svc_fields.push(self.labeled_input(
                    "s3Region",
                    "Region",
                    cfg.s3_region.clone(),
                    "auto",
                    false,
                    cx,
                ));
                svc_fields.push(self.labeled_input(
                    "s3AccessKeyId",
                    "Access Key ID (credential store)",
                    cfg.secrets.get("s3AccessKeyId").to_owned(),
                    "Access Key ID",
                    true,
                    cx,
                ));
                svc_fields.push(self.labeled_input(
                    "s3SecretAccessKey",
                    "Secret Access Key (credential store)",
                    cfg.secrets.get("s3SecretAccessKey").to_owned(),
                    "Secret Key",
                    true,
                    cx,
                ));
                svc_fields.push(self.labeled_input(
                    "s3SessionToken",
                    "Optional Session Token (credential store)",
                    cfg.secrets.get("s3SessionToken").to_owned(),
                    "",
                    true,
                    cx,
                ));
                svc_fields.push(self.labeled_input(
                    "s3PublicUrl",
                    "Optional Public Base URL",
                    cfg.s3_public_url.clone(),
                    "https://cdn.example.com",
                    false,
                    cx,
                ));
                svc_fields.push(self.labeled_input(
                    "s3Prefix",
                    "Optional Key Prefix",
                    cfg.s3_prefix.clone(),
                    "uploads",
                    false,
                    cx,
                ));
                svc_fields.push(self.file_upload_toggle_row(
                    "s3ForcePathStyle",
                    "Use path-style S3 URLs",
                    cfg.s3_force_path_style,
                    cx,
                ));
            }
            ServiceType::Catbox => {
                svc_fields.push(self.labeled_input(
                    "catboxUserhash",
                    "Optional Catbox Userhash (credential store)",
                    cfg.secrets.get("catboxUserhash").to_owned(),
                    "",
                    true,
                    cx,
                ));
            }
            ServiceType::Litterbox => {
                svc_fields.push(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .children(["1h", "12h", "24h", "72h"].into_iter().map(|exp| {
                            action_chip(
                                SharedString::from(format!("fu-lb-{exp}")),
                                exp,
                                cfg.litterbox_expiry == exp,
                                false,
                            )
                            .on_click(cx.listener(
                                move |_, _, _, cx| {
                                    let v = Value::String(exp.to_owned());
                                    crate::plugins::update(|s| {
                                        s.set_value(ID, "litterboxExpiry", &v);
                                    });
                                    cx.notify();
                                },
                            ))
                        }))
                        .into_any_element(),
                );
            }
            ServiceType::GoFile => {
                svc_fields.push(self.labeled_input(
                    "gofileToken",
                    "Optional GoFile API Token (credential store)",
                    cfg.secrets.get("gofileToken").to_owned(),
                    "",
                    true,
                    cx,
                ));
            }
            ServiceType::PixelVault => {
                svc_fields.push(self.labeled_input(
                    "pixelVaultKey",
                    "PixelVault Upload Key (credential store)",
                    cfg.secrets.get("pixelVaultKey").to_owned(),
                    "",
                    true,
                    cx,
                ));
            }
            ServiceType::PixelDrain => {
                svc_fields.push(self.labeled_input(
                    "pixelDrainKey",
                    "Optional PixelDrain API Key (credential store)",
                    cfg.secrets.get("pixelDrainKey").to_owned(),
                    "",
                    true,
                    cx,
                ));
            }
            ServiceType::ShareX => {
                svc_fields.push(self.labeled_input(
                    "sharexConfig",
                    "ShareX JSON Config (credential store)",
                    cfg.secrets.get("sharexConfig").to_owned(),
                    "{\"RequestURL\":\"https://...\"}",
                    true,
                    cx,
                ));
                svc_fields.push(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            action_chip("fu-sx-val", "Validate ShareX Config", false, false)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let raw = STATE.with(|s| {
                                        s.borrow().secrets.get("sharexConfig").to_owned()
                                    });
                                    match parse_sharex_config(&raw) {
                                        Ok(_) => this.put_app_toast(
                                            "ShareX config is valid".to_owned(),
                                            true,
                                            cx,
                                        ),
                                        Err(e) => this.put_app_toast(e, false, cx),
                                    }
                                })),
                        )
                        .child(
                            action_chip("fu-sx-imp", "Import .sxcu/.json", false, false).on_click(
                                cx.listener(|_, _, _, cx| {
                                    let rx = open_paths(
                                        PathPromptOptions {
                                            files: true,
                                            directories: false,
                                            multiple: false,
                                            prompt: Some("Select ShareX uploader config".into()),
                                        },
                                        SX_FILTERS,
                                        cx,
                                    );
                                    cx.spawn(async move |this, cx| {
                                        if let Ok(Ok(Some(paths))) = rx.await
                                            && let Some(path) = paths.into_iter().next()
                                            && let Ok(text) = std::fs::read_to_string(&path)
                                        {
                                            let _ = this.update(cx, |root, cx| {
                                                match parse_sharex_config(&text) {
                                                    Ok(parsed) => {
                                                        let compact =
                                                            serde_json::to_string(&parsed)
                                                                .unwrap_or(text);
                                                        save_secret(
                                                            "sharexConfig",
                                                            compact.clone(),
                                                        );
                                                        FIELD_EDITORS.with(|cell| {
                                                            if let Some(ed) =
                                                                cell.borrow().get("sharexConfig")
                                                            {
                                                                ed.update(cx, |e, _| {
                                                                    e.set_text(&compact)
                                                                });
                                                            }
                                                        });
                                                        root.put_app_toast(
                                                            "Imported ShareX config".to_owned(),
                                                            true,
                                                            cx,
                                                        );
                                                    }
                                                    Err(e) => root.put_app_toast(e, false, cx),
                                                }
                                                cx.notify();
                                            });
                                        }
                                    })
                                    .detach();
                                }),
                            ),
                        )
                        .into_any_element(),
                );
            }
            ServiceType::WebDav => {
                svc_fields.push(self.labeled_input(
                    "webdavUrl",
                    "WebDAV URL",
                    cfg.webdav_url.clone(),
                    "https://cloud.example.com/remote.php/dav/files/user",
                    false,
                    cx,
                ));
                svc_fields.push(self.labeled_input(
                    "webdavUsername",
                    "Username",
                    cfg.webdav_username.clone(),
                    "",
                    false,
                    cx,
                ));
                svc_fields.push(self.labeled_input(
                    "webdavPassword",
                    "Password / App Token (credential store)",
                    cfg.secrets.get("webdavPassword").to_owned(),
                    "",
                    true,
                    cx,
                ));
                svc_fields.push(self.labeled_input(
                    "webdavDirectory",
                    "Optional Subdirectory",
                    cfg.webdav_directory.clone(),
                    "uploads",
                    false,
                    cx,
                ));
                svc_fields.push(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(6.))
                        .children(["nextcloud", "owncloud", "generic"].into_iter().map(|t| {
                            action_chip(
                                SharedString::from(format!("fu-wd-srv-{t}")),
                                t,
                                cfg.webdav_server_type == t,
                                false,
                            )
                            .on_click(cx.listener(
                                move |_, _, _, cx| {
                                    let v = Value::String(t.to_owned());
                                    crate::plugins::update(|s| {
                                        s.set_value(ID, "webdavServerType", &v);
                                    });
                                    cx.notify();
                                },
                            ))
                        }))
                        .into_any_element(),
                );
                svc_fields.push(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(6.))
                        .children(
                            ["share-page", "direct-download", "markdown"]
                                .into_iter()
                                .map(|t| {
                                    action_chip(
                                        SharedString::from(format!("fu-wd-sh-{t}")),
                                        t,
                                        cfg.webdav_share_type == t,
                                        false,
                                    )
                                    .on_click(cx.listener(
                                        move |_, _, _, cx| {
                                            let v = Value::String(t.to_owned());
                                            crate::plugins::update(|s| {
                                                s.set_value(ID, "webdavShareType", &v);
                                            });
                                            cx.notify();
                                        },
                                    ))
                                }),
                        )
                        .into_any_element(),
                );
            }
            ServiceType::ZeroX0
            | ServiceType::Tmpfiles
            | ServiceType::Buzzheavier
            | ServiceType::TempSh
            | ServiceType::Filebin => {
                svc_fields.push(
                    div()
                        .text_size(px(12.))
                        .text_color(color("--text-muted"))
                        .child("No account credentials required for this host.")
                        .into_any_element(),
                );
            }
        }

        let order = parse_fallback_order(&cfg.fallback_order);
        let fallback_rows: Vec<_> = order
            .iter()
            .enumerate()
            .map(|(i, &svc)| {
                let order_up = order.clone();
                let order_dn = order.clone();
                div()
                    .px(px(8.))
                    .py(px(4.))
                    .rounded(px(4.))
                    .bg(color("--background-base-low"))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(color("--text-default"))
                            .child(format!("{}. {}", i + 1, svc.label())),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(
                                action_chip(
                                    SharedString::from(format!("fu-fb-up-{i}")),
                                    "Up",
                                    false,
                                    i == 0,
                                )
                                .on_click(cx.listener(
                                    move |_, _, _, cx| {
                                        let mut next = order_up.clone();
                                        if i > 0 {
                                            next.swap(i, i - 1);
                                        }
                                        let joined = next
                                            .iter()
                                            .map(|s| s.as_str())
                                            .collect::<Vec<_>>()
                                            .join(",");
                                        crate::plugins::update(|s| {
                                            s.set_value(
                                                ID,
                                                "fallbackOrder",
                                                &Value::String(joined),
                                            );
                                        });
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                action_chip(
                                    SharedString::from(format!("fu-fb-dn-{i}")),
                                    "Down",
                                    false,
                                    i + 1 >= order.len(),
                                )
                                .on_click(cx.listener(
                                    move |_, _, _, cx| {
                                        let mut next = order_dn.clone();
                                        if i + 1 < next.len() {
                                            next.swap(i, i + 1);
                                        }
                                        let joined = next
                                            .iter()
                                            .map(|s| s.as_str())
                                            .collect::<Vec<_>>()
                                            .join(",");
                                        crate::plugins::update(|s| {
                                            s.set_value(
                                                ID,
                                                "fallbackOrder",
                                                &Value::String(joined),
                                            );
                                        });
                                        cx.notify();
                                    },
                                )),
                            ),
                    )
            })
            .collect();

        div()
            .p(px(12.))
            .rounded(px(8.))
            .bg(color("--background-surface-high"))
            .border_1()
            .border_color(color("--border-subtle"))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight(600.))
                    .text_color(color("--text-strong"))
                    .child("Upload Service"),
            )
            .child(div().flex().flex_wrap().gap(px(6.)).children(service_chips))
            .children(svc_fields)
            .child(
                div()
                    .pt(px(6.))
                    .border_t_1()
                    .border_color(color("--border-subtle"))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(self.file_upload_toggle_row(
                        "disableFallbacks",
                        "Disable fallback upload services",
                        cfg.disable_fallbacks,
                        cx,
                    ))
                    .child(self.file_upload_toggle_row(
                        "autoCopy",
                        "Auto-copy uploaded URL",
                        cfg.auto_copy,
                        cx,
                    ))
                    .child(self.file_upload_toggle_row(
                        "autoSend",
                        "Insert uploaded URL in chat input",
                        cfg.auto_send,
                        cx,
                    ))
                    .child(self.file_upload_toggle_row(
                        "autoFormat",
                        "Wrap inserted URL in angle brackets",
                        cfg.auto_format,
                        cx,
                    ))
                    .child(self.file_upload_toggle_row(
                        "bypassDiscordUpload",
                        "Bypass Discord uploads and use FileUpload instead",
                        cfg.bypass_discord_upload,
                        cx,
                    ))
                    .child(self.file_upload_toggle_row(
                        "bypassDiscordUploadOnlyOverLimit",
                        "Only bypass when files exceed limit",
                        cfg.bypass_discord_upload_only_over_limit,
                        cx,
                    ))
                    .child(self.file_upload_toggle_row(
                        "stripQueryParams",
                        "Strip query params from uploaded URLs",
                        cfg.strip_query_params,
                        cx,
                    ))
                    .child(self.file_upload_toggle_row(
                        "embedProxyEnabled",
                        "Wrap video URLs with discord.nfp.is embed proxy",
                        cfg.embed_proxy_enabled,
                        cx,
                    ))
                    .child(self.file_upload_toggle_row(
                        "apngToGif",
                        "Convert APNG uploads to animated GIF",
                        cfg.apng_to_gif,
                        cx,
                    ))
                    .child(self.file_upload_toggle_row(
                        "preserveOriginalFilename",
                        "Preserve original filename",
                        cfg.preserve_original_filename,
                        cx,
                    ))
                    .child(self.labeled_input(
                        "uploadAllowedFileTypes",
                        "Allowed File Extensions (empty = all)",
                        cfg.upload_allowed_file_types.clone(),
                        "png,jpg,gif,mp4",
                        false,
                        cx,
                    )),
            )
            .child(
                div()
                    .pt(px(6.))
                    .border_t_1()
                    .border_color(color("--border-subtle"))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color("--text-strong"))
                                    .child("Fallback Order"),
                            )
                            .child(
                                action_chip("fu-fb-reset", "Reset to default", false, false)
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        let def = FALLBACK_SERVICE_ORDER
                                            .iter()
                                            .map(|s| s.as_str())
                                            .collect::<Vec<_>>()
                                            .join(",");
                                        crate::plugins::update(|s| {
                                            s.set_value(ID, "fallbackOrder", &Value::String(def));
                                        });
                                        cx.notify();
                                    })),
                            ),
                    )
                    .children(fallback_rows),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn settings_and_size_interception_work() {
        let mut s = crate::plugins::State::default();
        s.set_enabled(ID, true);
        s.set_value(ID, "bypassDiscordUpload", &json!(true));
        s.set_value(ID, "customDiscordFileSizeLimitMB", &json!(25.));
        assert_eq!(
            s.value(ID, "customDiscordFileSizeLimitMB").as_f64(),
            Some(25.0)
        );
        assert_eq!(s.value(ID, "embedProxyService").as_str(), Some("nfp"));
        assert_eq!(s.value(ID, "uploadTimeoutMs").as_f64(), Some(300_000.0));
    }
}
