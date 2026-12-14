//! GlobalBadges (Equicord `src/equicordplugins/globalBadges`, GPL-3.0-or-later): the badges other client mods give
//! people (`<apiUrl>/users`, fetched while the plugin is on and every 30 minutes) lead a profile's badge row
//! (`BadgePosition.START`): each 20px picture round and at 90%, its tooltip the badge's text, and a right click its
//! menu: Copy Badge Name, Copy Badge Image Link. Vencord's and Equicord's own entries are left out, and each other
//! mod's behind its Show switch. The plugin card has "Join GlobalBadges Server". Not part of the pinned client.
//!
//! GAP: the badge directory entry a click opens in the original (the client mod's BadgeAPI fills Discord's badge
//! directory with its badges), the toolbox's "Refetch Global Badges", and the "Allow Host" notice (no content
//! security policy here). The Show switches are listed one by one, where the original edits them in one multi-select.

use super::super::Root;
use super::dataset_cache::{
    LookupLru, OptUserId, VisitOptStr, atomic_write_file, binary_search_u64, is_file_fresh,
    read_str, read_u32, write_str,
};
use crate::plugins::State;
use dc_state::Id;
use serde::de::{self, DeserializeSeed, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

const ID: &str = "GlobalBadges";
pub(in crate::ui) const KEY: &str = "plugin-global-badges";
const INVITE_LINK: &str = "https://discord.gg/kwHCJPxp8t";
const REFRESH: Duration = Duration::from_secs(30 * 60);
const DISK_FILE: &str = "global-badges.v1.bin";
const DISK_MAGIC: &[u8; 8] = b"GVGBD001";
const MAX_TEXT_STR: usize = 8192;

/// `blockedMods`.
const BLOCKED: &[&str] = &["vencord", "equicord"];

const CONDITIONAL_MODS: &[(&str, &str)] = &[
    ("aero", "showAero"),
    ("velocity", "showVelocity"),
    ("badgevault", "showCustom"),
    ("nekocord", "showNekocord"),
    ("reviewdb", "showReviewDB"),
    ("aliucord", "showAliucord"),
    ("raincord", "showRaincord"),
    ("enmity", "showEnmity"),
    ("paicord", "showPaicord"),
    ("bunny", "showBunny"),
    ("goosemod", "showGooseMod"),
    ("replugged", "showReplugged"),
    ("betterdiscord", "showBetterDiscord"),
    ("vendroidenhanced", "showVendroidEnhanced"),
    ("revenge", "showRevenge"),
    ("record", "showReCord"),
];

#[derive(Clone, Debug)]
struct CachedConfig {
    api_url: Option<String>,
    shown_mods: [bool; 16],
}

impl CachedConfig {
    fn from_state(state: &State) -> Option<Arc<Self>> {
        if !state.master || !state.enabled(ID) {
            return None;
        }
        let base = state.value(ID, "apiUrl");
        let base = base.as_str().unwrap_or_default();
        let api_url = (!base.is_empty()).then(|| {
            if base.ends_with('/') {
                format!("{base}users")
            } else {
                format!("{base}/users")
            }
        });
        let mut shown_mods = [false; 16];
        for (slot, &(_, key)) in shown_mods.iter_mut().zip(CONDITIONAL_MODS) {
            *slot = state.value(ID, key) == Value::Bool(true);
        }
        Some(Arc::new(Self {
            api_url,
            shown_mods,
        }))
    }

    fn module_shown(&self, module: &str) -> bool {
        if module.is_empty() || BLOCKED.contains(&module) {
            return false;
        }
        for (idx, &(name, _)) in CONDITIONAL_MODS.iter().enumerate() {
            if module == name {
                return self.shown_mods[idx];
            }
        }
        true
    }
}

fn current_cfg() -> Option<Arc<CachedConfig>> {
    if crate::plugins::bypassed() {
        return None;
    }
    thread_local! {
        static CACHE: RefCell<Option<(u64, Option<Arc<CachedConfig>>)>> = const { RefCell::new(None) };
    }
    let rev = crate::plugins::revision();
    let cfg = CACHE.with(|cell| {
        let mut guard = cell.borrow_mut();
        if let Some((cached_rev, cfg)) = guard.as_ref()
            && *cached_rev == rev
        {
            return cfg.clone();
        }
        let next = crate::plugins::with(CachedConfig::from_state);
        *guard = Some((rev, next.clone()));
        next
    });
    if cfg.is_some() {
        crate::plugins::note(ID);
    }
    cfg
}

/// A badge as the list gives it. Its texts are shared: the list repeats the same few badges for many thousands of
/// users.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::ui) struct GlobalBadge {
    pub image: gpui::SharedString,
    pub tooltip: gpui::SharedString,
    pub module: gpui::SharedString,
}

/// Packed badge store: unique `(image, tooltip, module)` tuples live once in `palette`, and users are sorted for
/// binary search with flat palette indices (avoiding one heap `Vec` and 72-byte `GlobalBadge` copy per user entry).
#[derive(Default)]
struct Badges {
    palette: Vec<GlobalBadge>,
    users: Box<[Id]>,
    /// End offset into `entries` for each user in `users`.
    ends: Box<[u32]>,
    /// Indices into `palette`.
    entries: Box<[u32]>,
}

impl Badges {
    fn get(&self, user: Id) -> impl Iterator<Item = &GlobalBadge> {
        let range = match self.users.binary_search(&user) {
            Ok(index) => {
                let start = index.checked_sub(1).map_or(0, |before| self.ends[before]) as usize;
                start..self.ends[index] as usize
            }
            Err(_) => 0..0,
        };
        self.entries[range]
            .iter()
            .map(|&idx| &self.palette[idx as usize])
    }
}

#[derive(Clone, Debug)]
struct DiskBadges {
    path: PathBuf,
    source_url: String,
    palette_count: usize,
    palette_blob_len: u32,
    user_count: usize,
    entries_len: usize,
    palette_offsets_offset: u64,
    palette_blob_offset: u64,
    users_offset: u64,
    ends_offset: u64,
    entries_offset: u64,
}

impl DiskBadges {
    fn write_from(path: &Path, source_url: &str, badges: &Badges, seq: u64) -> io::Result<Self> {
        let palette_count = u32::try_from(badges.palette.len())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "too many badge palette"))?;
        let user_count = u32::try_from(badges.users.len())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "too many badge users"))?;
        let entries_len = u32::try_from(badges.entries.len())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "too many badge entries"))?;
        let mut palette_offsets = Vec::with_capacity(badges.palette.len());
        let mut palette_blob = Vec::new();
        for badge in &badges.palette {
            let off = u32::try_from(palette_blob.len()).map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidInput, "badge palette too large")
            })?;
            palette_offsets.push(off);
            write_str(&mut palette_blob, &badge.image)?;
            write_str(&mut palette_blob, &badge.tooltip)?;
            write_str(&mut palette_blob, &badge.module)?;
        }
        let palette_blob_len = u32::try_from(palette_blob.len())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "badge palette too large"))?;
        atomic_write_file(path, seq, |writer| {
            writer.write_all(DISK_MAGIC)?;
            writer.write_all(&palette_count.to_le_bytes())?;
            writer.write_all(&palette_blob_len.to_le_bytes())?;
            writer.write_all(&user_count.to_le_bytes())?;
            writer.write_all(&entries_len.to_le_bytes())?;
            write_str(writer, source_url)?;
            for &off in &palette_offsets {
                writer.write_all(&off.to_le_bytes())?;
            }
            writer.write_all(&palette_blob)?;
            for &id in badges.users.iter() {
                writer.write_all(&id.to_le_bytes())?;
            }
            for &end in badges.ends.iter() {
                writer.write_all(&end.to_le_bytes())?;
            }
            for &idx in badges.entries.iter() {
                writer.write_all(&idx.to_le_bytes())?;
            }
            Ok(())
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
                "bad global-badges magic",
            ));
        }
        let palette_count = read_u32(&mut file)? as usize;
        let palette_blob_len = read_u32(&mut file)?;
        let user_count = read_u32(&mut file)? as usize;
        let entries_len = read_u32(&mut file)? as usize;
        let source_url = read_str(&mut file, MAX_TEXT_STR)?;
        let palette_offsets_offset = file.stream_position()?;
        let pal_off_bytes = (palette_count as u64)
            .checked_mul(4)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "badge overflow"))?;
        let palette_blob_offset = palette_offsets_offset
            .checked_add(pal_off_bytes)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "badge overflow"))?;
        let users_offset = palette_blob_offset
            .checked_add(u64::from(palette_blob_len))
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "badge overflow"))?;
        let users_bytes = (user_count as u64)
            .checked_mul(8)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "badge overflow"))?;
        let ends_offset = users_offset
            .checked_add(users_bytes)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "badge overflow"))?;
        let ends_bytes = (user_count as u64)
            .checked_mul(4)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "badge overflow"))?;
        let entries_offset = ends_offset
            .checked_add(ends_bytes)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "badge overflow"))?;
        let entries_bytes = (entries_len as u64)
            .checked_mul(4)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "badge overflow"))?;
        let expected_len = entries_offset
            .checked_add(entries_bytes)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "badge overflow"))?;
        if file_len != expected_len {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "global-badges file length mismatch",
            ));
        }
        Ok(Self {
            path: path.to_path_buf(),
            source_url,
            palette_count,
            palette_blob_len,
            user_count,
            entries_len,
            palette_offsets_offset,
            palette_blob_offset,
            users_offset,
            ends_offset,
            entries_offset,
        })
    }

    fn get(&self, user: Id) -> io::Result<Option<Arc<[GlobalBadge]>>> {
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
            (read_u32(&mut file)? as usize, read_u32(&mut file)? as usize)
        } else {
            file.seek(SeekFrom::Start(self.ends_offset))?;
            (0, read_u32(&mut file)? as usize)
        };
        if end < start || end > self.entries_len {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "corrupt badge range",
            ));
        }
        let count = end - start;
        if count == 0 {
            return Ok(None);
        }
        file.seek(SeekFrom::Start(self.entries_offset + (start as u64) * 4))?;
        let mut indices = Vec::with_capacity(count);
        for _ in 0..count {
            let idx = read_u32(&mut file)? as usize;
            if idx >= self.palette_count {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "badge palette index out of range",
                ));
            }
            indices.push(idx);
        }
        let mut out = Vec::with_capacity(count);
        for idx in indices {
            file.seek(SeekFrom::Start(
                self.palette_offsets_offset + (idx as u64) * 4,
            ))?;
            let off = read_u32(&mut file)?;
            if off >= self.palette_blob_len {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "badge palette offset out of range",
                ));
            }
            file.seek(SeekFrom::Start(self.palette_blob_offset + u64::from(off)))?;
            let image = read_str(&mut file, MAX_TEXT_STR)?;
            let tooltip = read_str(&mut file, MAX_TEXT_STR)?;
            let module = read_str(&mut file, MAX_TEXT_STR)?;
            out.push(GlobalBadge {
                image: image.into(),
                tooltip: tooltip.into(),
                module: module.into(),
            });
        }
        Ok(Some(Arc::from(out)))
    }
}

enum BadgeStore {
    Memory(Arc<Badges>),
    Disk(Arc<DiskBadges>),
}

static STORE: RwLock<Option<(u64, BadgeStore)>> = RwLock::new(None);
static GENERATION: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// The badge whose menu is open: its text and picture link.
    static MENU: RefCell<Option<(String, String)>> = const { RefCell::new(None) };
    static LRU: RefCell<LookupLru<Arc<[GlobalBadge]>>> = RefCell::new(LookupLru::default());
    static LAST: RefCell<Option<Instant>> = const { RefCell::new(None) };
}

fn finish_badges(
    mut palette: Vec<GlobalBadge>,
    mut spans: Vec<(Id, u32, u32)>,
    raw_entries: &[u32],
) -> Badges {
    spans.sort_unstable_by_key(|(id, _, _)| *id);
    spans.dedup_by_key(|(id, _, _)| *id);
    let total_entries: usize = spans.iter().map(|(_, s, e)| (e - s) as usize).sum();
    let mut users = Vec::with_capacity(spans.len());
    let mut ends = Vec::with_capacity(spans.len());
    let mut entries = Vec::with_capacity(total_entries);
    for (id, start, end) in spans {
        entries.extend_from_slice(&raw_entries[start as usize..end as usize]);
        users.push(id);
        ends.push(entries.len() as u32);
    }
    palette.shrink_to_fit();
    Badges {
        palette,
        users: users.into_boxed_slice(),
        ends: ends.into_boxed_slice(),
        entries: entries.into_boxed_slice(),
    }
}

/// Zero-AST streaming parser for `<apiUrl>/users`.
fn parse_bytes(bytes: &[u8]) -> Option<Badges> {
    struct Builder {
        texts: std::collections::HashSet<gpui::SharedString>,
        palette: Vec<GlobalBadge>,
        palette_ids: HashMap<(gpui::SharedString, gpui::SharedString, gpui::SharedString), u32>,
        spans: Vec<(Id, u32, u32)>,
        raw_entries: Vec<u32>,
    }
    impl Builder {
        fn intern(&mut self, text: &str) -> gpui::SharedString {
            if let Some(known) = self.texts.get(text) {
                return known.clone();
            }
            let shared = gpui::SharedString::from(text.to_owned());
            self.texts.insert(shared.clone());
            shared
        }

        fn push_badge(&mut self, image: &str, tooltip: &str, module: &str) {
            let key = (self.intern(image), self.intern(tooltip), self.intern(module));
            let idx = if let Some(&idx) = self.palette_ids.get(&key) {
                idx
            } else {
                let Ok(idx) = u32::try_from(self.palette.len()) else {
                    return;
                };
                self.palette.push(GlobalBadge {
                    image: key.0.clone(),
                    tooltip: key.1.clone(),
                    module: key.2.clone(),
                });
                self.palette_ids.insert(key, idx);
                idx
            };
            self.raw_entries.push(idx);
        }
    }

    enum BadgeField {
        Badge,
        Tooltip,
        Mod,
        Other,
    }
    impl<'de> de::Deserialize<'de> for BadgeField {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            struct FieldVisitor;
            impl Visitor<'_> for FieldVisitor {
                type Value = BadgeField;
                fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                    f.write_str("badge field key")
                }
                fn visit_str<E: de::Error>(self, value: &str) -> Result<BadgeField, E> {
                    Ok(match value {
                        "badge" => BadgeField::Badge,
                        "tooltip" => BadgeField::Tooltip,
                        "mod" => BadgeField::Mod,
                        _ => BadgeField::Other,
                    })
                }
            }
            deserializer.deserialize_str(FieldVisitor)
        }
    }

    struct BadgeSeed<'a>(&'a mut Builder);
    impl<'de> DeserializeSeed<'de> for BadgeSeed<'_> {
        type Value = ();

        fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
            deserializer.deserialize_any(self)
        }
    }
    impl<'de> Visitor<'de> for BadgeSeed<'_> {
        type Value = ();

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("badge object")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
            let mut image: Option<gpui::SharedString> = None;
            let mut tooltip: Option<gpui::SharedString> = None;
            let mut module: Option<gpui::SharedString> = None;
            while let Some(key) = map.next_key::<BadgeField>()? {
                match key {
                    BadgeField::Badge => {
                        let mut set = |s: &str| image = Some(self.0.intern(s));
                        map.next_value_seed(VisitOptStr(&mut set))?;
                    }
                    BadgeField::Tooltip => {
                        let mut set = |s: &str| tooltip = Some(self.0.intern(s));
                        map.next_value_seed(VisitOptStr(&mut set))?;
                    }
                    BadgeField::Mod => {
                        let mut set = |s: &str| module = Some(self.0.intern(s));
                        map.next_value_seed(VisitOptStr(&mut set))?;
                    }
                    BadgeField::Other => {
                        map.next_value::<IgnoredAny>()?;
                    }
                }
            }
            if let Some(image) = image {
                let tooltip_str = tooltip.as_deref().unwrap_or_default();
                let module_str = module.as_deref().unwrap_or_default();
                self.0.push_badge(&image, tooltip_str, module_str);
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
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
            while seq.next_element::<IgnoredAny>()?.is_some() {}
            Ok(())
        }
    }

    struct UserListSeed<'a> {
        user_id: Id,
        builder: &'a mut Builder,
    }
    impl<'de> DeserializeSeed<'de> for UserListSeed<'_> {
        type Value = ();

        fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
            deserializer.deserialize_any(self)
        }
    }
    impl<'de> Visitor<'de> for UserListSeed<'_> {
        type Value = ();

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("user badge array")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
            let Ok(start) = u32::try_from(self.builder.raw_entries.len()) else {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                return Ok(());
            };
            while seq.next_element_seed(BadgeSeed(self.builder))?.is_some() {}
            let Ok(end) = u32::try_from(self.builder.raw_entries.len()) else {
                self.builder.raw_entries.truncate(start as usize);
                return Ok(());
            };
            self.builder.spans.push((self.user_id, start, end));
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
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
            while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
            Ok(())
        }
    }

    struct UsersMapSeed<'a>(&'a mut Builder);
    impl<'de> DeserializeSeed<'de> for UsersMapSeed<'_> {
        type Value = ();

        fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
            deserializer.deserialize_any(self)
        }
    }
    impl<'de> Visitor<'de> for UsersMapSeed<'_> {
        type Value = ();

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("users map")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
            while let Some(OptUserId(user)) = map.next_key::<OptUserId>()? {
                if let Some(user_id) = user {
                    map.next_value_seed(UserListSeed {
                        user_id,
                        builder: self.0,
                    })?;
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
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
            while seq.next_element::<IgnoredAny>()?.is_some() {}
            Ok(())
        }
    }

    struct RootVisitor;
    impl<'de> Visitor<'de> for RootVisitor {
        type Value = Badges;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("global badges object")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Badges, A::Error> {
            let mut builder = Builder {
                texts: Default::default(),
                palette: Vec::new(),
                palette_ids: HashMap::new(),
                spans: Vec::new(),
                raw_entries: Vec::new(),
            };
            while let Some(key) = map.next_key::<String>()? {
                if key == "users" {
                    map.next_value_seed(UsersMapSeed(&mut builder))?;
                } else {
                    map.next_value::<IgnoredAny>()?;
                }
            }
            Ok(finish_badges(
                builder.palette,
                builder.spans,
                &builder.raw_entries,
            ))
        }
    }

    let mut de = serde_json::Deserializer::from_slice(bytes);
    de.deserialize_map(RootVisitor).ok()
}

/// Parses raw GlobalBadges HTTP bytes off the UI thread and spills directly to `cache_dir()/global-badges.v1.bin`.
pub(crate) fn ingest_bytes(source_url: &str, bytes: &[u8]) -> bool {
    let Some(parsed) = parse_bytes(bytes) else {
        return false;
    };
    let seq = GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
    if !cfg!(test)
        && let Some(cache_dir) = crate::storage::cache_dir()
    {
        let path = cache_dir.join(DISK_FILE);
        if let Ok(disk) = DiskBadges::write_from(&path, source_url, &parsed, seq) {
            if let Ok(mut slot) = STORE.write() {
                *slot = Some((seq, BadgeStore::Disk(Arc::new(disk))));
            }
            return true;
        }
    }
    if let Ok(mut slot) = STORE.write() {
        *slot = Some((seq, BadgeStore::Memory(Arc::new(parsed))));
    }
    true
}

#[cfg_attr(not(test), allow(dead_code))]
fn api_url(state: &State) -> Option<String> {
    if !state.is_on(ID) {
        return None;
    }
    let key = |name: &str| state.value(ID, name);
    let base = key("apiUrl").as_str().unwrap_or_default().to_owned();
    if base.is_empty() {
        return None;
    }
    Some(if base.ends_with('/') {
        format!("{base}users")
    } else {
        format!("{base}/users")
    })
}

/// Whether badges of `module` are shown: not Vencord's or Equicord's, and its switch on (`conditionalMods`; an
/// unknown mod always).
#[cfg_attr(not(test), allow(dead_code))]
fn shown(state: &State, module: &str) -> bool {
    if module.is_empty() || BLOCKED.contains(&module) {
        return false;
    }
    let flag = |name: &str| state.value(ID, name) == Value::Bool(true);
    match module {
        "aero" => flag("showAero"),
        "velocity" => flag("showVelocity"),
        "badgevault" => flag("showCustom"),
        "nekocord" => flag("showNekocord"),
        "reviewdb" => flag("showReviewDB"),
        "aliucord" => flag("showAliucord"),
        "raincord" => flag("showRaincord"),
        "enmity" => flag("showEnmity"),
        "paicord" => flag("showPaicord"),
        "bunny" => flag("showBunny"),
        "goosemod" => flag("showGooseMod"),
        "replugged" => flag("showReplugged"),
        "betterdiscord" => flag("showBetterDiscord"),
        "vendroidenhanced" => flag("showVendroidEnhanced"),
        "revenge" => flag("showRevenge"),
        "record" => flag("showReCord"),
        _ => true,
    }
}

fn parse(body: &Value) -> Badges {
    let Some(map) = body["users"].as_object() else {
        return Badges::default();
    };
    let mut texts: std::collections::HashSet<gpui::SharedString> = Default::default();
    let mut shared = |text: &str| -> gpui::SharedString {
        if let Some(known) = texts.get(text) {
            return known.clone();
        }
        let text = gpui::SharedString::from(text.to_owned());
        texts.insert(text.clone());
        text
    };
    let mut palette: Vec<GlobalBadge> = Vec::new();
    let mut palette_ids: HashMap<(&str, &str, &str), u32> = HashMap::new();
    let mut spans: Vec<(Id, u32, u32)> = Vec::with_capacity(map.len());
    let mut raw_entries: Vec<u32> = Vec::with_capacity(map.len());

    for (id, badges) in map {
        let (Ok(user_id), Some(list)) = (id.parse::<Id>(), badges.as_array()) else {
            continue;
        };
        let Ok(start) = u32::try_from(raw_entries.len()) else {
            break;
        };
        for badge in list {
            let Some(image_str) = badge["badge"].as_str() else {
                continue;
            };
            let tooltip_str = badge["tooltip"].as_str().unwrap_or_default();
            let module_str = badge["mod"].as_str().unwrap_or_default();
            let key = (image_str, tooltip_str, module_str);
            let idx = if let Some(&idx) = palette_ids.get(&key) {
                idx
            } else {
                let Ok(idx) = u32::try_from(palette.len()) else {
                    continue;
                };
                palette.push(GlobalBadge {
                    image: shared(image_str),
                    tooltip: shared(tooltip_str),
                    module: shared(module_str),
                });
                palette_ids.insert(key, idx);
                idx
            };
            raw_entries.push(idx);
        }
        let Ok(end) = u32::try_from(raw_entries.len()) else {
            raw_entries.truncate(start as usize);
            break;
        };
        spans.push((user_id, start, end));
    }

    spans.sort_unstable_by_key(|(id, _, _)| *id);
    spans.dedup_by_key(|(id, _, _)| *id);

    let total_entries: usize = spans.iter().map(|(_, s, e)| (e - s) as usize).sum();
    let mut users = Vec::with_capacity(spans.len());
    let mut ends = Vec::with_capacity(spans.len());
    let mut entries = Vec::with_capacity(total_entries);
    for (id, start, end) in spans {
        entries.extend_from_slice(&raw_entries[start as usize..end as usize]);
        users.push(id);
        ends.push(entries.len() as u32);
    }
    palette.shrink_to_fit();
    Badges {
        palette,
        users: users.into_boxed_slice(),
        ends: ends.into_boxed_slice(),
        entries: entries.into_boxed_slice(),
    }
}

/// The image cache key and URL of a badge's picture.
fn picture_source(badge: &GlobalBadge) -> (String, String) {
    (
        format!("global-badge:{}", badge.image),
        badge.image.to_string(),
    )
}

/// `getGlobalBadges`: the badges shown for `user` (none while the plugin is off).
pub(in crate::ui) fn global_badges(user: Id) -> Vec<GlobalBadge> {
    let Some(cfg) = current_cfg() else {
        return Vec::new();
    };
    let (generation, disk) = {
        let Ok(guard) = STORE.read() else {
            return Vec::new();
        };
        let Some((gen_id, store)) = guard.as_ref() else {
            return Vec::new();
        };
        match store {
            BadgeStore::Memory(badges) => {
                return badges
                    .get(user)
                    .filter(|badge| cfg.module_shown(&badge.module))
                    .cloned()
                    .collect();
            }
            BadgeStore::Disk(disk) => (*gen_id, Arc::clone(disk)),
        }
    };
    let Some(list) = LRU.with(|cache| {
        cache
            .borrow_mut()
            .get_or_insert_with(generation, user, || disk.get(user).ok().flatten())
    }) else {
        return Vec::new();
    };
    list.iter()
        .filter(|badge| cfg.module_shown(&badge.module))
        .cloned()
        .collect()
}

impl Root {
    /// `start` and the 30 minute interval: reuses a fresh `global-badges.v1.bin` table on startup, else fetches.
    pub(in crate::ui) fn global_badges_prepare(&mut self) {
        let Some(cfg) = current_cfg() else {
            LAST.with(|last| *last.borrow_mut() = None);
            return;
        };
        let Some(url) = cfg.api_url.clone() else {
            LAST.with(|last| *last.borrow_mut() = None);
            return;
        };
        let first_check = LAST.with(|last| last.borrow().is_none());
        let due = LAST.with(|last| last.borrow().is_none_or(|at| at.elapsed() >= REFRESH));
        if !due {
            return;
        }
        LAST.with(|last| *last.borrow_mut() = Some(Instant::now()));
        if first_check
            && !cfg!(test)
            && let Some(cache_dir) = crate::storage::cache_dir()
        {
            let path = cache_dir.join(DISK_FILE);
            if is_file_fresh(&path, REFRESH)
                && let Ok(disk) = DiskBadges::open(&path)
                && disk.source_url == url
            {
                let seq = GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
                if let Ok(mut slot) = STORE.write() {
                    *slot = Some((seq, BadgeStore::Disk(Arc::new(disk))));
                }
                return;
            }
        }
        let _ = self.requests.send(crate::net::Request::FetchPublicJson {
            key: KEY.to_owned(),
            url,
        });
    }

    /// The list arrived. True when the key was ours. No picture is asked for here: the list names every badge of
    /// every user the mods know (thousands), and the original's `<img>` loads a badge's picture only once a profile
    /// shows it (`global_badge_elements`).
    pub(in crate::ui) fn global_badges_fetched(
        &mut self,
        key: &str,
        body: &Value,
        cx: &mut gpui::Context<Self>,
    ) -> bool {
        if key != KEY {
            return false;
        }
        if let Some(ok) = body.get("streamed").and_then(Value::as_bool) {
            if ok {
                cx.notify();
            }
            return true;
        }
        if body.is_object() {
            let parsed = parse(body);
            let seq = GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
            if let Ok(mut slot) = STORE.write() {
                *slot = Some((seq, BadgeStore::Memory(Arc::new(parsed))));
            }
            cx.notify();
        }
        true
    }

    /// `BadgeContextMenu` at the pointer.
    fn global_badge_menu(
        &mut self,
        at: gpui::Point<gpui::Pixels>,
        name: String,
        link: String,
        _window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) {
        MENU.with(|menu| *menu.borrow_mut() = Some((name, link)));
        self.open_context_menu(super::super::context_menu::Target::PluginBadge, at, cx);
    }

    /// The menu's rows: Copy Badge Name (when it has a text), Copy Badge Image Link.
    pub(in crate::ui) fn global_badge_items(&self) -> Vec<super::super::context_menu::Entry> {
        use super::super::context_menu::{Act, Entry, Row};
        let Some((name, link)) = MENU.with(|menu| menu.borrow().clone()) else {
            return Vec::new();
        };
        let mut items = Vec::new();
        if !name.is_empty() {
            items.push(Entry::Row(
                Row::new(Act::PluginCopyBadgeName, "Copy Badge Name").icon("menu_copy_text"),
            ));
        }
        if !link.is_empty() {
            items.push(Entry::Row(
                Row::new(Act::PluginCopyBadgeLink, "Copy Badge Image Link")
                    .icon("menu_copy_message_link"),
            ));
        }
        items
    }

    /// `copyWithToast`.
    pub(in crate::ui) fn global_badge_copy(&mut self, link: bool, cx: &mut gpui::Context<Self>) {
        let Some((name, url)) = MENU.with(|menu| menu.borrow().clone()) else {
            return;
        };
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(if link {
            url
        } else {
            name
        }));
        self.show_success_toast("Copied to clipboard!".to_owned(), cx);
    }

    /// The plugin card's "Join GlobalBadges Server".
    pub(in crate::ui) fn global_badges_settings(
        &self,
        cx: &mut gpui::Context<Self>,
    ) -> gpui::AnyElement {
        use super::super::{color, icon};
        use gpui::{
            InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled,
            div, px,
        };
        div()
            .id("global-badges-join")
            .w_full()
            .h(px(50.))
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
            .child("Join GlobalBadges Server")
            .child(icon(
                "link_external_small",
                16.,
                "--control-secondary-text-default",
            ))
            .on_click(cx.listener(|this, _, _, cx| {
                this.follow_link(INVITE_LINK, "Join GlobalBadges Server", cx)
            }))
            .into_any_element()
    }

    /// The badges before Discord's in a profile's row (`place` keeps each tooltip's key apart).
    pub(in crate::ui) fn global_badge_elements(
        &self,
        place: &'static str,
        user: Id,
        cx: &mut gpui::Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        use super::super::tooltip::{Side, Tip};
        use gpui::{InteractiveElement, IntoElement, ParentElement, Styled, div, img, px};
        global_badges(user)
            .into_iter()
            .enumerate()
            .map(|(index, badge)| {
                let (key, url) = picture_source(&badge);
                let picture = self.images.get(&key).cloned();
                if picture.is_none() {
                    self.want_image(key, url, cx);
                }
                let (name, link) = (badge.tooltip.to_string(), badge.image.to_string());
                let target = div()
                    .id(gpui::SharedString::from(format!(
                        "{place}-global-badge-{user}-{index}"
                    )))
                    .size(px(20.))
                    .rounded_full()
                    .overflow_hidden()
                    .children(picture.map(|picture| img(picture).size(px(20.)).rounded_full()))
                    .paint_scale(0.9, gpui::point(0.5, 0.5))
                    .on_mouse_up(
                        gpui::MouseButton::Right,
                        cx.listener(move |this, event: &gpui::MouseUpEvent, window, cx| {
                            cx.stop_propagation();
                            this.global_badge_menu(
                                event.position,
                                name.clone(),
                                link.clone(),
                                window,
                                cx,
                            );
                        }),
                    );
                self.with_tip(
                    format!("{place}-global-badge-tip-{user}-{index}"),
                    Tip::body(super::super::tooltip::Body::Text(badge.tooltip), Side::Top),
                    target,
                    cx,
                )
                .into_any_element()
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    impl Badges {
        fn badges_of(&self, user: Id) -> Vec<GlobalBadge> {
            self.get(user).cloned().collect()
        }
    }

    #[test]
    fn badges_follow_the_switches_and_blocked_mods() {
        let parsed = parse(&json!({"users": {"5": [
            {"badge": "https://b/1.png", "tooltip": "One", "mod": "aero"},
            {"badge": "https://b/2.png", "tooltip": "Two", "mod": "vencord"},
            {"badge": "https://b/3.png", "tooltip": "Three", "mod": "other"}
        ]}}));
        assert_eq!(parsed.badges_of(5).len(), 3);
        let mut state = State::default();
        state.set_enabled(ID, true);
        assert!(shown(&state, "aero") && !shown(&state, "vencord") && shown(&state, "other"));
        state.set_value(ID, "showAero", &Value::Bool(false));
        assert!(!shown(&state, "aero"));
        assert_eq!(
            api_url(&state).as_deref(),
            Some("https://badges.equicord.org/users")
        );
    }

    #[test]
    fn users_with_the_same_badge_share_its_texts() {
        let badge = json!({"badge": "https://badges.example/a-long-badge-name.png", "tooltip": "A badge that many thousands of users share", "mod": "aero"});
        let parsed =
            parse(&json!({"users": {"9": [badge.clone()], "5": [badge.clone()], "6": [badge]}}));
        assert_eq!(parsed.palette.len(), 1);
        let (five, six, nine) = (
            &parsed.badges_of(5)[0],
            &parsed.badges_of(6)[0],
            &parsed.badges_of(9)[0],
        );
        assert_eq!(five, six);
        assert_eq!(five, nine);
        assert!(parsed.badges_of(7).is_empty());
        // Short texts are stored inline; long ones are one shared allocation.
        assert!(std::ptr::eq(five.image.as_ref(), six.image.as_ref()));
        assert!(std::ptr::eq(five.tooltip.as_ref(), six.tooltip.as_ref()));
    }

    #[test]
    fn a_drawn_badge_asks_for_its_own_picture_under_one_key() {
        let parsed = parse(&json!({"users": {"5": [
            {"badge": "https://b/1.png", "tooltip": "One", "mod": "aero"}
        ]}}));
        assert_eq!(
            picture_source(&parsed.badges_of(5)[0]),
            (
                "global-badge:https://b/1.png".to_owned(),
                "https://b/1.png".to_owned()
            )
        );
    }

    #[test]
    fn streaming_parse_and_disk_table_roundtrip_global_badges() {
        let payload = json!({
            "users": {
                "9": [{"badge": "https://b/1.png", "tooltip": "One", "mod": "aero"}],
                "5": [
                    {"badge": "https://b/1.png", "tooltip": "One", "mod": "aero"},
                    {"badge": "https://b/2.png", "tooltip": "Two", "mod": "other"}
                ],
                "bad": "skip",
                "12": []
            },
            "extra": true
        });
        let raw = serde_json::to_vec(&payload).unwrap();
        let streamed = parse_bytes(&raw).expect("stream parse global badges");
        assert_eq!(streamed.palette.len(), 2);
        let dir = std::env::temp_dir().join(format!(
            "cloudcord-global-badges-test-{}",
            std::process::id()
        ));
        let path = dir.join(DISK_FILE);
        let disk = DiskBadges::write_from(&path, "https://badges.example/users", &streamed, 1)
            .expect("write global-badges.v1.bin");
        assert_eq!(disk.source_url, "https://badges.example/users");
        assert_eq!(
            disk.get(5).unwrap().as_deref(),
            Some(streamed.badges_of(5).as_slice())
        );
        assert_eq!(
            disk.get(9).unwrap().as_deref(),
            Some(streamed.badges_of(9).as_slice())
        );
        assert_eq!(disk.get(12).unwrap(), None);
        assert_eq!(disk.get(99).unwrap(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
