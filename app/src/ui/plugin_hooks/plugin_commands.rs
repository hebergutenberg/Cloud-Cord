//! The plugins' slash commands (Vencord's `CommandsAPI`): a plugin's command joins the built-in ones
//! (`inputType: BUILT_IN`, application `-1`, the "Built-In" section) while its plugin is on, and runs here. A command
//! answers in the conversation as `sendMessage` does, or privately from Clyde (`sendBotMessage`).
//!
//! - SpotifyShareCommands (Vencord `src/plugins/spotifyShareCommands`): /track, /album and /artist send the link of what
//!   your Spotify plays now (`open.spotify.com/track/<id>`, the album's, the first artist's), after the optional
//!   message; without a track, Clyde says "You're not listening to any music.".
//! - FriendInvites (Vencord `src/plugins/friendInvites`): /create friend invite (`POST /users/@me/invites`), /view friend
//!   invites (`GET`) and /revoke friend invites (`DELETE`), each answered by Clyde with the invites' links, expiry and
//!   uses.
//!
//! - BetterCommands (Equicord `src/equicordplugins/betterCommands`): /refresh fetches the open channel's (or server's)
//!   application command index again, Clyde saying so before and after.
//!
//! GAP: BetterCommands' `user` option asks for a bot's own application index, which the app does not fetch (it keeps
//! the channel and server indexes). SpotifyShareCommands' "Failed to find the track on spotify." for a local file: the app's Spotify store keeps
//! no player for a track without an id, so a local file reads as no music. Not part of the pinned client.

use super::super::Root;
use super::super::slash::{Builtin, Cmd, Filled, built_in, message_option, string_value};
use dc_state::Id;
use gpui::Context;
use serde_json::{Value, json};

/// What a command does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Does {
    Track,
    Album,
    Artist,
    CreateInvite,
    ViewInvites,
    RevokeInvites,
    /// MessageTags' `/tags`; the tags' own commands are `TAG_BIT` and their place (`message_tags.rs`).
    Tags,
    /// BetterCommands' `/refresh`.
    Refresh,
    /// SilentTyping's `/silent-typing` (`silent_typing.rs`).
    SilentTyping,
    /// GoogleThat's `/googlethat <input>`.
    GoogleThat,
    /// Signature's `/signature [value]`.
    Signature,
    /// InRole's `/inrole <role>`.
    InRole,
    /// PetPet's `/petpet`.
    PetPet,
    /// SaveFavoriteGIFs' `/savegifs` and `/saveworkinggifs`.
    SaveGifs,
    SaveWorkingGifs,
}

struct Command {
    plugin: &'static str,
    name: &'static str,
    description: &'static str,
    does: Does,
}

const COMMANDS: &[Command] = &[
    Command {
        plugin: "SpotifyShareCommands",
        name: "track",
        description: "Share your current Spotify track in chat",
        does: Does::Track,
    },
    Command {
        plugin: "SpotifyShareCommands",
        name: "album",
        description: "Share your current Spotify album in chat",
        does: Does::Album,
    },
    Command {
        plugin: "SpotifyShareCommands",
        name: "artist",
        description: "Share your current Spotify artist in chat",
        does: Does::Artist,
    },
    Command {
        plugin: "BetterCommands",
        name: "refresh",
        description: "Refreshes the specified applications commands locally",
        does: Does::Refresh,
    },
    Command {
        plugin: "SilentTyping",
        name: "silent-typing",
        description: "Hide your typing indicator from chat.",
        does: Does::SilentTyping,
    },
    Command {
        plugin: "GoogleThat",
        name: "googlethat",
        description: "Send a search engine link for a query.",
        does: Does::GoogleThat,
    },
    Command {
        plugin: "Signature",
        name: "signature",
        description: "Toggle appending your signature to outgoing messages.",
        does: Does::Signature,
    },
    Command {
        plugin: "InRole",
        name: "inrole",
        description: "Know who is in a role",
        does: Does::InRole,
    },
    Command {
        plugin: "PetPet",
        name: "petpet",
        description: "Create a petpet gif from an image!",
        does: Does::PetPet,
    },
    Command {
        plugin: "SaveFavoriteGIFs",
        name: "savegifs",
        description: "Export all favorite GIF URLs to a text file",
        does: Does::SaveGifs,
    },
    Command {
        plugin: "SaveFavoriteGIFs",
        name: "saveworkinggifs",
        description: "Test favorite GIF URLs and export working ones",
        does: Does::SaveWorkingGifs,
    },
    Command {
        plugin: "MessageTags",
        name: "tags",
        description: "Manage all custom commands",
        does: Does::Tags,
    },
    Command {
        plugin: "FriendInvites",
        name: "create friend invite",
        description: "Generates a friend invite link.",
        does: Does::CreateInvite,
    },
    Command {
        plugin: "FriendInvites",
        name: "view friend invites",
        description: "View a list of all generated friend invites.",
        does: Does::ViewInvites,
    },
    Command {
        plugin: "FriendInvites",
        name: "revoke friend invites",
        description: "Revokes all generated friend invites.",
        does: Does::RevokeInvites,
    },
];

/// The answers to FriendInvites' requests come back under this key: `<prefix><does>:<channel>`.
pub(in crate::ui) const KEY: &str = "plugin-friend-invites:";

/// `<t:…:R>` of an ISO time.
fn relative(iso: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(iso)
        .map(|time| format!("<t:{}:R>", time.timestamp()))
        .unwrap_or_else(|_| "<t:0:R>".to_owned())
}

/// The line of a created invite.
fn created_line(invite: &Value) -> String {
    format!(
        "discord.gg/{} · Expires: {} · Max uses: `{}`",
        invite["code"].as_str().unwrap_or_default(),
        relative(invite["expires_at"].as_str().unwrap_or_default()),
        invite["max_uses"]
    )
}

/// The list of all invites, or the empty answer.
fn list_lines(invites: &Value) -> String {
    let lines: Vec<String> = invites
        .as_array()
        .into_iter()
        .flatten()
        .map(|invite| {
            format!(
                "_discord.gg/{}_ · Expires: {} · Times used: `{}/{}`",
                invite["code"].as_str().unwrap_or_default(),
                relative(invite["expires_at"].as_str().unwrap_or_default()),
                invite["uses"],
                invite["max_uses"]
            )
        })
        .collect();
    if lines.is_empty() {
        "You have no active friend invites!".to_owned()
    } else {
        lines.join("\n")
    }
}

/// The text sent for a Spotify command: the link after the optional message.
/// `/silent-typing`'s options, in the original's order.
fn silent_typing_options() -> Vec<super::super::slash::Opt> {
    use super::super::slash::{BOOLEAN, Opt, STRING};
    let mut toggle = Opt::new(
        "toggle",
        STRING,
        "Toggle functionality globally, for the channel, or for the guild.",
        false,
    );
    toggle.choices = vec![
        ("Global".to_owned(), json!("global")),
        ("Channel".to_owned(), json!("channel")),
        ("Guild".to_owned(), json!("guild")),
    ];
    let mut options = vec![toggle];
    for (name, description) in [
        (
            "chat-bar-indicators",
            "Hide other users' typing indicators from above the chat bar.",
        ),
        (
            "members-list-indicators",
            "Hide other users' typing indicators from the members list.",
        ),
        (
            "dm-list-indicators",
            "Hide typing indicators on conversations in the Direct Messages list.",
        ),
        (
            "chat-icon",
            "Show an icon in the chat bar for toggling the plugin on the go.",
        ),
        (
            "chat-context-menu",
            "Show a dropdown in the chat context menu to toggle plugin settings on the go.",
        ),
        (
            "default-hidden",
            "Whether to hide typing in DMs/channels/guilds by default or not.",
        ),
    ] {
        options.push(Opt::new(name, BOOLEAN, description, false));
    }
    options
}

fn share_text(message: &str, link: &str) -> String {
    if message.is_empty() {
        link.to_owned()
    } else {
        format!("{message} {link}")
    }
}

impl Root {
    /// The commands of the plugins that are on.
    pub(in crate::ui) fn plugin_commands(&self) -> Vec<Cmd> {
        if crate::plugins::bypassed() {
            return Vec::new();
        }
        COMMANDS
            .iter()
            .enumerate()
            .filter(|(_, command)| command.does != Does::Tags && crate::plugins::on(command.plugin))
            .map(|(index, command)| {
                let options = match command.does {
                    Does::Track | Does::Album | Does::Artist => {
                        vec![message_option("Your message", false)]
                    }
                    Does::Refresh => vec![super::super::slash::Opt::new(
                        "user",
                        super::super::slash::USER,
                        "specific user to try and refresh",
                        false,
                    )],
                    Does::SilentTyping => silent_typing_options(),
                    Does::GoogleThat => vec![super::super::slash::Opt::new(
                        "input",
                        super::super::slash::STRING,
                        "The search query",
                        true,
                    )],
                    Does::Signature => vec![super::super::slash::Opt::new(
                        "value",
                        super::super::slash::BOOLEAN,
                        "Enable or disable signature (omit to toggle)",
                        false,
                    )],
                    Does::InRole => vec![super::super::slash::Opt::new(
                        "role",
                        super::super::slash::ROLE,
                        "The role",
                        true,
                    )],
                    Does::PetPet => super::petpet::command_options(),
                    _ => Vec::new(),
                };
                built_in(
                    -1000 - index as i32,
                    command.name,
                    Builtin::Plugin(index as u16),
                    command.description,
                    options,
                )
            })
            // MoreCommands' commands (`more_commands.rs`).
            .chain(self.more_commands())
            .chain(
                COMMANDS
                    .iter()
                    .position(|command| command.does == Does::Tags)
                    .map(|index| self.message_tags_commands(index as u16))
                    .unwrap_or_default(),
            )
            .collect()
    }

    /// A plugin's command ran.
    pub(in crate::ui) fn run_plugin_command(
        &mut self,
        index: u16,
        filled: &[Filled],
        channel: Id,
        cx: &mut Context<Self>,
    ) {
        // MessageTags' tag commands.
        if index & super::message_tags::TAG_BIT != 0 {
            if crate::plugins::on("MessageTags") && !crate::plugins::bypassed() {
                self.message_tags_run(
                    usize::from(index & !super::message_tags::TAG_BIT),
                    filled,
                    channel,
                );
            }
            return;
        }
        if index & super::more_commands::MORE_BIT != 0 {
            self.more_commands_run(index & !super::more_commands::MORE_BIT, filled, channel, cx);
            return;
        }
        let Some(command) = COMMANDS.get(usize::from(index)) else {
            return;
        };
        if crate::plugins::bypassed() || !crate::plugins::on(command.plugin) {
            return;
        }
        match command.does {
            Does::Track | Does::Album | Does::Artist => {
                let Some(player) = self.stores.spotify.player().cloned() else {
                    self.clyde_says(channel, "You're not listening to any music.", "Clyde");
                    return;
                };
                let link = match command.does {
                    Does::Track => Some(format!(
                        "https://open.spotify.com/track/{}",
                        player.track_id
                    )),
                    // `getTrack().album.id` and `.artists[0].id` (the player's `Track`).
                    Does::Album => Some(&player.track.album_id)
                        .filter(|id| !id.is_empty())
                        .map(|id| format!("https://open.spotify.com/album/{id}")),
                    _ => player
                        .track
                        .artists
                        .first()
                        .map(|(id, _)| format!("https://open.spotify.com/artist/{id}")),
                };
                let Some(link) = link else {
                    self.clyde_says(channel, "Failed to find the track on spotify.", "Clyde");
                    return;
                };
                self.last_typing_sent = None;
                self.send(share_text(&string_value(filled, "message"), &link));
            }
            Does::Tags => self.message_tags_manage(filled, channel, cx),
            Does::SilentTyping => {
                let toggle = string_value(filled, "toggle");
                let flag = |name: &str| {
                    filled
                        .iter()
                        .find(|step| step.opt.name == name)
                        .and_then(|step| step.value.as_bool())
                };
                // `chat-bar-indicators` is offered but, as in the original's `execute`, changes nothing.
                let switches = [
                    (
                        "hideMembersListTypingIndicators",
                        flag("members-list-indicators"),
                    ),
                    ("hideDmListTypingIndicators", flag("dm-list-indicators")),
                    ("chatIcon", flag("chat-icon")),
                    ("chatContextMenu", flag("chat-context-menu")),
                    ("defaultHidden", flag("default-hidden")),
                ];
                self.silent_typing_command(
                    Some(toggle.as_str()).filter(|toggle| !toggle.is_empty()),
                    &switches,
                    channel,
                );
            }
            Does::GoogleThat => {
                let query = string_value(filled, "input");
                if !query.trim().is_empty() {
                    let message = crate::plugins::with(|state| {
                        let engine = state.value("GoogleThat", "defaultEngine");
                        let custom = state.value("GoogleThat", "customEngineURL");
                        let hyperlink = state.value("GoogleThat", "hyperlink");
                        let embed = state.value("GoogleThat", "embed");
                        let options = crate::plugins::google_that::Options {
                            default_engine: engine.as_str().unwrap_or("Google").to_owned(),
                            custom_engine_url: custom.as_str().unwrap_or("").to_owned(),
                            hyperlink: hyperlink.as_bool().unwrap_or(false),
                            embed: embed.as_bool().unwrap_or(true),
                        };
                        crate::plugins::google_that::format_search_message(&options, &query)
                    });
                    self.send(message);
                }
            }
            Does::Signature => {
                let next = match filled
                    .iter()
                    .find(|step| step.opt.name == "value")
                    .and_then(|step| step.value.as_bool())
                {
                    Some(enabled) => {
                        super::signature::set_signature_enabled(enabled);
                        enabled
                    }
                    None => super::signature::toggle_signature(),
                };
                let status = if next { "enabled" } else { "disabled" };
                self.clyde_says(channel, &format!("Signature {status}."), "Clyde");
            }
            Does::InRole => {
                let Some(guild_id) = self.guild_of_channel(channel) else {
                    self.clyde_says(channel, "Make sure that you are in a server.", "Clyde");
                    return;
                };
                if let Ok(role_id) = string_value(filled, "role").parse::<Id>() {
                    self.open_in_role_modal(guild_id, role_id, cx);
                }
            }
            Does::PetPet => self.petpet_run(filled, channel, cx),
            Does::SaveGifs => self.save_favorite_gifs_export(cx),
            Does::SaveWorkingGifs => self.save_working_favorite_gifs_export(cx),
            Does::Refresh => {
                // `APPLICATION_COMMAND_INDEX_FETCH_REQUEST` for the channel's (or server's) index, fetched again.
                self.clyde_says(channel, "Refreshing application commands...", "Clyde");
                if let Some(key) = self.command_index_key() {
                    self.requested.remove(&key);
                }
                self.request_command_index();
                self.clyde_says(channel, "Commands refreshed successfully!", "Clyde");
            }
            Does::CreateInvite | Does::ViewInvites | Does::RevokeInvites => {
                let (method, body, tag) = match command.does {
                    Does::CreateInvite => (reqwest::Method::POST, Some(json!({})), "create"),
                    Does::ViewInvites => (reqwest::Method::GET, None, "view"),
                    _ => (reqwest::Method::DELETE, None, "revoke"),
                };
                let _ = self.requests.send(crate::net::Request::Rest {
                    key: Some(format!("{KEY}{tag}:{channel}")),
                    method,
                    route: "/users/@me/invites".to_owned(),
                    body,
                });
            }
        }
    }

    /// FriendInvites' answer: Clyde says what came back. True when the key was ours.
    pub(in crate::ui) fn friend_invites_answered(&mut self, key: &str, body: &Value) -> bool {
        let Some(rest) = key.strip_prefix(KEY) else {
            return false;
        };
        let Some((tag, channel)) = rest.split_once(':') else {
            return true;
        };
        let Ok(channel) = channel.parse::<Id>() else {
            return true;
        };
        // The original's promise rejects on a failed request: nothing is said.
        if body["ok"] != Value::Bool(true) {
            return true;
        }
        let answer = &body["body"];
        let text = match tag {
            "create" => created_line(answer),
            "view" => list_lines(answer),
            _ => "All friend invites have been revoked.".to_owned(),
        };
        self.clyde_says(channel, &text, "Clyde");
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_read_as_the_original_writes_them() {
        let invite = json!({"code": "abc", "expires_at": "2026-11-25T10:00:00+00:00", "max_uses": 5, "uses": 1});
        assert_eq!(
            created_line(&invite),
            "discord.gg/abc · Expires: <t:1795600800:R> · Max uses: `5`"
        );
        assert_eq!(
            list_lines(&json!([invite])),
            "_discord.gg/abc_ · Expires: <t:1795600800:R> · Times used: `1/5`"
        );
        assert_eq!(list_lines(&json!([])), "You have no active friend invites!");
        assert_eq!(share_text("", "L"), "L");
        assert_eq!(share_text("hey", "L"), "hey L");
    }

    #[test]
    fn every_plugin_with_commands_is_defined() {
        for command in COMMANDS {
            assert!(
                crate::plugins::registry_has(command.plugin),
                "{}",
                command.plugin
            );
        }
    }
}
