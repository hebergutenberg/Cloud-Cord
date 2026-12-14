//! The interface languages: the official message catalogs, the current locale, and the official formatter.
//!
//! The official client (`@discord/intl`, module 95498) keeps one `MessageLoader` per catalog (module 802249 is the main
//! one; 94 loaders in all, the others per feature, their keys unique across them) and an `IntlManager` (module 461217)
//! with the current locale. `LocaleStore` (module 773669) takes the locale from the settings proto's
//! `localization.locale` and calls `setLocale` (module 449275 `Av`), which loads the locale's catalog chunk of every
//! loader and re-renders: no restart. A key missing in the locale falls back to en-US, then to an empty message
//! (`MessageLoader.get`, module 965413).
//!
//! Here en-US is compiled in (`data/en-US.json.zst`, from `tools/gen-intl.py`); the other locales are installed at run
//! time from the pinned build's own catalog chunks ([`chunk_files`], [`catalog_json`], [`install`]). Lookups:
//! - [`t`] / `t!("key")`: a message by its catalog key (the hashed key the bundle uses, `t.intl.string(t.t.hPBScv)`),
//!   as plain text.
//! - `t!("key", name = value)` / [`format`]: with placeholders, plurals and selects (`formatToPlainString`).
//! - [`tr`]: a literal en-US text, looked up through the compile-time table of literal en-US messages ([`keys_of`]),
//!   so existing English literals adopt without naming their key.
//! - [`string`]: `intl.string`, the message reserialized (rich-text tags as markdown).
//! - [`parts::parts`]: a text drawn in parts (words, links, bold words), as the whole message they make.
//! - [`humanize`]: moment's `duration.humanize()` in the locale's moment words ("2 minutes", "a day ago").

mod ast;
mod chunk;
mod chunks;
mod format;
mod hash;
mod locale_data;
pub mod parts;
mod relative;
mod reverse;

pub use ast::Node;
pub use chunk::catalog_json;
pub use format::{Arg, Args};
pub use hash::message_key;
pub use locale_data::month_names;
pub use relative::{humanize, humanize_in, humanize_rounded, round_down, set_round_down};

use serde_json::value::RawValue;
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{OnceLock, RwLock};

/// The default locale of every loader (`DEFAULT_LOCALE`, module 461217).
pub const DEFAULT_LOCALE: &str = "en-US";

struct Message {
    nodes: Vec<Node>,
    /// The plain text of a message that reads no value, formatted once.
    text: Option<Box<str>>,
}

impl Message {
    /// The message of one catalog value, `None` for a value of another shape (which the catalog then lacks).
    fn parse(raw: &str, formatters: &locale_data::Formatters) -> Option<Message> {
        let value: serde_json::Value = serde_json::from_str(raw).ok()?;
        let nodes = ast::parse(&value)?;
        let text = ast::needs_no_values(&nodes)
            .then(|| format::plain(&nodes, &[], formatters).into_boxed_str());
        Some(Message { nodes, text })
    }
}

/// Sentinel `Entry::source_idx` indicating the key/value live in `Catalog::overflow`.
const OVERFLOW_SOURCE: u8 = u8::MAX;

/// Compact 12-byte index record referencing slices inside `Catalog::sources` (down from 56 bytes with an inline
/// `Cow` + `&RawValue` + `OnceLock` per entry).
#[derive(Clone, Copy)]
#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
struct Entry {
    key_off: u32,
    raw_off: u32,
    raw_len: u16,
    source_idx: u8,
    key_len: u8,
}

struct OverflowEntry {
    key: Cow<'static, str>,
    raw: &'static str,
}

/// Thread-safe lazy cache of parsed messages, keyed by entry index so only the few hundred messages actually looked
/// up occupy heap instead of allocating a `OnceLock` for all ~29,000 catalog keys.
#[derive(Default)]
struct ParsedCache {
    map: RwLock<HashMap<u32, Option<*const Message>>>,
}

// SAFETY: `Message` is `Send + Sync`; pointers refer to immutable heap-allocated `Box<Message>` entries owned
// exclusively by `ParsedCache` until `Drop`.
unsafe impl Send for ParsedCache {}
unsafe impl Sync for ParsedCache {}

impl ParsedCache {
    fn peek(&self, index: u32) -> Option<Option<&Message>> {
        let guard = self.map.read().ok()?;
        let ptr = *guard.get(&index)?;
        // SAFETY: `ptr` lives for the lifetime of `&self` and is never mutated or freed while `&self` is borrowed.
        Some(ptr.map(|p| unsafe { &*p }))
    }

    fn get_or_insert(&self, index: u32, parse: impl FnOnce() -> Option<Message>) -> Option<&Message> {
        if let Some(found) = self.peek(index) {
            return found;
        }
        let parsed = parse();
        let Ok(mut guard) = self.map.write() else {
            return None;
        };
        let ptr = *guard.entry(index).or_insert_with(|| {
            parsed.map(|message| Box::into_raw(Box::new(message)) as *const Message)
        });
        // SAFETY: `ptr` lives for the lifetime of `&self` and is never mutated or freed while `&self` is borrowed.
        ptr.map(|p| unsafe { &*p })
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.map.read().map_or(0, |map| map.len())
    }
}

impl Drop for ParsedCache {
    fn drop(&mut self) {
        if let Ok(map) = self.map.get_mut() {
            for (_, ptr) in map.drain() {
                if let Some(ptr) = ptr {
                    // SAFETY: Every `Some` pointer was created by `Box::into_raw(Box::new(message))` and is freed
                    // exactly once here when `&mut self` is dropped.
                    unsafe { drop(Box::from_raw(ptr as *mut Message)) };
                }
            }
        }
    }
}

/// A locale's catalog. The JSON is kept as text with a compact 12-byte sorted index beside it, and a message is parsed
/// the first time it is looked up: of some 29,000 en-US messages a run reads a few hundred.
struct Catalog {
    formatters: &'static locale_data::Formatters,
    /// The catalog JSONs, in the order they were given.
    sources: Cow<'static, [&'static str]>,
    /// Rare entries with escaped keys, oversized slices, or source indices `>= 255`.
    overflow: Box<[OverflowEntry]>,
    /// Every key by name; of a key given twice, the last value that is a message.
    entries: Cow<'static, [Entry]>,
    parsed: ParsedCache,
}

/// A catalog key, borrowed from the JSON unless it holds an escape.
struct Key<'de>(Cow<'de, str>);

impl<'de> serde::Deserialize<'de> for Key<'de> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visit;
        impl<'de> serde::de::Visitor<'de> for Visit {
            type Value = Key<'de>;
            fn expecting(&self, out: &mut std::fmt::Formatter) -> std::fmt::Result {
                out.write_str("a catalog key")
            }
            fn visit_borrowed_str<E>(self, text: &'de str) -> Result<Key<'de>, E> {
                Ok(Key(Cow::Borrowed(text)))
            }
            fn visit_str<E>(self, text: &str) -> Result<Key<'de>, E> {
                Ok(Key(Cow::Owned(text.to_owned())))
            }
        }
        deserializer.deserialize_str(Visit)
    }
}

/// Calls `each` with every key and raw value of a catalog JSON object, in catalog order.
fn each_raw<'de>(
    json: &'de str,
    each: &mut dyn FnMut(Cow<'de, str>, &'de RawValue),
) -> Result<(), serde_json::Error> {
    struct Visit<'f, 'de>(&'f mut dyn FnMut(Cow<'de, str>, &'de RawValue));
    impl<'de> serde::de::Visitor<'de> for Visit<'_, 'de> {
        type Value = ();
        fn expecting(&self, out: &mut std::fmt::Formatter) -> std::fmt::Result {
            out.write_str("a catalog object")
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
            while let Some(Key(key)) = map.next_key()? {
                let raw: &'de RawValue = map.next_value()?;
                (self.0)(key, raw);
            }
            Ok(())
        }
    }
    let mut deserializer = serde_json::Deserializer::from_str(json);
    serde::Deserializer::deserialize_map(&mut deserializer, Visit(each))?;
    deserializer.end()
}

fn slice_offset(container: &str, slice: &str) -> Option<u32> {
    let base = container.as_ptr() as usize;
    let end = base.checked_add(container.len())?;
    let ptr = slice.as_ptr() as usize;
    if ptr >= base && ptr.checked_add(slice.len())? <= end {
        u32::try_from(ptr - base).ok()
    } else {
        None
    }
}

fn key_of<'a>(entry: Entry, sources: &'a [&'static str], overflow: &'a [OverflowEntry]) -> &'a str {
    if entry.source_idx == OVERFLOW_SOURCE {
        overflow[entry.key_off as usize].key.as_ref()
    } else {
        let start = entry.key_off as usize;
        &sources[entry.source_idx as usize][start..start + entry.key_len as usize]
    }
}

fn raw_of(entry: Entry, sources: &[&'static str], overflow: &[OverflowEntry]) -> &'static str {
    if entry.source_idx == OVERFLOW_SOURCE {
        overflow[entry.key_off as usize].raw
    } else {
        let start = entry.raw_off as usize;
        &sources[entry.source_idx as usize][start..start + entry.raw_len as usize]
    }
}

impl Catalog {
    /// The catalog of one or more catalog JSONs (a locale has one per loader), merged. The JSONs are copied and kept for
    /// the rest of the run.
    fn parse(locale: &str, jsons: &[&str]) -> Result<Catalog, String> {
        Self::from_static(
            locale,
            jsons
                .iter()
                .map(|json| &*Box::leak((*json).to_owned().into_boxed_str()))
                .collect(),
        )
    }

    fn from_static(locale: &str, sources: Vec<&'static str>) -> Result<Catalog, String> {
        let formatters = locale_data::formatters(locale);
        let mut entries = Vec::new();
        let mut overflow = Vec::new();
        for (source_i, json) in sources.iter().copied().enumerate() {
            let source_u8 = u8::try_from(source_i)
                .ok()
                .filter(|&idx| idx < OVERFLOW_SOURCE);
            each_raw(json, &mut |key, raw| {
                let raw_str = raw.get();
                let compact = match (&key, source_u8) {
                    (Cow::Borrowed(borrowed_key), Some(source_idx)) => {
                        match (
                            slice_offset(json, borrowed_key),
                            u8::try_from(borrowed_key.len()),
                            slice_offset(json, raw_str),
                            u16::try_from(raw_str.len()),
                        ) {
                            (Some(key_off), Ok(key_len), Some(raw_off), Ok(raw_len)) => {
                                Some(Entry {
                                    key_off,
                                    raw_off,
                                    raw_len,
                                    source_idx,
                                    key_len,
                                })
                            }
                            _ => None,
                        }
                    }
                    _ => None,
                };
                if let Some(entry) = compact {
                    entries.push(entry);
                } else {
                    let overflow_idx = overflow.len() as u32;
                    overflow.push(OverflowEntry { key, raw: raw_str });
                    entries.push(Entry {
                        key_off: overflow_idx,
                        raw_off: 0,
                        raw_len: 0,
                        source_idx: OVERFLOW_SOURCE,
                        key_len: 0,
                    });
                }
            })
            .map_err(|error| format!("{locale}: {error}"))?;
        }
        // Stable: a key's values stay in the order they came.
        entries.sort_by(|a, b| key_of(*a, &sources, &overflow).cmp(key_of(*b, &sources, &overflow)));
        let mut kept: Vec<Entry> = Vec::with_capacity(entries.len());
        let mut entries = entries.into_iter().peekable();
        while let Some(first) = entries.next() {
            let first_key = key_of(first, &sources, &overflow);
            if entries
                .peek()
                .is_none_or(|next| key_of(*next, &sources, &overflow) != first_key)
            {
                kept.push(first);
                continue;
            }
            let mut same = vec![first];
            while entries
                .peek()
                .is_some_and(|next| key_of(*next, &sources, &overflow) == first_key)
            {
                same.extend(entries.next());
            }
            // A key given twice (keys are unique across the loaders, so this does not happen in the pinned build) keeps
            // its last value that is a message, as a merge that skipped the others would.
            let last = same.len() - 1;
            let chosen = (0..same.len())
                .rev()
                .find(|index| {
                    Message::parse(raw_of(same[*index], &sources, &overflow), formatters).is_some()
                })
                .unwrap_or(last);
            kept.push(same.swap_remove(chosen));
        }
        kept.shrink_to_fit();
        Ok(Catalog {
            formatters,
            sources: Cow::Owned(sources),
            overflow: overflow.into_boxed_slice(),
            entries: Cow::Owned(kept),
            parsed: ParsedCache::default(),
        })
    }

    fn get(&self, key: &str) -> Option<&Message> {
        let index = self
            .entries
            .binary_search_by(|entry| key_of(*entry, &self.sources, &self.overflow).cmp(key))
            .ok()?;
        let entry = self.entries[index];
        self.parsed.get_or_insert(index as u32, || {
            Message::parse(raw_of(entry, &self.sources, &self.overflow), self.formatters)
        })
    }

    /// Every message in catalog order, with its key. A message nothing looked up yet is parsed for the call and not kept,
    /// so a pass over the whole catalog leaves it as compact as it was.
    fn each_message(&self, mut each: impl FnMut(&str, &Message)) {
        for json in self.sources.iter().copied() {
            let _ = each_raw(json, &mut |key, raw| {
                let Ok(index) = self
                    .entries
                    .binary_search_by(|entry| key_of(*entry, &self.sources, &self.overflow).cmp(&*key))
                else {
                    return;
                };
                let entry_raw = raw_of(self.entries[index], &self.sources, &self.overflow);
                // A key given twice is the message of the value it kept, once.
                if !std::ptr::eq(entry_raw.as_ptr(), raw.get().as_ptr())
                    || entry_raw.len() != raw.get().len()
                {
                    return;
                }
                match self.parsed.peek(index as u32) {
                    Some(Some(message)) => each(&key, message),
                    Some(None) => {}
                    None => {
                        if let Some(message) = Message::parse(entry_raw, self.formatters) {
                            each(&key, &message);
                        }
                    }
                }
            });
        }
    }

    /// How many keys have a parsed message, for the tests.
    #[cfg(test)]
    fn parsed_count(&self) -> usize {
        self.parsed.len()
    }
}

/// Uncompressed en-US catalog emitted by `build.rs` into `.rdata` (file-backed, read-only, zero private heap).
const EN_US_JSON: &str = include_str!(concat!(env!("OUT_DIR"), "/en-US.json"));
/// Pre-sorted compact entry index emitted by `build.rs` into `.rdata` so `en_us()` loads with zero heap allocation.
static EN_US_ENTRIES: &[Entry] = include!(concat!(env!("OUT_DIR"), "/en-US-entries.rs"));

fn en_us() -> &'static Catalog {
    static EN_US: OnceLock<Catalog> = OnceLock::new();
    EN_US.get_or_init(|| Catalog {
        formatters: locale_data::formatters(DEFAULT_LOCALE),
        sources: Cow::Borrowed(&[EN_US_JSON]),
        overflow: Box::default(),
        entries: Cow::Borrowed(EN_US_ENTRIES),
        parsed: ParsedCache::default(),
    })
}

/// Loads the compiled-in en-US catalog now (it is otherwise read on the first lookup by key).
pub fn preload() {
    en_us();
}

/// Every locale the loaders know, en-US first.
pub fn locales() -> impl Iterator<Item = &'static str> {
    // Listed once: the interface asks for its locale every frame.
    static LOCALES: OnceLock<Vec<&'static str>> = OnceLock::new();
    LOCALES
        .get_or_init(|| {
            let mut seen: Vec<&'static str> = vec![DEFAULT_LOCALE];
            for (locale, _, _) in chunks::CHUNKS {
                if !seen.contains(locale) {
                    seen.push(locale);
                }
            }
            seen
        })
        .iter()
        .copied()
}

fn known(code: &str) -> Option<&'static str> {
    locales().find(|known| *known == code)
}

/// The asset files of the pinned build that hold a locale's catalogs, one per loader, module 802249's first
/// (`MODULE_INDEX.tsv`). Every one of them is loaded on a locale change (module 449275 `Av`,
/// `loadAllMessagesInLocale`).
pub fn chunk_files(code: &str) -> impl Iterator<Item = &'static str> {
    chunks::CHUNKS
        .iter()
        .filter(move |(locale, _, _)| *locale == code)
        .map(|(_, _, file)| *file)
}

struct State {
    locale: &'static str,
    catalog: Option<&'static Catalog>,
}

fn state() -> &'static RwLock<State> {
    static STATE: OnceLock<RwLock<State>> = OnceLock::new();
    STATE.get_or_init(|| {
        RwLock::new(State {
            locale: DEFAULT_LOCALE,
            catalog: None,
        })
    })
}

fn installed() -> &'static RwLock<HashMap<&'static str, &'static Catalog>> {
    static INSTALLED: OnceLock<RwLock<HashMap<&'static str, &'static Catalog>>> = OnceLock::new();
    INSTALLED.get_or_init(Default::default)
}

static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Changes whenever what a lookup returns may have changed: the locale, or its catalog arriving. Views that keep
/// formatted text key it by this.
pub fn generation() -> u64 {
    GENERATION.load(Ordering::Relaxed)
}

/// The current locale (`intl.currentLocale`).
pub fn locale() -> &'static str {
    state().read().map_or(DEFAULT_LOCALE, |state| state.locale)
}

fn current() -> (&'static str, Option<&'static Catalog>) {
    state().read().map_or((DEFAULT_LOCALE, None), |state| {
        (state.locale, state.catalog)
    })
}

/// `intl.setLocale`: a locale the loader does not know falls back to en-US. True when the locale changed.
pub fn set_locale(code: &str) -> bool {
    if state().read().is_ok_and(|state| state.locale == code) {
        return false;
    }
    let code = known(code).unwrap_or(DEFAULT_LOCALE);
    let catalog = installed()
        .read()
        .ok()
        .and_then(|map| map.get(code).copied());
    let Ok(mut state) = state().write() else {
        return false;
    };
    if state.locale == code {
        return false;
    }
    state.locale = code;
    state.catalog = catalog;
    GENERATION.fetch_add(1, Ordering::Relaxed);
    true
}

/// Whether a locale's catalog is ready (en-US always is).
pub fn is_loaded(code: &str) -> bool {
    code == DEFAULT_LOCALE || installed().read().is_ok_and(|map| map.contains_key(code))
}

/// Installs a locale's catalogs from their JSON (what [`catalog_json`] reads out of each chunk). They are kept for the
/// rest of the run, as the official loaders keep every locale they loaded.
pub fn install(code: &str, jsons: &[&str]) -> Result<(), String> {
    let Some(code) = known(code).filter(|code| *code != DEFAULT_LOCALE) else {
        return Err(format!("{code} is not a locale of the loader"));
    };
    if is_loaded(code) {
        return Ok(());
    }
    let catalog: &'static Catalog = Box::leak(Box::new(Catalog::parse(code, jsons)?));
    if let Ok(mut map) = installed().write() {
        map.entry(code).or_insert(catalog);
    }
    if let Ok(mut state) = state().write()
        && state.locale == code
    {
        state.catalog = Some(catalog);
    }
    GENERATION.fetch_add(1, Ordering::Relaxed);
    Ok(())
}

/// `MessageLoader.get`: the locale's message, else en-US's, else none.
fn message(key: &str) -> Option<(&'static str, &'static Message)> {
    let (locale, catalog) = current();
    message_in(locale, catalog, key)
}

/// [`message`] for a given locale and its catalog. A key the locale's catalog lacks (one of `en-US.newer.json`, which
/// only en-US has) resolves to the en-US message.
fn message_in(
    locale: &'static str,
    catalog: Option<&'static Catalog>,
    key: &str,
) -> Option<(&'static str, &'static Message)> {
    if let Some(found) = catalog.and_then(|catalog| catalog.get(key)) {
        return Some((locale, found));
    }
    let found = en_us().get(key);
    if found.is_none() {
        debug_once(|| format!("message {key} has no value in {locale} nor in en-US"));
    }
    found.map(|found| (DEFAULT_LOCALE, found))
}

/// A message as plain text, by its catalog key (`formatToPlainString` without values). A message that needs values
/// formats with none (its placeholders print nothing); use [`format`] for those.
pub fn t(key: &str) -> &'static str {
    match message(key) {
        Some((
            _,
            Message {
                text: Some(text), ..
            },
        )) => text,
        Some((locale, message)) => {
            debug_once(|| format!("message {key} needs values, formatted without"));
            leak_cached(locale, key, || {
                format::plain(&message.nodes, &[], locale_data::formatters(locale))
            })
        }
        None => "",
    }
}

fn leak_cached(locale: &'static str, key: &str, make: impl FnOnce() -> String) -> &'static str {
    static CACHE: OnceLock<RwLock<HashMap<(&'static str, String), &'static str>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    let id = (locale, key.to_owned());
    if let Some(found) = cache.read().ok().and_then(|map| map.get(&id).copied()) {
        return found;
    }
    let made: &'static str = Box::leak(make().into_boxed_str());
    match cache.write() {
        Ok(mut map) => map.entry(id).or_insert(made),
        Err(_) => made,
    }
}

/// `intl.format` to plain text (`formatToPlainString`): placeholders, numbers, plurals and selects filled from `values`.
pub fn format(key: &str, values: &Args<'_>) -> String {
    match message(key) {
        Some((locale, message)) => {
            format::plain(&message.nodes, values, locale_data::formatters(locale))
        }
        None => String::new(),
    }
}

/// [`format_runs`] by paragraph: each top-level `$p` tag of the message (`<$p>...</><$p>...</>`, a `p` element each
/// in the official client) is one list of runs, and what lies between them another. A message without paragraphs is
/// a single paragraph.
pub fn paragraph_runs(key: &str, values: &Args<'_>) -> Vec<Vec<(String, Option<Box<str>>)>> {
    let Some((locale, message)) = message(key) else {
        return Vec::new();
    };
    let formatters = locale_data::formatters(locale);
    let mut out = Vec::new();
    let mut loose: Vec<Node> = Vec::new();
    for node in &message.nodes {
        match node {
            Node::Tag { name, children, .. } if &**name == "$p" => {
                if !loose.is_empty() {
                    out.push(format::runs(
                        &std::mem::take(&mut loose),
                        values,
                        formatters,
                    ));
                }
                out.push(format::runs(children, values, formatters));
            }
            other => loose.push(other.clone()),
        }
    }
    if !loose.is_empty() {
        out.push(format::runs(&loose, values, formatters));
    }
    out.retain(|runs| !runs.is_empty());
    out
}

/// [`format`] in runs of text, each with the innermost rich-text tag around it (`$b` is bold): for messages whose
/// placeholders the official client styles, such as "**{a}** is typing...".
pub fn format_runs(key: &str, values: &Args<'_>) -> Vec<(String, Option<Box<str>>)> {
    match message(key) {
        Some((locale, message)) => {
            format::runs(&message.nodes, values, locale_data::formatters(locale))
        }
        None => Vec::new(),
    }
}

/// `intl.string`: the message reserialized, rich-text tags as markdown and placeholders as `{name}`.
pub fn string(key: &str) -> Cow<'static, str> {
    match message(key) {
        Some((_, message)) => match (&message.text, ast::literal(&message.nodes)) {
            (Some(text), Some(_)) => Cow::Borrowed(&**text),
            _ => Cow::Owned(format::reserialize(&message.nodes)),
        },
        None => Cow::Borrowed(""),
    }
}

/// A number as `Intl.NumberFormat` writes it in the current locale (`intl.data.formatNumber`).
pub fn number(value: f64) -> String {
    locale_data::formatters(locale()).number(value, None)
}

/// CSS `text-transform: uppercase` in the current locale. The root element's `lang` is the locale (module 446269
/// hands `locale` to the root element context), and Chromium upper-cases a Turkish or Azerbaijani `i` to `İ`.
pub fn uppercase(text: &str) -> String {
    uppercase_in(locale(), text)
}

/// [`uppercase`] in a given locale.
pub fn uppercase_in(code: &str, text: &str) -> String {
    let language = code.split('-').next().unwrap_or(code);
    if matches!(language, "tr" | "az") {
        text.chars()
            .map(|ch| match ch {
                'i' => "İ".to_owned(),
                other => other.to_uppercase().collect(),
            })
            .collect()
    } else {
        text.to_uppercase()
    }
}

/// A literal message of an installed locale's own catalog, whatever the current locale (none when the locale is not
/// installed or lacks the key).
pub fn t_in(code: &str, key: &str) -> Option<&'static str> {
    let catalog = installed().read().ok()?.get(code).copied()?;
    catalog.get(key)?.text.as_deref()
}

/// Whether the en-US catalog has the key.
pub fn has_key(key: &str) -> bool {
    en_us().get(key).is_some()
}

/// The en-US text of a key, when it is literal text.
pub fn en_us_text(key: &str) -> Option<&'static str> {
    en_us().get(key).and_then(|message| message.text.as_deref())
}

/// The placeholder [`template_key`] reads in a skeleton: one or more values in a row.
pub const TEMPLATE_HOLE: char = '\u{0}';

/// A message's literal words with each run of values (arguments, numbers, dates, selects, plurals) as one
/// [`TEMPLATE_HOLE`]; tags keep their children's words.
fn skeleton(nodes: &[Node], out: &mut String) {
    for node in nodes {
        match node {
            Node::Text(text) => out.push_str(text),
            Node::Tag { children, .. } => skeleton(children, out),
            _ => {
                if !out.ends_with(TEMPLATE_HOLE) {
                    out.push(TEMPLATE_HOLE);
                }
            }
        }
    }
}

/// The first key, in catalog order, of the en-US message that takes values and reads as `skeleton_text` around them
/// (each run of values a [`TEMPLATE_HOLE`]). A text composed in code from such a skeleton is that message in English
/// only.
pub fn template_key(skeleton_text: &str) -> Option<&'static str> {
    static TEMPLATES: OnceLock<std::collections::HashMap<String, &'static str>> = OnceLock::new();
    let templates = TEMPLATES.get_or_init(|| {
        let mut map = std::collections::HashMap::new();
        en_us().each_message(|key, message| {
            let mut text = String::new();
            skeleton(&message.nodes, &mut text);
            if text.contains(TEMPLATE_HOLE) && !map.contains_key(&text) {
                let key: &'static str = Box::leak(key.to_owned().into_boxed_str());
                map.insert(text, key);
            }
        });
        map
    });
    templates.get(skeleton_text).copied()
}

/// The keys of the literal en-US messages whose text is `text`, in catalog order.
pub fn keys_of(text: &str) -> impl Iterator<Item = &'static str> {
    let table = reverse::REVERSE;
    let start = table.partition_point(|(known, _)| *known < text);
    table[start..]
        .iter()
        .take_while(move |(known, _)| *known == text)
        .map(|(_, key)| *key)
}

/// What [`tr`] does with a literal in a locale.
#[derive(Debug, PartialEq, Eq)]
pub enum Resolved<'a> {
    /// No literal en-US message has this text: it stays as written.
    Unknown,
    /// The text of the message (or the literal, when the locale lacks it).
    One(&'a str),
    /// Several keys share the text and their translations differ: the translation most of them have (on a tie, the
    /// earliest key's in catalog order). A call site that means one of them names its key with [`t`] instead.
    Ambiguous(&'a str),
}

fn resolve<'a>(text: &'a str, catalog: Option<&'static Catalog>) -> Resolved<'a> {
    let mut keys = keys_of(text).peekable();
    if keys.peek().is_none() {
        return Resolved::Unknown;
    }
    let translation = |key: &str| -> &'a str {
        catalog
            .and_then(|catalog| catalog.get(key))
            .and_then(|message| message.text.as_deref())
            .unwrap_or(text)
    };
    let translations: Vec<&'a str> = keys.map(translation).collect();
    if translations.iter().all(|found| *found == translations[0]) {
        return Resolved::One(translations[0]);
    }
    // The translation most of the keys share; on a tie, the one of the earliest key.
    let mut best = translations[0];
    let mut best_count = 0;
    for candidate in &translations {
        let count = translations
            .iter()
            .filter(|found| *found == candidate)
            .count();
        if count > best_count {
            best = candidate;
            best_count = count;
        }
    }
    Resolved::Ambiguous(best)
}

/// An en-US literal in the current locale, found through the literal en-US messages with that exact text. The literal
/// stays as written when no message has it (logged once in a debug build) or the locale's catalog is not loaded yet.
pub fn tr(text: &str) -> &str {
    let (locale, catalog) = current();
    if locale == DEFAULT_LOCALE {
        if cfg!(debug_assertions) && keys_of(text).next().is_none() {
            debug_once(|| format!("tr: no en-US message reads {text:?}"));
        }
        return text;
    }
    match resolve(text, catalog) {
        Resolved::Unknown => {
            debug_once(|| format!("tr: no en-US message reads {text:?}"));
            text
        }
        Resolved::One(found) => found,
        Resolved::Ambiguous(found) => {
            debug_once(|| {
                let keys: Vec<_> = keys_of(text).collect();
                format!(
                    "tr: {text:?} is {keys:?}, translated differently in {locale}; using the most common"
                )
            });
            found
        }
    }
}

/// The name of a locale in the current language (module 226536 `getAvailableLocales`, `localizedName`).
pub fn localized_locale_name(code: &str) -> &'static str {
    t(&message_key(code))
}

/// The locale a system language maps to (module 226536 `kt`): itself, its language, `es`/`nb`/`nn` aliases, Chinese
/// Traditional script, else the first available locale of the same language, else `default`.
pub fn match_locale<'a>(tag: &str, available: &[&'a str], default: &'a str) -> &'a str {
    let find = |code: &str| available.iter().copied().find(|known| *known == code);
    if let Some(found) = find(tag) {
        return found;
    }
    let parts: Vec<&str> = tag.split('-').collect();
    if let Some(found) = find(parts[0]) {
        return found;
    }
    if parts.len() == 1 {
        let alias = match parts[0] {
            "es" => Some("es-ES"),
            "nb" | "nn" => Some("no"),
            _ => None,
        };
        if let Some(found) = alias.and_then(find) {
            return found;
        }
    }
    if parts[0] == "zh" && parts.len() > 1 && parts[1] == "Hant" {
        return find("zh-TW").unwrap_or(default);
    }
    available
        .iter()
        .copied()
        .find(|known| known.split('-').next() == Some(parts[0]))
        .unwrap_or(default)
}

/// A line in the log, once per distinct text, in a debug build only.
pub(crate) fn debug_once(make: impl FnOnce() -> String) {
    if !cfg!(debug_assertions) {
        return;
    }
    static SEEN: OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> = OnceLock::new();
    let line = make();
    let Ok(mut seen) = SEEN.get_or_init(Default::default).lock() else {
        return;
    };
    if seen.insert(line.clone()) {
        tracing::warn!(target: "dc_intl", "{line}");
    }
}

/// `t!("key")` is [`t`]; `t!("key", name = value, ...)` is [`format`] with those values.
#[macro_export]
macro_rules! t {
    ($key:literal) => {
        $crate::t($key)
    };
    ($key:literal, $($name:ident = $value:expr),+ $(,)?) => {
        $crate::format($key, &[$((stringify!($name), $crate::Arg::from($value))),+])
    };
}

#[cfg(test)]
mod tests;
