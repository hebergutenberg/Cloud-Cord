//! The newest page of messages of each channel opened lately, kept on disk beside the start cache (`start_cache`), so
//! a channel opened again, in this run or a later one, draws its messages at once while its page is asked for. The
//! official client does the same from its local message database (module 138399 `fetchLocalMessages`:
//! `LOCAL_MESSAGES_LOADED` with `stale`, then the server's page).
//!
//! One file per channel in the `pages` folder, the page as the server answered it (newest first, at most 50, the
//! messages' `member` objects left out), zstd-compressed with the account and the channel it belongs to; and an
//! index of the channels, least recently opened first. At most [`MAX_CHANNELS`] channels and [`MAX_TOTAL_BYTES`] on
//! disk: the least recently opened go first. A page of another account, another version, or past its bounds is
//! never drawn. Logging out removes the folder. Nothing here logs a message, a channel or an account.
//!
//! The page drawn from here leaves the channel's window stale, as READY leaves every window: the open asks the
//! server, and its answer replaces the page under the same scroll position (`restore_scroll_anchor`). It is drawn
//! only with everything the gateway brought the channel since, and only when that is all the channel holds
//! (`page_tail`): otherwise the open waits for the server's page.

use super::Root;
use dc_state::Id;
use serde_json::{Value, json};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Bumped when the files change shape.
const VERSION: u64 = 1;
const DIR: &str = "pages";
const INDEX: &str = "index.json";
/// Channels kept.
pub(crate) const MAX_CHANNELS: usize = 32;
/// Bytes kept on disk, all pages together (compressed).
pub(crate) const MAX_TOTAL_BYTES: u64 = 4 * 1024 * 1024;
/// The most one page may hold uncompressed, as the start cache's page (`start_cache::MAX_MESSAGES_BYTES`).
const MAX_PAGE_BYTES: usize = 512 * 1024;
/// Messages kept of a channel: one page.
const MAX_MESSAGES: usize = dc_state::message_window::INITIAL_PAGE as usize;
/// The most bytes the index may have on disk.
const MAX_INDEX_BYTES: u64 = 64 * 1024;

/// The channels kept, least recently opened first, with their files' sizes.
#[derive(Clone, Debug, Default, PartialEq)]
struct Index {
    account: u64,
    entries: Vec<(u64, u64)>,
}

impl Index {
    fn bytes(&self) -> u64 {
        self.entries.iter().map(|(_, bytes)| bytes).sum()
    }

    fn touch(&mut self, channel: u64) {
        if let Some(at) = self.entries.iter().position(|(known, _)| *known == channel) {
            let entry = self.entries.remove(at);
            self.entries.push(entry);
        }
    }
}

/// The pages folder and its index, read on first use.
pub(crate) struct Shelf {
    dir: PathBuf,
    index: Option<Index>,
}

fn page_file(dir: &Path, channel: u64) -> PathBuf {
    dir.join(format!("{channel}.json.zst"))
}

/// Writes `bytes` beside `path` under a name of its own and renames it over `path`.
fn write_atomic(path: &Path, bytes: &[u8]) -> bool {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let next = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let temporary = path.with_extension(format!("tmp{next}"));
    if std::fs::write(&temporary, bytes).is_err() {
        let _ = std::fs::remove_file(&temporary);
        return false;
    }
    if std::fs::rename(&temporary, path).is_err() {
        let _ = std::fs::remove_file(&temporary);
        return false;
    }
    true
}

/// The page to keep: the newest [`MAX_MESSAGES`] messages, their `member` objects left out (the members the view has
/// are newer than any kept), compressed with the account and the channel. `None` when it is not a page or too large.
pub(crate) fn encode(account: u64, channel: u64, page: &Value) -> Option<Vec<u8>> {
    let messages: Vec<Value> = page
        .as_array()?
        .iter()
        .take(MAX_MESSAGES)
        .map(|message| {
            let mut message = message.clone();
            if let Some(object) = message.as_object_mut() {
                object.remove("member");
            }
            message
        })
        .collect();
    if messages.is_empty() {
        return None;
    }
    let json = serde_json::to_vec(&json!({
        "version": VERSION,
        "account": account.to_string(),
        "channel": channel.to_string(),
        "page": messages,
    }))
    .ok()?;
    if json.len() > MAX_PAGE_BYTES {
        return None;
    }
    zstd::encode_all(json.as_slice(), 3).ok()
}

/// The kept page in `compressed`, when it is `account`'s page of `channel` and within the bounds.
fn decode(compressed: &[u8], account: u64, channel: u64) -> Option<Value> {
    let decoder = zstd::Decoder::new(compressed).ok()?;
    let mut json = Vec::new();
    decoder
        .take(MAX_PAGE_BYTES as u64 + 1)
        .read_to_end(&mut json)
        .ok()?;
    if json.len() > MAX_PAGE_BYTES {
        return None;
    }
    let mut value: Value = serde_json::from_slice(&json).ok()?;
    let id = |key: &str| value[key].as_str().and_then(|id| id.parse::<u64>().ok());
    if value["version"].as_u64() != Some(VERSION)
        || id("account") != Some(account)
        || id("channel") != Some(channel)
    {
        return None;
    }
    let page = value["page"].take();
    let count = page.as_array()?.len();
    (count > 0 && count <= MAX_MESSAGES).then_some(page)
}

impl Shelf {
    pub(crate) fn new(dir: PathBuf) -> Self {
        Self { dir, index: None }
    }

    /// The index, read from disk the first time. Files it does not name (left by a crash mid-write) are removed.
    fn index(&mut self) -> &mut Index {
        if self.index.is_none() {
            let index = self.read_index().unwrap_or_default();
            if let Ok(listing) = std::fs::read_dir(&self.dir) {
                for file in listing.flatten() {
                    let name = file.file_name();
                    let name = name.to_string_lossy();
                    if name == INDEX {
                        continue;
                    }
                    let kept = name
                        .strip_suffix(".json.zst")
                        .and_then(|stem| stem.parse::<u64>().ok())
                        .is_some_and(|channel| {
                            index.entries.iter().any(|(known, _)| *known == channel)
                        });
                    if !kept {
                        let _ = std::fs::remove_file(file.path());
                    }
                }
            }
            self.index = Some(index);
        }
        self.index.get_or_insert_with(Index::default)
    }

    fn read_index(&self) -> Option<Index> {
        let path = self.dir.join(INDEX);
        if std::fs::metadata(&path).ok()?.len() > MAX_INDEX_BYTES {
            return None;
        }
        let value: Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
        if value["version"].as_u64() != Some(VERSION) {
            return None;
        }
        let account = value["account"].as_str()?.parse().ok()?;
        let entries = value["entries"]
            .as_array()?
            .iter()
            .filter_map(|entry| {
                Some((
                    entry.get(0)?.as_str()?.parse().ok()?,
                    entry.get(1)?.as_u64()?,
                ))
            })
            .take(MAX_CHANNELS)
            .collect();
        Some(Index { account, entries })
    }

    fn write_index(&self) {
        let Some(index) = &self.index else {
            return;
        };
        let entries: Vec<Value> = index
            .entries
            .iter()
            .map(|(channel, bytes)| json!([channel.to_string(), bytes]))
            .collect();
        let value =
            json!({"version": VERSION, "account": index.account.to_string(), "entries": entries});
        if let Ok(bytes) = serde_json::to_vec(&value) {
            write_atomic(&self.dir.join(INDEX), &bytes);
        }
    }

    /// Keeps `compressed` (from [`encode`]) as `account`'s newest page of `channel`, the most recently opened, and
    /// drops the least recently opened past the bounds. Another account's pages are removed first.
    pub(crate) fn put(&mut self, account: u64, channel: u64, compressed: &[u8]) {
        if compressed.len() as u64 > MAX_TOTAL_BYTES {
            return;
        }
        if self.index().account != account {
            self.clear();
            self.index().account = account;
        }
        let _ = std::fs::create_dir_all(&self.dir);
        if !write_atomic(&page_file(&self.dir, channel), compressed) {
            return;
        }
        let index = self.index();
        index.entries.retain(|(known, _)| *known != channel);
        index.entries.push((channel, compressed.len() as u64));
        let mut dropped = Vec::new();
        while index.entries.len() > MAX_CHANNELS
            || (index.bytes() > MAX_TOTAL_BYTES && index.entries.len() > 1)
        {
            dropped.push(index.entries.remove(0).0);
        }
        for channel in dropped {
            let _ = std::fs::remove_file(page_file(&self.dir, channel));
        }
        self.write_index();
    }

    /// `account`'s kept page of `channel`, now the most recently opened.
    pub(crate) fn get(&mut self, account: u64, channel: u64) -> Option<Value> {
        let index = self.index();
        if index.account != account {
            return None;
        }
        let bytes = index
            .entries
            .iter()
            .find(|(known, _)| *known == channel)
            .map(|(_, bytes)| *bytes)?;
        let path = page_file(&self.dir, channel);
        if std::fs::metadata(&path).ok()?.len() != bytes {
            return None;
        }
        let page = decode(&std::fs::read(path).ok()?, account, channel)?;
        // The new order reaches the disk with the next page kept.
        self.index().touch(channel);
        Some(page)
    }

    /// The channels `account` has a page kept of.
    pub(crate) fn kept(&mut self, account: u64) -> Vec<u64> {
        let index = self.index();
        if index.account != account {
            return Vec::new();
        }
        index.entries.iter().map(|(channel, _)| *channel).collect()
    }

    /// Removes the page kept of `channel`.
    pub(crate) fn remove(&mut self, channel: u64) {
        let index = self.index();
        let before = index.entries.len();
        index.entries.retain(|(known, _)| *known != channel);
        if index.entries.len() != before {
            let _ = std::fs::remove_file(page_file(&self.dir, channel));
            self.write_index();
        }
    }

    /// Removes every kept page.
    pub(crate) fn clear(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
        self.index = Some(Index::default());
    }

    #[cfg(test)]
    fn channels(&mut self) -> Vec<u64> {
        self.index()
            .entries
            .iter()
            .map(|(channel, _)| *channel)
            .collect()
    }
}

static SHELF: Mutex<Option<Shelf>> = Mutex::new(None);

/// Runs `work` on the shelf of the app's cache folder, when this run uses the cache.
fn with_shelf<T>(work: impl FnOnce(&mut Shelf) -> T) -> Option<T> {
    if !super::start_cache::enabled() {
        return None;
    }
    let mut slot = SHELF.lock().ok()?;
    if slot.is_none() {
        *slot = Some(Shelf::new(crate::storage::cache_dir()?.join(DIR)));
    }
    slot.as_mut().map(work)
}

/// Keeps `page`, the server's newest page of `channel`, for its next open. Compressed and written off the UI thread.
pub(crate) fn save(account: Option<u64>, channel: u64, page: &Value) {
    let (true, Some(account)) = (super::start_cache::enabled(), account) else {
        return;
    };
    let page = page.clone();
    std::thread::spawn(move || {
        if let Some(compressed) = encode(account, channel, &page) {
            with_shelf(|shelf| shelf.put(account, channel, &compressed));
        }
    });
}

/// The kept page of `channel`, when this run uses the cache and one was kept for `account`.
pub(crate) fn load(account: Option<u64>, channel: u64) -> Option<Value> {
    let account = account?;
    with_shelf(|shelf| shelf.get(account, channel)).flatten()
}

/// The channels with a page kept for `account`.
pub(crate) fn kept_channels(account: Option<u64>) -> Vec<u64> {
    let Some(account) = account else {
        return Vec::new();
    };
    with_shelf(|shelf| shelf.kept(account)).unwrap_or_default()
}

/// Removes the page kept of `channel`, off the UI thread.
pub(crate) fn remove(channel: u64) {
    if !super::start_cache::enabled() {
        return;
    }
    std::thread::spawn(move || with_shelf(|shelf| shelf.remove(channel)));
}

/// Logging out removes every kept page.
pub(crate) fn forget() {
    if let Ok(mut slot) = SHELF.lock() {
        *slot = None;
    }
    if let Some(dir) = crate::storage::cache_dir() {
        let _ = std::fs::remove_dir_all(dir.join(DIR));
    }
}

/// The ids of the users a page embeds (authors, mentions, replies' authors, interactions' users): every object with
/// an `id` and a `username`.
fn embedded_users(value: &Value, out: &mut Vec<Id>) {
    match value {
        Value::Object(object) => {
            if object.contains_key("username")
                && let Some(id) = object
                    .get("id")
                    .and_then(Value::as_str)
                    .and_then(|id| id.parse().ok())
            {
                out.push(id);
            }
            for child in object.values() {
                embedded_users(child, out);
            }
        }
        Value::Array(items) => {
            for item in items {
                embedded_users(item, out);
            }
        }
        _ => {}
    }
}

/// Puts a kept page in the stores as the channel's messages, with the window left stale so the open still asks the
/// server. Messages the gateway brought that are newer than the page stay, and the users the stores already know keep
/// what they know: a kept page is older than both.
pub(crate) fn apply_kept_page(stores: &mut dc_state::Stores, channel: Id, page: &Value) {
    let mut users = Vec::new();
    embedded_users(page, &mut users);
    let known: Vec<(Id, dc_state::User)> = users
        .into_iter()
        .filter_map(|user| Some((user, stores.users.get(&user)?.clone())))
        .collect();
    let loading_more = stores
        .windows
        .get(&channel)
        .is_some_and(|window| window.loading_more);
    // Any request start keeps the sent messages newer than the page (`load_messages_since`).
    stores.load_messages_since(channel, page, 1);
    for (id, user) in known {
        stores.users.insert(id, user);
    }
    if let Some(window) = stores.windows.get_mut(&channel) {
        window.ready = false;
        window.loading_more = loading_more;
    }
}

impl Root {
    /// Draws `channel`'s kept page when nothing of it is loaded, before its page is asked for, with what the gateway
    /// brought it since (`page_tail::draw`). A page holding a link that has expired or expires within the hour is not
    /// drawn (`open_channel_messages` clears such pages too). Returns whether a page was drawn.
    pub(super) fn paint_kept_page(&mut self, channel: Id) -> bool {
        // Only a channel never loaded in this run: what it holds came from the gateway alone, if anything.
        let loaded = self
            .stores
            .windows
            .get(&channel)
            .is_some_and(|window| window.has_fetched || window.ready || window.loading_more);
        if loaded {
            return false;
        }
        let Some(tail) = self.page_tails.usable(channel) else {
            return false;
        };
        let account = self.stores.current_user.as_ref().map(|me| me.id);
        let Some(page) = load(account, channel) else {
            return false;
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_millis() as u64);
        let expiring = page.as_array().into_iter().flatten().any(|message| {
            dc_state::Message::from_value(message)
                .is_some_and(|message| super::cdn::message_links_expiring(&message, now))
        });
        if expiring {
            return false;
        }
        super::page_tail::draw(&mut self.stores, channel, &page, tail)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cloudcord-page-shelf-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn message(id: u64, channel: u64) -> Value {
        json!({
            "id": id.to_string(),
            "channel_id": channel.to_string(),
            "type": 0,
            "content": format!("message {id}"),
            "timestamp": "2026-12-01T10:00:00.000000+00:00",
            "author": {"id": "500", "username": "kept", "global_name": "Kept", "avatar": null, "discriminator": "0"},
            "member": {"nick": "old nick", "roles": []},
            "attachments": [],
            "embeds": [],
            "mentions": [],
        })
    }

    /// A page as the server answers it: newest first.
    fn page(channel: u64, newest: u64, count: u64) -> Value {
        Value::Array(
            (0..count)
                .map(|back| message(newest - back, channel))
                .collect(),
        )
    }

    #[test]
    fn a_kept_page_comes_back_only_for_its_account_and_channel() {
        let dir = temp_dir("roundtrip");
        let mut shelf = Shelf::new(dir.clone());
        let kept = encode(1, 10, &page(10, 100, 3)).unwrap();
        shelf.put(1, 10, &kept);
        let back = shelf.get(1, 10).unwrap();
        assert_eq!(back.as_array().unwrap().len(), 3);
        assert_eq!(back[0]["id"], "100");
        // The members are newer in the view than any kept page: they are not kept.
        assert!(back[0].get("member").is_none());
        assert!(shelf.get(2, 10).is_none());
        assert!(shelf.get(1, 11).is_none());
        // A new run reads the same index from disk.
        let mut again = Shelf::new(dir.clone());
        assert!(again.get(1, 10).is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn only_the_newest_page_is_kept() {
        let long = page(10, 1_000, 80);
        let kept = decode(&encode(1, 10, &long).unwrap(), 1, 10).unwrap();
        assert_eq!(kept.as_array().unwrap().len(), MAX_MESSAGES);
        assert_eq!(kept[0]["id"], "1000");
        assert!(encode(1, 10, &json!([])).is_none());
        assert!(encode(1, 10, &json!({"not": "a page"})).is_none());
    }

    #[test]
    fn the_least_recently_opened_channels_go_past_the_channel_bound() {
        let dir = temp_dir("channels");
        let mut shelf = Shelf::new(dir.clone());
        for channel in 0..MAX_CHANNELS as u64 {
            shelf.put(
                1,
                channel,
                &encode(1, channel, &page(channel, 50, 2)).unwrap(),
            );
        }
        // Opening channel 0 again makes channel 1 the least recently opened.
        assert!(shelf.get(1, 0).is_some());
        shelf.put(1, 999, &encode(1, 999, &page(999, 50, 2)).unwrap());
        let channels = shelf.channels();
        assert_eq!(channels.len(), MAX_CHANNELS);
        assert!(!channels.contains(&1));
        assert!(channels.contains(&0));
        assert_eq!(channels.last(), Some(&999));
        assert!(!page_file(&dir, 1).exists());
        assert!(shelf.get(1, 1).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_least_recently_opened_channels_go_past_the_byte_bound() {
        let dir = temp_dir("bytes");
        let mut shelf = Shelf::new(dir.clone());
        // Incompressible bytes stand in for pages, so a few of them reach the byte bound.
        let size = (MAX_TOTAL_BYTES / 3) as usize;
        let blob = |seed: u64| -> Vec<u8> {
            let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
            (0..size)
                .map(|_| {
                    state ^= state << 13;
                    state ^= state >> 7;
                    state ^= state << 17;
                    state as u8
                })
                .collect()
        };
        for channel in 1..=4 {
            shelf.put(1, channel, &blob(channel));
        }
        let channels = shelf.channels();
        assert_eq!(channels, vec![2, 3, 4]);
        assert!(shelf.index().bytes() <= MAX_TOTAL_BYTES);
        assert!(!page_file(&dir, 1).exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn another_accounts_pages_are_removed_and_strays_swept() {
        let dir = temp_dir("account");
        let mut shelf = Shelf::new(dir.clone());
        shelf.put(1, 10, &encode(1, 10, &page(10, 100, 2)).unwrap());
        // A file the index does not name, as a crash mid-write leaves.
        std::fs::write(dir.join("77.json.zst"), b"stray").unwrap();
        let mut next_run = Shelf::new(dir.clone());
        assert!(next_run.get(1, 10).is_some());
        assert!(!dir.join("77.json.zst").exists());
        next_run.put(2, 20, &encode(2, 20, &page(20, 100, 2)).unwrap());
        assert!(next_run.get(1, 10).is_none());
        assert!(!page_file(&dir, 10).exists());
        assert!(next_run.get(2, 20).is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_damaged_or_foreign_file_is_never_drawn() {
        let dir = temp_dir("damaged");
        let mut shelf = Shelf::new(dir.clone());
        shelf.put(1, 10, &encode(1, 10, &page(10, 100, 2)).unwrap());
        // Same size, other bytes.
        let size = std::fs::metadata(page_file(&dir, 10)).unwrap().len() as usize;
        std::fs::write(page_file(&dir, 10), vec![0_u8; size]).unwrap();
        assert!(shelf.get(1, 10).is_none());
        // Channel 10's file holding channel 11's page.
        let other = encode(1, 11, &page(11, 100, 2)).unwrap();
        shelf.put(1, 10, &other);
        assert!(shelf.get(1, 10).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Replays an open of a kept channel against a server that answers its page after 300 ms: the kept messages are
    /// in the stores (and so in the frame) before the answer lands, and the answer then replaces them, keeping a
    /// message the gateway brought meanwhile.
    #[tokio::test]
    async fn a_kept_channel_is_drawn_before_its_page_lands() {
        use crate::net::warm_page_replay_tests::{client, serve_page};
        let dir = temp_dir("replay");
        let mut shelf = Shelf::new(dir.clone());
        shelf.put(1, 10, &encode(1, 10, &page(10, 100, 3)).unwrap());
        let live = page(10, 104, 6);
        let (origin, count, _) =
            serve_page(live.clone(), std::time::Duration::from_millis(300)).await;
        let client = client(&origin);
        let mut stores = dc_state::Stores::default();
        // The open: the request goes out and the kept page is drawn at once.
        let fetch = tokio::spawn(async move { crate::net::newest_page(&client, 10).await });
        let kept = shelf.get(1, 10).unwrap();
        apply_kept_page(&mut stores, 10, &kept);
        assert!(!fetch.is_finished(), "drawn before the page lands");
        let ids = |stores: &dc_state::Stores| -> Vec<Id> {
            stores.messages[&10]
                .iter()
                .map(|message| message.id)
                .collect()
        };
        assert_eq!(ids(&stores), vec![98, 99, 100]);
        assert!(
            !stores.window(10).ready,
            "the open's request is still wanted"
        );
        let (answer, started_ms) = fetch.await.unwrap().unwrap();
        // A message the gateway brought after the request went out.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        let created = (now.max(started_ms) - 1_420_070_400_000) << 22;
        stores.receive_message(dc_state::Message::from_value(&message(created, 10)).unwrap());
        stores.load_messages_since(10, &answer, started_ms);
        assert_eq!(ids(&stores), vec![99, 100, 101, 102, 103, 104, created]);
        assert!(stores.window(10).ready);
        assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_kept_page_leaves_the_window_stale_and_known_users_untouched() {
        let mut stores = dc_state::Stores::default();
        let fresh = dc_state::User::from_value(
            &json!({"id": "500", "username": "fresh", "global_name": "Fresh", "avatar": null, "discriminator": "0"}),
        )
        .unwrap();
        stores.users.insert(500, fresh.clone());
        // A message the gateway brought before the channel was ever opened, newer than the kept page.
        let live = 1_000_u64 << 22;
        stores.receive_message(dc_state::Message::from_value(&message(live, 10)).unwrap());
        apply_kept_page(&mut stores, 10, &page(10, 100, 3));
        let ids: Vec<Id> = stores.messages[&10]
            .iter()
            .map(|message| message.id)
            .collect();
        assert_eq!(ids, vec![98, 99, 100, live]);
        let window = stores.window(10);
        assert!(!window.ready, "the open still asks the server");
        assert_eq!(stores.users.get(&500), Some(&fresh));
    }
}
