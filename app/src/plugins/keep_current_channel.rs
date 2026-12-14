//! KeepCurrentChannel (Vencord `src/plugins/keepCurrentChannel`, GPL-3.0-or-later):
//! persists the exact active place (`@me` DM, `@favorites`, or server channel) and resolves
//! post-READY navigation on launch and account switching.

use serde_json::{Value, json};

const STORE_KEY: &str = "KeepCurrentChannel_previousData";
pub(crate) const FAVORITES_GUILD: &str = "@favorites";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SavedPlace {
    pub guild_id: Option<String>,
    pub channel_id: Option<u64>,
}

impl SavedPlace {
    pub(crate) fn from_value(value: &Value) -> Option<Self> {
        let obj = value.as_object()?;
        let guild_id = obj
            .get("guildId")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty() && *s != "@me")
            .map(str::to_owned);
        let channel_id = obj
            .get("channelId")
            .and_then(|v| v.as_str())
            .and_then(|s| s.parse::<u64>().ok());
        Some(Self {
            guild_id,
            channel_id,
        })
    }

    pub(crate) fn to_value(&self) -> Value {
        json!({
            "guildId": self.guild_id,
            "channelId": self.channel_id.map(|id| id.to_string()),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RestoreAction {
    Guild { guild: u64, channel: Option<u64> },
    HomeDm { channel: u64 },
    Favorites { channel: Option<u64> },
}

pub(crate) fn load_saved() -> Option<SavedPlace> {
    crate::storage::get(STORE_KEY).and_then(|v| SavedPlace::from_value(&v))
}

pub(crate) fn save_place(place: &SavedPlace) {
    crate::storage::set(STORE_KEY, place.to_value());
}

/// Resolves what to open after `READY` when KeepCurrentChannel is enabled.
pub(crate) fn resolve_restore(
    place: &SavedPlace,
    has_guild: impl Fn(u64) -> bool,
    has_dm: impl Fn(u64) -> bool,
    has_favorite: impl Fn(u64) -> bool,
    favorites_enabled: bool,
) -> Option<RestoreAction> {
    match place.guild_id.as_deref() {
        Some(FAVORITES_GUILD) => {
            if !favorites_enabled {
                return None;
            }
            let channel = place.channel_id.filter(|cid| has_favorite(*cid));
            Some(RestoreAction::Favorites { channel })
        }
        Some(raw_guild) => {
            let guild = raw_guild.parse::<u64>().ok()?;
            if !has_guild(guild) {
                return None;
            }
            Some(RestoreAction::Guild {
                guild,
                channel: place.channel_id,
            })
        }
        None => {
            let cid = place.channel_id.filter(|cid| has_dm(*cid))?;
            Some(RestoreAction::HomeDm { channel: cid })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_saved_place_and_resolves_dm_guild_and_favorites() {
        let dm = SavedPlace {
            guild_id: None,
            channel_id: Some(42),
        };
        assert_eq!(SavedPlace::from_value(&dm.to_value()), Some(dm.clone()));
        assert_eq!(
            resolve_restore(&dm, |_| false, |id| id == 42, |_| false, false),
            Some(RestoreAction::HomeDm { channel: 42 })
        );
        assert_eq!(
            resolve_restore(&dm, |_| false, |_| false, |_| false, false),
            None
        );

        let fav = SavedPlace {
            guild_id: Some(FAVORITES_GUILD.into()),
            channel_id: Some(77),
        };
        assert_eq!(
            resolve_restore(&fav, |_| false, |_| false, |id| id == 77, true),
            Some(RestoreAction::Favorites { channel: Some(77) })
        );
        assert_eq!(
            resolve_restore(&fav, |_| false, |_| false, |_| false, true),
            Some(RestoreAction::Favorites { channel: None })
        );
        assert_eq!(
            resolve_restore(&fav, |_| false, |_| false, |id| id == 77, false),
            None
        );

        let guild = SavedPlace {
            guild_id: Some("99".into()),
            channel_id: Some(100),
        };
        assert_eq!(
            resolve_restore(&guild, |id| id == 99, |_| false, |_| false, false),
            Some(RestoreAction::Guild {
                guild: 99,
                channel: Some(100)
            })
        );
    }
}
