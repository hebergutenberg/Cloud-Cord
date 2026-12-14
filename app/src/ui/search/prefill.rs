//! Ctrl+F and the token checks of the search box, against what the client knows of channels, threads and people.
use super::tokens::{self, Names, Scope};
use super::*;
use dc_state::{Channel, ChannelKind, Guild};

/// The names a server's channels are searched by: a text channel under its name, the second of a name as `name~1`
/// (`getTextChannelNameDisambiguations`, counted in channel order), any other channel under its name.
pub(in crate::ui) fn guild_channel_names(guild: &Guild) -> Vec<(Id, String)> {
    let text_like =
        |channel: &&Channel| crate::ui::channel_settings::should_slug_channel_name(channel.kind);
    let mut text: Vec<&Channel> = guild.channels.iter().filter(text_like).collect();
    text.sort_by_key(|channel| (channel.position, channel.id));
    let names = tokens::disambiguate(text.iter().map(|channel| channel.name.as_str()));
    let mut out: Vec<(Id, String)> = text
        .iter()
        .zip(names)
        .map(|(channel, name)| (channel.id, name))
        .collect();
    out.extend(
        guild
            .channels
            .iter()
            .filter(|channel| channel.kind != ChannelKind::Category && !text_like(channel))
            .map(|channel| (channel.id, channel.name.clone())),
    );
    out
}

/// What the search box checks a typed answer against.
struct Known<'a>(&'a Root);

impl Names for Known<'_> {
    fn user(&self, value: &str) -> bool {
        let root = self.0;
        if value == "@me" {
            return root.stores.current_user.is_some();
        }
        root.stores
            .current_user
            .iter()
            .chain(root.stores.users.values())
            .any(|user| user.username == value)
            || root.current_guild().is_some_and(|guild| {
                root.stores
                    .members
                    .of(guild.id)
                    .iter()
                    .any(|member| member.user.username == value)
            })
    }

    fn channel(&self, name: &str) -> bool {
        let root = self.0;
        if let Some(guild) = root.current_guild() {
            return guild_channel_names(guild)
                .iter()
                .any(|(_, known)| known == name)
                || guild.threads.iter().any(|thread| thread.name == name);
        }
        root.stores.private_channels.iter().any(|dm| {
            if dm.kind == 1 {
                root.stores
                    .dm_recipient(dm)
                    .is_some_and(|user| user.username == name)
            } else {
                root.private_channel_name(dm) == name
            }
        })
    }
}

impl Root {
    /// Brings the token boxes of the search box up to date with its text.
    pub(super) fn refresh_search_tokens(&self, field: &Entity<Editor>, cx: &mut Context<Self>) {
        let editor = field.read(cx);
        if editor.tokens_checked() {
            return;
        }
        let text = editor.text().to_owned();
        let spans = tokens::tokenize(&text, &Known(self));
        field.update(cx, |editor, _| editor.set_tokens(&text, spans));
    }

    /// The text Ctrl+F puts in the box (`FOCUS_SEARCH` with `prefillCurrentChannel`, module 586944 `ee`): the filter
    /// for the open channel, thread or conversation. Nothing for a place the filter cannot name: no open channel, or
    /// one the server obfuscates.
    pub(super) fn search_prefill(&self) -> Option<String> {
        if let Some(guild) = self.current_guild() {
            if let Some(channel) = self.current_channel() {
                if channel.is_obfuscated() {
                    return None;
                }
                let name = guild_channel_names(guild)
                    .into_iter()
                    .find(|(id, _)| *id == channel.id)
                    .map_or_else(|| channel.name.clone(), |(_, name)| name);
                return (!name.is_empty()).then(|| tokens::prefill(Scope::Channel(&name)));
            }
            let thread = self.current_thread()?;
            return (!thread.name.is_empty()).then(|| tokens::prefill(Scope::Thread(&thread.name)));
        }
        let dm = self.current_dm()?;
        if dm.kind == 1 {
            let user = self.stores.dm_recipient(dm)?;
            Some(tokens::prefill(Scope::Dm(&user.username)))
        } else {
            Some(tokens::prefill(Scope::Group(
                &self.private_channel_name(dm),
            )))
        }
    }

    /// Ctrl+F: the box is replaced by the open place's `in:` filter and focused, with the caret after it. Where
    /// there is none to name, it is only focused (Ctrl+Shift+F always only focuses).
    pub(in crate::ui) fn focus_search_in_channel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(query) = self.search_prefill() else {
            self.focus_search(window, cx);
            return;
        };
        let field = self.ensure_search(window, cx);
        // A search of another place is cleared by the header; clear it here so the filter is not wiped after.
        let scope = self.header_search_scope();
        if self
            .search
            .as_ref()
            .is_some_and(|search| search.scope != scope)
        {
            self.clear_search(cx);
            self.search.as_mut().unwrap().scope = scope;
        }
        field.update(cx, |editor, cx| {
            editor.set_text(&query);
            cx.notify();
        });
        if let Some(search) = self.search.as_mut() {
            search.selected_option = 0;
        }
        self.focus_search(window, cx);
    }
}
