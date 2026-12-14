//! Peer-to-peer file transfer over the room's reliable WebRTC data channel.
//!
//! Files are never sent through Discord or a storage relay. The receiver must
//! accept an offer and choose a destination before the first data chunk arrives.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::fs::{self, File};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{mpsc, watch};
use tokio::time::{Duration, Instant};
use webrtc::data_channel::{DataChannel, DataChannelEvent};

pub const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const PROTOCOL_VERSION: u8 = 1;
pub(crate) const DATA_CHANNEL_LABEL: &str = "cloudcord-file-transfer-v1";
const MAX_CONTROL_BYTES: usize = 4096;
const MAX_DATA_CHANNEL_MESSAGE_BYTES: usize = 16 * 1024;
const CHUNK_HEADER_BYTES: usize = 26;
const CHUNK_BYTES: usize = 12 * 1024;
const CHUNK_KIND: u8 = 0xCC;
const OFFER_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const RECEIVE_IDLE_TIMEOUT: Duration = Duration::from_secs(2 * 60);
const COMPLETE_TIMEOUT: Duration = Duration::from_secs(60);
const FILE_IO_TIMEOUT: Duration = Duration::from_secs(30);
const CHANNEL_SEND_TIMEOUT: Duration = Duration::from_secs(30);
const CONTROL_SEND_TIMEOUT: Duration = Duration::from_secs(10);
const TIMEOUT_CHECK_INTERVAL: Duration = Duration::from_secs(5);

fn send_progress(events: &mpsc::Sender<Event>, event: Event) -> Result<(), String> {
    // Progress may be dropped; blocking here would stall reads and cancellation.
    match events.try_send(event) {
        Ok(()) | Err(mpsc::error::TrySendError::Full(_)) => Ok(()),
        Err(mpsc::error::TrySendError::Closed(_)) => Err("A interface de transferência foi encerrada.".into()),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TransferId([u8; 16]);

impl TransferId {
    fn random() -> Result<Self, String> {
        let mut id = [0; 16];
        getrandom::fill(&mut id).map_err(|_| "Não foi possível criar o identificador da transferência.".to_owned())?;
        Ok(Self(id))
    }

    fn parse(value: &str) -> Option<Self> {
        if value.len() != 32 || !value.is_ascii() {
            return None;
        }
        let mut id = [0; 16];
        for (index, pair) in value.as_bytes().chunks_exact(2).enumerate() {
            id[index] = (hex_digit(pair[0])? << 4) | hex_digit(pair[1])?;
        }
        Some(Self(id))
    }

    fn hex(self) -> String {
        hex_encode(&self.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Sending,
    Receiving,
}

pub enum Command {
    SendFile { path: PathBuf },
    Accept { id: TransferId, destination: PathBuf },
    Reject { id: TransferId },
    Cancel { id: TransferId },
}

pub enum Event {
    Ready,
    Closed,
    Offer { id: TransferId, name: String, size: u64 },
    AwaitingAcceptance { id: TransferId, name: String, size: u64 },
    Progress { id: TransferId, name: String, direction: Direction, transferred: u64, total: u64 },
    AwaitingConfirmation { id: TransferId, name: String },
    Completed { id: TransferId, name: String },
    Rejected { id: TransferId, name: String },
    Failed { id: Option<TransferId>, name: Option<String>, message: String },
    Cancelled { id: TransferId, name: String },
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum WireMessage {
    Offer { version: u8, id: String, name: String, size: u64 },
    Accept { version: u8, id: String },
    Reject { version: u8, id: String, code: RejectCode },
    Finish { version: u8, id: String, size: u64, chunks: u64, sha256: String },
    Complete { version: u8, id: String },
    Cancel { version: u8, id: String },
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum RejectCode {
    Busy,
    Declined,
    TooLarge,
    InvalidOffer,
    DestinationUnavailable,
}

enum Active {
    IncomingOffer { id: TransferId, name: String, total: u64, expires_at: Instant },
    Receiving(ReceivingFile),
    OutgoingWaiting {
        id: TransferId,
        name: String,
        total: u64,
        file: File,
        expires_at: Instant,
    },
    OutgoingSending {
        id: TransferId,
        name: String,
        total: u64,
        cancel: watch::Sender<bool>,
        task: tokio::task::JoinHandle<()>,
        completion_received: bool,
    },
    OutgoingAwaitingComplete { id: TransferId, name: String, expires_at: Instant },
}

struct ReceivingFile {
    id: TransferId,
    name: String,
    total: u64,
    received: u64,
    next_sequence: u64,
    chunks: u64,
    digest: Sha256,
    file: File,
    destination: PathBuf,
    temporary: tempfile::TempPath,
    last_activity: Instant,
}

async fn create_transfer_temp(parent: PathBuf) -> Result<(File, tempfile::TempPath), String> {
    let (file, path) = tokio::task::spawn_blocking(move || {
        tempfile::Builder::new()
            .prefix(".cloudcord-transfer-")
            .suffix(".part")
            .tempfile_in(parent)
            .map(|file| file.into_parts())
    })
    .await
    .map_err(|_| "A criação do arquivo temporário foi interrompida.".to_owned())?
    .map_err(|_| "Não foi possível criar um arquivo temporário na pasta escolhida.".to_owned())?;
    Ok((File::from_std(file), path))
}

async fn persist_temp_noclobber(temp: tempfile::TempPath, destination: PathBuf) -> std::io::Result<()> {
    // Keep the platform-specific no-replace operation behind tempfile's safe API.
    tokio::task::spawn_blocking(move || temp.persist_noclobber(destination).map_err(|error| error.error))
        .await
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::Other, error.to_string()))?
}

async fn probe_noclobber_publish(parent: &Path) -> Result<(), String> {
    // Exercise the same publication path before asking the peer to send bytes.
    let (file, temp) = create_transfer_temp(parent.to_path_buf()).await?;
    drop(file);
    let probe = parent.join(format!(".cloudcord-transfer-{}.probe", TransferId::random()?.hex()));
    persist_temp_noclobber(temp, probe.clone())
        .await
        .map_err(|_| "A pasta escolhida não permite publicar arquivos sem sobrescrever destinos existentes.".to_owned())?;
    if fs::remove_file(&probe).await.is_err() {
        let _ = fs::remove_file(&probe).await;
        return Err("Não foi possível limpar o arquivo temporário de verificação.".into());
    }
    Ok(())
}

async fn prepare_destination(destination: PathBuf, id: TransferId) -> Result<ReceivingFile, String> {
    if destination.file_name().is_none() {
        return Err("Escolha um nome de arquivo válido para salvar a transferência.".into());
    }
    match fs::symlink_metadata(&destination).await {
        Ok(_) => return Err("O destino já existe. Escolha outro nome para não sobrescrever arquivos.".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err("Não foi possível verificar o destino escolhido.".into()),
    }
    let parent = destination.parent().filter(|path| !path.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    let parent_metadata = fs::metadata(parent).await.map_err(|_| "A pasta escolhida não está disponível.".to_owned())?;
    if !parent_metadata.is_dir() {
        return Err("A pasta escolhida não está disponível.".into());
    }
    probe_noclobber_publish(parent).await?;
    let (file, temporary) = create_transfer_temp(parent.to_path_buf()).await?;
    Ok(ReceivingFile {
        id,
        name: destination.file_name().unwrap_or_default().to_string_lossy().into_owned(),
        total: 0,
        received: 0,
        next_sequence: 0,
        chunks: 0,
        digest: Sha256::new(),
        file,
        destination,
        temporary,
        last_activity: Instant::now(),
    })
}

pub async fn run(
    channel: Arc<dyn DataChannel>,
    mut commands: mpsc::Receiver<Command>,
    events: mpsc::Sender<Event>,
) {
    let (worker_tx, mut worker_rx) = mpsc::channel::<(TransferId, Result<(), String>)>(1);
    let mut active: Option<Active> = None;
    let mut opened = false;
    let mut last_progress = 0_u64;
    let mut timeout_check = tokio::time::interval(TIMEOUT_CHECK_INTERVAL);
    timeout_check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    timeout_check.tick().await;

    loop {
        tokio::select! {
            _ = timeout_check.tick() => {
                expire_active_if_needed(&mut active, &channel, &events, &mut last_progress).await;
            }
            event = channel.poll() => match event {
                Some(DataChannelEvent::OnOpen) => {
                    opened = true;
                    let _ = events.send(Event::Ready).await;
                }
                Some(DataChannelEvent::OnMessage(message)) => {
                    let parsed_wire = if message.is_string && message.data.len() <= MAX_CONTROL_BYTES {
                        serde_json::from_slice::<WireMessage>(&message.data).ok()
                    } else {
                        None
                    };
                    let expired = expire_active_if_needed(&mut active, &channel, &events, &mut last_progress).await;
                    if expired {
                        let stale_control = parsed_wire.is_some()
                            && !matches!(parsed_wire.as_ref(), Some(WireMessage::Offer { .. }));
                        if !message.is_string || stale_control {
                            continue;
                        }
                    }
                    let result = if message.data.len() > MAX_DATA_CHANNEL_MESSAGE_BYTES {
                        Err("A outra ponta enviou uma mensagem acima do limite do canal.".to_owned())
                    } else if message.is_string {
                        if message.data.len() > MAX_CONTROL_BYTES {
                            let _ = events.send(Event::Failed {
                                id: active.as_ref().and_then(Active::id),
                                name: active.as_ref().and_then(Active::name).map(str::to_owned),
                                message: "O controle da transferência excedeu o limite permitido.".into(),
                            }).await;
                            let _ = channel.close().await;
                            break;
                        }
                        let wire = parsed_wire.ok_or_else(|| "O protocolo da transferência recebeu uma mensagem inválida.".to_owned());
                        match wire {
                            Ok(wire) => handle_wire(wire, &channel, &events, &worker_tx, &mut active).await,
                            Err(error) => Err(error),
                        }
                    } else {
                        handle_chunk(&message.data, &events, &mut active, &mut last_progress).await
                    };
                    if let Err(message) = result {
                        let id = active.as_ref().and_then(Active::id);
                        let name = active.as_ref().and_then(Active::name).map(str::to_owned);
                        if let Some(id) = id {
                            let _ = send_wire(&channel, WireMessage::Cancel { version: PROTOCOL_VERSION, id: id.hex() }).await;
                        }
                        let _ = events.send(Event::Failed { id, name, message }).await;
                        let _ = channel.close().await;
                        break;
                    }
                }
                Some(DataChannelEvent::OnError) => {
                    let _ = events.send(Event::Failed {
                        id: active.as_ref().and_then(Active::id),
                        name: active.as_ref().and_then(Active::name).map(str::to_owned),
                        message: "O canal de transferência apresentou uma falha.".into(),
                    }).await;
                    break;
                }
                Some(DataChannelEvent::OnClosing | DataChannelEvent::OnClose) | None => {
                    break;
                }
                Some(_) => {}
            },
            command = commands.recv() => {
                expire_active_if_needed(&mut active, &channel, &events, &mut last_progress).await;
                match command {
                Some(Command::SendFile { path }) => {
                    if !opened {
                        let _ = events.send(Event::Failed { id: None, name: None, message: "A conexão P2P ainda está preparando o canal de arquivos.".into() }).await;
                    } else if active.is_some() {
                        let _ = events.send(Event::Failed { id: None, name: None, message: "Conclua ou cancele a transferência atual antes de iniciar outra.".into() }).await;
                    } else if let Err(message) = start_outgoing(path, &channel, &events, &mut active).await {
                        let _ = events.send(Event::Failed { id: None, name: None, message }).await;
                    }
                }
                Some(Command::Accept { id, destination }) => {
                    let pending = match active.take() {
                        Some(Active::IncomingOffer { id: pending_id, name, total, .. }) if pending_id == id => Some((name, total)),
                        other => { active = other; None }
                    };
                    if let Some((name, total)) = pending {
                        match prepare_destination(destination, id).await {
                            Ok(mut receiving) => {
                                receiving.name = name.clone();
                                receiving.total = total;
                                receiving.last_activity = Instant::now();
                                if send_wire(&channel, WireMessage::Accept { version: PROTOCOL_VERSION, id: id.hex() }).await.is_ok() {
                                    active = Some(Active::Receiving(receiving));
                                    last_progress = 0;
                                    let _ = send_progress(&events, Event::Progress { id, name, direction: Direction::Receiving, transferred: 0, total });
                                } else {
                                    let _ = events.send(Event::Failed { id: Some(id), name: Some(name), message: "Não foi possível iniciar a transferência pela conexão P2P.".into() }).await;
                                }
                            }
                            Err(message) => {
                                let _ = send_wire(&channel, WireMessage::Reject { version: PROTOCOL_VERSION, id: id.hex(), code: RejectCode::DestinationUnavailable }).await;
                                let _ = events.send(Event::Failed { id: Some(id), name: Some(name), message }).await;
                            }
                        }
                    }
                }
                Some(Command::Reject { id }) => {
                    let rejected = match active.take() {
                        Some(Active::IncomingOffer { id: pending_id, name, .. }) if pending_id == id => Some(name),
                        other => { active = other; None }
                    };
                    if let Some(name) = rejected {
                        let _ = send_wire(&channel, WireMessage::Reject { version: PROTOCOL_VERSION, id: id.hex(), code: RejectCode::Declined }).await;
                        let _ = events.send(Event::Rejected { id, name }).await;
                    }
                }
                Some(Command::Cancel { id }) => {
                    if let Some(state) = active.take() {
                        if state.id() == Some(id) {
                            let name = state.name().unwrap_or("arquivo").to_owned();
                            cancel_active(state, &channel).await;
                            let _ = events.send(Event::Cancelled { id, name }).await;
                            active = None;
                            last_progress = 0;
                        } else {
                            active = Some(state);
                        }
                    }
                }
                None => break,
                }
            },
            worker = worker_rx.recv() => if let Some((id, result)) = worker {
                let state = active.take();
                match state {
                    Some(Active::OutgoingSending { id: current, name, completion_received, .. }) if current == id => {
                        match result {
                            Ok(()) => {
                                if completion_received {
                                    let _ = events.send(Event::Completed { id, name }).await;
                                } else {
                                    let _ = events.send(Event::AwaitingConfirmation { id, name: name.clone() }).await;
                                    active = Some(Active::OutgoingAwaitingComplete { id, name, expires_at: Instant::now() + COMPLETE_TIMEOUT });
                                }
                            }
                            Err(message) => {
                                let _ = send_wire(&channel, WireMessage::Cancel { version: PROTOCOL_VERSION, id: id.hex() }).await;
                                let _ = events.send(Event::Failed { id: Some(id), name: Some(name), message }).await;
                            }
                        }
                        last_progress = 0;
                    }
                    other => active = other,
                }
            },
        }
    }

    if let Some(state) = active.take() {
        stop_active(state).await;
    }
    let _ = channel.close().await;
    let _ = events.send(Event::Closed).await;
}

impl Active {
    fn is_expired(&self, now: Instant) -> bool {
        match self {
            Self::IncomingOffer { expires_at, .. }
            | Self::OutgoingWaiting { expires_at, .. }
            | Self::OutgoingAwaitingComplete { expires_at, .. } => now >= *expires_at,
            Self::Receiving(receiving) => now.duration_since(receiving.last_activity) >= RECEIVE_IDLE_TIMEOUT,
            Self::OutgoingSending { .. } => false,
        }
    }

    fn id(&self) -> Option<TransferId> {
        match self {
            Self::IncomingOffer { id, .. }
            | Self::OutgoingWaiting { id, .. }
            | Self::OutgoingSending { id, .. }
            | Self::OutgoingAwaitingComplete { id, .. } => Some(*id),
            Self::Receiving(receiving) => Some(receiving.id),
        }
    }

    fn name(&self) -> Option<&str> {
        match self {
            Self::IncomingOffer { name, .. }
            | Self::OutgoingWaiting { name, .. }
            | Self::OutgoingSending { name, .. }
            | Self::OutgoingAwaitingComplete { name, .. } => Some(name),
            Self::Receiving(receiving) => Some(&receiving.name),
        }
    }
}

async fn expire_active_if_needed(
    active: &mut Option<Active>,
    channel: &Arc<dyn DataChannel>,
    events: &mpsc::Sender<Event>,
    last_progress: &mut u64,
) -> bool {
    if !active.as_ref().map_or(false, |state| state.is_expired(Instant::now())) {
        return false;
    }
    let Some(state) = active.take() else {
        return false;
    };
    let id = state.id();
    let name = state.name().unwrap_or("arquivo").to_owned();
    let message = if matches!(&state, Active::OutgoingAwaitingComplete { .. }) {
        "O envio terminou, mas não chegou a confirmação final. O arquivo pode ter sido salvo; confirme com a outra pessoa antes de reenviar."
    } else {
        "A transferência expirou por falta de resposta ou atividade."
    };
    stop_active(state).await;
    if let Some(id) = id {
        let _ = send_wire_unblocked(channel, WireMessage::Cancel { version: PROTOCOL_VERSION, id: id.hex() }).await;
    }
    let _ = events.send(Event::Failed {
        id,
        name: Some(name),
        message: message.into(),
    }).await;
    *last_progress = 0;
    true
}

async fn cancel_active(state: Active, channel: &Arc<dyn DataChannel>) {
    let id = state.id();
    stop_active(state).await;
    if let Some(id) = id {
        if send_wire_unblocked(channel, WireMessage::Cancel { version: PROTOCOL_VERSION, id: id.hex() }).await.is_err() {
            let _ = channel.close().await;
        }
    }
}

async fn stop_active(state: Active) {
    if let Active::OutgoingSending { cancel, task, .. } = state {
        let _ = cancel.send(true);
        task.abort();
        let _ = task.await;
    }
}

async fn start_outgoing(
    path: PathBuf,
    channel: &Arc<dyn DataChannel>,
    events: &mpsc::Sender<Event>,
    active: &mut Option<Active>,
) -> Result<(), String> {
    let file = File::open(&path).await.map_err(|_| "Não foi possível abrir o arquivo escolhido.".to_owned())?;
    let metadata = file.metadata().await.map_err(|_| "Não foi possível ler o arquivo escolhido.".to_owned())?;
    if !metadata.is_file() {
        return Err("Escolha um arquivo comum, não uma pasta ou dispositivo.".into());
    }
    let total = metadata.len();
    if total > MAX_FILE_BYTES {
        return Err("O limite local desta transferência é 2 GiB.".into());
    }
    let raw_name = path.file_name().map(|name| name.to_string_lossy()).unwrap_or_default();
    let name = sanitize_name(&raw_name);
    let id = TransferId::random()?;
    send_wire(channel, WireMessage::Offer { version: PROTOCOL_VERSION, id: id.hex(), name: name.clone(), size: total }).await?;
    *active = Some(Active::OutgoingWaiting { id, name, total, file, expires_at: Instant::now() + OFFER_TIMEOUT });
    let event = Event::AwaitingAcceptance { id, name: active.as_ref().and_then(Active::name).unwrap_or("arquivo").to_owned(), size: total };
    if events.send(event).await.is_err() {
        *active = None;
        let _ = send_wire(channel, WireMessage::Cancel { version: PROTOCOL_VERSION, id: id.hex() }).await;
        return Err("A interface de transferência foi encerrada.".to_owned());
    }
    Ok(())
}

async fn handle_wire(
    wire: WireMessage,
    channel: &Arc<dyn DataChannel>,
    events: &mpsc::Sender<Event>,
    worker_tx: &mpsc::Sender<(TransferId, Result<(), String>)>,
    active: &mut Option<Active>,
) -> Result<(), String> {
    match wire {
        WireMessage::Offer { version, id, name, size } => {
            let id = TransferId::parse(&id).ok_or_else(|| "A oferta de arquivo contém um identificador inválido.".to_owned())?;
            if version != PROTOCOL_VERSION {
                send_wire(channel, WireMessage::Reject { version: PROTOCOL_VERSION, id: id.hex(), code: RejectCode::InvalidOffer }).await?;
                return Ok(());
            }
            if size > MAX_FILE_BYTES {
                send_wire(channel, WireMessage::Reject { version: PROTOCOL_VERSION, id: id.hex(), code: RejectCode::TooLarge }).await?;
                return Ok(());
            }
            if active.is_some() {
                send_wire(channel, WireMessage::Reject { version: PROTOCOL_VERSION, id: id.hex(), code: RejectCode::Busy }).await?;
                return Ok(());
            }
            let name = sanitize_name(&name);
            *active = Some(Active::IncomingOffer { id, name: name.clone(), total: size, expires_at: Instant::now() + OFFER_TIMEOUT });
            events.send(Event::Offer { id, name, size }).await.map_err(|_| "A interface de transferência foi encerrada.".to_owned())?;
        }
        WireMessage::Accept { version, id } => {
            if version != PROTOCOL_VERSION {
                return Err("A outra ponta usa uma versão incompatível do protocolo de arquivos.".into());
            }
            let id = TransferId::parse(&id).ok_or_else(|| "A resposta da transferência contém um identificador inválido.".to_owned())?;
            let state = active.take();
            match state {
                Some(Active::OutgoingWaiting { id: current, name, total, file, .. }) if current == id => {
                    let (cancel, cancel_rx) = watch::channel(false);
                    let channel = channel.clone();
                    let worker_tx = worker_tx.clone();
                    let events = (*events).clone();
                    let name_for_worker = name.clone();
                    let task = tokio::spawn(async move {
                        let result = send_file(channel, file, id, name_for_worker, total, cancel_rx, events).await;
                        let _ = worker_tx.send((id, result)).await;
                    });
                    *active = Some(Active::OutgoingSending { id, name, total, cancel, task, completion_received: false });
                }
                other => *active = other,
            }
        }
        WireMessage::Reject { version, id, code } => {
            if version != PROTOCOL_VERSION {
                return Err("A outra ponta usa uma versão incompatível do protocolo de arquivos.".into());
            }
            let id = TransferId::parse(&id).ok_or_else(|| "A resposta da transferência contém um identificador inválido.".to_owned())?;
            let state = active.take();
            match state {
                Some(Active::OutgoingWaiting { id: current, name, .. }) if current == id => {
                    let message = match code {
                        RejectCode::Busy => "A outra pessoa está ocupada com outra transferência.",
                        RejectCode::Declined => "A outra pessoa recusou a transferência.",
                        RejectCode::TooLarge => "O arquivo excede o limite local da outra pessoa.",
                        RejectCode::InvalidOffer => "A outra pessoa recusou os dados da oferta.",
                        RejectCode::DestinationUnavailable => "A outra pessoa não conseguiu preparar o destino escolhido.",
                    };
                    events.send(Event::Failed { id: Some(id), name: Some(name), message: message.into() }).await.ok();
                }
                other => *active = other,
            }
        }
        WireMessage::Finish { version, id, size, chunks, sha256 } => {
            if version != PROTOCOL_VERSION {
                return Err("A outra ponta usa uma versão incompatível do protocolo de arquivos.".into());
            }
            let id = TransferId::parse(&id).ok_or_else(|| "A confirmação de arquivo contém um identificador inválido.".to_owned())?;
            let state = active.take();
            match state {
                Some(Active::Receiving(receiving)) if receiving.id == id => {
                    let actual_digest = hex_encode(&receiving.digest.clone().finalize());
                    if size != receiving.total || size != receiving.received || chunks != receiving.chunks || sha256 != actual_digest {
                        let _ = send_wire(channel, WireMessage::Cancel { version: PROTOCOL_VERSION, id: id.hex() }).await;
                        events.send(Event::Failed { id: Some(id), name: Some(receiving.name.clone()), message: "A verificação de integridade falhou; o arquivo incompleto foi descartado.".into() }).await.ok();
                        *active = None;
                        return Ok(());
                    }
                    let sync_result = tokio::time::timeout(FILE_IO_TIMEOUT, receiving.file.sync_all()).await;
                    let sync_error = match sync_result {
                        Err(_) => Some("A finalização do arquivo recebido excedeu o tempo limite; o temporário será descartado."),
                        Ok(Err(_)) => Some("Não foi possível finalizar o arquivo recebido; o temporário será descartado."),
                        Ok(Ok(())) => None,
                    };
                    if let Some(message) = sync_error {
                        let name = receiving.name.clone();
                        drop(receiving);
                        let _ = send_wire(channel, WireMessage::Cancel { version: PROTOCOL_VERSION, id: id.hex() }).await;
                        events.send(Event::Failed { id: Some(id), name: Some(name), message: message.into() }).await.ok();
                        return Ok(());
                    }
                    drop(receiving.file);
                    match persist_temp_noclobber(receiving.temporary, receiving.destination.clone()).await {
                        Ok(()) => {
                            let _ = send_wire(channel, WireMessage::Complete { version: PROTOCOL_VERSION, id: id.hex() }).await;
                            events.send(Event::Completed { id, name: receiving.name }).await.ok();
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                            let _ = send_wire(channel, WireMessage::Cancel { version: PROTOCOL_VERSION, id: id.hex() }).await;
                            events.send(Event::Failed { id: Some(id), name: Some(receiving.name), message: "O destino foi criado durante a transferência; nenhum arquivo foi sobrescrito.".into() }).await.ok();
                        }
                        Err(_) => {
                            let _ = send_wire(channel, WireMessage::Cancel { version: PROTOCOL_VERSION, id: id.hex() }).await;
                            events.send(Event::Failed { id: Some(id), name: Some(receiving.name), message: "Não foi possível publicar o arquivo no destino escolhido.".into() }).await.ok();
                        }
                    }
                }
                other => *active = other,
            }
        }
        WireMessage::Complete { version, id } => {
            if version != PROTOCOL_VERSION {
                return Err("A outra ponta usa uma versão incompatível do protocolo de arquivos.".into());
            }
            let id = TransferId::parse(&id).ok_or_else(|| "A confirmação de transferência contém um identificador inválido.".to_owned())?;
            let state = active.take();
            match state {
                Some(Active::OutgoingAwaitingComplete { id: current, name, .. }) if current == id => {
                    events.send(Event::Completed { id, name }).await.ok();
                }
                Some(Active::OutgoingSending { id: current, name, total, cancel, task, .. }) if current == id => {
                    *active = Some(Active::OutgoingSending { id: current, name, total, cancel, task, completion_received: true });
                }
                other => *active = other,
            }
        }
        WireMessage::Cancel { version, id } => {
            if version != PROTOCOL_VERSION {
                return Err("A outra ponta usa uma versão incompatível do protocolo de arquivos.".into());
            }
            let id = TransferId::parse(&id).ok_or_else(|| "O cancelamento contém um identificador inválido.".to_owned())?;
            let state = active.take();
            match state {
                Some(state) if state.id() == Some(id) => {
                    let name = state.name().unwrap_or("arquivo").to_owned();
                    stop_active(state).await;
                    events.send(Event::Cancelled { id, name }).await.ok();
                }
                other => *active = other,
            }
        }
    }
    Ok(())
}

async fn handle_chunk(
    packet: &[u8],
    events: &mpsc::Sender<Event>,
    active: &mut Option<Active>,
    last_progress: &mut u64,
) -> Result<(), String> {
    if packet.len() < CHUNK_HEADER_BYTES + 1 || packet.len() > CHUNK_HEADER_BYTES + CHUNK_BYTES
        || packet[0] != CHUNK_KIND || packet[1] != PROTOCOL_VERSION
    {
        return Err("A outra ponta enviou um bloco fora do protocolo.".into());
    }
    let id = TransferId(packet[2..18].try_into().map_err(|_| "O bloco tem identificador inválido.".to_owned())?);
    let sequence = u64::from_be_bytes(packet[18..26].try_into().map_err(|_| "O bloco tem sequência inválida.".to_owned())?);
    let state = active.as_mut().ok_or_else(|| "A outra ponta enviou dados sem uma oferta aceita.".to_owned())?;
    let Active::Receiving(receiving) = state else {
        return Err("A outra ponta enviou dados sem uma oferta aceita.".into());
    };
    if receiving.id != id || sequence != receiving.next_sequence {
        return Err("A sequência recebida não corresponde à transferência ativa.".into());
    }
    let data = &packet[CHUNK_HEADER_BYTES..];
    let received = receiving.received.checked_add(data.len() as u64).ok_or_else(|| "O arquivo recebido excedeu o limite local.".to_owned())?;
    if received > receiving.total || received > MAX_FILE_BYTES {
        return Err("O arquivo recebido excedeu o tamanho anunciado ou o limite local de 2 GiB.".into());
    }
    tokio::time::timeout(FILE_IO_TIMEOUT, receiving.file.write_all(data))
        .await
        .map_err(|_| "A gravação do arquivo recebido excedeu o tempo limite; o temporário será descartado.".to_owned())?
        .map_err(|_| "Não foi possível gravar o arquivo recebido; o temporário será descartado.".to_owned())?;
    receiving.last_activity = Instant::now();
    receiving.digest.update(data);
    receiving.received = received;
    receiving.next_sequence = receiving.next_sequence.checked_add(1).ok_or_else(|| "A transferência excedeu o número permitido de blocos.".to_owned())?;
    receiving.chunks = receiving.chunks.checked_add(1).ok_or_else(|| "A transferência excedeu o número permitido de blocos.".to_owned())?;
    if received.saturating_sub(*last_progress) >= 1024 * 1024 || received == receiving.total {
        *last_progress = received;
        send_progress(events, Event::Progress {
            id,
            name: receiving.name.clone(),
            direction: Direction::Receiving,
            transferred: received,
            total: receiving.total,
        })?;
    }
    Ok(())
}

async fn send_file(
    channel: Arc<dyn DataChannel>,
    mut file: File,
    id: TransferId,
    name: String,
    total: u64,
    mut cancel: watch::Receiver<bool>,
    events: mpsc::Sender<Event>,
) -> Result<(), String> {
    let mut buffer = vec![0_u8; CHUNK_BYTES];
    let mut digest = Sha256::new();
    let mut sent = 0_u64;
    let mut sequence = 0_u64;
    let mut last_progress = 0_u64;
    while sent < total {
        let remaining = usize::try_from(total - sent).unwrap_or(CHUNK_BYTES).min(CHUNK_BYTES);
        let count = tokio::select! {
            changed = cancel.changed() => {
                let _ = changed;
                return Err("A transferência foi cancelada.".into());
            }
            read = tokio::time::timeout(FILE_IO_TIMEOUT, file.read(&mut buffer[..remaining])) => {
                read.map_err(|_| "A leitura do arquivo excedeu o tempo limite.".to_owned())?
                    .map_err(|_| "Não foi possível ler o arquivo durante a transferência.".to_owned())?
            },
        };
        if count == 0 {
            return Err("O arquivo mudou durante a transferência e ficou menor que o tamanho anunciado.".into());
        }
        sent = sent.checked_add(count as u64).ok_or_else(|| "O tamanho do arquivo excedeu o limite local.".to_owned())?;
        if sent > total || sent > MAX_FILE_BYTES {
            return Err("O arquivo mudou durante a transferência e excedeu o tamanho permitido.".into());
        }
        digest.update(&buffer[..count]);
        let mut packet = Vec::with_capacity(CHUNK_HEADER_BYTES + count);
        packet.extend_from_slice(&[CHUNK_KIND, PROTOCOL_VERSION]);
        packet.extend_from_slice(&id.0);
        packet.extend_from_slice(&sequence.to_be_bytes());
        packet.extend_from_slice(&buffer[..count]);
        tokio::select! {
            changed = cancel.changed() => {
                let _ = changed;
                return Err("A transferência foi cancelada.".into());
            }
            result = tokio::time::timeout(CHANNEL_SEND_TIMEOUT, async {
                channel.writable().await.map_err(|_| ())?;
                channel.send(packet.as_slice().into()).await.map_err(|_| ())
            }) => match result {
                Err(_) => return Err("O envio pela conexão P2P excedeu o tempo limite.".into()),
                Ok(Err(_)) => return Err("A conexão P2P foi encerrada durante o envio.".into()),
                Ok(Ok(())) => {},
            },
        }
        sequence = sequence.checked_add(1).ok_or_else(|| "A transferência excedeu o número permitido de blocos.".to_owned())?;
        if sent.saturating_sub(last_progress) >= 1024 * 1024 || sent == total {
            last_progress = sent;
            send_progress(&events, Event::Progress { id, name: name.clone(), direction: Direction::Sending, transferred: sent, total })?;
        }
    }
    let mut extra = [0_u8; 1];
    let extra_count = tokio::select! {
        changed = cancel.changed() => {
            let _ = changed;
            return Err("A transferência foi cancelada.".into());
        }
        read = tokio::time::timeout(FILE_IO_TIMEOUT, file.read(&mut extra)) => {
            read.map_err(|_| "A verificação final do arquivo excedeu o tempo limite.".to_owned())?
                .map_err(|_| "Não foi possível validar o tamanho final do arquivo.".to_owned())?
        },
    };
    if extra_count != 0 {
        return Err("O arquivo aumentou durante a transferência; nenhum arquivo final foi publicado.".into());
    }
    let sha256 = hex_encode(&digest.finalize());
    send_wire(&channel, WireMessage::Finish { version: PROTOCOL_VERSION, id: id.hex(), size: sent, chunks: sequence, sha256 }).await
}

async fn send_wire(channel: &Arc<dyn DataChannel>, message: WireMessage) -> Result<(), String> {
    let encoded = serde_json::to_vec(&message).map_err(|_| "Não foi possível codificar o controle da transferência.".to_owned())?;
    if encoded.len() > MAX_CONTROL_BYTES {
        return Err("O controle da transferência excedeu o tamanho permitido.".into());
    }
    let text = std::str::from_utf8(&encoded).map_err(|_| "O controle da transferência ficou inválido.".to_owned())?;
    tokio::time::timeout(CONTROL_SEND_TIMEOUT, channel.send_text(text))
        .await
        .map_err(|_| "O envio do controle pela conexão P2P excedeu o tempo limite.".to_owned())?
        .map_err(|_| "Não foi possível enviar o controle pela conexão P2P.".into())
}

async fn send_wire_unblocked(channel: &Arc<dyn DataChannel>, message: WireMessage) -> Result<(), String> {
    let encoded = serde_json::to_vec(&message).map_err(|_| "Não foi possível codificar o cancelamento.".to_owned())?;
    if encoded.len() > MAX_CONTROL_BYTES {
        return Err("O cancelamento excedeu o limite permitido.".into());
    }
    let text = std::str::from_utf8(&encoded).map_err(|_| "O cancelamento ficou inválido.".to_owned())?;
    tokio::time::timeout(CONTROL_SEND_TIMEOUT, channel.try_send_text(text))
        .await
        .map_err(|_| "O cancelamento pela conexão P2P excedeu o tempo limite.".to_owned())?
        .map_err(|_| "O canal está ocupado; a transferência será encerrada.".into())
}

fn sanitize_name(value: &str) -> String {
    let mut name = String::new();
    for character in value.chars() {
        let character = if character.is_control()
            || matches!(character, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            || "<>:\"/\\|?*".contains(character)
        {
            '_'
        } else {
            character
        };
        if name.len() + character.len_utf8() > 255 {
            break;
        }
        name.push(character);
    }
    let name = name.trim().trim_matches('.').to_owned();
    let stem = name.split('.').next().unwrap_or_default().trim_end_matches(' ').to_ascii_uppercase();
    const WINDOWS_RESERVED: &[&str] = &[
        "CON", "CONIN$", "CONOUT$", "PRN", "AUX", "NUL", "COM0", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "COM¹", "COM²", "COM³",
        "LPT0", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9", "LPT¹", "LPT²", "LPT³",
    ];
    if name.is_empty() || WINDOWS_RESERVED.contains(&stem.as_str()) {
        "arquivo".into()
    } else {
        name
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut value = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        value.push(HEX[(byte >> 4) as usize] as char);
        value.push(HEX[(byte & 0x0f) as usize] as char);
    }
    value
}

fn hex_digit(value: u8) -> Option<u8> {
    match value {
        b'0'..=b'9' => Some(value - b'0'),
        b'a'..=b'f' => Some(value - b'a' + 10),
        b'A'..=b'F' => Some(value - b'A' + 10),
        _ => None,
    }
}
