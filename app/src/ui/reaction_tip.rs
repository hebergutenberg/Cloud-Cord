//! The popout over a reaction pill (module 30492 `e_` for the text, `eT` for the box, CSS `reactionTooltip_5l5ajC`
//! in module 912842). It names the first three reactors and counts the rest.

use dc_state::User;

/// How long the pointer rests on a pill before the popout opens (`setTimeout(..., 500)` in module 30492).
pub(super) const DELAY_MS: u64 = 500;
/// The same for a super reaction's pill (`t?750:500`).
pub(super) const BURST_DELAY_MS: u64 = 750;
/// The most reactors the popout names (`take(3)`).
pub(super) const NAMED: usize = 3;

/// The emoji's name as the popout writes it (`b3` in module 815807): `:name:` for a custom emoji, the first
/// shortcode of a unicode one.
pub(super) fn emoji_label(name: &str, custom: bool) -> String {
    if custom {
        return format!(":{name}:");
    }
    let plain = |text: &str| text.replace('\u{fe0f}', "");
    dc_tokens::emoji_data::EMOJIS
        .iter()
        .find(|emoji| plain(emoji.surrogates) == plain(name))
        .and_then(|emoji| emoji.names.first())
        .map_or_else(|| name.to_owned(), |first| format!(":{first}:"))
}

/// `setTimeout(eO, 200)` in `eU` of module 30492: leaving the pill or the popout closes it this much later, and
/// entering either one first keeps it, so the pointer can cross the 8px between them.
pub(super) const CLOSE_DELAY_MS: u64 = 200;

/// When the popout of a pill opens and closes: the pill's `eM` waits 500ms (750 for a super reaction), and both the
/// pill and the popout (`onMouseEnter: eP`, `onMouseLeave: eU`) hold it open.
pub(super) fn timing(burst: bool) -> super::hover_popout::Timing {
    super::hover_popout::Timing {
        open: if burst { BURST_DELAY_MS } else { DELAY_MS },
        close: CLOSE_DELAY_MS,
    }
}

/// Where the popout keeps the first reactors of a message's reaction, in `Root::fetched`.
pub(super) const TIP_REACTORS_PREFIX: &str = "reactors3:";

/// The key of a reaction's cached reactors under `prefix` (the popout's or the modal's), per kind as ReactionStore
/// keeps them (`${messageId}:${emoji}:${type}`).
pub(super) fn reactors_key(
    prefix: &str,
    message: dc_state::Id,
    route: &str,
    burst: bool,
) -> String {
    format!(
        "{prefix}{message}:{route}{}",
        if burst { ":burst" } else { "" }
    )
}

/// MessageReactionsStore `_` (module 956703) on a cached list of reactors: `MESSAGE_REACTION_ADD` puts the user at
/// the end unless they are there already (`users.set`), `MESSAGE_REACTION_REMOVE` drops them.
pub(super) fn apply_reactor(
    list: &mut Vec<serde_json::Value>,
    user: &serde_json::Value,
    add: bool,
) {
    let Some(id) = user["id"].as_str() else {
        return;
    };
    let known = list
        .iter()
        .position(|known| known["id"].as_str() == Some(id));
    match (add, known) {
        (true, None) => list.push(user.clone()),
        (false, Some(at)) => {
            list.remove(at);
        }
        _ => {}
    }
}

/// A user as the reactions route returns one, for the cached lists.
pub(super) fn user_value(user: &User) -> serde_json::Value {
    serde_json::json!({
        "id": user.id.to_string(),
        "username": user.username,
        "global_name": user.global_name,
        "avatar": user.avatar,
        "discriminator": user.discriminator,
        "bot": user.bot,
    })
}

/// A reaction added or taken back, as the gateway tells it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ReactorEvent {
    pub message: dc_state::Id,
    pub user: dc_state::Id,
    /// The reaction as its route names it.
    pub route: String,
    pub burst: bool,
    pub add: bool,
}

impl ReactorEvent {
    pub(super) fn of(name: &str, data: &serde_json::Value) -> Option<Self> {
        let add = match name {
            "MESSAGE_REACTION_ADD" => true,
            "MESSAGE_REACTION_REMOVE" => false,
            _ => return None,
        };
        let parse = |value: &serde_json::Value| {
            value
                .as_str()
                .and_then(|id| id.parse::<dc_state::Id>().ok())
        };
        let emoji_name = data["emoji"]["name"].as_str()?;
        Some(Self {
            message: parse(&data["message_id"])?,
            user: parse(&data["user_id"])?,
            route: match parse(&data["emoji"]["id"]) {
                Some(id) => format!("{emoji_name}:{id}"),
                None => emoji_name.to_owned(),
            },
            burst: data["burst"].as_bool().unwrap_or(false) || data["type"].as_u64() == Some(1),
            add,
        })
    }
}

/// The reaction of a pill, from what its popout knows, for a message the client no longer holds.
pub(super) fn pill_reaction(route: &str, burst: bool, count: usize) -> dc_state::Reaction {
    let (name, emoji_id) = super::menu::parse_reaction_route(route);
    let count = count as u64;
    dc_state::Reaction {
        name: name.to_owned(),
        emoji_id,
        animated: false,
        count: if burst { 0 } else { count },
        me: false,
        burst_count: if burst { count } else { 0 },
        me_burst: false,
        burst_colors: Vec::new(),
    }
}

/// Where a reactor is named, for module 562153 `getNickname(guildId, channelId, user)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NameSource<'a> {
    /// A server's channel: the member's nickname there (`GuildMemberStore.getNick`), if the member is known.
    Guild(Option<&'a str>),
    /// A private channel: the friend nickname (`RelationshipStore.getNickname`).
    Private(Option<&'a str>),
    /// A channel the client does not know.
    Unknown,
}

/// Module 562153 `getName`: the nickname of `source`, else the user's own name (`own_name`, module 427262
/// `getName`: the global name, else the username, shortened in streamer mode).
pub(super) fn reactor_name(source: NameSource<'_>, own_name: impl FnOnce() -> String) -> String {
    match source {
        NameSource::Guild(nick) | NameSource::Private(nick) => nick.map(str::to_owned),
        NameSource::Unknown => None,
    }
    .unwrap_or_else(own_name)
}

/// The route's first reactors as the popout names them (`e_`): blocked and ignored users left out
/// (`reject(isBlockedOrIgnored)`), then the first three.
pub(super) fn names_with(
    body: &serde_json::Value,
    mut hidden: impl FnMut(&User) -> bool,
    mut format_name: impl FnMut(&User) -> String,
) -> Vec<String> {
    body.as_array()
        .into_iter()
        .flatten()
        .filter_map(User::from_value)
        .filter(|user| !hidden(user))
        .take(NAMED)
        .map(|user| format_name(&user))
        .collect()
}

/// The sentence for `names` and the reaction's `count`, in runs (`true` for the link): `e_` as the popout calls it
/// with its `onClick` hook, so one to three names, then "and N other(s)" for everyone else as a link (the
/// `reactionTooltip*NInteractive` strings, or their super reaction forms for a `burst` pill). Nothing when no name is
/// known.
pub(super) fn runs(
    label: &str,
    names: &[String],
    count: usize,
    burst: bool,
) -> Option<Vec<(String, bool)>> {
    let n = count.saturating_sub(names.len());
    let key = match (names.len().min(NAMED), n, burst) {
        (0, _, _) => return None,
        (1, 0, false) => "Oro30L",
        (1, _, false) => "dgtYDJ",
        (2, 0, false) => "p+0jvt",
        (2, _, false) => "0GBwVR",
        (_, 0, false) => "bbPMcR",
        (_, _, false) => "dK6/7W",
        (1, 0, true) => "z4q3+w",
        (1, _, true) => "G98B0W",
        (2, 0, true) => "R2HykW",
        (2, _, true) => "wkcffp",
        (_, 0, true) => "sNl6XR",
        (_, _, true) => "OhtGxz",
    };
    let mut args: Vec<(&str, dc_intl::Arg<'_>)> =
        vec![("emojiName", label.into()), ("n", n.into())];
    for (name, value) in ["a", "b", "c"].into_iter().zip(names) {
        args.push((name, value.as_str().into()));
    }
    Some(
        dc_intl::format_runs(key, &args)
            .into_iter()
            .map(|(text, tag)| (text, tag.as_deref() == Some("$link")))
            .collect(),
    )
}

/// The line under a super reaction's popout (module 30492 `eT`): what the account did, or may do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BurstPrompt {
    /// "You've sent this Super Reaction", with the Nitro mark for a subscriber.
    Sent { premium: bool },
    /// "Add Super Reaction", for a subscriber.
    Add,
    /// The Nitro upsell line, for everyone else.
    Upsell,
}

impl BurstPrompt {
    pub(super) fn of(me_burst: bool, premium: bool) -> Self {
        if me_burst {
            Self::Sent { premium }
        } else if premium {
            Self::Add
        } else {
            Self::Upsell
        }
    }
}

/// The text the reaction's emoji shows when it has no picture (module 565645): a unicode emoji the client has no file
/// for is drawn as text (`emoji emoji-text`, its name), and a picture that failed to load leaves its `alt` (the
/// emoji's name) in the box, as a broken image does. While a picture is on its way the box stays empty.
pub(super) fn emoji_text_fallback(
    name: &str,
    custom: bool,
    has_file: bool,
    failed: bool,
) -> Option<&str> {
    ((!custom && !has_file) || failed).then_some(name)
}

impl super::Root {
    /// Module 562153 `getName(guildId, channelId, user)` for someone who reacted to a message in `channel`: the
    /// guild comes from the channel (`null` for a private one), not from the view.
    pub(super) fn reactor_display_name(&self, channel: dc_state::Id, user: &User) -> String {
        let private = self.is_private_channel(channel);
        let source = match self.reaction_guild(channel) {
            Some(guild) => NameSource::Guild(
                self.stores
                    .members
                    .get(guild, user.id)
                    .and_then(|member| member.nick.as_deref()),
            ),
            None if private => NameSource::Private(self.nickname_for(user.id)),
            None => NameSource::Unknown,
        };
        reactor_name(source, || self.concealed_display_name(user).0)
    }

    fn is_private_channel(&self, channel: dc_state::Id) -> bool {
        self.stores
            .private_channels
            .iter()
            .any(|known| known.id == channel)
    }

    /// The server of a message's channel (`channel.getGuildId()`, `null` for a private channel). A channel the
    /// server's lists do not hold yet (a thread or forum post opened from a link) is taken to be in the open server.
    pub(super) fn reaction_guild(&self, channel: dc_state::Id) -> Option<dc_state::Id> {
        self.guild_of_channel(channel).or_else(|| {
            if self.is_private_channel(channel) {
                None
            } else {
                self.guild
            }
        })
    }

    /// A reaction of `user` was added or taken back: the popout's and the modal's cached reactors follow, as
    /// MessageReactionsStore does for `MESSAGE_REACTION_ADD` and `MESSAGE_REACTION_REMOVE`, so an open popout reads
    /// the change at once.
    pub(super) fn note_reactor(
        &mut self,
        message: dc_state::Id,
        route: &str,
        burst: bool,
        user: &serde_json::Value,
        add: bool,
    ) {
        for prefix in [TIP_REACTORS_PREFIX, super::reactions_modal::REACTORS_PREFIX] {
            if let Some(serde_json::Value::Array(list)) = self
                .fetched
                .get_mut(&reactors_key(prefix, message, route, burst))
            {
                apply_reactor(list, user, add);
            }
        }
    }

    /// The account's own reaction, as the client sends it (and takes it back when the request fails).
    pub(super) fn note_own_reactor(
        &mut self,
        message: dc_state::Id,
        route: &str,
        burst: bool,
        add: bool,
    ) {
        let Some(me) = self.stores.current_user.as_ref().map(user_value) else {
            return;
        };
        self.note_reactor(message, route, burst, &me, add);
    }

    /// `MESSAGE_REACTION_ADD` and `MESSAGE_REACTION_REMOVE` from the gateway: the user from the event's member, else
    /// the users the client knows (`UserStore.getUser`; an unknown user is not added).
    pub(super) fn reactors_dispatch(&mut self, name: &str, data: &serde_json::Value) {
        let Some(event) = ReactorEvent::of(name, data) else {
            return;
        };
        let user = if data["member"]["user"]["id"].is_string() {
            Some(data["member"]["user"].clone())
        } else {
            self.stores.users.get(&event.user).map(user_value)
        };
        let user = match (user, event.add) {
            (Some(user), _) => user,
            // A removal needs only the id.
            (None, false) => serde_json::json!({"id": event.user.to_string()}),
            (None, true) => return,
        };
        self.note_reactor(event.message, &event.route, event.burst, &user, event.add);
    }

    /// RelationshipStore `isBlockedOrIgnored` (module 994500).
    pub(super) fn reactor_hidden(&self, user: dc_state::Id) -> bool {
        self.is_blocked(user) || self.stores.is_ignored(user)
    }

    /// A press on the popout's emoji and sentence (`T` in module 30492 `eT`): the popout closes and the Reactions
    /// modal opens on the pill's reaction and kind (module 191226 `$` with `selectedReaction`). The modal lists the
    /// message's reactions; a message the client no longer holds still opens it, on `fallback` (the reactions the
    /// popout opened with, or the pill's own reaction).
    pub(super) fn open_reactions_from_tip(
        &mut self,
        channel: dc_state::Id,
        message: dc_state::Id,
        route: &str,
        burst: bool,
        fallback: Vec<dc_state::Reaction>,
        cx: &mut gpui::Context<Self>,
    ) {
        self.tip = None;
        self.tip_pending = None;
        self.tip_hover.dismiss();
        self.tip_inner_hover = false;
        let reactions = self
            .stores
            .messages
            .get(&channel)
            .and_then(|list| list.iter().find(|known| known.id == message))
            .or_else(|| {
                self.stores
                    .messages
                    .values()
                    .find_map(|list| list.iter().find(|known| known.id == message))
            })
            .map(|known| known.reactions.clone())
            .filter(|reactions| !reactions.is_empty())
            .unwrap_or(fallback);
        self.open_view_reactions_on(channel, message, reactions, Some((route, burst)), cx);
        cx.notify();
    }

    /// "Add Super Reaction" under a super reaction's popout (`onReactionClick`, the pill's own `eS`).
    pub(super) fn add_burst_from_tip(
        &mut self,
        channel: dc_state::Id,
        message: dc_state::Id,
        route: &str,
        cx: &mut gpui::Context<Self>,
    ) {
        // The account's super reaction makes the line "You've sent this Super Reaction": the popout goes, so a
        // second press cannot add it again.
        self.tip = None;
        self.tip_pending = None;
        self.tip_hover.dismiss();
        self.tip_inner_hover = false;
        if let Some(guild) = self.lurked_guild_of(channel) {
            self.open_lurker_popout(guild, super::blocked::LurkerPopoutKind::Reactions, cx);
            return;
        }
        let emoji = route.to_owned();
        self.track_reaction(&emoji);
        self.send_and_apply_reaction(
            channel,
            message,
            super::menu::ReactionOp {
                emoji,
                add: true,
                location: "Message",
                burst: true,
            },
            cx,
        );
    }

    /// A reaction pill's 20px emoji (`.reaction .emoji`), or its text when the picture is missing (`.emoji-text`:
    /// 20px, `--text-default`, clipped to the box).
    pub(super) fn reaction_emoji(
        &self,
        reaction: &dc_state::Reaction,
        image: Option<std::sync::Arc<gpui::Image>>,
    ) -> gpui::AnyElement {
        use gpui::{IntoElement, ParentElement, Styled, div, img, px};
        let key = match reaction.emoji_id {
            Some(id) => format!("emoji-id:{id}"),
            None => format!("emoji:{}", reaction.name),
        };
        let custom = reaction.emoji_id.is_some();
        let fallback = image
            .is_none()
            .then(|| {
                emoji_text_fallback(
                    &reaction.name,
                    custom,
                    custom || dc_tokens::emoji_file(&reaction.name).is_some(),
                    self.images.retries.failures(&key) > 0,
                )
            })
            .flatten();
        let animate = self.pref_on("animate_emojis", true) && !super::motion::reduced();
        let scale = self.ui_scale.get().max(1.);
        let pixels = (20. * scale).round().max(1.) as u32;
        div()
            .relative()
            .size(px(20.))
            .flex_none()
            .overflow_hidden()
            .children(image.map(|image| {
                if animate && super::gif_tiles::animated(image.bytes()) {
                    self.media_tile_weak(
                        &format!("reaction-pill-{key}"),
                        image,
                        super::gif_tiles::TileLook {
                            pixels: (pixels, pixels),
                            radius: 0.,
                            cover: false,
                            post: None,
                            wanted: true,
                        },
                    )
                } else {
                    img(image).size(px(20.)).into_any_element()
                }
            }))
            .children(fallback.map(|text| {
                div()
                    .text_size(px(20.))
                    .line_height(px(20.))
                    .whitespace_nowrap()
                    .text_color(super::color("--text-default"))
                    .child(text.to_owned())
            }))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    fn text(label: &str, names: &[String], count: usize, burst: bool) -> Option<String> {
        runs(label, names, count, burst)
            .map(|runs| runs.into_iter().map(|(text, _)| text).collect())
    }

    /// The runs drawn as the link.
    fn links(label: &str, names: &[String], count: usize, burst: bool) -> Vec<String> {
        runs(label, names, count, burst)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(text, link)| link.then_some(text))
            .collect()
    }

    #[test]
    fn a_missing_emoji_picture_leaves_its_name() {
        // A unicode emoji without a file is text from the start.
        assert_eq!(emoji_text_fallback("x", false, false, false), Some("x"));
        // A picture on its way leaves the box empty; a failed one shows its alt.
        assert_eq!(emoji_text_fallback("\u{1f499}", false, true, false), None);
        assert_eq!(
            emoji_text_fallback("\u{1f499}", false, true, true),
            Some("\u{1f499}")
        );
        assert_eq!(emoji_text_fallback("blob", true, true, true), Some("blob"));
        assert_eq!(emoji_text_fallback("blob", true, true, false), None);
    }

    #[test]
    fn one_name() {
        assert_eq!(
            text(":joy:", &list(&["ada"]), 1, false).as_deref(),
            Some(":joy: reacted by ada")
        );
        assert_eq!(
            text(":joy:", &list(&["ada"]), 2, false).as_deref(),
            Some(":joy: reacted by ada and 1 other")
        );
    }

    #[test]
    fn two_and_three_names() {
        assert_eq!(
            text(":a:", &list(&["x", "y"]), 2, false).as_deref(),
            Some(":a: reacted by x and y")
        );
        assert_eq!(
            text(":a:", &list(&["x", "y"]), 5, false).as_deref(),
            Some(":a: reacted by x, y, and 3 others")
        );
        assert_eq!(
            text(":a:", &list(&["x", "y", "z"]), 3, false).as_deref(),
            Some(":a: reacted by x, y, and z")
        );
        assert_eq!(
            text(":a:", &list(&["x", "y", "z"]), 9, false).as_deref(),
            Some(":a: reacted by x, y, z, and 6 others")
        );
    }

    #[test]
    fn super_reactions_have_their_own_sentences() {
        assert_eq!(
            text(":a:", &list(&["x"]), 1, true).as_deref(),
            Some(":a: Super reacted by x")
        );
        assert_eq!(
            text(":a:", &list(&["x", "y"]), 4, true).as_deref(),
            Some(":a: Super reacted by x, y, and 2 others")
        );
        assert_eq!(
            BurstPrompt::of(true, false),
            BurstPrompt::Sent { premium: false }
        );
        assert_eq!(BurstPrompt::of(false, true), BurstPrompt::Add);
        assert_eq!(BurstPrompt::of(false, false), BurstPrompt::Upsell);
    }

    #[test]
    fn the_others_are_a_link() {
        assert_eq!(links(":a:", &list(&["x"]), 2, false), ["1 other"]);
        assert_eq!(links(":a:", &list(&["x", "y"]), 5, false), ["3 others"]);
        assert_eq!(links(":a:", &list(&["x", "y", "z"]), 9, true), ["6 others"]);
        // Everyone named: no link.
        assert!(links(":a:", &list(&["x", "y", "z"]), 3, false).is_empty());
        assert!(links(":a:", &list(&["x"]), 1, true).is_empty());
    }

    #[test]
    fn a_reactor_is_named_as_the_channel_knows_them() {
        let own = || "Global".to_owned();
        // A server's channel: the nickname, else the user's own name; a friend nickname does not count there.
        assert_eq!(reactor_name(NameSource::Guild(Some("Nick")), own), "Nick");
        assert_eq!(reactor_name(NameSource::Guild(None), own), "Global");
        // A private channel: the friend nickname.
        assert_eq!(
            reactor_name(NameSource::Private(Some("Buddy")), own),
            "Buddy"
        );
        assert_eq!(reactor_name(NameSource::Private(None), own), "Global");
        assert_eq!(reactor_name(NameSource::Unknown, own), "Global");
    }

    #[test]
    fn hidden_reactors_are_left_out_before_the_first_three() {
        let user = |id: u64, name: &str| serde_json::json!({"id": id.to_string(), "username": name, "discriminator": "0"});
        let body = serde_json::json!([
            user(1, "a"),
            user(2, "blocked"),
            user(3, "c"),
            user(4, "d"),
            user(5, "e")
        ]);
        let names = names_with(
            &body,
            |user| user.id == 2,
            |user| user.username.to_uppercase(),
        );
        assert_eq!(names, ["A", "C", "D"]);
        // The hidden one counts among the others.
        assert_eq!(
            text(":a:", &names, 5, false).as_deref(),
            Some(":a: reacted by A, C, D, and 2 others")
        );
    }

    #[test]
    fn the_popout_waits_then_holds_across_the_gap() {
        assert_eq!(timing(false).open, 500);
        assert_eq!(timing(true).open, 750);
        assert_eq!(timing(false).close, 200);
    }

    #[test]
    fn reactors_follow_adds_and_removals_as_the_store_does() {
        let user = |id: &str| serde_json::json!({"id": id, "username": id});
        let mut list = vec![user("1"), user("2")];
        apply_reactor(&mut list, &user("3"), true);
        apply_reactor(&mut list, &user("1"), true);
        let ids = |list: &[serde_json::Value]| -> Vec<String> {
            list.iter()
                .map(|user| user["id"].as_str().unwrap_or_default().to_owned())
                .collect()
        };
        // A new reactor goes last; a known one keeps its place.
        assert_eq!(ids(&list), ["1", "2", "3"]);
        apply_reactor(&mut list, &serde_json::json!({"id": "2"}), false);
        assert_eq!(ids(&list), ["1", "3"]);
        // The popout reads the change with the pill's new count.
        let names = names_with(
            &serde_json::Value::Array(list),
            |_| false,
            |user| user.username.clone(),
        );
        assert_eq!(
            text(":a:", &names, 2, false).as_deref(),
            Some(":a: reacted by 1 and 3")
        );
    }

    #[test]
    fn gateway_reaction_events() {
        let event = ReactorEvent::of(
            "MESSAGE_REACTION_ADD",
            &serde_json::json!({"message_id": "5", "user_id": "7", "emoji": {"id": "9", "name": "blob"}, "burst": true}),
        );
        assert_eq!(
            event,
            Some(ReactorEvent {
                message: 5,
                user: 7,
                route: "blob:9".into(),
                burst: true,
                add: true,
            })
        );
        let removed = ReactorEvent::of(
            "MESSAGE_REACTION_REMOVE",
            &serde_json::json!({"message_id": "5", "user_id": "7", "emoji": {"id": null, "name": "x"}, "type": 0}),
        )
        .expect("an event");
        assert_eq!(
            (removed.route.as_str(), removed.burst, removed.add),
            ("x", false, false)
        );
        assert_eq!(
            ReactorEvent::of("MESSAGE_CREATE", &serde_json::json!({})),
            None
        );
        assert_eq!(
            reactors_key(TIP_REACTORS_PREFIX, 5, "x", true),
            "reactors3:5:x:burst"
        );
    }

    #[test]
    fn a_pill_of_a_message_no_longer_held_opens_the_modal_on_itself() {
        use super::super::reactions_modal::{opening_tab, tabs};
        let custom = pill_reaction("blob:42", true, 3);
        assert_eq!(
            (
                custom.name.as_str(),
                custom.emoji_id,
                custom.count,
                custom.burst_count
            ),
            ("blob", Some(42), 0, 3)
        );
        let reactions = vec![pill_reaction("\u{1f602}", false, 2)];
        let list = tabs(&reactions);
        assert_eq!(list.len(), 1);
        assert_eq!(
            opening_tab(&reactions, &list, Some(("\u{1f602}", false))),
            0
        );
    }

    #[test]
    fn nobody_known_means_no_popout() {
        assert_eq!(text(":a:", &[], 4, false), None);
    }

    #[test]
    fn labels() {
        assert_eq!(emoji_label("blob", true), ":blob:");
        assert_eq!(emoji_label("\u{1f602}", false), ":joy:");
    }
}

/// The pill and its popout as `Root::with_tip` and the tooltip layer wire them for a reaction (`Tip::held` with
/// [`timing`], the popout 8px above the pill), with the press on the popout standing in for
/// `Root::open_reactions_from_tip`.
#[cfg(all(test, feature = "capture"))]
mod pointer_tests {
    use super::super::hover_popout::{HoverPopout, Region, region, trigger};
    use super::super::reactions_modal::{opening_tab, tabs};
    use super::timing;
    use gpui::{
        Context, IntoElement, Modifiers, Render, TestAppContext, VisualTestContext, Window,
        anchored, deferred, div, point, prelude::*, px,
    };
    use std::time::Duration;

    struct Probe {
        popout: HoverPopout,
        reactions: Vec<dc_state::Reaction>,
        /// The tabs the Reactions modal was opened on.
        opened: Vec<usize>,
    }

    fn slot(probe: &mut Probe) -> &mut HoverPopout {
        &mut probe.popout
    }

    const PILL: &str = "reaction-tip-pill";

    impl Render for Probe {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            // A 48x30 pill at 100,100 and, while open, a 200x72 popout 8px above it (20..92).
            let popout = self.popout.shown(PILL).then(|| {
                let inner = div()
                    .id("reaction-tooltip-inner")
                    .size_full()
                    .on_click(cx.listener(|this, _, _, cx| {
                        let list = tabs(&this.reactions);
                        let tab = opening_tab(&this.reactions, &list, Some(("\u{1f602}", false)));
                        this.opened.push(tab);
                        this.popout.dismiss();
                        cx.notify();
                    }));
                deferred(anchored().position(point(px(80.), px(20.))).child(region(
                    slot,
                    PILL.into(),
                    Region::Body,
                    div().w(px(200.)).h(px(72.)).child(inner),
                    cx,
                )))
            });
            div().size_full().child(
                div()
                    .id(PILL)
                    .absolute()
                    .left(px(100.))
                    .top(px(100.))
                    .w(px(48.))
                    .h(px(30.))
                    .on_hover(cx.listener(|this, inside: &bool, _, cx| {
                        trigger(this, slot, PILL.into(), timing(false), *inside, cx);
                    }))
                    .children(popout),
            )
        }
    }

    fn reaction(name: &str, count: u64) -> dc_state::Reaction {
        dc_state::Reaction {
            name: name.to_owned(),
            emoji_id: None,
            animated: false,
            count,
            me: false,
            burst_count: 0,
            me_burst: false,
            burst_colors: Vec::new(),
        }
    }

    fn probe(cx: &mut TestAppContext) -> (gpui::Entity<Probe>, &mut VisualTestContext) {
        cx.add_window_view(|_, _| Probe {
            popout: HoverPopout::default(),
            reactions: vec![reaction("\u{1f525}", 4), reaction("\u{1f602}", 2)],
            opened: Vec::new(),
        })
    }

    fn to(x: f32, y: f32, cx: &mut VisualTestContext) {
        cx.simulate_mouse_move(point(px(x), px(y)), None, Modifiers::default());
    }

    fn wait(millis: u64, cx: &mut VisualTestContext) {
        cx.executor().advance_clock(Duration::from_millis(millis));
        cx.run_until_parked();
    }

    #[gpui::test]
    fn the_pointer_crosses_onto_the_popout_and_its_press_opens_the_reactions(
        cx: &mut TestAppContext,
    ) {
        let (probe, cx) = probe(cx);
        let shown = |cx: &mut VisualTestContext| probe.read_with(cx, |p, _| p.popout.shown(PILL));
        to(120., 115., cx);
        wait(450, cx);
        assert!(!shown(cx), "waits 500ms on the pill");
        wait(60, cx);
        assert!(shown(cx), "opens after the wait");
        // Up through the 8px gap: the close waits 200ms.
        to(120., 96., cx);
        wait(150, cx);
        assert!(shown(cx), "open while crossing the gap");
        // Onto the popout: it stays.
        to(120., 50., cx);
        wait(1000, cx);
        assert!(shown(cx), "open while the pointer is on the popout");
        cx.simulate_click(point(px(120.), px(50.)), Modifiers::default());
        // The hovered pill's reaction is the second tab (the most reacted comes first).
        assert_eq!(probe.read_with(cx, |p, _| p.opened.clone()), [1]);
        assert!(!shown(cx), "the press closes the popout");
    }

    #[gpui::test]
    fn leaving_both_closes_after_200ms(cx: &mut TestAppContext) {
        let (probe, cx) = probe(cx);
        let shown = |cx: &mut VisualTestContext| probe.read_with(cx, |p, _| p.popout.shown(PILL));
        to(120., 115., cx);
        wait(600, cx);
        assert!(shown(cx));
        to(120., 50., cx);
        to(400., 400., cx);
        wait(150, cx);
        assert!(shown(cx), "still open within the 200ms");
        wait(100, cx);
        assert!(
            !shown(cx),
            "closed once the pointer has been away for 200ms"
        );
    }

    #[gpui::test]
    fn a_pass_over_the_pill_never_opens(cx: &mut TestAppContext) {
        let (probe, cx) = probe(cx);
        to(120., 115., cx);
        wait(300, cx);
        to(400., 400., cx);
        wait(1000, cx);
        assert!(!probe.read_with(cx, |p, _| p.popout.shown(PILL)));
    }
}
