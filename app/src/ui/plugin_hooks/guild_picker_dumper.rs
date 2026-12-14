//! GuildPickerDumper (`src/equicordplugins/guildPickerDumper/index.tsx`, GPL-3.0-or-later):
//! exports a server's emojis and stickers as `.zip` archives into Downloads via `Request::DownloadAll`.

use super::super::Root;
use crate::net::Request;
use crate::plugins::zip::unique_filenames;
use dc_state::Id;
use gpui::Context;
use serde_json::Value;

const ID: &str = "GuildPickerDumper";
const KEY_PREFIX: &str = "plugin-guild-dumper:";

fn sanitize_filename(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            _ if c.is_control() => '_',
            _ => c,
        })
        .collect();
    let trimmed = clean.trim().trim_matches('.');
    if trimmed.is_empty() {
        "item".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn read_in(state: &crate::plugins::State) -> bool {
    state.is_on(ID)
}

pub(in crate::ui) fn on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(read_in)
}

fn sticker_url_and_ext(id: Id, format_type: u64) -> (String, &'static str) {
    let ext = match format_type {
        1 | 2 => "png",
        3 => "json",
        4 => "gif",
        _ => "png",
    };
    let url = if format_type == 3 {
        format!("https://discord.com/stickers/{id}.json")
    } else {
        format!("https://media.discordapp.net/stickers/{id}.{ext}?size=320")
    };
    (url, ext)
}

impl Root {
    pub(in crate::ui) fn guild_dump_emojis(&mut self, guild_id: Id, cx: &mut Context<Self>) {
        let Some(guild) = self.stores.guild(guild_id) else {
            return;
        };
        if guild.emojis.is_empty() {
            self.put_app_toast("This server has no custom emojis.".to_owned(), false, cx);
            return;
        }
        let raw_names: Vec<String> = guild
            .emojis
            .iter()
            .map(|e| {
                let ext = if e.animated { "gif" } else { "png" };
                format!("{}.{ext}", sanitize_filename(&e.name))
            })
            .collect();
        let names = unique_filenames(&raw_names);
        let files: Vec<(Vec<String>, String)> = guild
            .emojis
            .iter()
            .zip(names)
            .map(|(e, filename)| {
                let ext = if e.animated { "gif" } else { "png" };
                (
                    vec![format!(
                        "https://cdn.discordapp.com/emojis/{}.{ext}?size=512&quality=lossless",
                        e.id
                    )],
                    filename,
                )
            })
            .collect();
        let archive = format!("{}-emojis.zip", sanitize_filename(&guild.name));
        self.put_app_toast(
            format!(
                "Downloading {} emojis into Downloads/{archive}...",
                files.len()
            ),
            true,
            cx,
        );
        let _ = self.requests.send(Request::DownloadAll {
            files,
            archive,
            key: format!("{KEY_PREFIX}emojis:{guild_id}"),
        });
    }

    pub(in crate::ui) fn guild_dump_stickers(&mut self, guild_id: Id, cx: &mut Context<Self>) {
        let Some(guild) = self.stores.guild(guild_id) else {
            return;
        };
        let stickers = self.stores.stickers.guild_stickers(guild_id);
        if stickers.is_empty() {
            self.put_app_toast("This server has no custom stickers.".to_owned(), false, cx);
            return;
        }
        let raw_names: Vec<String> = stickers
            .iter()
            .map(|s| {
                let (_, ext) = sticker_url_and_ext(s.id, s.format_type);
                format!("{}.{ext}", sanitize_filename(&s.name))
            })
            .collect();
        let names = unique_filenames(&raw_names);
        let files: Vec<(Vec<String>, String)> = stickers
            .iter()
            .zip(names)
            .map(|(s, filename)| {
                let (url, _) = sticker_url_and_ext(s.id, s.format_type);
                (vec![url], filename)
            })
            .collect();
        let archive = format!("{}-stickers.zip", sanitize_filename(&guild.name));
        self.put_app_toast(
            format!(
                "Downloading {} stickers into Downloads/{archive}...",
                files.len()
            ),
            true,
            cx,
        );
        let _ = self.requests.send(Request::DownloadAll {
            files,
            archive,
            key: format!("{KEY_PREFIX}stickers:{guild_id}"),
        });
    }

    pub(in crate::ui) fn guild_picker_dumper_answered(
        &mut self,
        key: &str,
        body: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        if !key.starts_with(KEY_PREFIX) {
            return false;
        }
        let saved = body["saved"].as_u64().unwrap_or(0);
        let total = body["total"].as_u64().unwrap_or(0);
        if saved > 0 {
            self.put_app_toast(
                format!("Saved {saved} of {total} assets to Downloads."),
                true,
                cx,
            );
        } else {
            self.put_app_toast("Failed to download server assets.".to_owned(), false, cx);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::State;

    #[test]
    fn off_state_and_sticker_formats_work() {
        let mut state = State::default();
        assert!(!state.is_on(ID));
        state.set_enabled(ID, true);
        assert!(state.is_on(ID));
        assert_eq!(sticker_url_and_ext(42, 3).1, "json");
        assert_eq!(sticker_url_and_ext(42, 4).1, "gif");
        assert_eq!(sticker_url_and_ext(42, 1).1, "png");
    }
}
