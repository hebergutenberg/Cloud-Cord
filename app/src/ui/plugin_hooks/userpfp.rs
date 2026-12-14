//! UserPFP (Equicord `src/equicordplugins/userpfp`, GPL-3.0-or-later): avatars of the UserPFP list (`databaseSource`,
//! fetched while the plugin is on) and the ones you set yourself ("Set Avatar" in a person's menu, kept in this
//! client's storage, seen by you only) replace a person's avatar wherever it is drawn (`getUserAvatarURL`), unless
//! `preferNitro` and they have an animated avatar; a UserPFP-hosted picture is asked for still (`animated=false`, a
//! GIF as PNG), and an animated one (a GIF) plays where the app plays animated avatars. With `overrideServerAvatars` a server avatar gives way to the
//! custom one, or else to the person's own avatar. The "Custom Avatar" dialog shows Original → Local, takes a PNG/GIF
//! URL (Enter saves) or a PNG/JPEG dropped or chosen (a GIF or WebP file asks for a URL instead), and has Delete and
//! Save. The plugin card says it is local only and has "Join UserPFP Server" and "Support UserPFP here". The remote
//! list wins over a local entry for the same person, as the original merges them. Not part of the pinned client.
//!
//! GAP: the "Allow Host" notice (the desktop client's content security policy; this client loads any https picture).

use super::super::{Root, color, editor_style, modal};
use super::dataset_cache::{
    LookupLru, OptUserId, VisitOptStr, atomic_write_file, binary_search_u64, is_file_fresh,
    read_str, read_u32, write_str,
};
use crate::editor::{Editor, EditorEvent};
use crate::plugins::State;
use dc_state::{Id, User};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AppContext as _, Context, Entity, ExternalPaths, FontWeight, InteractiveElement,
    IntoElement, ParentElement, PathPromptOptions, SharedString, StatefulInteractiveElement,
    Styled, StyledImage as _, Subscription, Window, div, img, px,
};
use serde::de::{self, DeserializeSeed, Deserializer, IgnoredAny, MapAccess, Visitor};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fmt;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

const ID: &str = "UserPFP";
const STORAGE: &str = "plugin-userpfp-avatars";
const USERPFP_IMG_URL: &str = "https://raw.githubusercontent.com/UserPFP/img";
const INVITE_LINK: &str = "https://discord.gg/userpfp-1129784704267210844";
/// UserPFP's own donation page, as the plugin card links it (not this project's support link).
const DONATION_URL: &str = "https://ko-fi.com/coolesding";
pub(in crate::ui) const KEY: &str = "plugin-userpfp-database";
const DISK_FILE: &str = "userpfp.v1.bin";
const DISK_MAGIC: &[u8; 8] = b"GVUFP001";
const DISK_TTL: Duration = Duration::from_secs(6 * 60 * 60);
const MAX_SOURCE_STR: usize = 4096;

#[derive(Clone, Debug, PartialEq)]
struct Settings {
    override_server: bool,
    prefer_nitro: bool,
    source: String,
}

fn settings_of(state: &State) -> Option<Settings> {
    if !state.master || !state.enabled(ID) {
        return None;
    }
    let key = |name: &str| state.value(ID, name);
    let flag = |name: &str| state.value(ID, name) == Value::Bool(true);
    Some(Settings {
        override_server: flag("overrideServerAvatars"),
        prefer_nitro: key("preferNitro") != Value::Bool(false),
        source: key("databaseSource")
            .as_str()
            .unwrap_or_default()
            .to_owned(),
    })
}

fn current() -> Option<Arc<Settings>> {
    if crate::plugins::bypassed() {
        return None;
    }
    thread_local! {
        static CACHE: RefCell<Option<(u64, Option<Arc<Settings>>)>> = const { RefCell::new(None) };
    }
    let rev = crate::plugins::revision();
    let cfg = CACHE.with(|cell| {
        let mut guard = cell.borrow_mut();
        if let Some((cached_rev, cfg)) = guard.as_ref()
            && *cached_rev == rev
        {
            return cfg.clone();
        }
        let next = crate::plugins::with(settings_of).map(Arc::new);
        *guard = Some((rev, next.clone()));
        next
    });
    if cfg.is_some() {
        crate::plugins::note(ID);
    }
    cfg
}

/// Prefix tag bytes inside `PackedUrls::data`.
const URL_VERBATIM: char = '\x00';
const URL_USERPFP_IMG: char = '\x01';

/// Sorted, prefix-compressed table for the remote UserPFP list (avoids per-entry heap `String`s and repeating
/// `USERPFP_IMG_URL` thousands of times).
#[derive(Default)]
struct PackedUrls {
    users: Box<[Id]>,
    ends: Box<[u32]>,
    data: String,
}

fn decode_packed_url(entry: &str) -> Option<String> {
    if let Some(rest) = entry.strip_prefix(URL_USERPFP_IMG) {
        let mut out = String::with_capacity(USERPFP_IMG_URL.len() + rest.len());
        out.push_str(USERPFP_IMG_URL);
        out.push_str(rest);
        Some(out)
    } else {
        entry.strip_prefix(URL_VERBATIM).map(str::to_owned)
    }
}

impl PackedUrls {
    fn from_spans(mut spans: Vec<(Id, u32, u32)>, raw: &str) -> Self {
        spans.sort_unstable_by_key(|(id, _, _)| *id);
        spans.dedup_by_key(|(id, _, _)| *id);
        let estimated: usize = spans
            .iter()
            .filter_map(|&(_, s, e)| raw.get(s as usize..e as usize))
            .map(|url| {
                1 + url
                    .strip_prefix(USERPFP_IMG_URL)
                    .map_or(url.len(), str::len)
            })
            .sum();
        let mut users = Vec::with_capacity(spans.len());
        let mut ends = Vec::with_capacity(spans.len());
        let mut data = String::with_capacity(estimated);
        for (id, s, e) in spans {
            let Some(url) = raw.get(s as usize..e as usize) else {
                continue;
            };
            if let Some(rest) = url.strip_prefix(USERPFP_IMG_URL) {
                data.push(URL_USERPFP_IMG);
                data.push_str(rest);
            } else {
                data.push(URL_VERBATIM);
                data.push_str(url);
            }
            let Ok(end) = u32::try_from(data.len()) else {
                break;
            };
            users.push(id);
            ends.push(end);
        }
        Self {
            users: users.into_boxed_slice(),
            ends: ends.into_boxed_slice(),
            data,
        }
    }

    fn from_remote(remote: &serde_json::Map<String, Value>) -> Self {
        let mut pairs: Vec<(Id, &str)> = remote
            .iter()
            .filter_map(|(id, url)| Some((id.parse::<Id>().ok()?, url.as_str()?)))
            .collect();
        pairs.sort_unstable_by_key(|(id, _)| *id);
        pairs.dedup_by_key(|(id, _)| *id);
        let estimated: usize = pairs
            .iter()
            .map(|(_, url)| {
                1 + url
                    .strip_prefix(USERPFP_IMG_URL)
                    .map_or(url.len(), str::len)
            })
            .sum();
        let mut users = Vec::with_capacity(pairs.len());
        let mut ends = Vec::with_capacity(pairs.len());
        let mut data = String::with_capacity(estimated);
        for (id, url) in pairs {
            if let Some(rest) = url.strip_prefix(USERPFP_IMG_URL) {
                data.push(URL_USERPFP_IMG);
                data.push_str(rest);
            } else {
                data.push(URL_VERBATIM);
                data.push_str(url);
            }
            let Ok(end) = u32::try_from(data.len()) else {
                break;
            };
            users.push(id);
            ends.push(end);
        }
        Self {
            users: users.into_boxed_slice(),
            ends: ends.into_boxed_slice(),
            data,
        }
    }

    fn get(&self, user: Id) -> Option<String> {
        let index = self.users.binary_search(&user).ok()?;
        let start = index.checked_sub(1).map_or(0, |before| self.ends[before]) as usize;
        let entry = self.data.get(start..self.ends[index] as usize)?;
        decode_packed_url(entry)
    }

    fn contains(&self, user: Id) -> bool {
        self.users.binary_search(&user).is_ok()
    }
}

#[derive(Clone, Debug)]
struct DiskUrls {
    path: PathBuf,
    source_url: String,
    user_count: usize,
    data_len: u32,
    users_offset: u64,
    ends_offset: u64,
    data_offset: u64,
}

impl DiskUrls {
    fn write_from(path: &Path, source_url: &str, packed: &PackedUrls, seq: u64) -> io::Result<Self> {
        let user_count = u32::try_from(packed.users.len())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "too many userpfp users"))?;
        let data_len = u32::try_from(packed.data.len())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "userpfp data too large"))?;
        atomic_write_file(path, seq, |writer| {
            writer.write_all(DISK_MAGIC)?;
            writer.write_all(&user_count.to_le_bytes())?;
            writer.write_all(&data_len.to_le_bytes())?;
            write_str(writer, source_url)?;
            for &id in packed.users.iter() {
                writer.write_all(&id.to_le_bytes())?;
            }
            for &end in packed.ends.iter() {
                writer.write_all(&end.to_le_bytes())?;
            }
            writer.write_all(packed.data.as_bytes())
        })?;
        Self::open(path)
    }

    fn open(path: &Path) -> io::Result<Self> {
        let mut file = File::open(path)?;
        let file_len = file.metadata()?.len();
        let mut magic = [0u8; 8];
        file.read_exact(&mut magic)?;
        if &magic != DISK_MAGIC {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "bad userpfp magic",
            ));
        }
        let user_count = read_u32(&mut file)? as usize;
        let data_len = read_u32(&mut file)?;
        let source_url = read_str(&mut file, MAX_SOURCE_STR)?;
        let users_offset = file.stream_position()?;
        let users_bytes = (user_count as u64)
            .checked_mul(8)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "userpfp overflow"))?;
        let ends_offset = users_offset
            .checked_add(users_bytes)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "userpfp overflow"))?;
        let ends_bytes = (user_count as u64)
            .checked_mul(4)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "userpfp overflow"))?;
        let data_offset = ends_offset
            .checked_add(ends_bytes)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "userpfp overflow"))?;
        let expected_len = data_offset
            .checked_add(u64::from(data_len))
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "userpfp overflow"))?;
        if file_len != expected_len {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "userpfp file length mismatch",
            ));
        }
        Ok(Self {
            path: path.to_path_buf(),
            source_url,
            user_count,
            data_len,
            users_offset,
            ends_offset,
            data_offset,
        })
    }

    fn get(&self, user: Id) -> io::Result<Option<String>> {
        if self.user_count == 0 {
            return Ok(None);
        }
        let mut file = File::open(&self.path)?;
        let Some(index) = binary_search_u64(&mut file, self.users_offset, self.user_count, user)?
        else {
            return Ok(None);
        };
        let (start, end) = if let Some(prev) = index.checked_sub(1) {
            file.seek(SeekFrom::Start(self.ends_offset + (prev as u64) * 4))?;
            (read_u32(&mut file)?, read_u32(&mut file)?)
        } else {
            file.seek(SeekFrom::Start(self.ends_offset))?;
            (0, read_u32(&mut file)?)
        };
        if end < start || end > self.data_len {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "corrupt userpfp offsets",
            ));
        }
        let mut buf = vec![0u8; (end - start) as usize];
        file.seek(SeekFrom::Start(self.data_offset + u64::from(start)))?;
        file.read_exact(&mut buf)?;
        let entry = std::str::from_utf8(&buf)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid userpfp utf-8"))?;
        Ok(decode_packed_url(entry))
    }
}

/// Zero-AST streaming parser for UserPFP's `{"avatars": {"<id>": "<url>"}}` JSON.
fn parse_remote_bytes(bytes: &[u8]) -> Option<PackedUrls> {
    struct AvatarsSeed<'a> {
        spans: &'a mut Vec<(Id, u32, u32)>,
        raw: &'a mut String,
        seen: &'a mut bool,
    }
    impl<'de> DeserializeSeed<'de> for AvatarsSeed<'_> {
        type Value = ();

        fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
            deserializer.deserialize_any(self)
        }
    }
    impl<'de> Visitor<'de> for AvatarsSeed<'_> {
        type Value = ();

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("userpfp avatars map")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
            *self.seen = true;
            while let Some(OptUserId(user)) = map.next_key::<OptUserId>()? {
                if let Some(id) = user {
                    let start = self.raw.len();
                    let mut append = |url: &str| self.raw.push_str(url);
                    if map.next_value_seed(VisitOptStr(&mut append))?
                        && let (Ok(s), Ok(e)) =
                            (u32::try_from(start), u32::try_from(self.raw.len()))
                    {
                        self.spans.push((id, s, e));
                    } else {
                        self.raw.truncate(start);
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
        type Value = Option<PackedUrls>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("userpfp response object")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Option<PackedUrls>, A::Error> {
            let mut spans = Vec::new();
            let mut raw = String::new();
            let mut seen = false;
            while let Some(key) = map.next_key::<String>()? {
                if key == "avatars" {
                    map.next_value_seed(AvatarsSeed {
                        spans: &mut spans,
                        raw: &mut raw,
                        seen: &mut seen,
                    })?;
                } else {
                    map.next_value::<IgnoredAny>()?;
                }
            }
            Ok(seen.then(|| PackedUrls::from_spans(spans, &raw)))
        }
    }

    let mut de = serde_json::Deserializer::from_slice(bytes);
    de.deserialize_map(RootVisitor).ok().flatten()
}

enum RemoteStore {
    Memory(Arc<PackedUrls>),
    Disk(Arc<DiskUrls>),
}

static REMOTE: RwLock<Option<(u64, RemoteStore)>> = RwLock::new(None);
static REMOTE_GEN: AtomicU64 = AtomicU64::new(0);

/// Parses raw UserPFP HTTP bytes off the UI thread and spills directly to `cache_dir()/userpfp.v1.bin`.
pub(crate) fn ingest_bytes(source_url: &str, bytes: &[u8]) -> bool {
    let Some(packed) = parse_remote_bytes(bytes) else {
        return false;
    };
    let seq = REMOTE_GEN.fetch_add(1, Ordering::Relaxed) + 1;
    if !cfg!(test)
        && let Some(cache_dir) = crate::storage::cache_dir()
    {
        let path = cache_dir.join(DISK_FILE);
        if let Ok(disk) = DiskUrls::write_from(&path, source_url, &packed, seq) {
            if let Ok(mut slot) = REMOTE.write() {
                *slot = Some((seq, RemoteStore::Disk(Arc::new(disk))));
            }
            return true;
        }
    }
    if let Ok(mut slot) = REMOTE.write() {
        *slot = Some((seq, RemoteStore::Memory(Arc::new(packed))));
    }
    true
}

fn lookup_shared_remote(user: Id) -> Option<String> {
    let (generation, disk) = {
        let guard = REMOTE.read().ok()?;
        let (gen_id, store) = guard.as_ref()?;
        match store {
            RemoteStore::Memory(packed) => return packed.get(user),
            RemoteStore::Disk(disk) => (*gen_id, Arc::clone(disk)),
        }
    };
    REMOTE_LRU.with(|cache| {
        cache
            .borrow_mut()
            .get_or_insert_with(generation, user, || disk.get(user).ok().flatten())
    })
}

/// Combined avatar lookup: in-session overrides win over the remote list, which wins over local storage.
struct AvatarStore {
    local: HashMap<Id, String>,
    remote: PackedUrls,
    use_shared_remote: bool,
    overrides: HashMap<Id, Option<String>>,
}

impl AvatarStore {
    fn from_local(local: HashMap<Id, String>) -> Self {
        Self {
            local,
            remote: PackedUrls::default(),
            use_shared_remote: true,
            overrides: HashMap::new(),
        }
    }

    fn remote_get(&self, user: Id) -> Option<String> {
        if self.use_shared_remote {
            lookup_shared_remote(user)
        } else {
            self.remote.get(user)
        }
    }

    fn get(&self, user: Id) -> Option<String> {
        if let Some(entry) = self.overrides.get(&user) {
            return entry.clone();
        }
        self.remote_get(user)
            .or_else(|| self.local.get(&user).cloned())
    }

    fn contains(&self, user: Id) -> bool {
        if let Some(entry) = self.overrides.get(&user) {
            return entry.is_some();
        }
        let in_remote = if self.use_shared_remote {
            lookup_shared_remote(user).is_some()
        } else {
            self.remote.contains(user)
        };
        in_remote || self.local.contains_key(&user)
    }

    fn apply_remote(&mut self, remote: &serde_json::Map<String, Value>) {
        self.remote = PackedUrls::from_remote(remote);
        self.use_shared_remote = false;
        self.overrides.clear();
    }

    fn apply_shared_remote(&mut self) {
        self.remote = PackedUrls::default();
        self.use_shared_remote = true;
        self.overrides.clear();
    }

    fn set_override(&mut self, user: Id, url: Option<String>) {
        self.overrides.insert(user, url);
    }
}

thread_local! {
    /// `data.avatars`: the local ones, then the remote list over them.
    static AVATARS: RefCell<Option<AvatarStore>> = const { RefCell::new(None) };
    static REMOTE_LRU: RefCell<LookupLru<String>> = RefCell::new(LookupLru::default());
    static ASKED: Cell<bool> = const { Cell::new(false) };
    static DIALOG: RefCell<Option<Dialog>> = const { RefCell::new(None) };
}

struct Dialog {
    user: Id,
    url: Entity<Editor>,
    /// An uploaded file's `data:` URL (the field shows "(uploaded file)").
    upload: Option<String>,
    focus: bool,
    _subs: Vec<Subscription>,
}

fn local() -> HashMap<Id, String> {
    crate::storage::get(STORAGE)
        .and_then(|value| {
            Some(
                value
                    .as_object()?
                    .iter()
                    .filter_map(|(id, url)| Some((id.parse().ok()?, url.as_str()?.to_owned())))
                    .collect(),
            )
        })
        .unwrap_or_default()
}

fn avatars<R>(read: impl FnOnce(&AvatarStore) -> R) -> R {
    AVATARS.with(|cell| {
        let mut cell = cell.borrow_mut();
        read(cell.get_or_insert_with(|| AvatarStore::from_local(local())))
    })
}

/// `getAvatarHook`: the picture to show for `user`, or `None` for their own.
fn custom_url(url: &str, animated: bool) -> String {
    if url.starts_with("data:") {
        return url.to_owned();
    }
    let Ok(mut parsed) = url::Url::parse(url) else {
        return url.to_owned();
    };
    if url.starts_with(USERPFP_IMG_URL) {
        let pairs: Vec<(String, String)> = parsed
            .query_pairs()
            .filter(|(key, _)| key != "animated")
            .map(|(key, value)| (key.into_owned(), value.into_owned()))
            .collect();
        parsed
            .query_pairs_mut()
            .clear()
            .extend_pairs(pairs)
            .append_pair("animated", if animated { "true" } else { "false" });
        if !animated {
            let path = parsed
                .path()
                .replace(".gifv", ".png")
                .replace(".gif", ".png");
            parsed.set_path(&path);
        }
    }
    parsed.to_string()
}

/// The playing file of a custom avatar that moves (a GIF), where the app plays animated avatars: `Some(None)` when
/// the custom avatar is still (the person's own animation must not play over it), `None` without a custom avatar.
pub(in crate::ui) fn userpfp_live_avatar(user: &User) -> Option<Option<(String, String)>> {
    let url = userpfp_avatar(user, true)?;
    let moving = url::Url::parse(&url).is_ok_and(|parsed| {
        let path = parsed.path().to_ascii_lowercase();
        path.ends_with(".gif") || path.ends_with(".gifv")
    });
    Some(moving.then(|| (format!("userpfp-live:{url}"), url)))
}

/// The UserPFP avatar of `user`, as `getUserAvatarURL` would give it.
pub(in crate::ui) fn userpfp_avatar(user: &User, animated: bool) -> Option<String> {
    let settings = current()?;
    if settings.prefer_nitro
        && user
            .avatar
            .as_deref()
            .is_some_and(|hash| hash.starts_with("a_"))
    {
        return None;
    }
    let url = avatars(|list| list.get(user.id))?;
    Some(custom_url(&url, animated))
}

/// `getAvatarServerHook` with `overrideServerAvatars`: the custom avatar, else (for a member with a server avatar)
/// the person's own avatar; `None` keeps the server avatar.
pub(in crate::ui) fn userpfp_server_avatar(
    user: &User,
    has_server_avatar: bool,
) -> Option<(String, String)> {
    current().filter(|settings| settings.override_server)?;
    if let Some(url) = avatars(|list| list.get(user.id)) {
        let url = custom_url(&url, false);
        return Some((format!("userpfp:{url}"), url));
    }
    (has_server_avatar && user.avatar.is_some()).then(|| super::super::avatar_source(user))
}

impl Root {
    /// `start`: reuses a fresh `userpfp.v1.bin` table matching `settings.source`, else fetches once.
    pub(in crate::ui) fn userpfp_prepare(&mut self) {
        if ASKED.with(Cell::get) {
            return;
        }
        let Some(settings) = current() else {
            return;
        };
        ASKED.with(|asked| asked.set(true));
        if settings.source.is_empty() {
            return;
        }
        if !cfg!(test)
            && let Some(cache_dir) = crate::storage::cache_dir()
        {
            let path = cache_dir.join(DISK_FILE);
            if is_file_fresh(&path, DISK_TTL)
                && let Ok(disk) = DiskUrls::open(&path)
                && disk.source_url == settings.source
            {
                let seq = REMOTE_GEN.fetch_add(1, Ordering::Relaxed) + 1;
                if let Ok(mut slot) = REMOTE.write() {
                    *slot = Some((seq, RemoteStore::Disk(Arc::new(disk))));
                }
                return;
            }
        }
        let _ = self.requests.send(crate::net::Request::FetchPublicJson {
            key: KEY.to_owned(),
            url: settings.source.clone(),
        });
    }

    /// The list arrived: `Object.assign(data.avatars, remote.avatars)`. True when the key was ours.
    pub(in crate::ui) fn userpfp_fetched(
        &mut self,
        key: &str,
        body: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        if key != KEY {
            return false;
        }
        if let Some(ok) = body.get("streamed").and_then(Value::as_bool) {
            if ok {
                avatars(|_| ());
                AVATARS.with(|cell| {
                    if let Some(store) = cell.borrow_mut().as_mut() {
                        store.apply_shared_remote();
                    }
                });
                cx.notify();
            }
            return true;
        }
        if let Some(remote) = body["avatars"].as_object() {
            avatars(|_| ());
            AVATARS.with(|cell| {
                if let Some(store) = cell.borrow_mut().as_mut() {
                    store.apply_remote(remote);
                }
            });
            cx.notify();
        }
        true
    }

    /// "Set Avatar" in a person's menu, after a separator.
    pub(in crate::ui) fn with_userpfp_row(
        &self,
        mut items: Vec<super::super::context_menu::Entry>,
        target: super::super::context_menu::Target,
    ) -> Vec<super::super::context_menu::Entry> {
        use super::super::context_menu::{Act, Entry, Row, Target};
        if current().is_none() || !matches!(target, Target::User { .. }) {
            return items;
        }
        items.push(Entry::Separator);
        items.push(Entry::Row(
            Row::new(Act::PluginSetAvatar, "Set Avatar").icon("clips_pencil"),
        ));
        items
    }

    pub(in crate::ui) fn userpfp_open(&mut self, user: Id, cx: &mut Context<Self>) {
        let saved = avatars(|list| list.get(user)).unwrap_or_default();
        let (shown, upload) = if saved.starts_with("data:") {
            ("(uploaded file)".to_owned(), Some(saved))
        } else {
            (saved, None)
        };
        let url = cx.new(|cx| {
            let mut editor = Editor::new(editor_style(), cx);
            editor.set_single_line(true);
            editor.set_placeholder("https://example.com/image.png".to_owned());
            editor.set_text(&shown);
            editor
        });
        let sub = cx.subscribe(
            &url,
            |this: &mut Root, _: Entity<Editor>, event: &EditorEvent, cx| {
                match event {
                    EditorEvent::Submit(_) => this.userpfp_save(cx),
                    EditorEvent::Cancel => this.userpfp_close(cx),
                    EditorEvent::Edited => {
                        // Typing replaces an uploaded file with the URL typed.
                        DIALOG.with(|dialog| {
                            if let Some(dialog) = dialog.borrow_mut().as_mut() {
                                dialog.upload = None;
                            }
                        });
                    }
                }
                cx.notify();
            },
        );
        DIALOG.with(|dialog| {
            *dialog.borrow_mut() = Some(Dialog {
                user,
                url,
                upload,
                focus: true,
                _subs: vec![sub],
            });
        });
        cx.notify();
    }

    fn userpfp_close(&mut self, cx: &mut Context<Self>) {
        DIALOG.with(|dialog| dialog.borrow_mut().take());
        cx.notify();
    }

    fn userpfp_store(&mut self, user: Id, url: Option<String>) {
        avatars(|_| ());
        AVATARS.with(|cell| {
            if let Some(store) = cell.borrow_mut().as_mut() {
                store.set_override(user, url);
            }
        });
        // Only the ones set here are kept (the remote list is fetched again at start).
        let mut kept = local();
        match avatars(|list| list.get(user)) {
            Some(url) => {
                kept.insert(user, url);
            }
            None => {
                kept.remove(&user);
            }
        }
        let value: serde_json::Map<String, Value> = kept
            .into_iter()
            .map(|(id, url)| (id.to_string(), json!(url)))
            .collect();
        crate::storage::set(STORAGE, Value::Object(value));
    }

    /// `saveUserAvatar`: an empty field deletes.
    fn userpfp_save(&mut self, cx: &mut Context<Self>) {
        let Some((user, url)) = DIALOG.with(|dialog| {
            let dialog = dialog.borrow();
            let dialog = dialog.as_ref()?;
            let typed = dialog.url.read(cx).text().trim().to_owned();
            Some((dialog.user, dialog.upload.clone().unwrap_or(typed)))
        }) else {
            return;
        };
        self.userpfp_store(
            user,
            (!url.trim().is_empty()).then(|| url.trim().to_owned()),
        );
        self.userpfp_close(cx);
    }

    fn userpfp_delete(&mut self, cx: &mut Context<Self>) {
        if let Some(user) = DIALOG.with(|dialog| dialog.borrow().as_ref().map(|dialog| dialog.user))
        {
            self.userpfp_store(user, None);
        }
        self.userpfp_close(cx);
    }

    /// `handleFile`: a PNG or JPEG becomes the field's `data:` URL; a GIF or WebP asks for a URL.
    fn userpfp_file(&mut self, path: std::path::PathBuf, cx: &mut Context<Self>) {
        let extension = path
            .extension()
            .map(|extension| extension.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let mime = match extension.as_str() {
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "gif" | "webp" => {
                self.put_app_toast(
                    "GIFs/WebP must be added via URL. Imgur, GitHub, Tenor, Giphy and Discord links work without extra \
                     setup."
                        .to_owned(),
                    false,
                    cx,
                );
                return;
            }
            _ => return,
        };
        cx.spawn(async move |this, cx| {
            let read = cx
                .background_executor()
                .spawn(async move { std::fs::read(path) })
                .await;
            let Ok(bytes) = read else {
                return;
            };
            use base64::Engine as _;
            let url = format!(
                "data:{mime};base64,{}",
                base64::engine::general_purpose::STANDARD.encode(bytes)
            );
            let _ = this.update(cx, |this, cx| {
                let editor = DIALOG.with(|dialog| {
                    let mut dialog = dialog.borrow_mut();
                    let dialog = dialog.as_mut()?;
                    dialog.upload = Some(url.clone());
                    Some(dialog.url.clone())
                });
                if let Some(editor) = editor {
                    editor.update(cx, |editor, cx| {
                        editor.set_text("(uploaded file)");
                        cx.notify();
                    });
                }
                let _ = this;
                cx.notify();
            });
        })
        .detach();
    }

    fn userpfp_choose(&mut self, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = chosen.await
                && let Some(path) = paths.into_iter().next()
            {
                let _ = this.update(cx, |this, cx| this.userpfp_file(path, cx));
            }
        })
        .detach();
    }

    /// `SetAvatarModal`, while open.
    pub(in crate::ui) fn userpfp_dialog(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (user, url, upload) = DIALOG.with(|dialog| {
            let mut dialog = dialog.borrow_mut();
            let dialog = dialog.as_mut()?;
            if std::mem::take(&mut dialog.focus) {
                let handle = gpui::Focusable::focus_handle(dialog.url.read(cx), cx);
                window.focus(&handle, cx);
            }
            Some((dialog.user, dialog.url.clone(), dialog.upload.clone()))
        })?;
        current()?;
        let person = self.stores.users.get(&user).cloned().unwrap_or_default();
        let (original_key, original_url) = super::super::avatar_source(&User {
            id: user,
            ..person.clone()
        });
        let original = if avatars(|list| list.contains(user)) {
            // `IconUtils.getUserAvatarURL` is hooked too; the original box shows the person's own picture.
            match &person.avatar {
                Some(hash) => {
                    let url =
                        format!("https://cdn.discordapp.com/avatars/{user}/{hash}.webp?size=128");
                    (format!("avatar:{user}:{hash}:128"), url)
                }
                None => (original_key, original_url),
            }
        } else {
            (original_key, original_url)
        };
        let typed = url.read(cx).text().trim().to_owned();
        let preview = upload.clone().unwrap_or(typed);
        let preview_source =
            (!preview.is_empty()).then(|| (format!("userpfp-preview:{preview}"), preview.clone()));
        let picture = |source: &(String, String), cx: &mut Context<Self>| {
            let image = self.images.get(&source.0).cloned();
            if image.is_none() {
                self.want_image(source.0.clone(), source.1.clone(), cx);
            }
            image
        };
        let original_image = picture(&original, cx);
        let local_image = match &preview_source {
            Some(source) => picture(source, cx),
            None => original_image.clone(),
        };
        let active = preview_source.is_some();
        let avatar = |image: Option<std::sync::Arc<gpui::Image>>, active: bool| {
            div()
                .size(px(80.))
                .rounded_full()
                .overflow_hidden()
                .border_3()
                .border_color(color(if active {
                    "--brand-500"
                } else {
                    "--background-mod-normal"
                }))
                .children(
                    image.map(|image| img(image).size_full().object_fit(gpui::ObjectFit::Cover)),
                )
        };
        let label = |text: &'static str| {
            div()
                .text_size(px(11.))
                .text_color(color("--text-muted"))
                .child(text.to_uppercase())
        };
        let field_handle = gpui::Focusable::focus_handle(url.read(cx), cx);
        let body = div()
            .flex()
            .flex_col()
            .child(
                div()
                    .my(px(12.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(24.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(6.))
                            .child(label("Original"))
                            .child(avatar(original_image, false)),
                    )
                    .child(
                        div()
                            .mt(px(20.))
                            .text_size(px(24.))
                            .text_color(color("--text-muted"))
                            .child("→"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(6.))
                            .child(label("Local"))
                            .child(avatar(local_image, active)),
                    ),
            )
            .child(
                div()
                    .mb(px(8.))
                    .text_size(px(16.))
                    .line_height(px(20.))
                    .font_weight(FontWeight(600.))
                    .text_color(color("--text-strong"))
                    .child("Enter PNG/GIF URL"),
            )
            .child(
                div()
                    .cursor_text()
                    .on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| {
                        window.focus(&field_handle, cx)
                    })
                    .min_h(px(40.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(color("--input-border-default"))
                    .bg(gpui::rgba(0x0000001f))
                    .px(px(12.))
                    .py(px(10.))
                    .mb(px(8.))
                    .child(url),
            )
            .child(
                div()
                    .id("userpfp-dropzone")
                    .mt(px(8.))
                    .p(px(20.))
                    .rounded(px(10.))
                    .border_2()
                    .border_dashed()
                    .border_color(color("--background-mod-normal"))
                    .text_center()
                    .text_size(px(14.))
                    .text_color(color("--text-muted"))
                    .cursor_pointer()
                    .drag_over::<ExternalPaths>(|style, _, _, _| {
                        style
                            .border_color(color("--brand-500"))
                            .bg(gpui::hsla(0.65, 0.8, 0.6, 0.1))
                    })
                    .child(
                        "⬆ Drag an image or click to upload (for GIFs or WebP use a URL instead)",
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.userpfp_choose(cx)))
                    .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                        if let Some(path) = paths.paths().first().cloned() {
                            this.userpfp_file(path, cx);
                        }
                    })),
            )
            .into_any_element();
        let mut buttons = Vec::new();
        if avatars(|list| list.contains(user)) {
            buttons.push(modal::button(
                "userpfp-delete",
                "Delete",
                modal::Tone::Critical,
                |this, _, cx| this.userpfp_delete(cx),
            ));
        }
        buttons.push(modal::button(
            "userpfp-save",
            "Save",
            modal::Tone::Primary,
            |this, _, cx| this.userpfp_save(cx),
        ));
        let spec = modal::Spec {
            id: "userpfp-dialog",
            title: SharedString::from("Custom Avatar"),
            subtitle: None,
            body: Some(body),
            buttons,
            close: Box::new(|this, _, cx| this.userpfp_close(cx)),
        };
        Some(modal::render_small(spec, cx))
    }

    /// The plugin card's `settingsAboutComponent`.
    pub(in crate::ui) fn userpfp_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let button = |id: &'static str, label: &'static str, primary: bool| {
            div()
                .id(id)
                .flex_1()
                .h(px(50.))
                .rounded(px(8.))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(6.))
                .cursor_pointer()
                .border_1()
                .border_color(color("--control-secondary-border-default"))
                .bg(color("--control-secondary-background-default"))
                .text_color(color("--control-secondary-text-default"))
                .text_size(px(16.))
                .child(label)
                .when(primary, |this| {
                    this.child(super::super::icon(
                        "link_external_small",
                        16.,
                        "--control-secondary-text-default",
                    ))
                })
        };
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .mb(px(8.))
                    .p(px(12.))
                    .rounded(px(8.))
                    .bg(color("--background-feedback-mod-info"))
                    .text_size(px(14.))
                    .text_color(color("--text-default"))
                    .child("Using the set avatar feature is local only meaning only you see it change."),
            )
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(
                        button("userpfp-join", "Join UserPFP Server", true)
                            .on_click(cx.listener(|this, _, _, cx| this.follow_link(INVITE_LINK, "Join UserPFP Server", cx))),
                    )
                    .child(
                        button("userpfp-support", "Support UserPFP here ♥", false)
                            .on_click(cx.listener(|_, _, _, cx| cx.open_url(DONATION_URL))),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn userpfp_pictures_are_asked_for_still() {
        assert_eq!(
            custom_url(
                "https://raw.githubusercontent.com/UserPFP/img/main/a.gif",
                false
            ),
            "https://raw.githubusercontent.com/UserPFP/img/main/a.png?animated=false"
        );
        assert_eq!(
            custom_url(
                "https://raw.githubusercontent.com/UserPFP/img/main/a.gif?x=1",
                true
            ),
            "https://raw.githubusercontent.com/UserPFP/img/main/a.gif?x=1&animated=true"
        );
        assert_eq!(
            custom_url("https://example.com/a.gif", false),
            "https://example.com/a.gif"
        );
        assert_eq!(
            custom_url("data:image/png;base64,AA==", false),
            "data:image/png;base64,AA=="
        );
        let mut state = State::default();
        assert_eq!(settings_of(&state), None);
        state.set_enabled(ID, true);
        let settings = settings_of(&state).unwrap();
        assert!(settings.override_server && settings.prefer_nitro);
        assert_eq!(
            settings.source,
            "https://userpfp.github.io/UserPFP/source/data.json"
        );
    }

    #[test]
    fn packed_avatar_store_preserves_prefix_and_override_precedence() {
        let mut local = HashMap::new();
        local.insert(1, "https://local.example/1.png".to_owned());
        local.insert(2, "https://local.example/2.png".to_owned());
        let mut store = AvatarStore::from_local(local);
        assert_eq!(store.get(1).as_deref(), Some("https://local.example/1.png"));

        let remote = json!({
            "2": format!("{USERPFP_IMG_URL}/main/2.gif"),
            "9": "https://other.example/9.png",
            "5": format!("{USERPFP_IMG_URL}/main/5.png"),
        });
        store.apply_remote(remote.as_object().unwrap());
        assert_eq!(store.get(1).as_deref(), Some("https://local.example/1.png"));
        assert_eq!(
            store.get(2).as_deref(),
            Some("https://raw.githubusercontent.com/UserPFP/img/main/2.gif")
        );
        assert_eq!(
            store.get(5).as_deref(),
            Some("https://raw.githubusercontent.com/UserPFP/img/main/5.png")
        );
        assert_eq!(store.get(9).as_deref(), Some("https://other.example/9.png"));
        assert!(store.contains(5) && !store.contains(7));

        store.set_override(2, None);
        assert_eq!(store.get(2), None);
        assert!(!store.contains(2));
        store.set_override(7, Some("https://custom.example/7.png".to_owned()));
        assert_eq!(
            store.get(7).as_deref(),
            Some("https://custom.example/7.png")
        );

        let raw = serde_json::to_vec(&json!({ "avatars": remote, "meta": 123 })).unwrap();
        let streamed = parse_remote_bytes(&raw).expect("stream parse userpfp");
        let dir =
            std::env::temp_dir().join(format!("cloudcord-userpfp-test-{}", std::process::id()));
        let path = dir.join(DISK_FILE);
        let disk = DiskUrls::write_from(&path, "https://src.example/data.json", &streamed, 1)
            .expect("write userpfp.v1.bin");
        assert_eq!(disk.source_url, "https://src.example/data.json");
        assert_eq!(
            disk.get(2).unwrap().as_deref(),
            Some("https://raw.githubusercontent.com/UserPFP/img/main/2.gif")
        );
        assert_eq!(
            disk.get(5).unwrap().as_deref(),
            Some("https://raw.githubusercontent.com/UserPFP/img/main/5.png")
        );
        assert_eq!(
            disk.get(9).unwrap().as_deref(),
            Some("https://other.example/9.png")
        );
        assert_eq!(disk.get(7).unwrap(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
