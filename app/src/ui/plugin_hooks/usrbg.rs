//! USRBG (Vencord `src/plugins/usrbg`, GPL-3.0-or-later): the list of USRBG banners (`usrbg.is-hardly.online/users`)
//! is fetched once while the plugin is on. A person on it gets that banner in profiles (`getPreviewBanner`), unless
//! they have a banner of their own and `nitroFirst` is the Nitro banner; with `voiceBackground` their voice tile
//! (without a camera or stream) shows it as its background, covering it, in place of the tile's colour. The plugin
//! card has "Get your own USRBG banner". Not part of the pinned client.

use super::super::Root;
use super::dataset_cache::{
    LookupLru, OptUserId, VisitOptStr, atomic_write_file, binary_search_u64, is_file_fresh,
    read_str, read_u32, write_str,
};
use crate::plugins::State;
use dc_state::Id;
use serde::de::{self, DeserializeSeed, Deserializer, IgnoredAny, MapAccess, Visitor};
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::fmt;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

const ID: &str = "USRBG";
const API_URL: &str = "https://usrbg.is-hardly.online/users";
pub(in crate::ui) const KEY: &str = "plugin-usrbg";
const GUIDE: &str = "https://github.com/AutumnVN/usrbg#how-to-request-your-own-usrbg-banner";
const DISK_FILE: &str = "usrbg.v1.bin";
const DISK_MAGIC: &[u8; 8] = b"GVUBG001";
const DISK_TTL: Duration = Duration::from_secs(6 * 60 * 60);
const MAX_META_STR: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Settings {
    nitro_first: bool,
    voice_background: bool,
}

fn settings_of(state: &State) -> Option<Settings> {
    if !state.is_on(ID) {
        return None;
    }
    let key = |name: &str| state.value(ID, name);
    let flag = |name: &str| state.value(ID, name) == Value::Bool(true);
    Some(Settings {
        nitro_first: key("nitroFirst") != Value::Bool(false),
        voice_background: flag("voiceBackground"),
    })
}

fn current() -> Option<Settings> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(settings_of)
}

/// Entries per etag index block (1 offset per 64 users instead of 1 per user).
const ETAG_BLOCK: usize = 64;
const TAG_MASK: u8 = 0b1100_0000;
const LEN_MASK: u8 = 0b0011_1111;
const TAG_RAW: u8 = 0b0000_0000;
const TAG_HEX_LOWER: u8 = 0b0100_0000;
const TAG_HEX_UPPER: u8 = 0b1000_0000;
const TAG_RAW_LONG: u8 = 0b1100_0000;

fn hex_nibble_lower(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}

fn hex_nibble_upper(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn encode_etag(out: &mut Vec<u8>, etag: &str) {
    let bytes = etag.as_bytes();
    if !bytes.is_empty() && bytes.len() <= LEN_MASK as usize {
        if bytes.iter().all(|&b| hex_nibble_lower(b).is_some()) {
            out.push(TAG_HEX_LOWER | (bytes.len() as u8));
            for pair in bytes.chunks(2) {
                let hi = hex_nibble_lower(pair[0]).unwrap_or(0);
                let lo = pair.get(1).and_then(|&b| hex_nibble_lower(b)).unwrap_or(0);
                out.push((hi << 4) | lo);
            }
            return;
        }
        if bytes.iter().all(|&b| hex_nibble_upper(b).is_some()) {
            out.push(TAG_HEX_UPPER | (bytes.len() as u8));
            for pair in bytes.chunks(2) {
                let hi = hex_nibble_upper(pair[0]).unwrap_or(0);
                let lo = pair.get(1).and_then(|&b| hex_nibble_upper(b)).unwrap_or(0);
                out.push((hi << 4) | lo);
            }
            return;
        }
    }
    if bytes.len() <= LEN_MASK as usize {
        out.push(TAG_RAW | (bytes.len() as u8));
        out.extend_from_slice(bytes);
    } else {
        out.push(TAG_RAW_LONG);
        let mut len = bytes.len();
        loop {
            let mut b = (len & 0x7f) as u8;
            len >>= 7;
            if len != 0 {
                b |= 0x80;
            }
            out.push(b);
            if len == 0 {
                break;
            }
        }
        out.extend_from_slice(bytes);
    }
}

fn read_varint(buf: &[u8], pos: &mut usize) -> Option<usize> {
    let mut value = 0usize;
    let mut shift = 0u32;
    loop {
        let byte = *buf.get(*pos)?;
        *pos += 1;
        value |= ((byte & 0x7f) as usize) << shift;
        if byte & 0x80 == 0 {
            return Some(value);
        }
        shift += 7;
        if shift >= usize::BITS {
            return None;
        }
    }
}

fn skip_etag(buf: &[u8], pos: &mut usize) -> Option<()> {
    let header = *buf.get(*pos)?;
    *pos += 1;
    let payload = match header & TAG_MASK {
        TAG_RAW => (header & LEN_MASK) as usize,
        TAG_HEX_LOWER | TAG_HEX_UPPER => ((header & LEN_MASK) as usize).div_ceil(2),
        TAG_RAW_LONG => read_varint(buf, pos)?,
        _ => return None,
    };
    *pos = pos.checked_add(payload)?;
    Some(())
}

fn decode_etag(buf: &[u8], mut pos: usize) -> Option<String> {
    const LOWER: &[u8; 16] = b"0123456789abcdef";
    const UPPER: &[u8; 16] = b"0123456789ABCDEF";
    let header = *buf.get(pos)?;
    pos += 1;
    match header & TAG_MASK {
        TAG_RAW => {
            let len = (header & LEN_MASK) as usize;
            let slice = buf.get(pos..pos + len)?;
            std::str::from_utf8(slice).ok().map(str::to_owned)
        }
        TAG_RAW_LONG => {
            let len = read_varint(buf, &mut pos)?;
            let slice = buf.get(pos..pos + len)?;
            std::str::from_utf8(slice).ok().map(str::to_owned)
        }
        tag @ (TAG_HEX_LOWER | TAG_HEX_UPPER) => {
            let len = (header & LEN_MASK) as usize;
            let bytes = buf.get(pos..pos + len.div_ceil(2))?;
            let table = if tag == TAG_HEX_LOWER { LOWER } else { UPPER };
            let mut out = String::with_capacity(len);
            for i in 0..len {
                let b = bytes[i / 2];
                let nibble = if i % 2 == 0 { b >> 4 } else { b & 0x0f };
                out.push(table[nibble as usize] as char);
            }
            Some(out)
        }
        _ => None,
    }
}

/// `UsrbgApiReturn`. The list names every user with a banner (about a hundred thousand), so it is kept packed: the
/// ids sorted, and etags nibble-packed in 64-entry blocks without a per-user offset table.
#[derive(Clone, Debug, Default, PartialEq)]
struct Data {
    endpoint: String,
    bucket: String,
    prefix: String,
    users: Box<[Id]>,
    /// Start offset in `etags` for every `ETAG_BLOCK`-th entry in `users`.
    block_offsets: Box<[u32]>,
    etags: Box<[u8]>,
}

impl Data {
    fn etag(&self, user: Id) -> Option<String> {
        let index = self.users.binary_search(&user).ok()?;
        let mut pos = *self.block_offsets.get(index / ETAG_BLOCK)? as usize;
        for _ in 0..(index % ETAG_BLOCK) {
            skip_etag(&self.etags, &mut pos)?;
        }
        decode_etag(&self.etags, pos)
    }
}

#[derive(Clone, Debug)]
struct DiskData {
    path: PathBuf,
    endpoint: String,
    bucket: String,
    prefix: String,
    user_count: usize,
    block_count: usize,
    etags_len: u32,
    users_offset: u64,
    blocks_offset: u64,
    etags_offset: u64,
}

impl DiskData {
    fn write_from(path: &Path, data: &Data, seq: u64) -> io::Result<Self> {
        let user_count = u32::try_from(data.users.len())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "too many usrbg users"))?;
        let block_count = u32::try_from(data.block_offsets.len())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "too many usrbg blocks"))?;
        let etags_len = u32::try_from(data.etags.len())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "usrbg etags too large"))?;
        atomic_write_file(path, seq, |writer| {
            writer.write_all(DISK_MAGIC)?;
            writer.write_all(&user_count.to_le_bytes())?;
            writer.write_all(&block_count.to_le_bytes())?;
            writer.write_all(&etags_len.to_le_bytes())?;
            write_str(writer, &data.endpoint)?;
            write_str(writer, &data.bucket)?;
            write_str(writer, &data.prefix)?;
            for &id in data.users.iter() {
                writer.write_all(&id.to_le_bytes())?;
            }
            for &off in data.block_offsets.iter() {
                writer.write_all(&off.to_le_bytes())?;
            }
            writer.write_all(&data.etags)
        })?;
        Self::open(path)
    }

    fn open(path: &Path) -> io::Result<Self> {
        let mut file = File::open(path)?;
        let file_len = file.metadata()?.len();
        let mut magic = [0u8; 8];
        file.read_exact(&mut magic)?;
        if &magic != DISK_MAGIC {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "bad usrbg magic"));
        }
        let user_count = read_u32(&mut file)? as usize;
        let block_count = read_u32(&mut file)? as usize;
        let etags_len = read_u32(&mut file)?;
        if block_count != user_count.div_ceil(ETAG_BLOCK) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "usrbg block count mismatch",
            ));
        }
        let endpoint = read_str(&mut file, MAX_META_STR)?;
        let bucket = read_str(&mut file, MAX_META_STR)?;
        let prefix = read_str(&mut file, MAX_META_STR)?;
        let users_offset = file.stream_position()?;
        let users_bytes = (user_count as u64)
            .checked_mul(8)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "usrbg overflow"))?;
        let blocks_offset = users_offset
            .checked_add(users_bytes)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "usrbg overflow"))?;
        let blocks_bytes = (block_count as u64)
            .checked_mul(4)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "usrbg overflow"))?;
        let etags_offset = blocks_offset
            .checked_add(blocks_bytes)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "usrbg overflow"))?;
        let expected_len = etags_offset
            .checked_add(u64::from(etags_len))
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "usrbg overflow"))?;
        if file_len != expected_len {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "usrbg file length mismatch",
            ));
        }
        Ok(Self {
            path: path.to_path_buf(),
            endpoint,
            bucket,
            prefix,
            user_count,
            block_count,
            etags_len,
            users_offset,
            blocks_offset,
            etags_offset,
        })
    }

    fn etag(&self, user: Id) -> io::Result<Option<String>> {
        if self.user_count == 0 {
            return Ok(None);
        }
        let mut file = File::open(&self.path)?;
        let Some(index) = binary_search_u64(&mut file, self.users_offset, self.user_count, user)?
        else {
            return Ok(None);
        };
        let block_idx = index / ETAG_BLOCK;
        file.seek(SeekFrom::Start(self.blocks_offset + (block_idx as u64) * 4))?;
        let start = read_u32(&mut file)?;
        let end = if block_idx + 1 < self.block_count {
            read_u32(&mut file)?
        } else {
            self.etags_len
        };
        if end < start || end > self.etags_len {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "corrupt usrbg block offsets",
            ));
        }
        let mut block = vec![0u8; (end - start) as usize];
        file.seek(SeekFrom::Start(self.etags_offset + u64::from(start)))?;
        file.read_exact(&mut block)?;
        let mut pos = 0usize;
        for _ in 0..(index % ETAG_BLOCK) {
            skip_etag(&block, &mut pos)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "corrupt usrbg etag"))?;
        }
        Ok(decode_etag(&block, pos))
    }

    fn image_url(&self, user: Id) -> io::Result<Option<String>> {
        let Some(etag) = self.etag(user)? else {
            return Ok(None);
        };
        Ok(Some(format!(
            "{}/{}/{}{user}?{etag}",
            self.endpoint, self.bucket, self.prefix
        )))
    }
}

enum Store {
    Memory(Arc<Data>),
    Disk(Arc<DiskData>),
}

static STORE: RwLock<Option<(u64, Store)>> = RwLock::new(None);
static GENERATION: AtomicU64 = AtomicU64::new(0);

thread_local! {
    static LRU: RefCell<LookupLru<String>> = RefCell::new(LookupLru::default());
    static ASKED: Cell<bool> = const { Cell::new(false) };
}

fn pack_spans(
    endpoint: String,
    bucket: String,
    prefix: String,
    mut spans: Vec<(Id, u32, u32)>,
    raw_etags: &[u8],
) -> Option<Data> {
    spans.sort_unstable_by_key(|(id, _, _)| *id);
    spans.dedup_by_key(|(id, _, _)| *id);
    let mut users = Vec::with_capacity(spans.len());
    let mut block_offsets = Vec::with_capacity(spans.len().div_ceil(ETAG_BLOCK));
    let mut etags = Vec::with_capacity(spans.len() * 14);
    for (idx, (id, start, len)) in spans.into_iter().enumerate() {
        if idx % ETAG_BLOCK == 0 {
            block_offsets.push(u32::try_from(etags.len()).ok()?);
        }
        let start = start as usize;
        let end = start.checked_add(len as usize)?;
        let etag = std::str::from_utf8(raw_etags.get(start..end)?).ok()?;
        encode_etag(&mut etags, etag);
        users.push(id);
    }
    Some(Data {
        endpoint,
        bucket,
        prefix,
        users: users.into_boxed_slice(),
        block_offsets: block_offsets.into_boxed_slice(),
        etags: etags.into_boxed_slice(),
    })
}

/// Zero-AST streaming parser for `usrbg.is-hardly.online/users`.
fn parse_bytes(bytes: &[u8]) -> Option<Data> {
    struct UsersSeed<'a> {
        spans: &'a mut Vec<(Id, u32, u32)>,
        raw_etags: &'a mut Vec<u8>,
        seen: &'a mut bool,
    }
    impl<'de> DeserializeSeed<'de> for UsersSeed<'_> {
        type Value = ();

        fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
            deserializer.deserialize_any(self)
        }
    }
    impl<'de> Visitor<'de> for UsersSeed<'_> {
        type Value = ();

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("usrbg users map")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
            *self.seen = true;
            while let Some(OptUserId(user)) = map.next_key::<OptUserId>()? {
                if let Some(id) = user {
                    let start = self.raw_etags.len();
                    let mut append = |etag: &str| {
                        self.raw_etags.extend_from_slice(etag.as_bytes());
                    };
                    if map.next_value_seed(VisitOptStr(&mut append))?
                        && let (Ok(start_u32), Ok(len_u32)) = (
                            u32::try_from(start),
                            u32::try_from(self.raw_etags.len() - start),
                        )
                    {
                        self.spans.push((id, start_u32, len_u32));
                    } else {
                        self.raw_etags.truncate(start);
                    }
                } else {
                    map.next_value::<IgnoredAny>()?;
                }
            }
            Ok(())
        }

        fn visit_bool<E: de::Error>(self, _: bool) -> Result<(), E> {
            Ok(())
        }
        fn visit_i64<E: de::Error>(self, _: i64) -> Result<(), E> {
            Ok(())
        }
        fn visit_u64<E: de::Error>(self, _: u64) -> Result<(), E> {
            Ok(())
        }
        fn visit_f64<E: de::Error>(self, _: f64) -> Result<(), E> {
            Ok(())
        }
        fn visit_str<E: de::Error>(self, _: &str) -> Result<(), E> {
            Ok(())
        }
        fn visit_unit<E: de::Error>(self) -> Result<(), E> {
            Ok(())
        }
        fn visit_none<E: de::Error>(self) -> Result<(), E> {
            Ok(())
        }
        fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
            while seq.next_element::<IgnoredAny>()?.is_some() {}
            Ok(())
        }
    }

    struct RootVisitor;
    impl<'de> Visitor<'de> for RootVisitor {
        type Value = Option<Data>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("usrbg response object")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Option<Data>, A::Error> {
            let mut endpoint: Option<String> = None;
            let mut bucket: Option<String> = None;
            let mut prefix: Option<String> = None;
            let mut spans = Vec::new();
            let mut raw_etags = Vec::new();
            let mut users_seen = false;
            while let Some(key) = map.next_key::<String>()? {
                match key.as_str() {
                    "endpoint" => {
                        let mut set = |s: &str| endpoint = Some(s.to_owned());
                        map.next_value_seed(VisitOptStr(&mut set))?;
                    }
                    "bucket" => {
                        let mut set = |s: &str| bucket = Some(s.to_owned());
                        map.next_value_seed(VisitOptStr(&mut set))?;
                    }
                    "prefix" => {
                        let mut set = |s: &str| prefix = Some(s.to_owned());
                        map.next_value_seed(VisitOptStr(&mut set))?;
                    }
                    "users" => {
                        map.next_value_seed(UsersSeed {
                            spans: &mut spans,
                            raw_etags: &mut raw_etags,
                            seen: &mut users_seen,
                        })?;
                    }
                    _ => {
                        map.next_value::<IgnoredAny>()?;
                    }
                }
            }
            if !users_seen {
                return Ok(None);
            }
            let (Some(endpoint), Some(bucket), Some(prefix)) = (endpoint, bucket, prefix) else {
                return Ok(None);
            };
            Ok(pack_spans(endpoint, bucket, prefix, spans, &raw_etags))
        }
    }

    let mut de = serde_json::Deserializer::from_slice(bytes);
    de.deserialize_map(RootVisitor).ok().flatten()
}

fn install_data(data: Data) {
    let seq = GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
    if !cfg!(test)
        && let Some(cache_dir) = crate::storage::cache_dir()
    {
        let path = cache_dir.join(DISK_FILE);
        if let Ok(disk) = DiskData::write_from(&path, &data, seq) {
            if let Ok(mut slot) = STORE.write() {
                *slot = Some((seq, Store::Disk(Arc::new(disk))));
            }
            return;
        }
    }
    if let Ok(mut slot) = STORE.write() {
        *slot = Some((seq, Store::Memory(Arc::new(data))));
    }
}

/// Parses raw USRBG HTTP bytes off the UI thread and spills directly to `cache_dir()/usrbg.v1.bin`.
pub(crate) fn ingest_bytes(bytes: &[u8]) -> bool {
    let Some(data) = parse_bytes(bytes) else {
        return false;
    };
    install_data(data);
    true
}

fn parse(body: &Value) -> Option<Data> {
    let mut pairs: Vec<(Id, &str)> = body["users"]
        .as_object()?
        .iter()
        .filter_map(|(id, etag)| Some((id.parse().ok()?, etag.as_str()?)))
        .collect();
    pairs.sort_unstable_by_key(|(id, _)| *id);
    pairs.dedup_by_key(|(id, _)| *id);
    let mut users = Vec::with_capacity(pairs.len());
    let mut block_offsets = Vec::with_capacity(pairs.len().div_ceil(ETAG_BLOCK));
    let mut etags = Vec::with_capacity(pairs.len() * 14);
    for (idx, (id, etag)) in pairs.into_iter().enumerate() {
        if idx % ETAG_BLOCK == 0 {
            block_offsets.push(u32::try_from(etags.len()).ok()?);
        }
        encode_etag(&mut etags, etag);
        users.push(id);
    }
    Some(Data {
        endpoint: body["endpoint"].as_str()?.to_owned(),
        bucket: body["bucket"].as_str()?.to_owned(),
        prefix: body["prefix"].as_str()?.to_owned(),
        users: users.into_boxed_slice(),
        block_offsets: block_offsets.into_boxed_slice(),
        etags: etags.into_boxed_slice(),
    })
}

/// `getImageUrl`.
fn image_url(data: &Data, user: Id) -> Option<String> {
    let etag = data.etag(user)?;
    Some(format!(
        "{}/{}/{}{user}?{etag}",
        data.endpoint, data.bucket, data.prefix
    ))
}

fn lookup_url(user: Id) -> Option<String> {
    let (generation, store) = {
        let guard = STORE.read().ok()?;
        let (gen_id, store) = guard.as_ref()?;
        match store {
            Store::Memory(data) => return image_url(data, user),
            Store::Disk(disk) => (*gen_id, Arc::clone(disk)),
        }
    };
    LRU.with(|cache| {
        cache
            .borrow_mut()
            .get_or_insert_with(generation, user, || store.image_url(user).ok().flatten())
    })
}

/// `patchBannerUrl`: the USRBG banner to show instead, if any (`has_banner`: the profile's own banner).
pub(in crate::ui) fn usrbg_banner(user: Id, has_banner: bool) -> Option<String> {
    let settings = current()?;
    if has_banner && settings.nitro_first {
        return None;
    }
    lookup_url(user)
}

/// `getVoiceBackgroundStyles`: the banner behind a voice tile, with `voiceBackground`.
pub(in crate::ui) fn usrbg_voice_background(user: Id) -> Option<String> {
    current().filter(|settings| settings.voice_background)?;
    lookup_url(user)
}

impl Root {
    /// `start`: reuses a fresh `usrbg.v1.bin` table when available, else fetches once while the plugin is on.
    pub(in crate::ui) fn usrbg_prepare(&mut self) {
        if ASKED.with(Cell::get) || current().is_none() {
            return;
        }
        ASKED.with(|asked| asked.set(true));
        if !cfg!(test)
            && let Some(cache_dir) = crate::storage::cache_dir()
        {
            let path = cache_dir.join(DISK_FILE);
            if is_file_fresh(&path, DISK_TTL)
                && let Ok(disk) = DiskData::open(&path)
            {
                let seq = GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
                if let Ok(mut slot) = STORE.write() {
                    *slot = Some((seq, Store::Disk(Arc::new(disk))));
                }
                return;
            }
        }
        let _ = self.requests.send(crate::net::Request::FetchPublicJson {
            key: KEY.to_owned(),
            url: API_URL.to_owned(),
        });
    }

    /// The list arrived (`res.ok`): banners of the profiles already open are asked for. True when the key was ours.
    pub(in crate::ui) fn usrbg_fetched(
        &mut self,
        key: &str,
        body: &Value,
        cx: &mut gpui::Context<Self>,
    ) -> bool {
        if key != KEY {
            return false;
        }
        let ok = if let Some(streamed) = body.get("streamed").and_then(Value::as_bool) {
            streamed
        } else if let Some(data) = parse(body) {
            install_data(data);
            true
        } else {
            false
        };
        if ok {
            let users: Vec<Id> = self
                .fetched
                .keys()
                .filter_map(|key| key.strip_prefix("profile:")?.parse().ok())
                .collect();
            for user in users {
                if let Some(body) = self.fetched.get(&format!("profile:{user}")).cloned()
                    && let Some((key, url)) =
                        super::super::profile_art::banner_source(user, self.guild, &body)
                {
                    self.request_image(key, url);
                }
            }
            cx.notify();
        }
        true
    }

    /// The plugin card's `settingsAboutComponent`: the link button to USRBG's guide.
    pub(in crate::ui) fn usrbg_settings(&self, cx: &mut gpui::Context<Self>) -> gpui::AnyElement {
        use super::super::{color, icon};
        use gpui::{
            InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled,
            div, px,
        };
        div()
            .id("usrbg-guide")
            .min_h(px(38.))
            .px(px(15.))
            .py(px(7.))
            .rounded(px(8.))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(4.))
            .cursor_pointer()
            .border_1()
            .border_color(color("--control-secondary-border-default"))
            .bg(color("--control-secondary-background-default"))
            .text_color(color("--control-secondary-text-default"))
            .text_size(px(16.))
            .child("Get your own USRBG banner")
            .child(icon(
                "link_external_small",
                16.,
                "--control-secondary-text-default",
            ))
            .on_click(cx.listener(|_, _, _, cx| cx.open_url(GUIDE)))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn banners_follow_the_list_and_nitro_first() {
        let data = parse(&json!({
            "endpoint": "https://e", "bucket": "b", "prefix": "p/",
            "users": {"9": "nine", "5": "tag", "7": ""}
        }))
        .unwrap();
        assert_eq!(image_url(&data, 5).as_deref(), Some("https://e/b/p/5?tag"));
        assert_eq!(image_url(&data, 9).as_deref(), Some("https://e/b/p/9?nine"));
        assert_eq!(image_url(&data, 7).as_deref(), Some("https://e/b/p/7?"));
        assert_eq!(image_url(&data, 6), None);
        let mut state = State::default();
        assert_eq!(settings_of(&state), None);
        state.set_enabled(ID, true);
        assert_eq!(
            settings_of(&state),
            Some(Settings {
                nitro_first: true,
                voice_background: true
            })
        );
    }

    #[test]
    fn packed_etags_roundtrip_hex_arbitrary_and_multi_block() {
        let mut users = serde_json::Map::new();
        let long_etag = "x".repeat(90);
        let cases: Vec<(Id, String)> = (0..150u64)
            .map(|i| {
                let etag = match i % 6 {
                    0 => format!("{i:032x}"),
                    1 => format!("{i:017x}"),
                    2 => format!("{i:016X}"),
                    3 => String::new(),
                    4 => format!("non-hex-{i}-ü"),
                    _ => long_etag.clone(),
                };
                (1000 + i * 3, etag)
            })
            .collect();
        for (id, etag) in &cases {
            users.insert(id.to_string(), Value::String(etag.clone()));
        }
        let data = parse(&json!({
            "endpoint": "https://e", "bucket": "b", "prefix": "p/",
            "users": users
        }))
        .unwrap();
        assert_eq!(data.block_offsets.len(), 3);
        for (id, etag) in &cases {
            assert_eq!(data.etag(*id).as_deref(), Some(etag.as_str()));
        }
        assert_eq!(data.etag(1001), None);

        // Streaming byte parser and versioned disk table match in-memory lookups identically.
        let raw = serde_json::to_vec(&json!({
            "endpoint": "https://e", "bucket": "b", "prefix": "p/",
            "users": users, "ignored": [1, 2, 3]
        }))
        .unwrap();
        let streamed = parse_bytes(&raw).expect("stream parse usrbg");
        assert_eq!(streamed, data);

        let dir = std::env::temp_dir().join(format!("cloudcord-usrbg-test-{}", std::process::id()));
        let path = dir.join(DISK_FILE);
        let disk = DiskData::write_from(&path, &streamed, 1).expect("write usrbg.v1.bin");
        for (id, etag) in &cases {
            assert_eq!(
                disk.image_url(*id).unwrap().as_deref(),
                Some(format!("https://e/b/p/{id}?{etag}").as_str())
            );
        }
        assert_eq!(disk.image_url(1001).unwrap(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
