//! Settings -> Cloud Cord Live (P2P) page:
//! Direct internet-wide P2P screen sharing powered by `n0-computer/iroh` (QUIC + UDP hole-punching +
//! E2E encrypted relay fallback) with native H.264 (30/60 FPS) encoding and decoding via `dc-media`
//! — inspired by TailRemote's low-latency architecture, without needing Tailscale or any VPN.

use super::client_theme::solid;
use super::{ButtonKind, button, color, divider};
use crate::editor::Editor;
use crate::ui::{MONO, Root, editor_style};
use cloudcord_live::iroh_transport::{MediaKind, MediaPacket};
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
use tokio::sync::{mpsc, oneshot};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum QualityPreset {
    #[default]
    P720F30,
    P720F60,
    P1080F60,
}

impl QualityPreset {
    const ALL: &'static [Self] = &[Self::P720F30, Self::P720F60, Self::P1080F60];

    fn label(self) -> &'static str {
        match self {
            Self::P720F30 => "720p · 30 FPS",
            Self::P720F60 => "720p · 60 FPS",
            Self::P1080F60 => "1080p · 60 FPS",
        }
    }

    fn dims_fps_bitrate(self) -> (u32, u32, u32, u32) {
        match self {
            Self::P720F30 => (1280, 720, 30, 3_500_000),
            Self::P720F60 => (1280, 720, 60, 5_000_000),
            Self::P1080F60 => (1920, 1080, 60, 6_000_000),
        }
    }
}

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
    preset: QualityPreset,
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
            preset: QualityPreset::P720F30,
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

fn picture_to_gpui_image(pic: &dc_media::Picture) -> Option<Arc<Image>> {
    let rgba = pic.to_rgba()?;
    let img_buf = RgbaImage::from_raw(pic.width, pic.height, rgba)?;
    let rgb = DynamicImage::ImageRgba8(img_buf).to_rgb8();
    let mut out = Vec::with_capacity(64 * 1024);
    JpegEncoder::new_with_quality(&mut out, 82)
        .encode_image(&rgb)
        .ok()?;
    Some(Arc::new(Image::from_bytes(ImageFormat::Jpeg, out)))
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
                .timer(Duration::from_millis(33))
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
    let (media_tx, media_rx) = mpsc::channel::<MediaPacket>(16);
    let capture_running = Arc::new(AtomicBool::new(true));
    let keyframe_req = Arc::new(AtomicBool::new(false));

    let (preset, status) = LIVE_P2P_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        st.shutdown_tx = Some(shutdown_tx);
        st.capture_running = capture_running.clone();
        if let Ok(mut s) = st.status.lock() {
            s.active = true;
            s.role = "Host (H.264 P2P · Sem VPN)";
            s.state =
                "Gerando ticket temporário criptografado (QUIC / NAT Traversal)...".to_string();
            s.last_error = None;
            s.frames_sent = 0;
            s.frames_received = 0;
            s.latest_frame = None;
        }
        (st.preset, st.status.clone())
    });

    ensure_ui_poller(cx);

    // Native H.264 screen capture worker (30/60 FPS) pushing encoded access units over Iroh QUIC.
    let status_cap = status.clone();
    let running_cap = capture_running.clone();
    let keyframe_cap = keyframe_req.clone();
    std::thread::Builder::new()
        .name("cloudcord-live-p2p-h264".into())
        .spawn(move || {
            let source = dc_media::screen::sources()
                .ok()
                .and_then(|list| list.into_iter().next());
            let Some(source) = source else {
                if let Ok(mut s) = status_cap.lock() {
                    s.last_error = Some("Nenhuma tela encontrada para captura P2P.".to_string());
                }
                return;
            };

            let (width, height, fps, bitrate) = preset.dims_fps_bitrate();
            let settings = dc_media::screen::Settings {
                source: source.id,
                width,
                height,
                fps,
                bitrate,
                cursor: true,
                audio: false,
                max_resolution: Some((width, height)),
                codec: dc_media::VideoCodec::H264,
                overrides: dc_media::screen::Overrides::default(),
            };

            let tx_video = media_tx.clone();
            let st_video = status_cap.clone();
            let worker = match dc_media::screen::Worker::start(
                settings,
                move |frame| {
                    if frame.codec == dc_media::VideoCodec::H264 {
                        let _ = tx_video.try_send(MediaPacket {
                            kind: MediaKind::H264,
                            data: frame.data,
                        });
                        if let Ok(mut s) = st_video.lock() {
                            s.frames_sent += 1;
                        }
                    }
                },
                |_audio_chunk| {},
            ) {
                Ok(w) => w,
                Err(err) => {
                    if let Ok(mut s) = status_cap.lock() {
                        s.last_error = Some(format!("Erro ao iniciar captura H.264: {err}"));
                    }
                    return;
                }
            };

            while running_cap.load(Ordering::Acquire) {
                if keyframe_cap.swap(false, Ordering::AcqRel) {
                    worker.force_keyframe();
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            drop(worker);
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
                    s.state = format!(
                        "Sala P2P pronta ({} H.264)! Envie o Ticket Temporário abaixo ao seu amigo.",
                        preset.label()
                    );
                }
                let status_cb = status.clone();
                let kf_cb = keyframe_req.clone();
                cloudcord_live::iroh_transport::serve_host(
                    endpoint,
                    media_rx,
                    shutdown_rx,
                    move |msg| {
                        if let Ok(mut s) = status_cb.lock() {
                            s.state = msg;
                        }
                    },
                    move || {
                        kf_cb.store(true, Ordering::Release);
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
            s.role = "Convidado (H.264 P2P · Sem VPN)";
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
                let mut h264_decoder = dc_media::decode::Decoder::new().ok();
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
                    move |pkt| match pkt.kind {
                        MediaKind::H264 => {
                            if let Some(dec) = h264_decoder.as_mut()
                                && let Ok(Some(pic)) = dec.decode(&pkt.data)
                                && let Some(frame) = picture_to_gpui_image(&pic)
                                && let Ok(mut s) = status_frame.lock()
                            {
                                s.frames_received += 1;
                                s.latest_frame = Some(frame);
                                s.state = format!(
                                    "Assistindo tela H.264 ao vivo via P2P ({}x{} · {} frames).",
                                    pic.width, pic.height, s.frames_received
                                );
                            }
                        }
                        MediaKind::Jpeg => {
                            let frame = Arc::new(Image::from_bytes(ImageFormat::Jpeg, pkt.data));
                            if let Ok(mut s) = status_frame.lock() {
                                s.frames_received += 1;
                                s.latest_frame = Some(frame);
                            }
                        }
                        MediaKind::Opus => {}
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
        let (preset, ticket_editor, status, copied_notice) = LIVE_P2P_STATE.with(|cell| {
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
            (st.preset, ed, snap, st.copied_notice.clone())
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
                            .child("Cloud Cord Live (H.264 P2P Direto — Sem VPN)"),
                    )
                    .child(
                        div()
                            .text_size(px(13.0))
                            .text_color(color("--text-muted"))
                            .child("Compartilhamento de tela H.264 em 30/60 FPS pela internet usando Iroh (QUIC + UDP hole-punching + fallback E2E). Sem VPN, sem abrir portas no roteador: basta gerar o Ticket Temporário e enviar ao seu amigo."),
                    ),
            )
            .child(divider());

        // Quality selector row
        let mut quality_row = div().flex().items_center().gap(px(8.0)).child(
            div()
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(color("--text-muted"))
                .child("Qualidade:"),
        );
        for option in QualityPreset::ALL {
            let opt = *option;
            let selected = opt == preset;
            quality_row = quality_row.child(
                div()
                    .id(("live-p2p-preset", opt as usize))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        LIVE_P2P_STATE.with(|c| c.borrow_mut().preset = opt);
                        cx.notify();
                    }))
                    .child(button(
                        ("live-p2p-preset-btn", opt as usize),
                        opt.label(),
                        if selected {
                            ButtonKind::Primary
                        } else {
                            ButtonKind::Secondary
                        },
                    )),
            );
        }
        col = col.child(quality_row);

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

        // Live video viewer when receiving decoded H.264 frames from the Host.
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
                            .child("Transmissão de Tela H.264 ao Vivo (P2P Direto)"),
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
