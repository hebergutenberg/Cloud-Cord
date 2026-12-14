//! `UserStore`'s map, which remembers who looked for a user it does not hold and whether anyone listed it whole.
//! A user that arrives with an event (a message's author, a member list row) changes what is on screen only when
//! something looked for it and missed, or lists every user: [`Users::arrival_shows`] tells those arrivals apart.

use std::collections::{HashMap, HashSet, hash_map};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::{Id, User};

/// The most misses remembered; past it every arrival counts as looked for until the next one.
const MISSES: usize = 8192;

#[derive(Default)]
pub struct Users {
    map: HashMap<Id, User>,
    /// The ids looked for while the store did not hold them.
    missed: Mutex<HashSet<Id>>,
    /// Something walked the whole map since the last arrival that counted.
    listed: AtomicBool,
}

impl std::fmt::Debug for Users {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.map.fmt(f)
    }
}

impl Users {
    fn missed(&self) -> std::sync::MutexGuard<'_, HashSet<Id>> {
        self.missed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn miss(&self, id: Id) {
        let mut missed = self.missed();
        if missed.len() >= MISSES {
            missed.clear();
            self.listed.store(true, Ordering::Relaxed);
        }
        missed.insert(id);
    }

    pub fn get(&self, id: &Id) -> Option<&User> {
        let found = self.map.get(id);
        if found.is_none() {
            self.miss(*id);
        }
        found
    }

    pub fn contains_key(&self, id: &Id) -> bool {
        self.get(id).is_some()
    }

    pub fn iter(&self) -> hash_map::Iter<'_, Id, User> {
        self.listed.store(true, Ordering::Relaxed);
        self.map.iter()
    }

    pub fn values(&self) -> hash_map::Values<'_, Id, User> {
        self.listed.store(true, Ordering::Relaxed);
        self.map.values()
    }

    pub fn keys(&self) -> hash_map::Keys<'_, Id, User> {
        self.listed.store(true, Ordering::Relaxed);
        self.map.keys()
    }

    /// Whether the arrival of user `id`, absent until now, can change what anything shows: something looked for it,
    /// or something lists every user. Asking forgets both, as whoever showed the absence or the list draws again
    /// and looks again.
    pub(crate) fn arrival_shows(&self, id: Id) -> bool {
        let missed = self.missed().remove(&id);
        self.listed.swap(false, Ordering::Relaxed) || missed
    }

    /// Whether the store lacks user `id` and its arrival would show ([`Self::arrival_shows`]), without forgetting
    /// anything: for whoever decides beforehand that an event needs no redraw.
    pub fn awaits(&self, id: Id) -> bool {
        !self.map.contains_key(&id)
            && (self.listed.load(Ordering::Relaxed) || self.missed().contains(&id))
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    pub fn get_mut(&mut self, id: &Id) -> Option<&mut User> {
        self.map.get_mut(id)
    }

    pub fn insert(&mut self, id: Id, user: User) -> Option<User> {
        self.map.insert(id, user)
    }

    pub fn remove(&mut self, id: &Id) -> Option<User> {
        self.map.remove(id)
    }

    pub fn entry(&mut self, id: Id) -> hash_map::Entry<'_, Id, User> {
        self.map.entry(id)
    }

    pub fn retain(&mut self, keep: impl FnMut(&Id, &mut User) -> bool) {
        self.map.retain(keep);
    }

    pub fn clear(&mut self) {
        self.map.clear();
    }

    /// Gives back the map's spare room after an eviction left it mostly empty.
    pub(crate) fn shrink_if_sparse(&mut self) {
        crate::shrink_map_if_sparse(&mut self.map);
    }
}

impl std::ops::Index<&Id> for Users {
    type Output = User;

    fn index(&self, id: &Id) -> &User {
        &self.map[id]
    }
}

impl<'a> IntoIterator for &'a Users {
    type Item = (&'a Id, &'a User);
    type IntoIter = hash_map::Iter<'a, Id, User>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl From<HashMap<Id, User>> for Users {
    fn from(map: HashMap<Id, User>) -> Self {
        Self {
            map,
            ..Self::default()
        }
    }
}

impl Extend<(Id, User)> for Users {
    fn extend<T: IntoIterator<Item = (Id, User)>>(&mut self, users: T) {
        self.map.extend(users);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(id: Id) -> User {
        User {
            id,
            ..User::default()
        }
    }

    #[test]
    fn an_arrival_shows_only_where_someone_looked_or_listed() {
        let mut users = Users::default();
        // Nobody looked for 1: it arrives unseen.
        assert!(!users.arrival_shows(1));
        users.insert(1, user(1));
        // A lookup that finds its user is no miss.
        assert!(users.get(&1).is_some());
        assert!(!users.arrival_shows(1));
        // 2 was looked for and missed: its arrival shows, once.
        assert!(!users.contains_key(&2));
        assert!(users.awaits(2));
        assert!(!users.awaits(1));
        assert!(!users.awaits(9));
        assert!(users.arrival_shows(2));
        assert!(!users.arrival_shows(2));
        // Something listed every user: the next arrival shows, and the one after does not until it lists again.
        assert_eq!(users.values().count(), 1);
        assert!(users.arrival_shows(3));
        assert!(!users.arrival_shows(4));
        assert_eq!((&users).into_iter().count(), 1);
        assert!(users.arrival_shows(4));
    }

    #[test]
    fn a_message_of_an_author_nobody_looked_for_leaves_the_users_revision() {
        let mut stores = crate::Stores::default();
        let message = |author: &str, name: &str| serde_json::json!({"id": "1", "channel_id": "5", "author": {"id": author, "username": name}});
        stores.merge_message_users(&message("20", "ann"));
        assert_eq!(stores.users_revision(), 0);
        assert_eq!(stores.users[&20].username, "ann");
        // The same author again changes nothing.
        stores.merge_message_users(&message("20", "ann"));
        assert_eq!(stores.users_revision(), 0);
        // Something showed 21 as unknown: its arrival counts.
        assert!(stores.users.get(&21).is_none());
        stores.merge_message_users(&message("21", "bo"));
        assert_eq!(stores.users_revision(), 1);
    }

    #[test]
    fn more_misses_than_are_remembered_count_as_a_listing() {
        let users = Users::default();
        for id in 0..=MISSES as Id {
            users.get(&(id + 10));
        }
        // The first misses were dropped: any arrival shows once.
        assert!(users.arrival_shows(5));
        assert!(!users.arrival_shows(6));
        // The miss made after the drop is still known.
        assert!(users.arrival_shows(MISSES as Id + 10));
    }
}
