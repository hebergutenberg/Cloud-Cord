//! Shared zero-AST `serde` visitor helpers, binary-search disk table I/O, and bounded LRU lookup cache
//! for large remote plugin datasets (`USRBG`, `UserPFP`, `GlobalBadges`).

use dc_state::Id;
use serde::de::{self, DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor};
use std::collections::HashMap;
use std::fmt;
use std::fs::File;
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::time::{Duration, SystemTime};

/// Default positive + negative lookup cache capacity per dataset on the UI thread.
pub(super) const DEFAULT_LRU_CAP: usize = 256;

/// Bounded positive + negative LRU cache keyed by user ID, automatically invalidated when `generation` advances.
pub(super) struct LookupLru<V> {
    generation: u64,
    seq: u64,
    cap: usize,
    entries: HashMap<Id, (u64, Option<V>)>,
}

impl<V> Default for LookupLru<V> {
    fn default() -> Self {
        Self::new(DEFAULT_LRU_CAP)
    }
}

impl<V> LookupLru<V> {
    pub(super) fn new(cap: usize) -> Self {
        Self {
            generation: 0,
            seq: 0,
            cap: cap.max(1),
            entries: HashMap::new(),
        }
    }

    pub(super) fn sync_generation(&mut self, generation: u64) {
        if self.generation != generation {
            self.entries.clear();
            self.generation = generation;
            self.seq = 0;
        }
    }

    pub(super) fn get_or_insert_with(
        &mut self,
        generation: u64,
        key: Id,
        load: impl FnOnce() -> Option<V>,
    ) -> Option<V>
    where
        V: Clone,
    {
        self.sync_generation(generation);
        self.seq = self.seq.saturating_add(1);
        let stamp = self.seq;
        if let Some((seen, value)) = self.entries.get_mut(&key) {
            *seen = stamp;
            return value.clone();
        }
        let value = load();
        if self.entries.len() >= self.cap
            && let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, (seen, _))| *seen)
                .map(|(&id, _)| id)
        {
            self.entries.remove(&oldest);
        }
        self.entries.insert(key, (stamp, value.clone()));
        value
    }
}

/// Whether `path` exists and its modification time is younger than `ttl`.
pub(super) fn is_file_fresh(path: &Path, ttl: Duration) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    let Ok(modified) = meta.modified() else {
        return false;
    };
    SystemTime::now()
        .duration_since(modified)
        .is_ok_and(|age| age < ttl)
}

/// Atomically writes a versioned binary cache file via a sibling `.part` file and rename.
pub(super) fn atomic_write_file(
    path: &Path,
    seq: u64,
    write: impl FnOnce(&mut BufWriter<File>) -> io::Result<()>,
) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temp = path.with_extension(format!("bin.{}.{seq}.part", std::process::id()));
    let result = (|| -> io::Result<()> {
        let file = File::create(&temp)?;
        let mut writer = BufWriter::new(file);
        write(&mut writer)?;
        writer.flush()?;
        Ok(())
    })();
    if let Err(err) = result {
        let _ = std::fs::remove_file(&temp);
        return Err(err);
    }
    if let Err(err) = std::fs::rename(&temp, path) {
        let _ = std::fs::remove_file(&temp);
        return Err(err);
    }
    Ok(())
}

pub(super) fn write_str(writer: &mut impl Write, value: &str) -> io::Result<()> {
    let bytes = value.as_bytes();
    let len = u32::try_from(bytes.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "string too long"))?;
    writer.write_all(&len.to_le_bytes())?;
    writer.write_all(bytes)
}

pub(super) fn read_u32(reader: &mut impl Read) -> io::Result<u32> {
    let mut buf = [0u8; 4];
    reader.read_exact(&mut buf)?;
    Ok(u32::from_le_bytes(buf))
}

pub(super) fn read_str(reader: &mut impl Read, max_len: usize) -> io::Result<String> {
    let len = read_u32(reader)? as usize;
    if len > max_len {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "string length exceeds limit",
        ));
    }
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf)?;
    String::from_utf8(buf).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid utf-8"))
}

/// Binary searches a sorted array of `count` little-endian `u64` keys starting at `base_offset`.
/// Once the window narrows to `<= 64` entries (512 bytes), finishes in a single contiguous read.
pub(super) fn binary_search_u64(
    file: &mut File,
    base_offset: u64,
    count: usize,
    needle: u64,
) -> io::Result<Option<usize>> {
    let mut lo = 0usize;
    let mut hi = count;
    let mut slot = [0u8; 8];
    while hi - lo > 64 {
        let mid = lo + (hi - lo) / 2;
        file.seek(SeekFrom::Start(base_offset + (mid as u64) * 8))?;
        file.read_exact(&mut slot)?;
        let value = u64::from_le_bytes(slot);
        match value.cmp(&needle) {
            std::cmp::Ordering::Equal => return Ok(Some(mid)),
            std::cmp::Ordering::Less => lo = mid + 1,
            std::cmp::Ordering::Greater => hi = mid,
        }
    }
    if lo >= hi {
        return Ok(None);
    }
    let len = hi - lo;
    let mut buf = [0u8; 64 * 8];
    let slice = &mut buf[..len * 8];
    file.seek(SeekFrom::Start(base_offset + (lo as u64) * 8))?;
    file.read_exact(slice)?;
    let mut sub_lo = 0usize;
    let mut sub_hi = len;
    while sub_lo < sub_hi {
        let mid = sub_lo + (sub_hi - sub_lo) / 2;
        let off = mid * 8;
        let value = u64::from_le_bytes([
            slice[off],
            slice[off + 1],
            slice[off + 2],
            slice[off + 3],
            slice[off + 4],
            slice[off + 5],
            slice[off + 6],
            slice[off + 7],
        ]);
        match value.cmp(&needle) {
            std::cmp::Ordering::Equal => return Ok(Some(lo + mid)),
            std::cmp::Ordering::Less => sub_lo = mid + 1,
            std::cmp::Ordering::Greater => sub_hi = mid,
        }
    }
    Ok(None)
}

/// Zero-allocation string seed: invokes `f` if the JSON value is a string, silently skips any other JSON value.
pub(super) struct VisitOptStr<'a, F>(pub(super) &'a mut F);

impl<'de, F: FnMut(&str)> DeserializeSeed<'de> for VisitOptStr<'_, F> {
    type Value = bool;

    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<bool, D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de, F: FnMut(&str)> Visitor<'de> for VisitOptStr<'_, F> {
    type Value = bool;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("an optional string")
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<bool, E> {
        (self.0)(value);
        Ok(true)
    }

    fn visit_string<E: de::Error>(self, value: String) -> Result<bool, E> {
        (self.0)(&value);
        Ok(true)
    }

    fn visit_bool<E: de::Error>(self, _: bool) -> Result<bool, E> {
        Ok(false)
    }

    fn visit_i64<E: de::Error>(self, _: i64) -> Result<bool, E> {
        Ok(false)
    }

    fn visit_u64<E: de::Error>(self, _: u64) -> Result<bool, E> {
        Ok(false)
    }

    fn visit_f64<E: de::Error>(self, _: f64) -> Result<bool, E> {
        Ok(false)
    }

    fn visit_unit<E: de::Error>(self) -> Result<bool, E> {
        Ok(false)
    }

    fn visit_none<E: de::Error>(self) -> Result<bool, E> {
        Ok(false)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<bool, A::Error> {
        while seq.next_element::<IgnoredAny>()?.is_some() {}
        Ok(false)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<bool, A::Error> {
        while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
        Ok(false)
    }
}

/// Parses a JSON object key into `Option<Id>` without allocating a `String`.
pub(super) struct OptUserId(pub(super) Option<Id>);

impl<'de> de::Deserialize<'de> for OptUserId {
    fn deserialize<D: de::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct IdVisitor;
        impl Visitor<'_> for IdVisitor {
            type Value = OptUserId;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a user id string")
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<OptUserId, E> {
                Ok(OptUserId(value.parse::<Id>().ok()))
            }

            fn visit_string<E: de::Error>(self, value: String) -> Result<OptUserId, E> {
                Ok(OptUserId(value.parse::<Id>().ok()))
            }
        }
        deserializer.deserialize_str(IdVisitor)
    }
}
