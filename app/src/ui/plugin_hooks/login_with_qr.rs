//! LoginWithQR UI hooks (`Equicord/src/equicordplugins/loginWithQR`):
//! scans a Remote Auth QR image (file picker or clipboard paste) and runs the hold-to-confirm verify flow.

use super::super::native_dialog::{FileFilter, open_paths};
use super::super::{Root, color, editor_style};
use super::{action_chip, plugin_modal};
use crate::editor::Editor;
use crate::net::Request;
use crate::plugins::login_with_qr::{
    ID, QrLocation, decode_qr_image_bytes, decode_qr_rgba, extract_remote_auth_token,
};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AppContext as _, ClipboardEntry, Context, Entity, FontWeight, InteractiveElement,
    IntoElement, ParentElement, PathPromptOptions, RenderImage, StatefulInteractiveElement, Styled,
    div, img, px, rgba,
};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::sync::Arc;
use std::time::{Duration, Instant};

const RA_START_KEY: &str = "login-with-qr:start";
const RA_FINISH_KEY: &str = "login-with-qr:finish";
const RA_CANCEL_KEY: &str = "login-with-qr:cancel";
const HOLD_DURATION_MS: u64 = 1250;

static IMAGE_FILTERS: &[FileFilter] = &[
    FileFilter {
        name: "Images",
        spec: "*.png;*.jpg;*.jpeg;*.webp;*.gif;*.bmp",
    },
    FileFilter {
        name: "All files",
        spec: "*.*",
    },
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum ModalPhase {
    Closed,
    Scan,
    Verify,
    LoggedIn,
    NotFound,
}

struct QrUiState {
    phase: ModalPhase,
    error: Option<String>,
    loading: bool,
    handshake_token: Option<String>,
    preview_image: Option<Arc<RenderImage>>,
    preview_dims: (f32, f32),
    preview_loc: Option<QrLocation>,
    hold_started: Option<Instant>,
    hold_progress: f32,
    hold_sent: bool,
}

impl Default for QrUiState {
    fn default() -> Self {
        Self {
            phase: ModalPhase::Closed,
            error: None,
            loading: false,
            handshake_token: None,
            preview_image: None,
            preview_dims: (0.0, 0.0),
            preview_loc: None,
            hold_started: None,
            hold_progress: 0.0,
            hold_sent: false,
        }
    }
}

thread_local! {
    static STATE: RefCell<QrUiState> = RefCell::new(QrUiState::default());
    static MANUAL_EDITOR: RefCell<Option<Entity<Editor>>> = const { RefCell::new(None) };
}

pub(in crate::ui) fn on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(|s| s.is_on(ID))
}

#[cfg(feature = "capture")]
pub(in crate::ui) fn editors() -> Vec<Entity<Editor>> {
    MANUAL_EDITOR.with(|cell| cell.borrow().iter().cloned().collect())
}

fn ensure_manual_editor(cx: &mut Context<Root>) -> Entity<Editor> {
    MANUAL_EDITOR.with(|cell| {
        cell.borrow_mut()
            .get_or_insert_with(|| {
                cx.new(|cx| {
                    let mut ed = Editor::new(editor_style(), cx);
                    ed.set_single_line(true);
                    ed.set_placeholder(
                        "Paste https://discord.com/ra/... link (optional)".to_owned(),
                    );
                    ed
                })
            })
            .clone()
    })
}

fn preview_from_bytes(bytes: &[u8]) -> Option<(Arc<RenderImage>, (f32, f32))> {
    let dyn_img = image::load_from_memory(bytes).ok()?;
    let w = dyn_img.width().max(1);
    let h = dyn_img.height().max(1);
    let rgba = dyn_img.into_rgba8();
    let mut bgra = rgba.into_raw();
    for px in bgra.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    let frame = image::Frame::new(image::RgbaImage::from_raw(w, h, bgra)?);
    let (pw, ph) = if w > h {
        (340.0, (h as f32 / w as f32) * 340.0)
    } else {
        ((w as f32 / h as f32) * 260.0, 260.0)
    };
    Some((Arc::new(RenderImage::new(vec![frame])), (pw, ph)))
}

impl Root {
    pub(in crate::ui) fn login_with_qr_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let enabled = on();
        div()
            .p(px(12.))
            .rounded(px(8.))
            .bg(color("--background-surface-high"))
            .border_1()
            .border_color(color("--border-subtle"))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight(600.))
                            .text_color(color("--text-strong"))
                            .child("Scan a QR code"),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(color("--text-muted"))
                            .child(if enabled {
                                "Approve another Discord login by scanning or pasting its QR code."
                            } else {
                                "Enable LoginWithQR to scan a Remote Auth QR code."
                            }),
                    ),
            )
            .child(
                action_chip("lwq-settings-open", "Scan QR Code", enabled, !enabled).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.open_login_with_qr_modal(cx);
                    }),
                ),
            )
            .into_any_element()
    }

    pub(in crate::ui) fn open_login_with_qr_modal(&mut self, cx: &mut Context<Self>) {
        if !on() {
            return;
        }
        STATE.with(|s| {
            let mut st = s.borrow_mut();
            *st = QrUiState::default();
            st.phase = ModalPhase::Scan;
        });
        let ed = ensure_manual_editor(cx);
        ed.update(cx, |ed, _| ed.set_text(""));
        cx.notify();
    }

    fn close_qr_modal(&mut self, cx: &mut Context<Self>) {
        let cancel_tok = STATE.with(|s| {
            let mut st = s.borrow_mut();
            let cancel = if matches!(st.phase, ModalPhase::Verify) {
                st.handshake_token.take()
            } else {
                None
            };
            *st = QrUiState::default();
            cancel
        });
        if let Some(handshake) = cancel_tok {
            let _ = self.requests.send(Request::Rest {
                key: Some(RA_CANCEL_KEY.to_owned()),
                method: reqwest::Method::POST,
                route: "/users/@me/remote-auth/cancel".to_owned(),
                body: Some(json!({ "handshake_token": handshake })),
            });
        }
        cx.notify();
    }

    fn submit_ra_token(&mut self, token: String, cx: &mut Context<Self>) {
        STATE.with(|s| {
            let mut st = s.borrow_mut();
            st.loading = true;
            st.error = None;
        });
        let _ = self.requests.send(Request::Rest {
            key: Some(RA_START_KEY.to_owned()),
            method: reqwest::Method::POST,
            route: "/users/@me/remote-auth".to_owned(),
            body: Some(json!({ "fingerprint": token })),
        });
        cx.notify();
    }

    fn handle_qr_image_bytes(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        let preview = preview_from_bytes(bytes);
        match decode_qr_image_bytes(bytes) {
            Ok(Some(decoded)) => {
                if let Some(token) = extract_remote_auth_token(&decoded.data) {
                    STATE.with(|s| {
                        let mut st = s.borrow_mut();
                        if let Some((img, dims)) = preview {
                            st.preview_image = Some(img);
                            st.preview_dims = dims;
                        }
                        st.preview_loc = Some(decoded.location);
                    });
                    self.submit_ra_token(token, cx);
                } else {
                    STATE.with(|s| {
                        s.borrow_mut().error =
                            Some("That QR code is not a Discord login QR code.".to_owned());
                    });
                    cx.notify();
                }
            }
            Ok(None) => {
                STATE.with(|s| {
                    s.borrow_mut().error =
                        Some("Could not find a readable QR code in that image.".to_owned());
                });
                cx.notify();
            }
            Err(err) => {
                STATE.with(|s| {
                    s.borrow_mut().error = Some(err);
                });
                cx.notify();
            }
        }
    }

    fn handle_qr_clipboard_paste(&mut self, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else {
            STATE.with(|s| {
                s.borrow_mut().error = Some("Clipboard is empty.".to_owned());
            });
            cx.notify();
            return;
        };
        for entry in item.entries() {
            match entry {
                ClipboardEntry::Image(picture) => {
                    if let Ok(Some(decoded)) = decode_qr_image_bytes(&picture.bytes) {
                        if let Some(token) = extract_remote_auth_token(&decoded.data) {
                            if let Some((img, dims)) = preview_from_bytes(&picture.bytes) {
                                STATE.with(|s| {
                                    let mut st = s.borrow_mut();
                                    st.preview_image = Some(img);
                                    st.preview_dims = dims;
                                    st.preview_loc = Some(decoded.location);
                                });
                            }
                            self.submit_ra_token(token, cx);
                            return;
                        }
                    } else if let Ok(dyn_img) = image::load_from_memory(&picture.bytes) {
                        let rgba = dyn_img.to_rgba8();
                        if let Some(decoded) =
                            decode_qr_rgba(rgba.width(), rgba.height(), rgba.as_raw())
                            && let Some(token) = extract_remote_auth_token(&decoded.data)
                        {
                            self.submit_ra_token(token, cx);
                            return;
                        }
                    }
                    self.handle_qr_image_bytes(&picture.bytes, cx);
                    return;
                }
                ClipboardEntry::ExternalPaths(paths) => {
                    if let Some(first) = paths.paths().first()
                        && let Ok(bytes) = std::fs::read(first)
                    {
                        self.handle_qr_image_bytes(&bytes, cx);
                        return;
                    }
                }
                ClipboardEntry::String(txt) => {
                    let s_txt = txt.text();
                    if let Some(token) = extract_remote_auth_token(s_txt) {
                        self.submit_ra_token(token, cx);
                        return;
                    }
                }
            }
        }
        STATE.with(|s| {
            s.borrow_mut().error =
                Some("No QR image or Discord login link found in clipboard.".to_owned());
        });
        cx.notify();
    }

    pub(in crate::ui) fn login_with_qr_fetched(
        &mut self,
        key: &str,
        body: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        match key {
            RA_START_KEY => {
                let ok = body["ok"].as_bool() == Some(true);
                let handshake = body["body"]["handshake_token"].as_str().map(str::to_owned);
                STATE.with(|s| {
                    let mut st = s.borrow_mut();
                    st.loading = false;
                    st.preview_image = None;
                    st.preview_loc = None;
                    st.hold_started = None;
                    st.hold_progress = 0.0;
                    st.hold_sent = false;
                    if ok && let Some(tok) = handshake {
                        st.handshake_token = Some(tok);
                        st.phase = ModalPhase::Verify;
                    } else {
                        st.handshake_token = None;
                        st.phase = ModalPhase::NotFound;
                    }
                });
                cx.notify();
                true
            }
            RA_FINISH_KEY => {
                let ok = body["ok"].as_bool() == Some(true);
                STATE.with(|s| {
                    let mut st = s.borrow_mut();
                    st.loading = false;
                    st.hold_started = None;
                    st.phase = if ok {
                        ModalPhase::LoggedIn
                    } else {
                        ModalPhase::NotFound
                    };
                });
                cx.notify();
                true
            }
            RA_CANCEL_KEY => true,
            _ => false,
        }
    }

    fn start_hold_confirm(&mut self, cx: &mut Context<Self>) {
        let should_spawn = STATE.with(|s| {
            let mut st = s.borrow_mut();
            if st.phase != ModalPhase::Verify || st.loading || st.hold_started.is_some() {
                return false;
            }
            st.hold_started = Some(Instant::now());
            st.hold_progress = 0.0;
            st.hold_sent = false;
            true
        });
        if !should_spawn {
            return;
        }
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let outcome = this.update(cx, |root, cx| {
                    let (done, tok) = STATE.with(|s| {
                        let mut st = s.borrow_mut();
                        let Some(started) = st.hold_started else {
                            st.hold_progress = 0.0;
                            return (Some(false), None);
                        };
                        let elapsed = started.elapsed().as_millis() as f32;
                        let t = (elapsed / HOLD_DURATION_MS as f32).clamp(0.0, 1.0);
                        // EaseInOutSine matching VerifyModal.tsx
                        st.hold_progress = -(std::f32::consts::PI * t.min(1.0)).cos() * 0.5 + 0.5;
                        if elapsed >= HOLD_DURATION_MS as f32 && !st.hold_sent {
                            st.hold_sent = true;
                            st.loading = true;
                            return (Some(true), st.handshake_token.clone());
                        }
                        (None, None)
                    });
                    cx.notify();
                    if let (Some(true), Some(handshake)) = (done, tok) {
                        let _ = root.requests.send(Request::Rest {
                            key: Some(RA_FINISH_KEY.to_owned()),
                            method: reqwest::Method::POST,
                            route: "/users/@me/remote-auth/finish".to_owned(),
                            body: Some(json!({ "handshake_token": handshake })),
                        });
                        return true;
                    }
                    done.is_some()
                });
                if outcome.unwrap_or(true) {
                    break;
                }
            }
        })
        .detach();
    }

    fn stop_hold_confirm(&mut self, cx: &mut Context<Self>) {
        STATE.with(|s| {
            let mut st = s.borrow_mut();
            if !st.hold_sent {
                st.hold_started = None;
                st.hold_progress = 0.0;
            }
        });
        cx.notify();
    }

    pub(in crate::ui) fn login_with_qr_dialog(
        &self,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (phase, error, loading, preview, dims, hold_progress) = STATE.with(|s| {
            let st = s.borrow();
            (
                st.phase,
                st.error.clone(),
                st.loading,
                st.preview_image.clone(),
                st.preview_dims,
                st.hold_progress,
            )
        });
        if phase == ModalPhase::Closed {
            return None;
        }

        let card = match phase {
            ModalPhase::Closed => return None,
            ModalPhase::Scan => {
                let manual_ed = ensure_manual_editor(cx);
                plugin_modal::shell("login-with-qr-modal", 460.)
                    .child(plugin_modal::header(
                        "Scan QR Code",
                        None,
                        cx.listener(|this, _, _, cx| this.close_qr_modal(cx)),
                    ))
                    .child(
                        div()
                            .p(px(16.))
                            .flex()
                            .flex_col()
                            .gap(px(12.))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(color("--text-muted"))
                                    .child("Choose a screenshot/image containing a Discord login QR code, or paste an image/link from clipboard."),
                            )
                            .when_some(preview, |d, img_ref| {
                                d.child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .justify_center()
                                        .child(
                                            img(img_ref)
                                                .w(px(dims.0))
                                                .h(px(dims.1))
                                                .rounded(px(8.)),
                                        ),
                                )
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(
                                        action_chip("lwq-pick-file", "Choose Image", true, loading)
                                            .on_click(cx.listener(|_this, _, _, cx| {
                                                let rx = open_paths(
                                                    PathPromptOptions {
                                                        files: true,
                                                        directories: false,
                                                        multiple: false,
                                                        prompt: Some("Select QR code image".into()),
                                                    },
                                                    IMAGE_FILTERS,
                                                    cx,
                                                );
                                                cx.spawn(async move |this, cx| {
                                                    if let Ok(Ok(Some(paths))) = rx.await
                                                        && let Some(path) = paths.into_iter().next()
                                                        && let Ok(bytes) = std::fs::read(&path)
                                                    {
                                                        let _ = this.update(cx, |root, cx| {
                                                            root.handle_qr_image_bytes(&bytes, cx);
                                                        });
                                                    }
                                                })
                                                .detach();
                                            })),
                                    )
                                    .child(
                                        action_chip(
                                            "lwq-paste-clipboard",
                                            "Paste Clipboard",
                                            false,
                                            loading,
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.handle_qr_clipboard_paste(cx);
                                        })),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w(px(0.))
                                            .h(px(34.))
                                            .px(px(10.))
                                            .rounded(px(6.))
                                            .bg(color("--input-background-default"))
                                            .border_1()
                                            .border_color(color("--border-subtle"))
                                            .flex()
                                            .items_center()
                                            .child(manual_ed.clone()),
                                    )
                                    .child(
                                        action_chip("lwq-submit-url", "Verify Link", false, loading)
                                            .on_click(cx.listener(move |_this, _, _, cx| {
                                                let txt = manual_ed.read(cx).text().to_owned();
                                                if let Some(tok) = extract_remote_auth_token(&txt) {
                                                    _this.submit_ra_token(tok, cx);
                                                } else {
                                                    STATE.with(|s| {
                                                        s.borrow_mut().error = Some(
                                                            "Expected a https://discord.com/ra/<token> URL.".to_owned(),
                                                        );
                                                    });
                                                    cx.notify();
                                                }
                                            })),
                                    ),
                            )
                            .when_some(error, |d, msg| {
                                d.child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(color("--text-feedback-critical"))
                                        .child(msg),
                                )
                            }),
                    )
                    .child(plugin_modal::footer(vec![
                        action_chip("lwq-cancel-btn", "Close", false, false)
                            .on_click(cx.listener(|this, _, _, cx| this.close_qr_modal(cx)))
                            .into_any_element(),
                    ]))
            }
            ModalPhase::Verify => plugin_modal::shell("login-with-qr-verify", 440.)
                .child(plugin_modal::header(
                    "Verify Login",
                    None,
                    cx.listener(|this, _, _, cx| this.close_qr_modal(cx)),
                ))
                .child(
                    div()
                        .p(px(18.))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(12.))
                        .child(
                            div()
                                .text_size(px(16.))
                                .font_weight(FontWeight(700.))
                                .text_color(color("--text-strong"))
                                .child("Are you trying to log in?"),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .font_weight(FontWeight(600.))
                                .text_color(color("--text-feedback-critical"))
                                .child(
                                    "Never scan a login QR code from another user or application.",
                                ),
                        )
                        .child(
                            div()
                                .id("lwq-hold-confirm")
                                .w(px(260.))
                                .h(px(38.))
                                .relative()
                                .rounded(px(6.))
                                .overflow_hidden()
                                .bg(color("--status-danger"))
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(!loading, |d| d.cursor_pointer())
                                .child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .bottom_0()
                                        .left_0()
                                        .w(px(260.0 * hold_progress))
                                        .bg(rgba(0x00000044)),
                                )
                                .child(
                                    div()
                                        .relative()
                                        .text_size(px(13.))
                                        .font_weight(FontWeight(600.))
                                        .text_color(gpui::white())
                                        .child(if loading {
                                            "Confirming..."
                                        } else {
                                            "Hold to confirm login"
                                        }),
                                )
                                .on_mouse_down(
                                    gpui::MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        this.start_hold_confirm(cx);
                                    }),
                                )
                                .on_mouse_up(
                                    gpui::MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        this.stop_hold_confirm(cx);
                                    }),
                                )
                                .on_mouse_up_out(
                                    gpui::MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        this.stop_hold_confirm(cx);
                                    }),
                                ),
                        ),
                )
                .child(plugin_modal::footer(vec![
                    action_chip("lwq-verify-cancel", "Cancel", false, false)
                        .on_click(cx.listener(|this, _, _, cx| this.close_qr_modal(cx)))
                        .into_any_element(),
                ])),
            ModalPhase::LoggedIn => plugin_modal::shell("login-with-qr-success", 420.)
                .child(plugin_modal::header(
                    "Verify Login",
                    None,
                    cx.listener(|this, _, _, cx| this.close_qr_modal(cx)),
                ))
                .child(
                    div()
                        .p(px(18.))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_size(px(16.))
                                .font_weight(FontWeight(700.))
                                .text_color(color("--status-positive"))
                                .child("You're in!"),
                        )
                        .child(
                            div()
                                .text_size(px(13.))
                                .text_color(color("--text-default"))
                                .child("Successfully logged into the other device."),
                        ),
                )
                .child(plugin_modal::footer(vec![
                    action_chip("lwq-done-btn", "Okay", true, false)
                        .on_click(cx.listener(|this, _, _, cx| this.close_qr_modal(cx)))
                        .into_any_element(),
                ])),
            ModalPhase::NotFound => plugin_modal::shell("login-with-qr-notfound", 420.)
                .child(plugin_modal::header(
                    "Verify Login",
                    None,
                    cx.listener(|this, _, _, cx| this.close_qr_modal(cx)),
                ))
                .child(
                    div()
                        .p(px(18.))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_size(px(16.))
                                .font_weight(FontWeight(700.))
                                .text_color(color("--text-feedback-critical"))
                                .child("QR Code Not Found"),
                        )
                        .child(
                            div()
                                .text_size(px(13.))
                                .text_color(color("--text-default"))
                                .child(
                                    "The QR code has expired or is invalid. Try scanning again.",
                                ),
                        ),
                )
                .child(plugin_modal::footer(vec![
                    action_chip("lwq-nf-close", "Close", false, false)
                        .on_click(cx.listener(|this, _, _, cx| this.close_qr_modal(cx)))
                        .into_any_element(),
                ])),
        };

        let _ = window;
        Some(plugin_modal::backdrop(
            "login-with-qr-backdrop",
            card,
            cx.listener(|this, _, _, cx| {
                this.close_qr_modal(cx);
            }),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_enable_and_reset_default_closed() {
        let mut s = crate::plugins::State::default();
        assert!(!s.is_on(ID));
        s.set_enabled(ID, true);
        assert!(s.is_on(ID));
        assert!(has_qr_phase_closed());
    }

    fn has_qr_phase_closed() -> bool {
        STATE.with(|s| s.borrow().phase == ModalPhase::Closed)
    }
}
