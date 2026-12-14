//! Where the app was last: the channel last open in each server, the server (or Home) last shown, and the Home page
//! last shown.
//!
//! The channel per server is `SelectedChannelStore.selectedChannelIds` (module 309010). The Home page is
//! `AppViewStore`'s home link (module 619921): what the Direct Messages button opens (`getHomeLink`, module 396655),
//! falling back to Friends (`DefaultRouteStore.fallbackRoute`, module 650048). The official client keeps the home
//! link in memory only and always starts on `/app`, which redirects to `/channels/@me`. Here all three are saved on
//! the machine, so the app starts where it was closed and the button keeps its page across a restart.
use super::history::Route;
use dc_state::Id;
use serde_json::{Map, Value, json};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;

#[cfg_attr(test, allow(dead_code))]
const KEY: &str = "SelectedChannelStore";

/// A Home page the Direct Messages button can return to. Each sets the home link when it is shown: a DM through
/// `CHANNEL_SELECT` with no guild, Friends (596339), Nitro (`APPLICATION_STORE_LOCATION_CHANGE`, 204504), Shop
/// (367234), Quest Home (635668), Message Requests (793706) and the Library (813662). Discovery and the Favorites
/// server are not Home pages and leave the link as it was.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum HomePage {
    #[default]
    Friends,
    Dm(Id),
    Nitro,
    Shop,
    Quests,
    MessageRequests,
    Library,
}

impl HomePage {
    /// The link as the official store holds it (`Routes` of module 901123).
    pub(super) fn path(self) -> String {
        match self {
            Self::Friends => "/channels/@me".to_owned(),
            Self::Dm(channel) => format!("/channels/@me/{channel}"),
            Self::Nitro => "/store".to_owned(),
            Self::Shop => "/shop".to_owned(),
            Self::Quests => "/quest-home".to_owned(),
            Self::MessageRequests => "/message-requests".to_owned(),
            Self::Library => "/library".to_owned(),
        }
    }

    /// The page a saved link names. Nitro keeps any `/store` path it was on.
    pub(super) fn from_path(path: &str) -> Option<Self> {
        let path = path.trim();
        if path == "/channels/@me" {
            return Some(Self::Friends);
        }
        if let Some(channel) = path.strip_prefix("/channels/@me/") {
            return channel.parse::<Id>().ok().map(Self::Dm);
        }
        if path == "/store" || path.starts_with("/store/") {
            return Some(Self::Nitro);
        }
        match path {
            "/shop" => Some(Self::Shop),
            "/quest-home" => Some(Self::Quests),
            "/message-requests" => Some(Self::MessageRequests),
            "/library" => Some(Self::Library),
            _ => None,
        }
    }

    /// The Home page a route shows, or `None` for a server, the Favorites server or Discovery.
    pub(super) fn of_route(route: &Route) -> Option<Self> {
        if route.guild.is_some() || route.favorites || route.discover.is_some() {
            return None;
        }
        Some(match route.channel {
            Some(channel) => Self::Dm(channel),
            None if route.message_requests => Self::MessageRequests,
            None if route.shop => Self::Shop,
            None if route.quests => Self::Quests,
            None if route.library => Self::Library,
            None if route.nitro => Self::Nitro,
            None => Self::Friends,
        })
    }
}

/// What is kept: a channel per server, the place last shown, and the home link.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Places {
    channels: HashMap<Id, Id>,
    /// `Some(None)` is Home; `None` is nothing saved yet.
    last: Option<Option<Id>>,
    home: HomePage,
}

impl Places {
    pub(super) fn parse(value: &Value) -> Self {
        let id = |text: &str| text.parse::<Id>().ok();
        let channels = value["channels"]
            .as_object()
            .map(|map| {
                map.iter()
                    .filter_map(|(guild, channel)| Some((id(guild)?, id(channel.as_str()?)?)))
                    .collect()
            })
            .unwrap_or_default();
        let last = match &value["last"] {
            Value::String(text) if text == "@me" => Some(None),
            Value::String(text) => id(text).map(Some),
            _ => None,
        };
        let home = value["home"]
            .as_str()
            .and_then(HomePage::from_path)
            .unwrap_or_default();
        Self {
            channels,
            last,
            home,
        }
    }

    pub(super) fn to_value(&self) -> Value {
        let channels: Map<String, Value> = self
            .channels
            .iter()
            .map(|(guild, channel)| (guild.to_string(), json!(channel.to_string())))
            .collect();
        let last = match self.last {
            Some(Some(guild)) => json!(guild.to_string()),
            Some(None) => json!("@me"),
            None => Value::Null,
        };
        json!({"channels": channels, "last": last, "home": self.home.path()})
    }

    pub(super) fn remember(&mut self, guild: Id, channel: Option<Id>) {
        if let Some(channel) = channel {
            self.channels.insert(guild, channel);
        }
        self.last = Some(Some(guild));
    }

    /// A Home page is shown: it becomes the home link (`APP_VIEW_SET_HOME_LINK`) and the place last shown.
    pub(super) fn remember_home(&mut self, page: HomePage) {
        self.home = page;
        self.last = Some(None);
    }

    /// `CHANNEL_DELETE` of the DM the home link names drops the link, so the button opens Friends.
    pub(super) fn forget_dm(&mut self, channel: Id) -> bool {
        if self.home == HomePage::Dm(channel) {
            self.home = HomePage::Friends;
            true
        } else {
            false
        }
    }

    pub(super) fn channel_of(&self, guild: Id) -> Option<Id> {
        self.channels.get(&guild).copied()
    }

    pub(super) fn last(&self) -> Option<Option<Id>> {
        self.last
    }

    pub(super) fn home(&self) -> HomePage {
        self.home
    }

    /// The page the Direct Messages button opens: the home link, or Friends when its DM is no longer open.
    pub(super) fn home_target(&self, dm_open: impl Fn(Id) -> bool) -> HomePage {
        match self.home {
            HomePage::Dm(channel) if !dm_open(channel) => HomePage::Friends,
            page => page,
        }
    }
}

thread_local! {
    static PLACES: RefCell<Option<Places>> = const { RefCell::new(None) };
    /// Set once the start has opened its place: before that the connecting screen is drawn on an empty Home, which
    /// is not a page anybody chose.
    static RECORDING: Cell<bool> = const { Cell::new(false) };
}

/// A harness run always starts on the same screen and leaves nothing behind.
#[cfg_attr(test, allow(dead_code))]
fn kept() -> bool {
    !crate::storage::is_capture_run()
}

/// A harness run keeps no place, so it starts as a first start does. `CLOUDCORD_START_PLACE` (capture builds only)
/// gives it one in memory, `<server id>/<channel id>`, `@me` or a Home page path such as `/shop`, as if the last run
/// had been closed there: the start's own requests for it can be measured that way. Nothing is read from or written
/// to the profile.
#[cfg_attr(test, allow(dead_code))]
fn harness_place() -> Places {
    #[cfg(feature = "capture")]
    if let Ok(place) = std::env::var("CLOUDCORD_START_PLACE") {
        return parse_place(&place);
    }
    Places::default()
}

/// `<server id>/<channel id>`, `<server id>`, `@me`, or a Home page path; anything else is no place.
#[cfg_attr(not(feature = "capture"), allow(dead_code))]
fn parse_place(place: &str) -> Places {
    let mut places = Places::default();
    let place = place.trim();
    if place == "@me" {
        places.remember_home(HomePage::Friends);
        return places;
    }
    if place.starts_with('/') {
        if let Some(page) = HomePage::from_path(place) {
            places.remember_home(page);
        }
        return places;
    }
    let mut parts = place.splitn(2, '/');
    let guild = parts.next().and_then(|guild| guild.parse::<Id>().ok());
    let channel = parts.next().and_then(|channel| channel.parse::<Id>().ok());
    if let Some(guild) = guild {
        places.remember(guild, channel);
    }
    places
}

#[cfg(not(test))]
fn load() -> Places {
    if kept() {
        crate::storage::get(KEY)
            .map(|value| Places::parse(&value))
            .unwrap_or_default()
    } else {
        harness_place()
    }
}

/// Written through `storage`, which replaces `storage.json` by writing beside it and renaming.
#[cfg(not(test))]
fn save(places: &Places) {
    if kept() {
        crate::storage::set(KEY, places.to_value());
    }
}

// Tests keep the saved value per thread, so tests running side by side never see each other's places.
#[cfg(test)]
thread_local! {
    static SAVED: RefCell<Option<Value>> = const { RefCell::new(None) };
}

#[cfg(test)]
fn load() -> Places {
    SAVED.with(|saved| {
        saved
            .borrow()
            .as_ref()
            .map(Places::parse)
            .unwrap_or_default()
    })
}

#[cfg(test)]
fn save(places: &Places) {
    SAVED.with(|saved| *saved.borrow_mut() = Some(places.to_value()));
}

fn with<R>(change: impl FnOnce(&mut Places) -> R) -> R {
    PLACES.with(|places| {
        let mut places = places.borrow_mut();
        change(places.get_or_insert_with(load))
    })
}

pub(super) fn remember(guild: Id, channel: Option<Id>) {
    with(|places| {
        let before = places.clone();
        places.remember(guild, channel);
        if *places != before {
            save(places);
        }
    });
}

/// Runs on every frame with the route on screen: a Home page shown becomes the home link.
pub(super) fn record_route(route: &Route) {
    if !RECORDING.get() {
        return;
    }
    let Some(page) = HomePage::of_route(route) else {
        return;
    };
    with(|places| {
        if places.last() != Some(None) || places.home() != page {
            places.remember_home(page);
            save(places);
        }
    });
}

pub(super) fn recording() -> bool {
    RECORDING.get()
}

/// The start has opened its place; from here on the Home page shown is recorded.
pub(super) fn start_recording() {
    RECORDING.set(true);
}

/// A new session draws its connecting screen first: nothing is recorded until it has opened its place.
pub(super) fn stop_recording() {
    RECORDING.set(false);
}

pub(super) fn forget_dm(channel: Id) {
    with(|places| {
        if places.forget_dm(channel) {
            save(places);
        }
    });
}

pub(super) fn channel_of(guild: Id) -> Option<Id> {
    with(|places| places.channel_of(guild))
}

/// The place to start on: `Some(Some(guild))`, `Some(None)` for Home, or `None` when nothing was saved.
pub(super) fn last() -> Option<Option<Id>> {
    with(|places| places.last())
}

pub(super) fn home_target(dm_open: impl Fn(Id) -> bool) -> HomePage {
    with(|places| places.home_target(dm_open))
}

/// The app is closed and started again: what was saved is read back.
#[cfg(test)]
fn restart() {
    PLACES.with(|places| *places.borrow_mut() = None);
    stop_recording();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::discover::Place;

    #[test]
    fn a_harness_place_names_a_channel_a_server_or_home() {
        let place = parse_place("1568692564637524109/1568692565136375900");
        assert_eq!(place.last(), Some(Some(1568692564637524109)));
        assert_eq!(
            place.channel_of(1568692564637524109),
            Some(1568692565136375900)
        );
        assert_eq!(parse_place("@me").last(), Some(None));
        assert_eq!(parse_place("@me").home(), HomePage::Friends);
        assert_eq!(parse_place("/shop").home(), HomePage::Shop);
        assert_eq!(parse_place("/shop").last(), Some(None));
        assert_eq!(
            parse_place("/channels/@me/1568692565136375900").home(),
            HomePage::Dm(1568692565136375900)
        );
        assert_eq!(parse_place("5").last(), Some(Some(5)));
        assert_eq!(parse_place("5").channel_of(5), None);
        assert_eq!(parse_place("nope").last(), None);
        assert_eq!(parse_place("/nope").last(), None);
        assert_eq!(parse_place("").last(), None);
    }

    #[test]
    fn each_server_keeps_its_own_channel_and_the_last_place_wins() {
        let mut places = Places::default();
        assert_eq!(places.last(), None);
        assert_eq!(places.home(), HomePage::Friends);
        places.remember(1, Some(10));
        places.remember(2, Some(20));
        places.remember(1, Some(11));
        assert_eq!(places.channel_of(1), Some(11));
        assert_eq!(places.channel_of(2), Some(20));
        assert_eq!(places.last(), Some(Some(1)));
        // A server opened on a page without a channel keeps the channel it had.
        places.remember(2, None);
        assert_eq!(places.channel_of(2), Some(20));
        assert_eq!(places.last(), Some(Some(2)));
        places.remember_home(HomePage::Dm(99));
        assert_eq!(places.last(), Some(None));
        assert_eq!(places.channel_of(1), Some(11));
        // A server does not change the home link.
        places.remember(1, Some(12));
        assert_eq!(places.last(), Some(Some(1)));
        assert_eq!(places.home(), HomePage::Dm(99));
    }

    #[test]
    fn deleting_the_linked_dm_falls_back_to_friends() {
        let mut places = Places::default();
        places.remember_home(HomePage::Dm(99));
        assert!(!places.forget_dm(100));
        assert_eq!(places.home(), HomePage::Dm(99));
        assert!(places.forget_dm(99));
        assert_eq!(places.home(), HomePage::Friends);
        // A page that is not a DM is never dropped by a channel deletion.
        places.remember_home(HomePage::Shop);
        assert!(!places.forget_dm(99));
        assert_eq!(places.home(), HomePage::Shop);
    }

    #[test]
    fn a_dm_that_is_no_longer_open_opens_friends() {
        let mut places = Places::default();
        places.remember_home(HomePage::Dm(5));
        assert_eq!(places.home_target(|channel| channel == 5), HomePage::Dm(5));
        assert_eq!(places.home_target(|_| false), HomePage::Friends);
        places.remember_home(HomePage::Quests);
        assert_eq!(places.home_target(|_| false), HomePage::Quests);
    }

    #[test]
    fn home_links_read_back_as_the_official_paths() {
        for (page, path) in [
            (HomePage::Friends, "/channels/@me"),
            (HomePage::Dm(424242), "/channels/@me/424242"),
            (HomePage::Nitro, "/store"),
            (HomePage::Shop, "/shop"),
            (HomePage::Quests, "/quest-home"),
            (HomePage::MessageRequests, "/message-requests"),
            (HomePage::Library, "/library"),
        ] {
            assert_eq!(page.path(), path);
            assert_eq!(HomePage::from_path(path), Some(page));
        }
        assert_eq!(HomePage::from_path("/store/skus/1"), Some(HomePage::Nitro));
        assert_eq!(HomePage::from_path("/channels/@me/x"), None);
        assert_eq!(HomePage::from_path("/discovery/servers"), None);
    }

    #[test]
    fn only_home_routes_are_home_pages() {
        let home = Route::default();
        assert_eq!(HomePage::of_route(&home), Some(HomePage::Friends));
        let dm = Route {
            channel: Some(7),
            ..Route::default()
        };
        assert_eq!(HomePage::of_route(&dm), Some(HomePage::Dm(7)));
        for (route, page) in [
            (
                Route {
                    nitro: true,
                    ..Route::default()
                },
                HomePage::Nitro,
            ),
            (
                Route {
                    shop: true,
                    ..Route::default()
                },
                HomePage::Shop,
            ),
            (
                Route {
                    quests: true,
                    ..Route::default()
                },
                HomePage::Quests,
            ),
            (
                Route {
                    message_requests: true,
                    ..Route::default()
                },
                HomePage::MessageRequests,
            ),
            (
                Route {
                    library: true,
                    ..Route::default()
                },
                HomePage::Library,
            ),
        ] {
            assert_eq!(HomePage::of_route(&route), Some(page));
        }
        let guild = Route {
            guild: Some(1),
            channel: Some(10),
            ..Route::default()
        };
        assert_eq!(HomePage::of_route(&guild), None);
        let favorites = Route {
            favorites: true,
            channel: Some(10),
            ..Route::default()
        };
        assert_eq!(HomePage::of_route(&favorites), None);
        let discover = Route {
            discover: Some(Place::Servers),
            ..Route::default()
        };
        assert_eq!(HomePage::of_route(&discover), None);
    }

    #[test]
    fn what_is_saved_reads_back_the_same_and_junk_reads_as_nothing() {
        let mut places = Places::default();
        places.remember(1554855651514122281, Some(1554855652386410528));
        places.remember(7, Some(70));
        assert_eq!(Places::parse(&places.to_value()), places);
        for page in [
            HomePage::Friends,
            HomePage::Dm(424242),
            HomePage::Nitro,
            HomePage::Shop,
            HomePage::Quests,
            HomePage::MessageRequests,
            HomePage::Library,
        ] {
            places.remember_home(page);
            assert_eq!(Places::parse(&places.to_value()), places);
        }
        // A file saved before the home link was kept opens Friends.
        let older = json!({"channels": {"7": "70"}, "last": "@me"});
        assert_eq!(Places::parse(&older).last(), Some(None));
        assert_eq!(Places::parse(&older).home(), HomePage::Friends);
        assert_eq!(Places::parse(&Value::Null), Places::default());
        let junk = json!({"channels": {"x": "y", "5": 6}, "last": 3, "home": "/nope"});
        assert_eq!(Places::parse(&junk), Places::default());
    }

    fn guild_route(guild: Id, channel: Id) -> Route {
        Route {
            guild: Some(guild),
            channel: Some(channel),
            ..Route::default()
        }
    }

    /// What `Root::select` does for a server: the server and its channel are remembered, and the frame draws it.
    fn open_guild(guild: Id, channel: Id) {
        remember(guild, Some(channel));
        record_route(&guild_route(guild, channel));
    }

    #[test]
    fn the_home_button_returns_to_the_last_home_page_through_a_session_and_a_restart() {
        restart();
        SAVED.with(|saved| *saved.borrow_mut() = None);
        // Before the start has opened its place, the connecting screen's empty Home is not recorded.
        record_route(&Route::default());
        assert_eq!(last(), None);
        start_recording();
        let open = |channel: Id| channel == 30 || channel == 31;

        // Home -> DM -> server -> Home: the button opens the DM.
        record_route(&Route::default());
        record_route(&Route {
            channel: Some(30),
            ..Route::default()
        });
        open_guild(1, 10);
        assert_eq!(home_target(open), HomePage::Dm(30));
        assert_eq!(last(), Some(Some(1)));

        // Discovery and the Favorites server leave the link alone.
        record_route(&Route {
            discover: Some(Place::Apps),
            ..Route::default()
        });
        record_route(&Route {
            favorites: true,
            channel: Some(10),
            ..Route::default()
        });
        assert_eq!(home_target(open), HomePage::Dm(30));

        // Shop and Quests are remembered the same way.
        record_route(&Route {
            shop: true,
            ..Route::default()
        });
        open_guild(2, 20);
        assert_eq!(home_target(open), HomePage::Shop);
        record_route(&Route {
            quests: true,
            ..Route::default()
        });
        open_guild(1, 10);
        assert_eq!(home_target(open), HomePage::Quests);

        // The linked DM is deleted while a server is open: the button opens Friends.
        record_route(&Route {
            channel: Some(31),
            ..Route::default()
        });
        open_guild(2, 20);
        forget_dm(31);
        assert_eq!(home_target(open), HomePage::Friends);
        // Deleting another DM leaves a page alone.
        record_route(&Route {
            message_requests: true,
            ..Route::default()
        });
        forget_dm(30);
        assert_eq!(home_target(open), HomePage::MessageRequests);

        // Closed on the Shop: the next start opens Home on the Shop, and the server keeps its channel.
        record_route(&Route {
            shop: true,
            ..Route::default()
        });
        restart();
        assert_eq!(last(), Some(None));
        assert_eq!(home_target(open), HomePage::Shop);
        assert_eq!(channel_of(2), Some(20));

        // Closed on a server with a DM as the link: the server opens, and the button still opens the DM.
        start_recording();
        record_route(&Route {
            channel: Some(30),
            ..Route::default()
        });
        open_guild(1, 10);
        restart();
        assert_eq!(last(), Some(Some(1)));
        assert_eq!(channel_of(1), Some(10));
        assert_eq!(home_target(open), HomePage::Dm(30));
        // The DM was closed while the app was not running: Friends.
        assert_eq!(home_target(|_| false), HomePage::Friends);
        restart();
    }
}
