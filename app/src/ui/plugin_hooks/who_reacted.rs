//! WhoReacted (Vencord `src/plugins/whoReacted`, GPL-3.0-or-later): after a reaction's count, the avatars of the people
//! who reacted (`UserSummaryItem`, five at most, at 90% and half an em after the count). Each reaction's first hundred
//! reactors are fetched once (`GET …/reactions/<emoji>?limit=100&type=<type>`, a read), one request every 250 ms, the
//! newest first (`queue.unshift`), and merged into the users as the original's `USER_UPDATE` does. Nothing is drawn on a
//! message with more than ten reactions. With `clickableAvatars` an avatar opens the person's profile instead of
//! reacting. Not part of the pinned client.

use super::super::{Root, avatar_source, color};
use crate::plugins::State;
use dc_state::{Id, Message, Stores, User};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, img, px,
};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

const ID: &str = "WhoReacted";
/// The fetched reactors' key: `<prefix><message>:<emoji>:<type>`.
const KEY: &str = "plugin-who-reacted:";
/// `UserSummaryItem` `max={5}`.
const MAX: usize = 5;
/// `sleep(250)` after each request.
const SPACING: Duration = Duration::from_millis(250);
/// Minimum cooldown before retrying a failed reactor list fetch (e.g. HTTP 429).
const RETRY_DEFAULT: Duration = Duration::from_secs(5);

#[derive(Default)]
struct Meta {
    last_fetched_count: HashMap<String, usize>,
    pending_count: HashMap<String, usize>,
    retry_after: HashMap<String, Instant>,
}

struct QueuedFetch {
    key: String,
    route: String,
    count: usize,
    force_refetch: bool,
}

thread_local! {
    /// Requests waiting their turn, the newest first; and whether the queue is being worked through.
    static QUEUE: RefCell<(VecDeque<QueuedFetch>, bool)> = const { RefCell::new((VecDeque::new(), false)) };
    /// Per-key fetch bookkeeping so count drift re-fetches once per new count and failures back off cleanly.
    static META: RefCell<Meta> = RefCell::new(Meta::default());
}

/// `clickableAvatars`, while the plugin is on.
fn read(state: &State) -> Option<bool> {
    state
        .is_on(ID)
        .then(|| state.value(ID, "clickableAvatars") != Value::Bool(false))
}

/// What `UserSummaryItem` draws for `count` people at most `MAX`: the avatars shown and the `+N` after them.
pub(super) fn summary(count: usize) -> (usize, Option<usize>) {
    if count > MAX {
        (MAX - 1, Some(count - (MAX - 1)))
    } else {
        (count, None)
    }
}

fn parse_id(value: &Value) -> Option<Id> {
    value
        .as_str()
        .and_then(|s| s.parse().ok())
        .or_else(|| value.as_u64())
}

fn key(message: Id, emoji: &str, burst: bool) -> String {
    format!("{KEY}{message}:{emoji}:{}", u8::from(burst))
}

fn emoji_route_from_value(emoji: &Value) -> Option<String> {
    let name = emoji["name"].as_str().filter(|s| !s.is_empty())?;
    let id = emoji["id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| emoji["id"].as_u64().map(|n| n.to_string()));
    Some(match id {
        Some(id) => format!("{name}:{id}"),
        None => name.to_owned(),
    })
}

fn user_to_json(user: &User) -> Value {
    let mut map = serde_json::Map::new();
    map.insert("id".into(), Value::String(user.id.to_string()));
    map.insert("username".into(), Value::String(user.username.clone()));
    map.insert(
        "discriminator".into(),
        Value::String(user.discriminator.clone()),
    );
    if let Some(global_name) = &user.global_name {
        map.insert("global_name".into(), Value::String(global_name.clone()));
    }
    if let Some(avatar) = &user.avatar {
        map.insert("avatar".into(), Value::String(avatar.clone()));
    }
    map.insert("bot".into(), Value::Bool(user.bot));
    map.insert("system".into(), Value::Bool(user.system));
    map.insert("flags".into(), json!(user.flags));
    map.insert("public_flags".into(), json!(user.public_flags));
    Value::Object(map)
}

fn upsert_cached_user(arr: &mut Vec<Value>, user_json: Value) {
    let Some(uid) = user_json["id"].as_str() else {
        return;
    };
    if arr
        .iter()
        .any(|existing| existing["id"].as_str() == Some(uid))
    {
        return;
    }
    arr.push(user_json);
}

fn remove_cached_user(arr: &mut Vec<Value>, user_id: Id) {
    let uid = user_id.to_string();
    arr.retain(|existing| existing["id"].as_str() != Some(uid.as_str()));
}

fn invalidate_key(
    fetched: &mut HashMap<String, Value>,
    requested: &mut HashSet<String>,
    meta: &mut Meta,
    key: &str,
) {
    fetched.remove(key);
    requested.remove(key);
    meta.last_fetched_count.remove(key);
    meta.pending_count.remove(key);
}

fn apply_add_reactor(
    fetched: &mut HashMap<String, Value>,
    requested: &mut HashSet<String>,
    stores: &Stores,
    meta: &mut Meta,
    key: &str,
    user_id: Id,
    embedded_user: Option<&Value>,
) {
    if let Some(Value::Array(arr)) = fetched.get_mut(key) {
        if let Some(user_val) = embedded_user
            .filter(|v| v.is_object() && v["id"].is_string())
            .cloned()
            .or_else(|| stores.users.get(&user_id).map(user_to_json))
        {
            upsert_cached_user(arr, user_val);
        } else {
            invalidate_key(fetched, requested, meta, key);
        }
    } else if requested.contains(key) {
        // An initial fetch is in flight and may miss this new reactor: allow count-drift re-fetch after it lands.
        meta.last_fetched_count.remove(key);
        meta.pending_count.remove(key);
    }
}

fn apply_fetched(
    fetched: &mut HashMap<String, Value>,
    requested: &mut HashSet<String>,
    stores: &mut Stores,
    meta: &mut Meta,
    key: &str,
    body: &Value,
    now: Instant,
) -> bool {
    if !key.starts_with(KEY) {
        return false;
    }
    if crate::net::is_fetch_failure(body) || !body.is_array() {
        requested.remove(key);
        meta.pending_count.remove(key);
        let wait_secs = body["retry_after"]
            .as_f64()
            .filter(|secs| secs.is_finite() && *secs > 0.0)
            .map(|secs| secs.clamp(1.0, 30.0))
            .unwrap_or(RETRY_DEFAULT.as_secs_f64());
        meta.retry_after
            .insert(key.to_owned(), now + Duration::from_secs_f64(wait_secs));
        return true;
    }
    let users = body.as_array().expect("checked is_array");
    for user in users {
        stores.merge_user(user);
    }
    let pending = meta.pending_count.remove(key).unwrap_or(users.len());
    meta.last_fetched_count
        .insert(key.to_owned(), pending.max(users.len()));
    meta.retry_after.remove(key);
    fetched.insert(key.to_owned(), body.clone());
    true
}

fn apply_dispatch(
    fetched: &mut HashMap<String, Value>,
    requested: &mut HashSet<String>,
    stores: &mut Stores,
    meta: &mut Meta,
    name: &str,
    data: &Value,
) {
    match name {
        "READY" => {
            fetched.retain(|k, _| !k.starts_with(KEY));
            requested.retain(|k| !k.starts_with(KEY));
            meta.last_fetched_count.clear();
            meta.pending_count.clear();
            meta.retry_after.clear();
            QUEUE.with(|queue| queue.borrow_mut().0.clear());
        }
        "MESSAGE_REACTION_ADD" => {
            let (Some(message_id), Some(user_id), Some(emoji_route)) = (
                parse_id(&data["message_id"]),
                parse_id(&data["user_id"]),
                emoji_route_from_value(&data["emoji"]),
            ) else {
                return;
            };
            let burst = data["burst"].as_bool().unwrap_or(false) || data["type"].as_u64() == Some(1);
            let embedded = data["member"]["user"]
                .is_object()
                .then_some(&data["member"]["user"]);
            if let Some(user_val) = embedded {
                stores.merge_user(user_val);
            }
            let key = key(message_id, &emoji_route, burst);
            apply_add_reactor(fetched, requested, stores, meta, &key, user_id, embedded);
        }
        "MESSAGE_REACTION_REMOVE" => {
            let (Some(message_id), Some(user_id), Some(emoji_route)) = (
                parse_id(&data["message_id"]),
                parse_id(&data["user_id"]),
                emoji_route_from_value(&data["emoji"]),
            ) else {
                return;
            };
            let burst = data["burst"].as_bool().unwrap_or(false) || data["type"].as_u64() == Some(1);
            let key = key(message_id, &emoji_route, burst);
            if let Some(Value::Array(arr)) = fetched.get_mut(&key) {
                remove_cached_user(arr, user_id);
            }
        }
        "MESSAGE_REACTION_ADD_MANY" => {
            let Some(message_id) = parse_id(&data["message_id"]) else {
                return;
            };
            for reaction in data["reactions"].as_array().into_iter().flatten() {
                let Some(emoji_route) = emoji_route_from_value(&reaction["emoji"]) else {
                    continue;
                };
                let burst = reaction["burst"].as_bool().unwrap_or(false)
                    || reaction["type"].as_u64() == Some(1);
                let key = key(message_id, &emoji_route, burst);
                for user in reaction["users"].as_array().into_iter().flatten() {
                    let Some(user_id) = parse_id(user) else {
                        continue;
                    };
                    apply_add_reactor(fetched, requested, stores, meta, &key, user_id, None);
                }
            }
        }
        "MESSAGE_REACTION_REMOVE_EMOJI" => {
            let (Some(message_id), Some(emoji_route)) = (
                parse_id(&data["message_id"]),
                emoji_route_from_value(&data["emoji"]),
            ) else {
                return;
            };
            for burst in [false, true] {
                let key = key(message_id, &emoji_route, burst);
                invalidate_key(fetched, requested, meta, &key);
            }
        }
        "MESSAGE_REACTION_REMOVE_ALL" => {
            let Some(message_id) = parse_id(&data["message_id"]) else {
                return;
            };
            let prefix = format!("{KEY}{message_id}:");
            fetched.retain(|k, _| !k.starts_with(&prefix));
            requested.retain(|k| !k.starts_with(&prefix));
            meta.last_fetched_count.retain(|k, _| !k.starts_with(&prefix));
            meta.pending_count.retain(|k, _| !k.starts_with(&prefix));
        }
        _ => {}
    }
}

fn should_fetch(
    fetched: &HashMap<String, Value>,
    requested: &HashSet<String>,
    meta: &Meta,
    key: &str,
    count: usize,
    now: Instant,
) -> Option<bool> {
    if meta.retry_after.get(key).is_some_and(|until| now < *until) {
        return None;
    }
    if meta.pending_count.get(key).copied() == Some(count) {
        return None;
    }
    let Some(body) = fetched.get(key) else {
        return (!requested.contains(key)).then_some(false);
    };
    let loaded = body.as_array().map_or(0, Vec::len);
    let expected = count.min(100);
    if loaded < expected && meta.last_fetched_count.get(key).copied() != Some(count) {
        Some(true)
    } else {
        None
    }
}

impl Root {
    fn enqueue_who_reacted_fetch(&self, item: QueuedFetch, cx: &mut Context<Self>) {
        let key = item.key.clone();
        let count = item.count;
        META.with(|meta| {
            meta.borrow_mut().pending_count.insert(key.clone(), count);
        });
        let fresh = QUEUE.with(|queue| {
            let mut queue = queue.borrow_mut();
            if let Some(existing) = queue.0.iter_mut().find(|queued| queued.key == key) {
                existing.count = item.count;
                existing.force_refetch |= item.force_refetch;
                return false;
            }
            queue.0.push_front(item);
            !std::mem::replace(&mut queue.1, true)
        });
        if fresh {
            cx.spawn(async move |this, cx| {
                while let Some(item) = QUEUE.with(|queue| queue.borrow_mut().0.pop_front()) {
                    let _ = this.update(cx, |this, _| {
                        if item.force_refetch {
                            this.requested.remove(&item.key);
                        }
                        if this.requested.insert(item.key.clone()) {
                            META.with(|meta| {
                                meta.borrow_mut()
                                    .pending_count
                                    .insert(item.key.clone(), item.count);
                            });
                            let _ = this.requests.send(crate::net::Request::Fetch {
                                key: item.key,
                                route: item.route,
                            });
                        } else {
                            META.with(|meta| {
                                meta.borrow_mut().pending_count.remove(&item.key);
                            });
                        }
                    });
                    cx.background_executor().timer(SPACING).await;
                }
                QUEUE.with(|queue| queue.borrow_mut().1 = false);
            })
            .detach();
        }
    }

    /// The avatars after the count of the reaction `emoji_route` names, or nothing. The first call for a reaction queues its fetch.
    pub(in crate::ui) fn who_reacted(
        &self,
        message: &Message,
        emoji_route: &str,
        burst: bool,
        count: usize,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if crate::plugins::bypassed() {
            return None;
        }
        let clickable = crate::plugins::with(read)?;
        if message.reactions.len() > 10 {
            return None;
        }
        let key = key(message.id, emoji_route, burst);
        let now = Instant::now();
        if let Some(force_refetch) = META.with(|meta| {
            should_fetch(&self.fetched, &self.requested, &meta.borrow(), &key, count, now)
        }) {
            let route = format!(
                "/channels/{}/messages/{}/reactions/{}?limit=100&type={}",
                message.channel_id,
                message.id,
                super::super::reactions_modal::encode(emoji_route),
                u8::from(burst),
            );
            self.enqueue_who_reacted_fetch(
                QueuedFetch {
                    key: key.clone(),
                    route,
                    count,
                    force_refetch,
                },
                cx,
            );
        }
        let body = self.fetched.get(&key)?;
        let users: Vec<User> = body
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(User::from_value)
            .collect();
        if users.is_empty() {
            return None;
        }
        let total = count.max(users.len());
        let (shown, more) = summary(total);
        let shown = shown.min(users.len());
        let kind = u8::from(burst);
        // `transform: scale(0.9)` of 16px avatars.
        let side = 16. * 0.9;
        let avatars = users.iter().take(shown).enumerate().map(|(index, user)| {
            let (image_key, url) = avatar_source(user);
            let picture = self.images.get(&image_key).cloned();
            if picture.is_none() {
                self.want_image(image_key, url, cx);
            }
            let face = div()
                .size(px(side))
                .rounded_full()
                .overflow_hidden()
                .bg(color("--background-mod-normal"))
                .children(picture.map(|picture| img(picture).size_full().rounded_full()));
            let face = if clickable {
                // `showUserPopout`; the press stops at the avatar (`handleClickAvatar`).
                self.profile_trigger(
                    format!(
                        "who-reacted-{}-{emoji_route}-{kind}-{}-{index}",
                        message.id, user.id
                    ),
                    user.id,
                    face,
                    cx,
                )
            } else {
                face.into_any_element()
            };
            div()
                .id(SharedString::from(format!(
                    "who-reacted-{}-{emoji_route}-{kind}-{}",
                    message.id, user.id
                )))
                .when(index > 0, |this| this.ml(px(-3.6)))
                .rounded_full()
                .border_1()
                .border_color(color("--background-base-lower"))
                .when(clickable, |this| {
                    this.on_click(|_, _, cx| cx.stop_propagation())
                })
                .child(face)
        });
        Some(
            div()
                .ml(px(8.))
                .flex()
                .items_center()
                .children(avatars)
                .children(more.map(|more| {
                    div()
                        .ml(px(-3.6))
                        .h(px(side))
                        .px(px(4.))
                        .rounded_full()
                        .bg(color("--background-mod-strong"))
                        .text_size(px(10.8))
                        .line_height(px(side))
                        .text_color(color("--text-default"))
                        .child(format!("+{more}"))
                }))
                .into_any_element(),
        )
    }

    /// The reactors of a fetch, merged into the users (`USER_UPDATE`); returns `true` when the key belongs to WhoReacted
    /// so failures and non-arrays are never permanently cached in `self.fetched`.
    pub(in crate::ui) fn who_reacted_fetched(&mut self, key: &str, body: &Value) -> bool {
        let now = Instant::now();
        META.with(|meta| {
            apply_fetched(
                &mut self.fetched,
                &mut self.requested,
                &mut self.stores,
                &mut meta.borrow_mut(),
                key,
                body,
                now,
            )
        })
    }

    /// Updates or invalidates cached WhoReacted reactor lists on gateway reaction events and `READY`.
    pub(in crate::ui) fn who_reacted_dispatch(&mut self, name: &str, data: &Value) {
        META.with(|meta| {
            apply_dispatch(
                &mut self.fetched,
                &mut self.requested,
                &mut self.stores,
                &mut meta.borrow_mut(),
                name,
                data,
            );
        });
    }

    /// Reflects optimistic own reaction add/remove (and `ReactFailed` rollback) in cached WhoReacted lists.
    pub(in crate::ui) fn who_reacted_own_change(
        &mut self,
        message: Id,
        emoji_route: &str,
        burst: bool,
        add: bool,
    ) {
        let Some(me) = self.stores.current_user.as_ref() else {
            return;
        };
        let key = key(message, emoji_route, burst);
        if let Some(Value::Array(arr)) = self.fetched.get_mut(&key) {
            if add {
                upsert_cached_user(arr, user_to_json(me));
            } else {
                remove_cached_user(arr, me.id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_user(id: &str, username: &str) -> Value {
        json!({
            "id": id,
            "username": username,
            "discriminator": "0",
            "avatar": format!("av_{id}")
        })
    }

    #[test]
    fn five_at_most_with_the_rest_counted() {
        assert_eq!(summary(0), (0, None));
        assert_eq!(summary(5), (5, None));
        assert_eq!(summary(6), (4, Some(2)));
        assert_eq!(summary(100), (4, Some(96)));
        assert_eq!(
            key(7, "\u{1f44d}", false),
            "plugin-who-reacted:7:\u{1f44d}:0"
        );
        assert_eq!(
            key(7, "\u{1f44d}", true),
            "plugin-who-reacted:7:\u{1f44d}:1"
        );
        let mut state = State::default();
        assert_eq!(read(&state), None);
        state.set_enabled(ID, true);
        assert_eq!(read(&state), Some(true));
        state.set_value(ID, "clickableAvatars", &json!(false));
        assert_eq!(read(&state), Some(false));
    }

    #[test]
    fn dispatch_updates_two_person_reaction_and_separates_burst_keys() {
        let mut fetched = HashMap::new();
        let mut requested = HashSet::new();
        let mut stores = Stores::default();
        let mut meta = Meta::default();
        let now = Instant::now();

        let plain_key = key(5, "\u{1f44d}", false);
        let burst_key = key(5, "\u{1f44d}", true);
        requested.insert(plain_key.clone());
        assert!(apply_fetched(
            &mut fetched,
            &mut requested,
            &mut stores,
            &mut meta,
            &plain_key,
            &json!([sample_user("10", "alice")]),
            now,
        ));
        assert_eq!(fetched[&plain_key].as_array().map(Vec::len), Some(1));

        // Second person reacts with embedded member.user -> cached list grows from 1 to 2 immediately.
        apply_dispatch(
            &mut fetched,
            &mut requested,
            &mut stores,
            &mut meta,
            "MESSAGE_REACTION_ADD",
            &json!({
                "message_id": "5",
                "user_id": "11",
                "emoji": {"name": "\u{1f44d}", "id": null},
                "member": {"user": sample_user("11", "bob")}
            }),
        );
        let ids: Vec<&str> = fetched[&plain_key]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|u| u["id"].as_str())
            .collect();
        assert_eq!(ids, vec!["10", "11"]);

        // First person unreacts -> cached list drops back to ["11"].
        apply_dispatch(
            &mut fetched,
            &mut requested,
            &mut stores,
            &mut meta,
            "MESSAGE_REACTION_REMOVE",
            &json!({
                "message_id": "5",
                "user_id": "10",
                "emoji": {"name": "\u{1f44d}", "id": null}
            }),
        );
        let ids: Vec<&str> = fetched[&plain_key]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|u| u["id"].as_str())
            .collect();
        assert_eq!(ids, vec!["11"]);

        // Unknown reactor invalidates cache so next render re-fetches instead of keeping 1 avatar forever.
        apply_dispatch(
            &mut fetched,
            &mut requested,
            &mut stores,
            &mut meta,
            "MESSAGE_REACTION_ADD",
            &json!({
                "message_id": "5",
                "user_id": "99",
                "emoji": {"name": "\u{1f44d}", "id": null}
            }),
        );
        assert!(!fetched.contains_key(&plain_key));
        assert!(!requested.contains(&plain_key));

        // Burst (:1) and plain (:0) stay isolated, and REMOVE_EMOJI / REMOVE_ALL clear caches.
        fetched.insert(plain_key.clone(), json!([sample_user("10", "alice")]));
        fetched.insert(burst_key.clone(), json!([sample_user("12", "carol")]));
        apply_dispatch(
            &mut fetched,
            &mut requested,
            &mut stores,
            &mut meta,
            "MESSAGE_REACTION_REMOVE_EMOJI",
            &json!({
                "message_id": "5",
                "emoji": {"name": "\u{1f44d}", "id": null}
            }),
        );
        assert!(!fetched.contains_key(&plain_key));
        assert!(!fetched.contains_key(&burst_key));

        let other_key = key(5, "\u{2764}", false);
        fetched.insert(other_key.clone(), json!([sample_user("10", "alice")]));
        apply_dispatch(
            &mut fetched,
            &mut requested,
            &mut stores,
            &mut meta,
            "MESSAGE_REACTION_REMOVE_ALL",
            &json!({"message_id": "5"}),
        );
        assert!(!fetched.contains_key(&other_key));
    }

    #[test]
    fn failed_fetch_is_not_cached_and_count_drift_refetches_once_per_count() {
        let mut fetched = HashMap::new();
        let mut requested = HashSet::new();
        let mut stores = Stores::default();
        let mut meta = Meta::default();
        let k = key(9, "party:42", true);
        let t0 = Instant::now();

        requested.insert(k.clone());
        assert!(apply_fetched(
            &mut fetched,
            &mut requested,
            &mut stores,
            &mut meta,
            &k,
            &json!({"ok": false, "fetch_failed": true, "status": 429, "retry_after": 2.0}),
            t0,
        ));
        assert!(!fetched.contains_key(&k));
        assert!(!requested.contains(&k));
        // Cooldown suppresses immediate retry, then allows retry once elapsed.
        assert_eq!(should_fetch(&fetched, &requested, &meta, &k, 2, t0), None);
        assert_eq!(
            should_fetch(&fetched, &requested, &meta, &k, 2, t0 + Duration::from_secs(3)),
            Some(false)
        );

        // Stale 1-user response stored while count is actually 2 -> queues a single re-fetch with force=true.
        meta.pending_count.insert(k.clone(), 1);
        assert!(apply_fetched(
            &mut fetched,
            &mut requested,
            &mut stores,
            &mut meta,
            &k,
            &json!([sample_user("1", "one")]),
            t0 + Duration::from_secs(3),
        ));
        assert_eq!(
            should_fetch(&fetched, &requested, &meta, &k, 2, t0 + Duration::from_secs(4)),
            Some(true)
        );
        // Once force-refetch completes for count=2 (even if API returned 1 due to deleted account), it does not spin.
        meta.pending_count.insert(k.clone(), 2);
        assert!(apply_fetched(
            &mut fetched,
            &mut requested,
            &mut stores,
            &mut meta,
            &k,
            &json!([sample_user("1", "one")]),
            t0 + Duration::from_secs(4),
        ));
        assert_eq!(
            should_fetch(&fetched, &requested, &meta, &k, 2, t0 + Duration::from_secs(5)),
            None
        );
    }
}
