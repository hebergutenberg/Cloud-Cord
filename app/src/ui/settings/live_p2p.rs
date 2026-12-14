//! Settings -> Cloud Cord Live (P2P) page:
//! Direct internet-wide P2P screen sharing powered by `n0-computer/iroh` (QUIC + UDP hole-punching +
//! E2E encrypted relay fallback) — no VPN, no port forwarding, single temporary room ticket.

use super::client_theme::solid;
use super::{ButtonKind, button, color, divider};
use crate::editor::Editor;
use crate::ui::{MONO, Root, editor_style};
use gpui::{
    AnyElement, AppContext as _, ClipboardItem, Context, Entity, FontWeight, Image, ImageFormat,
    InteractiveElement, IntoElement, ObjectFit, ParentElement, StatefulInteractiveElement, Styled,
    StyledImage as _, div, img, px,
};
use image::{DynamicImage, RgbaImage, codecs::jpeg::JpegEncoder};
use std::cell::RefCell;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;
use tokio::sync::{oneshot, watch};

#[derive(Clone)]
struct LiveP2pStatus {
    active: bool,
    role: &'static str,
    state: String,
    ticket: String,
    last_error: Option<String>,
    frames_sent: u64,
    frames_received: u64,
    latest_frame: Option<Arc<Image>>,
}

impl Default for LiveP2pStatus {
    fn default() -> Self {
        Self {
            active: false,
            role: "Inativo",
            state: "Nenhuma sala P2P ativa.".to_string(),
            ticket: String::new(),
            last_error: None,
            frames_sent: 0,
            frames_received: 0,
            latest_frame: None,
        }
    }
}

struct LiveP2pUiState {
    join_ticket_editor: Option<Entity<Editor>>,
    status: Arc<Mutex<LiveP2pStatus>>,
    shutdown_tx: Option<oneshot::Sender<()>>,
    capture_running: Arc<AtomicBool>,
    copied_notice: Option<String>,
    poller_running: bool,
}

impl Default for LiveP2pUiState {
    fn default() -> Self {
        Self {
            join_ticket_editor: None,
            status: Arc::new(Mutex::new(LiveP2pStatus::default())),
            shutdown_tx: None,
            capture_running: Arc::new(AtomicBool::new(false)),
            copied_notice: None,
            poller_running: false,
        }
    }
}

thread_local! {
    static LIVE_P2P_STATE: RefCell<LiveP2pUiState> = RefCell::new(LiveP2pUiState::default());
}

fn encode_picture_jpeg(pic: &dc_media::Picture) -> Option<Vec<u8>> {
    let rgba = pic.to_rgba()?;
    let img_buf = RgbaImage::from_raw(pic.width, pic.height, rgba)?;
    let rgb = DynamicImage::ImageRgba8(img_buf).to_rgb8();
    let mut out = Vec::with_capacity(64 * 1024);
    JpegEncoder::new_with_quality(&mut out, 72)
        .encode_image(&rgb)
        .ok()?;
    Some(out)
}

fn stop_live_room() {
    LIVE_P2P_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        st.capture_running.store(false, Ordering::Release);
        if let Some(tx) = st.shutdown_tx.take() {
            let _ = tx.send(());
        }
        if let Ok(mut status) = st.status.lock() {
            *status = LiveP2pStatus::default();
        }
        st.copied_notice = None;
    });
}

fn ensure_ui_poller(cx: &mut Context<Root>) {
    let should_start = LIVE_P2P_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        if st.poller_running {
            false
        } else {
            st.poller_running = true;
            true
        }
    });
    if !should_start {
        return;
    }
    cx.spawn(async move |this, cx| {
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(120))
                .await;
            let active = LIVE_P2P_STATE.with(|cell| {
                cell.borrow()
                    .status
                    .lock()
                    .map(|s| s.active)
                    .unwrap_or(false)
            });
            let updated = this.update(cx, |_, cx| cx.notify());
            if updated.is_err() || !active {
                LIVE_P2P_STATE.with(|cell| {
                    cell.borrow_mut().poller_running = false;
                });
                break;
            }
        }
    })
    .detach();
}

fn start_iroh_host_room(cx: &mut Context<Root>) {
    stop_live_room();
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let (frames_tx, frames_rx) = watch::channel::<Option<Arc<Vec<u8>>>>(None);
    let capture_running = Arc::new(AtomicBool::new(true));

    let status = LIVE_P2P_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        st.shutdown_tx = Some(shutdown_tx);
        st.capture_running = capture_running.clone();
        if let Ok(mut s) = st.status.lock() {
            s.active = true;
            s.role = "Host (P2P Internet / Sem VPN)";
            s.state =
                "Gerando ticket temporário criptografado (QUIC / NAT Traversal)...".to_string();
            s.last_error = None;
            s.frames_sent = 0;
            s.frames_received = 0;
            s.latest_frame = None;
        }
        st.status.clone()
    });

    ensure_ui_poller(cx);

    // Spawn lightweight screen capture thread pushing JPEG frames to the Iroh QUIC stream.
    let status_cap = status.clone();
    let running_cap = capture_running.clone();
    std::thread::Builder::new()
        .name("cloudcord-live-p2p-capture".into())
        .spawn(move || {
            let source_id = dc_media::screen::sources()
                .ok()
                .and_then(|list| list.into_iter().next())
                .map(|s| s.id);
            let Some(source_id) = source_id else {
                if let Ok(mut s) = status_cap.lock() {
                    s.last_error = Some("Nenhuma tela encontrada para captura P2P.".to_string());
                }
                return;
            };
            while running_cap.load(Ordering::Acquire) {
                if let Ok(pic) = dc_media::screen::thumbnail(&source_id, 1280, 720)
                    && let Some(jpeg) = encode_picture_jpeg(&pic)
                {
                    let _ = frames_tx.send(Some(Arc::new(jpeg)));
                    if let Ok(mut s) = status_cap.lock() {
                        s.frames_sent += 1;
                    }
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        })
        .ok();

    std::thread::Builder::new()
        .name("cloudcord-live-iroh-host".into())
        .spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                capture_running.store(false, Ordering::Release);
                if let Ok(mut s) = status.lock() {
                    s.active = false;
                    s.last_error = Some("Falha ao iniciar runtime P2P.".to_string());
                }
                return;
            };
            rt.block_on(async move {
                let (endpoint, ticket) = match cloudcord_live::iroh_transport::bind_host().await {
                    Ok(v) => v,
                    Err(err) => {
                        capture_running.store(false, Ordering::Release);
                        if let Ok(mut s) = status.lock() {
                            s.active = false;
                            s.role = "Inativo";
                            s.last_error = Some(err);
                            s.state = "Falha ao criar sala P2P.".to_string();
                        }
                        return;
                    }
                };
                if let Ok(mut s) = status.lock() {
                    s.active = true;
                    s.ticket = ticket;
                    s.state = "Sala P2P pronta e capturando sua tela! Envie o Ticket Temporário abaixo ao seu amigo.".to_string();
                }
                let status_cb = status.clone();
                cloudcord_live::iroh_transport::serve_host(
                    endpoint,
                    frames_rx,
                    shutdown_rx,
                    move |msg| {
                        if let Ok(mut s) = status_cb.lock() {
                            s.state = msg;
                        }
                    },
                )
                .await;
                capture_running.store(false, Ordering::Release);
                if let Ok(mut s) = status.lock() {
                    s.active = false;
                    s.role = "Inativo";
                    s.ticket.clear();
                    s.state = "Sala P2P encerrada (ticket destruído).".to_string();
                }
            });
        })
        .ok();
}

fn start_iroh_join_room(ticket: String, cx: &mut Context<Root>) {
    stop_live_room();
    let ticket = ticket.trim().to_string();
    if let Err(err) = cloudcord_live::iroh_transport::decode_ticket(&ticket) {
        LIVE_P2P_STATE.with(|cell| {
            let st = cell.borrow();
            if let Ok(mut s) = st.status.lock() {
                s.active = false;
                s.last_error = Some(err);
            }
        });
        return;
    }

    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let status = LIVE_P2P_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        st.shutdown_tx = Some(shutdown_tx);
        if let Ok(mut s) = st.status.lock() {
            s.active = true;
            s.role = "Convidado (P2P Internet / Sem VPN)";
            s.ticket = ticket.clone();
            s.state = "Conectando ao Host via P2P direto (QUIC)...".to_string();
            s.last_error = None;
            s.frames_sent = 0;
            s.frames_received = 0;
            s.latest_frame = None;
        }
        st.status.clone()
    });

    ensure_ui_poller(cx);

    std::thread::Builder::new()
        .name("cloudcord-live-iroh-guest".into())
        .spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            rt.block_on(async move {
                let status_cb = status.clone();
                let status_frame = status.clone();
                if let Err(err) = cloudcord_live::iroh_transport::connect_guest(
                    &ticket,
                    shutdown_rx,
                    move |msg| {
                        if let Ok(mut s) = status_cb.lock() {
                            s.state = msg;
                        }
                    },
                    move |jpeg_bytes| {
                        let frame = Arc::new(Image::from_bytes(ImageFormat::Jpeg, jpeg_bytes));
                        if let Ok(mut s) = status_frame.lock() {
                            s.frames_received += 1;
                            s.latest_frame = Some(frame);
                            s.state = format!(
                                "Assistindo tela ao vivo via P2P criptografado ({} frames recebidos).",
                                s.frames_received
                            );
                        }
                    },
                )
                .await
                {
                    if let Ok(mut s) = status.lock() {
                        s.active = false;
                        s.role = "Inativo";
                        s.last_error = Some(err);
                        s.state = "Não foi possível conectar ao Host P2P.".to_string();
                    }
                    return;
                }
                if let Ok(mut s) = status.lock() {
                    s.active = false;
                    s.role = "Inativo";
                    s.latest_frame = None;
                    s.state = "Desconectado da sala P2P.".to_string();
                }
            });
        })
        .ok();
}

impl Root {
    pub(super) fn live_p2p_page(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let (ticket_editor, status, copied_notice) = LIVE_P2P_STATE.with(|cell| {
            let mut st = cell.borrow_mut();
            let ed = st
                .join_ticket_editor
                .get_or_insert_with(|| {
                    cx.new(|cx| {
                        let mut e = Editor::new(editor_style(), cx);
                        e.set_single_line(true);
                        e.set_placeholder(
                            "Cole o Ticket Temporário do Host (cc-p2p-...)".to_string(),
                        );
                        e
                    })
                })
                .clone();
            let snap = st.status.lock().map(|s| s.clone()).unwrap_or_default();
            (ed, snap, st.copied_notice.clone())
        });

        let ticket_for_join = ticket_editor.clone();

        let mut col = div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .w_full()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(px(16.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(color("--text-default"))
                            .child("Cloud Cord Live (P2P Direto — Sem VPN)"),
                    )
                    .child(
                        div()
                            .text_size(px(13.0))
                            .text_color(color("--text-muted"))
                            .child("Compartilhamento de tela ponto-a-ponto pela internet usando Iroh (QUIC + UDP hole-punching + fallback E2E). Não precisa instalar VPN nem abrir portas no roteador: basta gerar um Ticket Temporário e compartilhar com seu amigo."),
                    ),
            )
            .child(divider());

        let mut status_card = div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .p(px(14.0))
            .rounded(px(8.0))
            .bg(solid("--background-base-lower"))
            .border_1()
            .border_color(color("--border-subtle"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(14.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(color("--text-default"))
                            .child(format!("Status: {}", status.role)),
                    )
                    .child(
                        div()
                            .px(px(8.0))
                            .py(px(2.0))
                            .rounded(px(4.0))
                            .bg(if status.active {
                                color("--status-positive")
                            } else {
                                solid("--background-surface-highest")
                            })
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(color("--text-default"))
                            .child(if status.active { "ONLINE P2P" } else { "OFFLINE" }),
                    ),
            )
            .child(
                div()
                    .text_size(px(13.0))
                    .text_color(color("--text-muted"))
                    .child(status.state.clone()),
            );

        if let Some(err) = &status.last_error {
            status_card = status_card.child(
                div()
                    .text_size(px(12.0))
                    .text_color(color("--status-danger"))
                    .child(err.clone()),
            );
        }

        if let Some(notice) = copied_notice {
            status_card = status_card.child(
                div()
                    .text_size(px(12.0))
                    .text_color(color("--status-positive"))
                    .child(notice),
            );
        }

        if status.active && !status.ticket.is_empty() {
            let ticket_copy = status.ticket.clone();
            let preview = if status.ticket.len() > 64 {
                format!("{}...", &status.ticket[..64])
            } else {
                status.ticket.clone()
            };
            status_card = status_card.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .pt(px(4.0))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(color("--text-muted"))
                            .child("TICKET TEMPORÁRIO DA SALA (VÁLIDO ENQUANTO ESTIVER ABERTA)"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex_1()
                                    .px(px(10.0))
                                    .py(px(6.0))
                                    .rounded(px(6.0))
                                    .bg(solid("--background-base-lowest"))
                                    .font_family(MONO)
                                    .text_size(px(11.0))
                                    .text_color(color("--text-default"))
                                    .child(preview),
                            )
                            .child(
                                div()
                                    .id("live-p2p-copy-ticket-wrap")
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            ticket_copy.clone(),
                                        ));
                                        LIVE_P2P_STATE.with(|c| {
                                            c.borrow_mut().copied_notice = Some(
                                                "Ticket Temporário copiado! Envie para o seu amigo colar abaixo."
                                                    .to_string(),
                                            );
                                        });
                                        cx.notify();
                                    }))
                                    .child(button(
                                        "live-p2p-copy-ticket",
                                        "Copiar Ticket",
                                        ButtonKind::Primary,
                                    )),
                            ),
                    ),
            );
        }

        col = col.child(status_card);

        // Live video viewer when receiving frames from the Host.
        if let Some(frame) = status.latest_frame.clone() {
            col = col.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .p(px(10.0))
                    .rounded(px(8.0))
                    .bg(solid("--background-base-lowest"))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(color("--text-default"))
                            .child("Transmissão de Tela ao Vivo (P2P Direto)"),
                    )
                    .child(
                        img(frame)
                            .w_full()
                            .h(px(360.0))
                            .object_fit(ObjectFit::Contain)
                            .rounded(px(6.0)),
                    ),
            );
        }

        col = col.child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    div()
                        .id("live-p2p-host-wrap")
                        .on_click(cx.listener(|_, _, _, cx| {
                            start_iroh_host_room(cx);
                            cx.notify();
                        }))
                        .child(button(
                            "live-p2p-host",
                            "Criar Sala P2P (Transmitir Tela)",
                            ButtonKind::Primary,
                        )),
                )
                .child(
                    div()
                        .id("live-p2p-stop-wrap")
                        .on_click(cx.listener(|_, _, _, cx| {
                            stop_live_room();
                            cx.notify();
                        }))
                        .child(button(
                            "live-p2p-stop",
                            "Encerrar Sala P2P",
                            ButtonKind::Secondary,
                        )),
                ),
        );

        col = col.child(divider()).child(
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .p(px(14.0))
                .rounded(px(8.0))
                .bg(solid("--background-base-lower"))
                .border_1()
                .border_color(color("--border-subtle"))
                .child(
                    div()
                        .text_size(px(14.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color("--text-default"))
                        .child("Assistir uma Sala P2P"),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(color("--text-muted"))
                                .child("Ticket Temporário do Host"),
                        )
                        .child(
                            div()
                                .px(px(10.0))
                                .py(px(6.0))
                                .rounded(px(6.0))
                                .bg(solid("--background-base-lowest"))
                                .border_1()
                                .border_color(color("--border-subtle"))
                                .child(ticket_editor.clone()),
                        ),
                )
                .child(
                    div().pt(px(4.0)).child(
                        div()
                            .id("live-p2p-join-wrap")
                            .on_click(cx.listener(move |_, _, _, cx| {
                                let ticket = ticket_for_join.read(cx).text().to_string();
                                start_iroh_join_room(ticket, cx);
                                cx.notify();
                            }))
                            .child(button(
                                "live-p2p-join",
                                "Conectar e Assistir Tela P2P",
                                ButtonKind::Primary,
                            )),
                    ),
                ),
        );

        vec![col.into_any_element()]
    }
}
