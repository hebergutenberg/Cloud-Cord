//! A video file as it arrives, so playback starts before the whole file is in, as a media element does.
//!
//! One streamed `GET` fills the file from its first byte (with `Range: bytes=0-`, so the answer says whether the server
//! serves byte ranges). An MP4 whose `moov` box (its sample index) comes after its media data has that box fetched by a
//! second, ranged `GET` of the file's end as soon as the head shows where the media data ends. Readers wait for the
//! bytes they need; the store never holds more than the file (at most [`crate::video_vod::MAX_VIDEO_BYTES`]) and the
//! end piece (at most [`MAX_TAIL`]).

use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;

/// The largest end piece fetched apart: a `moov` box past this waits for the front to reach it.
pub(crate) const MAX_TAIL: usize = 16 * 1024 * 1024;
/// How far before the index the end piece starts: the sound's demuxer reads up to this much of the media data's end
/// while it skips the media data on its way to the index.
const TAIL_LEAD: usize = 2 * dc_voice::sound::STREAM_READ_AHEAD;
/// How long a fetch may wait for its answer or for the next piece of the body before it fails.
const IDLE_TIMEOUT: Duration = Duration::from_secs(30);
/// How often a waiting reader looks at its cancel flag.
const WAIT_SLICE: Duration = Duration::from_millis(25);

/// A top-level box of an MP4 file: its type, where it starts, and its whole length with the header (`None`: it runs to
/// the end of the file).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TopBox {
    pub kind: [u8; 4],
    pub offset: usize,
    pub len: Option<usize>,
}

/// The top-level boxes whose headers lie in `bytes` (a piece of the file starting at file offset `base`), in order. It
/// stops at the first header not wholly in `bytes`, after a box that runs to the end of the file, and at anything that
/// is not a box header.
pub(crate) fn top_boxes(bytes: &[u8], base: usize, total: Option<usize>) -> Vec<TopBox> {
    let mut out = Vec::new();
    let mut at = 0usize;
    while let Some(header) = bytes.get(at..at.saturating_add(8)) {
        let size32 = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
        let kind = [header[4], header[5], header[6], header[7]];
        if !kind.iter().all(|byte| byte.is_ascii_graphic() || *byte == b' ') {
            break;
        }
        let len = match size32 {
            0 => None,
            1 => {
                let Some(large) = bytes.get(at + 8..at + 16) else {
                    break;
                };
                let large = u64::from_be_bytes(large.try_into().unwrap_or_default());
                match usize::try_from(large) {
                    Ok(large) if large >= 16 => Some(large),
                    _ => break,
                }
            }
            size if size >= 8 => Some(size),
            _ => break,
        };
        let offset = base + at;
        if let (Some(len), Some(total)) = (len, total)
            && offset.saturating_add(len) > total
        {
            break;
        }
        out.push(TopBox { kind, offset, len });
        let Some(len) = len else {
            break;
        };
        at = at.saturating_add(len);
    }
    out
}

/// Where an MP4 file's sample index is, as far as its first bytes tell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MoovPlace {
    /// More of the head is needed to know.
    Unknown,
    /// The `moov` box spans `offset..offset + len`.
    At { offset: usize, len: usize },
    /// The media data comes first and ends at `from`: the `moov` box is in `from..` (the file's end).
    After { from: usize },
    /// Not an MP4 file this reader can place (WebM, a fragmented MP4, a media box running to the end): it is read
    /// whole.
    Whole,
}

/// Places the `moov` box from the file's first bytes `head` (the whole file is `total` bytes, when known).
pub(crate) fn moov_place(head: &[u8], total: Option<usize>) -> MoovPlace {
    if head.len() < 8 {
        return MoovPlace::Unknown;
    }
    if crate::video_container::is_ebml(head) || head.get(4..8) != Some(b"ftyp") {
        return MoovPlace::Whole;
    }
    let mut end = 0usize;
    for top in top_boxes(head, 0, total) {
        match (&top.kind, top.len) {
            (b"moov", Some(len)) => return MoovPlace::At { offset: top.offset, len },
            (b"moov", None) => {
                return match total {
                    Some(total) => MoovPlace::At {
                        offset: top.offset,
                        len: total - top.offset,
                    },
                    None => MoovPlace::Whole,
                };
            }
            (b"moof", _) | (b"mdat", None) => return MoovPlace::Whole,
            (b"mdat", Some(len)) if top.offset + len > head.len() => {
                return MoovPlace::After {
                    from: top.offset + len,
                };
            }
            _ => {}
        }
        end = top.len.map_or(usize::MAX, |len| top.offset + len);
    }
    if total.is_some_and(|total| end >= total) {
        // Every box was seen and none was the index.
        return MoovPlace::Whole;
    }
    MoovPlace::Unknown
}

/// The bytes `start..=to` of the file's end to fetch apart, when the index is after the media data and that piece is
/// small enough. The piece starts [`TAIL_LEAD`] bytes before the index (the end of the media data that the sound's
/// demuxer reads on its way past it).
pub(crate) fn tail_range(place: MoovPlace, total: Option<usize>) -> Option<(usize, usize)> {
    let (MoovPlace::After { from }, Some(total)) = (place, total) else {
        return None;
    };
    (from < total && total - from <= MAX_TAIL).then(|| (from.saturating_sub(TAIL_LEAD), total - 1))
}

/// The sample index of a file, once it can be read.
pub(crate) enum Index {
    /// The file's head as a small file of its own: its `ftyp` box, an empty `mdat` box when the media data comes
    /// first, and its `moov` box. The file is `total` bytes; samples are read from the [`Source`] as they arrive.
    Moov { header: Vec<u8>, total: usize },
    /// The whole file (a WebM, or an MP4 this reader cannot place).
    Whole(Arc<Vec<u8>>),
}

#[derive(Default)]
struct State {
    /// The file from its first byte, as far as it has come. Grown in place while it is fetched; shared only once it is
    /// complete.
    front: Arc<Vec<u8>>,
    /// The end piece fetched apart: where it starts in the file, and its bytes so far.
    tail: Option<(usize, Vec<u8>)>,
    tail_asked: bool,
    total: Option<usize>,
    /// The server answered the front's range (206).
    ranges: bool,
    complete: bool,
    failed: Option<String>,
    /// Nobody reads any more: the fetches stop.
    closed: bool,
    /// When the first byte of the front came in.
    first_byte: Option<std::time::Instant>,
    /// When the last byte of the file came in.
    completed_at: Option<std::time::Instant>,
}

impl State {
    /// Whether `offset..offset + len` is in, and where: in the front, or at `start` of the tail.
    fn has(&self, offset: usize, len: usize) -> bool {
        let end = offset.saturating_add(len);
        if end <= self.front.len() {
            return true;
        }
        self.tail
            .as_ref()
            .is_some_and(|(start, bytes)| offset >= *start && end <= start + bytes.len())
    }

    fn slice(&self, offset: usize, len: usize) -> Option<&[u8]> {
        let end = offset.checked_add(len)?;
        if let Some(bytes) = self.front.get(offset..end) {
            return Some(bytes);
        }
        let (start, bytes) = self.tail.as_ref()?;
        bytes.get(offset.checked_sub(*start)?..end - start)
    }

    /// The bytes in from `offset` on, up to the next gap.
    fn run_from(&self, offset: usize) -> &[u8] {
        if let Some(bytes) = self.front.get(offset..)
            && !bytes.is_empty()
        {
            return bytes;
        }
        match &self.tail {
            Some((start, bytes)) if offset >= *start => bytes.get(offset - start..).unwrap_or(&[]),
            _ => &[],
        }
    }

    fn past_end(&self, offset: usize) -> bool {
        match self.total {
            Some(total) => offset >= total,
            None => self.complete && offset >= self.front.len(),
        }
    }

    /// The head file of [`Index::Moov`] for the `moov` box at `offset..offset + len`.
    fn header(&self, offset: usize, len: usize, media_first: bool) -> Option<Vec<u8>> {
        let ftyp = top_boxes(&self.front, 0, self.total)
            .into_iter()
            .next()
            .filter(|top| &top.kind == b"ftyp")?;
        let ftyp = self.front.get(..ftyp.len?)?;
        let moov = self.slice(offset, len)?;
        let mut header = Vec::with_capacity(ftyp.len() + 8 + moov.len());
        header.extend_from_slice(ftyp);
        if media_first {
            header.extend_from_slice(&8u32.to_be_bytes());
            header.extend_from_slice(b"mdat");
        }
        header.extend_from_slice(moov);
        Some(header)
    }

    fn index(&self) -> Option<Result<Index, String>> {
        let whole = || {
            self.complete
                .then(|| Ok(Index::Whole(Arc::clone(&self.front))))
        };
        if self.complete {
            // All of it is here: the track reads straight from the file.
            return whole();
        }
        match moov_place(&self.front, self.total) {
            MoovPlace::At { offset, len } => {
                let total = self.total.unwrap_or(self.front.len());
                let media_first = top_boxes(&self.front, 0, self.total)
                    .iter()
                    .take_while(|top| top.offset < offset)
                    .any(|top| &top.kind == b"mdat");
                if self.has(offset, len) {
                    let header = self.header(offset, len, media_first)?;
                    return Some(Ok(Index::Moov { header, total }));
                }
                whole()
            }
            MoovPlace::After { from } => {
                if let Some((start, bytes)) = &self.tail
                    && let Some(from_tail) = from.checked_sub(*start).and_then(|at| bytes.get(at..))
                {
                    for top in top_boxes(from_tail, from, self.total) {
                        if &top.kind == b"moov"
                            && let Some(len) =
                                top.len.or_else(|| self.total.map(|total| total - top.offset))
                            && self.has(top.offset, len)
                        {
                            let header = self.header(top.offset, len, true)?;
                            let total = self.total.unwrap_or(start + bytes.len());
                            return Some(Ok(Index::Moov { header, total }));
                        }
                    }
                }
                whole()
            }
            MoovPlace::Whole | MoovPlace::Unknown => whole(),
        }
    }
}

/// A video file being fetched (or already in memory), read by the decoder and the sound while it arrives.
pub(crate) struct Source {
    state: Mutex<State>,
    grew: Condvar,
}

/// Why a read gave up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ReadError {
    /// The reader's cancel flag was raised (a newer seek, or the player stopping).
    Cancelled,
    /// The download failed, or the bytes are past the file's end.
    Failed(String),
}

impl Source {
    fn with_state(state: State) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(state),
            grew: Condvar::new(),
        })
    }

    /// A file already in memory.
    pub(crate) fn complete(bytes: Arc<Vec<u8>>) -> Arc<Self> {
        let total = bytes.len();
        Self::with_state(State {
            front: bytes,
            total: Some(total),
            complete: true,
            first_byte: Some(std::time::Instant::now()),
            completed_at: Some(std::time::Instant::now()),
            ..State::default()
        })
    }

    /// An empty file that [`fetch`] fills.
    pub(crate) fn pending() -> Arc<Self> {
        Self::with_state(State::default())
    }

    /// Stops the fetches and wakes every reader.
    pub(crate) fn close(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.closed = true;
        }
        self.grew.notify_all();
    }

    pub(crate) fn total(&self) -> Option<usize> {
        self.state.lock().ok().and_then(|state| state.total)
    }

    /// The whole file, once it is in.
    pub(crate) fn whole(&self) -> Option<Arc<Vec<u8>>> {
        let state = self.state.lock().ok()?;
        state.complete.then(|| Arc::clone(&state.front))
    }

    /// How much of the file the sound's demuxer scans for top-level boxes: through the index when the index comes
    /// before the media data (so opening the sound never waits for the media data's end), else the whole file.
    pub(crate) fn demux_len(&self) -> Option<usize> {
        let state = self.state.lock().ok()?;
        if !state.complete
            && let MoovPlace::At { offset, len } = moov_place(&state.front, state.total)
        {
            return Some(offset + len);
        }
        state.total
    }

    /// When the whole file was in.
    pub(crate) fn completed_at(&self) -> Option<std::time::Instant> {
        self.state.lock().ok().and_then(|state| state.completed_at)
    }

    /// Why the download failed, if it did.
    pub(crate) fn failure(&self) -> Option<String> {
        self.state.lock().ok().and_then(|state| state.failed.clone())
    }

    /// The whole file, waiting for the rest of it to arrive.
    pub(crate) fn whole_when_in(&self, cancel: &dyn Fn() -> bool) -> Result<Arc<Vec<u8>>, ReadError> {
        self.wait_for(cancel, |state| {
            state.complete.then(|| Ok(Arc::clone(&state.front)))
        })
    }

    pub(crate) fn first_byte(&self) -> Option<std::time::Instant> {
        self.state.lock().ok().and_then(|state| state.first_byte)
    }

    /// Waits until `ready` says the state holds what is wanted (or the fetch failed, the source closed, or `cancel`).
    fn wait_for<T>(
        &self,
        cancel: &dyn Fn() -> bool,
        mut ready: impl FnMut(&State) -> Option<Result<T, ReadError>>,
    ) -> Result<T, ReadError> {
        let Ok(mut state) = self.state.lock() else {
            return Err(ReadError::Failed("video source lock poisoned".to_owned()));
        };
        loop {
            if let Some(result) = ready(&state) {
                return result;
            }
            if let Some(reason) = &state.failed {
                return Err(ReadError::Failed(reason.clone()));
            }
            if state.closed || cancel() {
                return Err(ReadError::Cancelled);
            }
            state = match self.grew.wait_timeout(state, WAIT_SLICE) {
                Ok((guard, _)) => guard,
                Err(_) => return Err(ReadError::Failed("video source lock poisoned".to_owned())),
            };
        }
    }

    /// The sample index, once enough of the file is in to read it.
    pub(crate) fn index(&self, cancel: &dyn Fn() -> bool) -> Result<Index, ReadError> {
        self.wait_for(cancel, |state| {
            state
                .index()
                .map(|result| result.map_err(ReadError::Failed))
        })
    }

    /// Runs `read` on the file's bytes `offset..offset + len` once they are in.
    pub(crate) fn read<T>(
        &self,
        offset: usize,
        len: usize,
        cancel: &dyn Fn() -> bool,
        read: impl FnOnce(&[u8]) -> T,
    ) -> Result<T, ReadError> {
        let mut read = Some(read);
        self.wait_for(cancel, |state| {
            if state.has(offset, len) {
                let bytes = state.slice(offset, len)?;
                return read.take().map(|read| Ok(read(bytes)));
            }
            state.past_end(offset.saturating_add(len).saturating_sub(1)).then(|| {
                Err(ReadError::Failed("sample outside file".to_owned()))
            })
        })
    }

    /// Copies up to `buf.len()` bytes from `offset` into `buf` once at least one is in; 0 at the file's end.
    pub(crate) fn read_some(
        &self,
        offset: usize,
        buf: &mut [u8],
        cancel: &dyn Fn() -> bool,
    ) -> Result<usize, ReadError> {
        self.wait_for(cancel, |state| {
            let run = state.run_from(offset);
            if !run.is_empty() {
                let count = run.len().min(buf.len());
                buf[..count].copy_from_slice(&run[..count]);
                return Some(Ok(count));
            }
            state.past_end(offset).then_some(Ok(0))
        })
    }

    // The fetch's side.

    /// The front's answer arrived: `false` stops its body.
    fn front_head(&self, head: &dc_http::download::Head, max: usize) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        if state.closed {
            return false;
        }
        if head.start != 0 {
            state.failed = Some("video answer does not start at the file's start".to_owned());
            drop(state);
            self.grew.notify_all();
            return false;
        }
        let total = head.total.and_then(|total| usize::try_from(total).ok());
        state.total = total;
        state.ranges = head.partial;
        if let Some(front) = Arc::get_mut(&mut state.front) {
            front.reserve_exact(total.unwrap_or(0).min(max));
        }
        true
    }

    /// A piece of the front arrived. Returns whether the body goes on, and the end piece to fetch apart when this piece
    /// showed that the index comes after the media data.
    fn front_piece(&self, piece: &[u8]) -> (bool, Option<(usize, usize)>) {
        let Ok(mut state) = self.state.lock() else {
            return (false, None);
        };
        if state.closed {
            return (false, None);
        }
        if state.first_byte.is_none() {
            state.first_byte = Some(std::time::Instant::now());
        }
        let Some(front) = Arc::get_mut(&mut state.front) else {
            state.failed = Some("video buffer shared while it is fetched".to_owned());
            return (false, None);
        };
        front.extend_from_slice(piece);
        let mut tail = None;
        if !state.tail_asked && state.ranges {
            let place = moov_place(&state.front, state.total);
            if place != MoovPlace::Unknown {
                state.tail_asked = true;
                tail = tail_range(place, state.total);
                if let Some((from, to)) = tail {
                    state.tail = Some((from, Vec::with_capacity(to + 1 - from)));
                }
            }
        }
        drop(state);
        self.grew.notify_all();
        (true, tail)
    }

    fn front_done(&self, result: Result<(), String>) {
        if let Ok(mut state) = self.state.lock() {
            match result {
                Ok(()) if state.closed => {}
                Ok(()) => {
                    if state.total.is_none_or(|total| state.front.len() >= total) {
                        state.total = Some(state.front.len());
                        state.complete = true;
                        state.completed_at = Some(std::time::Instant::now());
                        // The end piece is in the front now.
                        state.tail = None;
                    } else {
                        state.failed = Some("video download ended early".to_owned());
                    }
                }
                Err(reason) => {
                    if !state.closed {
                        state.failed = Some(reason);
                    }
                }
            }
        }
        self.grew.notify_all();
    }

    /// The end piece's answer: only a 206 from `from` is kept; anything else drops the piece and leaves the index to
    /// the front.
    fn tail_head(&self, head: &dc_http::download::Head, from: usize) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        let usable = head.partial && head.start as usize == from && !state.closed && !state.complete;
        if !usable {
            state.tail = None;
        }
        usable
    }

    fn tail_piece(&self, piece: &[u8]) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        if state.closed || state.complete {
            return false;
        }
        let Some((_, bytes)) = state.tail.as_mut() else {
            return false;
        };
        bytes.extend_from_slice(piece);
        drop(state);
        self.grew.notify_all();
        true
    }

    fn tail_failed(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.tail = None;
        }
        self.grew.notify_all();
    }
}

/// A blocking reader of a [`Source`] for decoders that take `Read + Seek` (the sound's).
pub(crate) struct Reader {
    source: Arc<Source>,
    pos: u64,
    cancel: Arc<dyn Fn() -> bool + Send + Sync>,
}

impl Reader {
    pub(crate) fn new(source: Arc<Source>, cancel: Arc<dyn Fn() -> bool + Send + Sync>) -> Self {
        Self {
            source,
            pos: 0,
            cancel,
        }
    }
}

impl std::io::Read for Reader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let offset = usize::try_from(self.pos).map_err(std::io::Error::other)?;
        let cancel = Arc::clone(&self.cancel);
        match self.source.read_some(offset, buf, &*cancel) {
            Ok(count) => {
                self.pos += count as u64;
                Ok(count)
            }
            // Not `Interrupted`: readers retry that kind, and a cancelled read has to end the decode.
            Err(ReadError::Cancelled) => Err(std::io::Error::other("video read cancelled")),
            Err(ReadError::Failed(reason)) => Err(std::io::Error::other(reason)),
        }
    }
}

impl std::io::Seek for Reader {
    fn seek(&mut self, to: std::io::SeekFrom) -> std::io::Result<u64> {
        let total = self.source.total().map(|total| total as i128);
        let next = match to {
            std::io::SeekFrom::Start(at) => i128::from(at),
            std::io::SeekFrom::Current(delta) => i128::from(self.pos) + i128::from(delta),
            std::io::SeekFrom::End(delta) => match total {
                Some(total) => total + i128::from(delta),
                None => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::Unsupported,
                        "video length not known yet",
                    ));
                }
            },
        };
        self.pos = u64::try_from(next.max(0)).unwrap_or(0);
        Ok(self.pos)
    }
}

fn runtime() -> Option<&'static tokio::runtime::Runtime> {
    static RUNTIME: OnceLock<Option<tokio::runtime::Runtime>> = OnceLock::new();
    RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_name("dc-video-fetch")
                .enable_all()
                .build()
                .ok()
        })
        .as_ref()
}

fn failure_text(failure: dc_http::download::Failure) -> String {
    match failure {
        dc_http::download::Failure::Status(code) => format!("HTTP {code}"),
        dc_http::download::Failure::TooLarge => "video exceeds 100 MiB size limit".to_owned(),
        other => other.to_string(),
    }
}

fn fetch_options(max: usize) -> dc_http::download::Fetch {
    dc_http::download::Fetch {
        max_bytes: max,
        timeout: None,
        redirects: 5,
        https_redirects: true,
    }
}

/// Starts fetching `url` into `source` on the video fetch runtime: the front at once, the end piece when the head
/// shows it is needed. `max` caps the file's size.
pub(crate) fn fetch(url: &str, source: &Arc<Source>, max: usize) -> Result<(), String> {
    if url.is_empty() {
        return Err("empty video URL".to_owned());
    }
    if !url.starts_with("https://") {
        return Err("refusing non-HTTPS video URL".to_owned());
    }
    let runtime = runtime().ok_or("no HTTP runtime")?;
    let url = url.to_owned();
    let source = Arc::clone(source);
    runtime.spawn(async move {
        let result = front(&url, &source, max).await;
        source.front_done(result);
    });
    Ok(())
}

async fn front(url: &str, source: &Arc<Source>, max: usize) -> Result<(), String> {
    let mut tails = Vec::new();
    let streamed = dc_http::download::stream(
        url,
        fetch_options(max),
        Some((0, None)),
        IDLE_TIMEOUT,
        |head| source.front_head(head, max),
        |piece| {
            let (more, tail) = source.front_piece(piece);
            if let Some((from, to)) = tail {
                let url = url.to_owned();
                let source = Arc::clone(source);
                tails.push(tokio::spawn(async move {
                    end_piece(&url, &source, from, to).await;
                }));
            }
            more
        },
    )
    .await
    .map_err(failure_text);
    for tail in tails {
        tail.abort();
    }
    streamed
}

async fn end_piece(url: &str, source: &Arc<Source>, from: usize, to: usize) {
    let result = dc_http::download::stream(
        url,
        fetch_options(MAX_TAIL + TAIL_LEAD),
        Some((from as u64, Some(to as u64))),
        IDLE_TIMEOUT,
        |head| source.tail_head(head, from),
        |piece| source.tail_piece(piece),
    )
    .await;
    if result.is_err() {
        source.tail_failed();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn top(kind: &[u8; 4], payload: usize) -> Vec<u8> {
        let mut out = ((payload + 8) as u32).to_be_bytes().to_vec();
        out.extend_from_slice(kind);
        out.resize(payload + 8, 0xAB);
        out
    }

    /// `ftyp`, then `moov` and `mdat` in the given order.
    fn file(moov_first: bool) -> (Vec<u8>, usize, usize) {
        let ftyp = top(b"ftyp", 16);
        let moov = top(b"moov", 300);
        let mdat = top(b"mdat", TAIL_LEAD + 5000);
        let mut out = ftyp.clone();
        if moov_first {
            out.extend_from_slice(&moov);
            out.extend_from_slice(&mdat);
            (out, ftyp.len(), moov.len())
        } else {
            out.extend_from_slice(&mdat);
            out.extend_from_slice(&moov);
            (out, ftyp.len() + mdat.len(), moov.len())
        }
    }

    #[test]
    fn a_faststart_file_places_its_index_from_the_head() {
        let (bytes, moov_at, moov_len) = file(true);
        let total = Some(bytes.len());
        assert_eq!(moov_place(&bytes[..4], total), MoovPlace::Unknown);
        assert_eq!(moov_place(&bytes[..30], total), MoovPlace::Unknown);
        assert_eq!(
            moov_place(&bytes[..moov_at + 8], total),
            MoovPlace::At {
                offset: moov_at,
                len: moov_len
            }
        );
        assert_eq!(tail_range(moov_place(&bytes, total), total), None);
        // The sound's demuxer stops scanning at the index's end, never reaching for the media data's end.
        let source = Source::pending();
        source.front_head(
            &dc_http::download::Head {
                partial: true,
                start: 0,
                total: total.map(|total| total as u64),
                content_type: String::new(),
            },
            usize::MAX,
        );
        source.front_piece(&bytes[..moov_at + moov_len + 100]);
        assert_eq!(source.demux_len(), Some(moov_at + moov_len));
        source.front_piece(&bytes[moov_at + moov_len + 100..]);
        source.front_done(Ok(()));
        assert_eq!(source.demux_len(), total);
        assert!(source.completed_at().is_some());
    }

    #[test]
    fn an_index_after_the_media_asks_for_the_files_end_only() {
        let (bytes, moov_at, _) = file(false);
        let total = Some(bytes.len());
        // The `mdat` header is enough: the index starts where the media data ends.
        let place = moov_place(&bytes[..24 + 8], total);
        assert_eq!(place, MoovPlace::After { from: moov_at });
        // The piece starts early enough to hold the media data's end that the sound's demuxer reads.
        assert_eq!(
            tail_range(place, total),
            Some((moov_at - TAIL_LEAD, bytes.len() - 1))
        );
        // Without the length the end cannot be asked for.
        assert_eq!(tail_range(place, None), None);
        // An end piece past the cap is left to the front.
        let far = MoovPlace::After { from: 10 };
        assert_eq!(tail_range(far, Some(10 + MAX_TAIL + 1)), None);
        // Once the front holds it all, the index is found in place.
        assert_eq!(
            moov_place(&bytes, total),
            MoovPlace::At {
                offset: moov_at,
                len: 308
            }
        );
        // The sound's demuxer scans the whole file: the end piece holds what it reads of the media data.
        let source = Source::pending();
        let head = dc_http::download::Head {
            partial: true,
            start: 0,
            total: total.map(|total| total as u64),
            content_type: String::new(),
        };
        source.front_head(&head, usize::MAX);
        source.front_piece(&bytes[..40]);
        assert_eq!(source.demux_len(), total);
    }

    #[test]
    fn webm_fragments_and_open_ended_media_are_read_whole() {
        assert_eq!(
            moov_place(&[0x1A, 0x45, 0xDF, 0xA3, 0, 0, 0, 0], None),
            MoovPlace::Whole
        );
        let mut fragmented = top(b"ftyp", 16);
        fragmented.extend_from_slice(&top(b"moof", 40));
        assert_eq!(moov_place(&fragmented, None), MoovPlace::Whole);
        let mut open = top(b"ftyp", 16);
        open.extend_from_slice(&[0, 0, 0, 0]);
        open.extend_from_slice(b"mdat");
        assert_eq!(moov_place(&open, None), MoovPlace::Whole);
        let mut no_index = top(b"ftyp", 16);
        no_index.extend_from_slice(&top(b"free", 4));
        assert_eq!(
            moov_place(&no_index, Some(no_index.len())),
            MoovPlace::Whole
        );
    }

    #[test]
    fn a_64_bit_box_length_is_read() {
        let mut bytes = top(b"ftyp", 16);
        bytes.extend_from_slice(&1u32.to_be_bytes());
        bytes.extend_from_slice(b"mdat");
        bytes.extend_from_slice(&(1_000_000u64).to_be_bytes());
        let total = Some(24 + 1_000_000 + 100);
        assert_eq!(
            moov_place(&bytes, total),
            MoovPlace::After {
                from: 24 + 1_000_000
            }
        );
        // A length past the announced file is not a box.
        assert!(top_boxes(&bytes, 0, Some(100)).len() == 1);
    }

    #[test]
    fn reads_wait_for_their_bytes_and_see_the_end_piece() {
        let (bytes, moov_at, moov_len) = file(false);
        let source = Source::pending();
        let head = dc_http::download::Head {
            partial: true,
            start: 0,
            total: Some(bytes.len() as u64),
            content_type: String::new(),
        };
        assert!(source.front_head(&head, usize::MAX));
        let (more, tail) = source.front_piece(&bytes[..40]);
        assert!(more);
        let start = moov_at - TAIL_LEAD;
        assert_eq!(tail, Some((start, bytes.len() - 1)));
        let never = || false;
        // The index is not there yet; a cancelled wait says so.
        assert_eq!(
            source.index(&|| true).err(),
            Some(ReadError::Cancelled)
        );
        let tail_head = dc_http::download::Head {
            start: start as u64,
            ..head.clone()
        };
        assert!(source.tail_head(&tail_head, start));
        assert!(source.tail_piece(&bytes[start..]));
        match source.index(&never) {
            Ok(Index::Moov { header, total }) => {
                // `ftyp`, an empty `mdat`, then the `moov` box from the end piece.
                assert_eq!(header[..24], bytes[..24]);
                assert_eq!(&header[24..32], &[0, 0, 0, 8, b'm', b'd', b'a', b't']);
                assert_eq!(header[32..], bytes[moov_at..moov_at + moov_len]);
                assert_eq!(total, bytes.len());
            }
            _ => panic!("the index is in the end piece"),
        }
        // A sample in the media data waits for the front, on another thread.
        let reader = Arc::clone(&source);
        let waiter = std::thread::spawn(move || reader.read(100, 50, &|| false, <[u8]>::to_vec));
        std::thread::sleep(Duration::from_millis(60));
        assert!(!waiter.is_finished());
        source.front_piece(&bytes[40..]);
        source.front_done(Ok(()));
        assert_eq!(waiter.join().unwrap(), Ok(bytes[100..150].to_vec()));
        assert_eq!(source.whole().as_deref(), Some(&bytes));
        // Past the end is an error, not a wait.
        assert!(matches!(
            source.read(bytes.len(), 1, &never, |_| ()),
            Err(ReadError::Failed(_))
        ));
    }

    #[test]
    fn a_server_without_ranges_gets_no_end_request_and_a_200_end_answer_is_dropped() {
        let (bytes, moov_at, _) = file(false);
        let source = Source::pending();
        let head = dc_http::download::Head {
            partial: false,
            start: 0,
            total: Some(bytes.len() as u64),
            content_type: String::new(),
        };
        assert!(source.front_head(&head, usize::MAX));
        assert_eq!(source.front_piece(&bytes[..40]).1, None);

        let ranged = Source::pending();
        assert!(ranged.front_head(
            &dc_http::download::Head {
                partial: true,
                ..head.clone()
            },
            usize::MAX
        ));
        assert!(ranged.front_piece(&bytes[..40]).1.is_some());
        // The end answer came back whole: the piece is dropped, the front goes on.
        assert!(!ranged.tail_head(&head, moov_at));
        ranged.front_piece(&bytes[40..]);
        ranged.front_done(Ok(()));
        assert!(matches!(ranged.index(&|| false), Ok(Index::Whole(_))));
    }

    #[test]
    fn the_blocking_reader_reads_seeks_and_ends() {
        use std::io::{Read, Seek, SeekFrom};
        let bytes: Vec<u8> = (0..=255u8).cycle().take(4000).collect();
        let source = Source::complete(Arc::new(bytes.clone()));
        let mut reader = Reader::new(source, Arc::new(|| false));
        let mut buf = [0u8; 10];
        assert_eq!(reader.read(&mut buf).unwrap(), 10);
        assert_eq!(&buf, &bytes[..10]);
        reader.seek(SeekFrom::End(-4)).unwrap();
        let mut rest = Vec::new();
        reader.read_to_end(&mut rest).unwrap();
        assert_eq!(rest, bytes[3996..]);
    }

    /// A 1.5 s AV1 + AAC file with its index first (`ftyp`, `moov`, `free`, `mdat`).
    const AV1_AAC: &[u8] = include_bytes!("../../tests/fixtures/av1_clip.mp4");

    fn ranged_head(total: usize) -> dc_http::download::Head {
        dc_http::download::Head {
            partial: true,
            start: 0,
            total: Some(total as u64),
            content_type: String::new(),
        }
    }

    /// Decodes the sound of `source` as it streams, on another thread; the result is the samples decoded by the time
    /// the first ones came out, or `None` when the decode ended without any.
    fn first_sound(source: &Arc<Source>) -> std::sync::mpsc::Receiver<Option<usize>> {
        let (sender, receiver) = std::sync::mpsc::channel();
        let source = Arc::clone(source);
        std::thread::spawn(move || {
            let reader = Reader::new(Arc::clone(&source), Arc::new(|| false));
            let scanned = source.demux_len().map(|len| len as u64);
            let mut sender = Some(sender);
            let _ = dc_voice::sound::decode_stream(reader, scanned, |samples| {
                if let Some(sender) = sender.take() {
                    let _ = sender.send(Some(samples.len()));
                }
                true
            });
            if let Some(sender) = sender {
                let _ = sender.send(None);
            }
        });
        receiver
    }

    #[test]
    fn the_sound_of_a_faststart_file_starts_before_its_last_byte() {
        let source = Source::pending();
        assert!(source.front_head(&ranged_head(AV1_AAC.len()), usize::MAX));
        // Everything but the last byte: the demuxer must not reach for the media data's end to open the file.
        source.front_piece(&AV1_AAC[..AV1_AAC.len() - 1]);
        let sound = first_sound(&source);
        let first = sound.recv_timeout(Duration::from_secs(10));
        source.front_piece(&AV1_AAC[AV1_AAC.len() - 1..]);
        source.front_done(Ok(()));
        assert!(matches!(first, Ok(Some(count)) if count > 0), "{first:?}");
    }

    /// `AV1_AAC` laid out with its index last, after `pad` more bytes of media data: `ftyp`, `mdat`, `moov`, with the
    /// sample offsets moved to match.
    fn index_last(pad: usize) -> Vec<u8> {
        let boxes = top_boxes(AV1_AAC, 0, Some(AV1_AAC.len()));
        let part = |kind: &[u8; 4]| {
            let top = boxes.iter().find(|top| &top.kind == kind).unwrap();
            &AV1_AAC[top.offset..top.offset + top.len.unwrap()]
        };
        let (ftyp, mut moov, mdat) = (part(b"ftyp"), part(b"moov").to_vec(), part(b"mdat"));
        let old_payload = boxes.iter().find(|top| &top.kind == b"mdat").unwrap().offset + 8;
        let new_payload = ftyp.len() + 8 + pad;
        let mut at = 0;
        while let Some(found) = moov[at..].windows(4).position(|window| window == b"stco") {
            let table = at + found + 4;
            let count = u32::from_be_bytes(moov[table + 4..table + 8].try_into().unwrap()) as usize;
            for entry in 0..count {
                let slot = table + 8 + entry * 4;
                let offset = u32::from_be_bytes(moov[slot..slot + 4].try_into().unwrap()) as usize;
                let moved = (offset - old_payload + new_payload) as u32;
                moov[slot..slot + 4].copy_from_slice(&moved.to_be_bytes());
            }
            at = table + 8 + count * 4;
        }
        let mut out = ftyp.to_vec();
        out.extend_from_slice(&((mdat.len() + pad) as u32).to_be_bytes());
        out.extend_from_slice(b"mdat");
        out.resize(new_payload, 0);
        out.extend_from_slice(&mdat[8..]);
        out.extend_from_slice(&moov);
        out
    }

    #[test]
    fn the_sound_of_a_file_indexed_last_starts_from_the_end_piece() {
        // Far more media data than the demuxer's read-ahead, so it seeks over most of it and reads its end.
        let bytes = index_last(4 * dc_voice::sound::STREAM_READ_AHEAD);
        let source = Source::pending();
        assert!(source.front_head(&ranged_head(bytes.len()), usize::MAX));
        let (more, tail) = source.front_piece(&bytes[..64]);
        assert!(more);
        let (start, to) = tail.expect("the index is asked for apart");
        let mut tail_head = ranged_head(bytes.len());
        tail_head.start = start as u64;
        assert!(source.tail_head(&tail_head, start));
        assert!(source.tail_piece(&bytes[start..=to]));
        // Only the file's first 64 bytes and its end piece are in.
        assert!(matches!(source.index(&|| false), Ok(Index::Moov { .. })));
        let sound = first_sound(&source);
        let first = sound.recv_timeout(Duration::from_secs(10));
        source.front_piece(&bytes[64..]);
        source.front_done(Ok(()));
        assert!(matches!(first, Ok(Some(count)) if count > 0), "{first:?}");
    }

    #[test]
    fn a_failed_or_short_download_wakes_the_readers_with_its_reason() {
        let source = Source::pending();
        let head = dc_http::download::Head {
            partial: true,
            start: 0,
            total: Some(100),
            content_type: String::new(),
        };
        source.front_head(&head, usize::MAX);
        source.front_piece(&[0; 10]);
        source.front_done(Ok(()));
        assert_eq!(
            source.read(50, 10, &|| false, |_| ()),
            Err(ReadError::Failed("video download ended early".to_owned()))
        );
    }
}
