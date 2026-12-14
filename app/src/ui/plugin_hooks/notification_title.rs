//! NotificationTitle (Equicord `src/equicordplugins/notificationTitle.discordDesktop`, GPL-3.0-or-later): a desktop
//! notification's title names the author, whom a reply answers, and where it was written. Not part of the pinned
//! client.
//!
//! `makeTitle`: the author's name (`getName`: the server nickname or the DM name); for a reply whose replied message is
//! known, "{author} replying to {repliedAuthor}" (`CHANNEL_MESSAGE_REPLY_A11Y_LABEL`); outside a one-to-one DM a second
//! line in brackets: the channel (`#name`), a thread as `"name" in #parent`, a group by its name, then `, Server`.

use super::super::Root;
use dc_state::{Id, User};
use serde_json::Value;

/// The second line's place: `where` of `makeTitle`.
pub(super) fn place_line(
    channel: &str,
    thread_parent: Option<&str>,
    guild: Option<&str>,
) -> String {
    let mut place = match thread_parent {
        Some(parent) => format!("\"{channel}\" in #{parent}"),
        None if guild.is_some() => format!("#{channel}"),
        None => channel.to_owned(),
    };
    if let Some(guild) = guild {
        place.push_str(&format!(", {guild}"));
    }
    place
}

impl Root {
    /// `getName(guild, channel, user)`.
    fn notification_name(&self, guild: Option<Id>, user: &User) -> String {
        guild
            .and_then(|guild| self.stores.members.get(guild, user.id))
            .and_then(|member| member.nick.clone())
            .unwrap_or_else(|| self.dm_display_name(user))
    }

    /// The title while the plugin is on, else `None` (the client's own title).
    pub(in crate::ui) fn notification_title(
        &self,
        message: &Value,
        channel: Id,
        author: &User,
    ) -> Option<String> {
        if crate::plugins::bypassed() || !crate::plugin_on!("NotificationTitle") {
            return None;
        }
        // The server, the channel's name and, for a thread, its parent's.
        let in_guild = self.stores.guilds.iter().find_map(|guild| {
            if let Some(known) = guild.channels.iter().find(|known| known.id == channel) {
                return Some((guild, known.name.clone(), None));
            }
            let thread = guild.threads.iter().find(|thread| thread.id == channel)?;
            let parent = guild
                .channels
                .iter()
                .find(|known| known.id == thread.parent_id)
                .map(|parent| parent.name.clone());
            Some((guild, thread.name.clone(), parent))
        });
        let guild = in_guild.as_ref().map(|(guild, _, _)| guild.id);
        let name = self.notification_name(guild, author);
        let mut title = name.clone();
        if message["type"].as_u64() == Some(19)
            && let Some(replied) = User::from_value(&message["referenced_message"]["author"])
        {
            let replied = self.notification_name(guild, &replied);
            title = dc_intl::t!("RhbQ2K", author = name, repliedAuthor = replied).to_string();
        }
        let place = match &in_guild {
            Some((guild, channel_name, parent)) => Some(place_line(
                channel_name,
                parent.as_deref(),
                Some(&guild.name),
            )),
            None => self
                .stores
                .private_channels
                .iter()
                .find(|known| known.id == channel && known.kind == 3)
                .map(|group| {
                    let name = group.name.clone().unwrap_or_else(|| {
                        group
                            .recipients
                            .iter()
                            .filter_map(|id| self.stores.users.get(id))
                            .map(|user| user.display_name().to_owned())
                            .collect::<Vec<_>>()
                            .join(", ")
                    });
                    place_line(&name, None, None)
                }),
        };
        if let Some(place) = place {
            title.push_str(&format!("\n({place})"));
        }
        Some(title)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_place_line_names_the_channel_thread_and_server() {
        assert_eq!(
            place_line("general", None, Some("Fixture")),
            "#general, Fixture"
        );
        assert_eq!(
            place_line("bug", Some("forum"), Some("Fixture")),
            "\"bug\" in #forum, Fixture"
        );
        assert_eq!(place_line("friends", None, None), "friends");
    }
}
