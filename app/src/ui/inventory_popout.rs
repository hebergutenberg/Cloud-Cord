//! Member activity hover details and replies (289287, 428249, 231188).

use super::{Root, color, editor_style, icon, motion, picker};
use crate::ui::motion::{Popout as _, Transitions as _};
use crate::{
    editor::{Editor, EditorEvent},
    net::Request,
    parity::Parity,
};
use dc_state::{
    Id,
    content_inventory::{Entry, GLOBAL_FEED},
};
use gpui::{
    AnyElement, Context, Entity, Focusable, FontWeight, IntoElement, Pixels, Point, SharedString,
    Subscription, Window, anchored, deferred, div, img, point, prelude::*, px, rgba,
};
use serde_json::{Value, json};
use std::time::Duration;

const REPLY_LIMIT: usize = 200;
/// The name the popout's add-reaction emoji button keeps its hover and spring under.
const ADD_REACTION_BUTTON: &str = "inventory-add-reaction-button";
const SEND_KEY: &str = "inventory-reply:";
/// How long a reply may stay unanswered before the popout is released.
const REPLY_TIMEOUT: Duration = Duration::from_secs(30);

/// How long the pointer must stay on a card before its popout opens, and stay away before it closes (289287 `uy`:
/// both `setTimeout(..., 100)`).
pub(super) const HOVER_DELAY: Duration = Duration::from_millis(100);

#[derive(Default)]
pub(super) struct State {
    open: Option<Open>,
    pointer: Pointer,
    pending: Option<Pending>,
    /// The "Message sending..." / "Message sent!" toast of a reply (289287 `cd`).
    toast: Option<Toast>,
}

/// Where the pointer is for the cards of the member list (289287 `uy`, its ref `I`). The popout and the layers opened
/// from it are portals rendered under the card, so for React the pointer over any of them is inside the card.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Pointer {
    /// The card the pointer is over.
    card: Option<Id>,
    /// Over the open popout.
    popout: bool,
    /// Over a layer opened from the popout: its "..." menu, its emoji picker or a user popout.
    child: bool,
}

/// `onRequestClose` of 289287 on the pointer: with `keyboard` the `b` of the open popout (`None` when none is open),
/// only a popout that showed in keyboard mode lets go (`b && O()`). True when a popout is open.
fn request_close(keyboard: Option<bool>, pointer: &mut Pointer) -> bool {
    if keyboard == Some(true) {
        pointer.release();
    }
    keyboard.is_some()
}

/// What a card's 100ms check does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Show,
    Hide,
    Stay,
}

impl Pointer {
    /// `I.current` of card `id`, with `open` the entry whose popout is shown.
    fn inside(self, id: Id, open: Option<Id>) -> bool {
        self.card == Some(id) || (open == Some(id) && (self.popout || self.child))
    }

    fn enter_card(&mut self, id: Id) {
        self.card = Some(id);
    }

    /// A leave reported after the pointer entered another card does not undo that card.
    fn leave_card(&mut self, id: Id) {
        if self.card == Some(id) {
            self.card = None;
        }
    }

    /// The check 100ms after the pointer entered or left card `id`: show while it is inside, hide its popout once it
    /// is not (`I.current && y(!0)`, `I.current || y(!1)`).
    pub(super) fn step(self, id: Id, open: Option<Id>) -> Step {
        let inside = self.inside(id, open);
        if inside && open != Some(id) {
            Step::Show
        } else if !inside && open == Some(id) {
            Step::Hide
        } else {
            Step::Stay
        }
    }

    /// `O` without a leave: the card no longer counts as hovered until the pointer enters it again.
    fn release(&mut self) {
        *self = Self::default();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Toast {
    Sending,
    Sent,
}

struct Open {
    entry: Entry,
    guild: Id,
    channel: Id,
    at: Point<Pixels>,
    editor: Entity<Editor>,
    _events: Subscription,
    palette: [gpui::Hsla; 2],
    palette_source: Option<std::sync::Arc<gpui::Image>>,
    art_height: f32,
    /// 289287 `b`: keyboard mode was on while the popout showed. Only then do Escape, a press outside and the
    /// popout's own `closePopout` close it (`onRequestClose: () => { b && O() }`).
    keyboard: bool,
}

fn still_waiting(pending: Option<&Pending>, key: &str) -> bool {
    pending.is_some_and(|pending| pending.key == key)
}

struct Pending {
    key: String,
    user: Id,
    content: String,
    entry: Value,
    open_dm: bool,
    channel: Option<Id>,
}

fn reply_body(channel: Id, content: &str, entry: &Value) -> Option<Value> {
    if content.trim().is_empty() || content.encode_utf16().count() > REPLY_LIMIT {
        return None;
    }
    let mut body = crate::net::send_body(channel, content, None);
    body["content_inventory_entry"] = json!({"unverified_content": entry});
    Some(body)
}

fn spotify_url(kind: &str, id: &str) -> Option<String> {
    if id.is_empty() {
        return None;
    }
    let mut url = reqwest::Url::parse("https://open.spotify.com/").ok()?;
    url.path_segments_mut().ok()?.extend([kind, id]);
    url.query_pairs_mut()
        .append_pair("utm_source", "discord")
        .append_pair("utm_medium", "desktop");
    Some(url.into())
}

pub(super) fn canonical_game_id(application: &Value) -> Option<&str> {
    // 327891/705751: GAME=5; old detectable applications must resolve a linked GAME.
    if application["type"] == 5 {
        application["id"].as_str()
    } else {
        application["linked_games"]
            .as_array()?
            .iter()
            .find(|game| game["application"]["type"] == 5)?["id"]
            .as_str()
    }
}

pub(super) fn game_cover_url(game: &Value) -> Option<String> {
    let cover = &game["media"]["cover"];
    let value = cover["value"].as_str().filter(|value| !value.is_empty())?;
    match cover["type"].as_str()? {
        "hash" => Some(format!(
            "https://cdn.discordapp.com/app-icons/{}/{value}.webp?size=128&keep_aspect_ratio=true",
            game["id"].as_str()?
        )),
        "url" => {
            let mut url = reqwest::Url::parse(value).ok()?;
            if matches!(
                url.host_str(),
                Some("images-ext-1.discordapp.net" | "images-ext-2.discordapp.net")
            ) && url.path().starts_with("/external/")
            {
                let query: Vec<(String, String)> = url
                    .query_pairs()
                    .filter(|(key, _)| key != "keep_aspect_ratio" && key != "format")
                    .map(|(key, value)| (key.into_owned(), value.into_owned()))
                    .collect();
                url.set_query(None);
                url.query_pairs_mut()
                    .extend_pairs(query)
                    .append_pair("keep_aspect_ratio", "true")
                    .append_pair("format", "webp");
            }
            Some(url.into())
        }
        _ => None,
    }
}

/// Where the popout's cover and title lead.
#[derive(Clone)]
enum HeroLink {
    Url(String),
    GameProfile(String),
}

/// 20805 `zD`: played (1) and top (3) game entries link their cover and title to the game's profile.
fn popout_game_profile(kind: u64, application: Option<&str>) -> Option<&str> {
    matches!(kind, 1 | 3).then_some(application).flatten()
}

fn game_steam_url(game: &Value) -> Option<String> {
    let id = game["third_party_skus"].as_array()?.iter().find(|sku| {
        sku["distributor"] == "steam" && sku["id"].as_str().is_some_and(|id| !id.is_empty())
    })?["id"]
        .as_str()?;
    let mut url = reqwest::Url::parse("https://store.steampowered.com/app/").ok()?;
    url.path_segments_mut().ok()?.pop_if_empty().push(id);
    Some(url.into())
}

fn artwork_style(image: Option<&gpui::Image>) -> ([gpui::Hsla; 2], f32) {
    let decoded = image.and_then(|image| image::load_from_memory(image.bytes()).ok());
    let height = decoded
        .as_ref()
        .filter(|image| image.width() > 0)
        .map_or(72., |image| {
            72. * image.height() as f32 / image.width() as f32
        });
    let colors = decoded.map(|image| crate::palette::avatar_palette(image.to_rgba8().as_raw()));
    let fallback: gpui::Hsla = color("--background-surface-high").into();
    let palette = std::array::from_fn(|index| {
        colors
            .as_ref()
            .and_then(|colors| colors.get(index))
            .map_or(fallback, |rgb| {
                let [r, g, b] = crate::palette::inventory_overlay_color(*rgb, 1.);
                rgba(u32::from_be_bytes([r, g, b, 255])).into()
            })
    });
    (palette, height)
}

impl Root {
    #[cfg(feature = "capture")]
    pub(crate) fn inventory_popout_status(&self) -> String {
        format!(
            "open={} keyboard={} pointer={:?} menu={} picker={} pending={} toast={:?}",
            self.inventory_popout.open.is_some(),
            self.inventory_popout
                .open
                .as_ref()
                .is_some_and(|open| open.keyboard),
            self.inventory_popout.pointer,
            self.context.open.is_some(),
            self.picker.is_some(),
            self.inventory_popout.pending.is_some(),
            self.inventory_popout.toast
        )
    }

    fn inventory_avatar_url(&self, user: &dc_state::User) -> String {
        let (_, original) = self.guild_avatar_source(user);
        let Ok(mut url) = reqwest::Url::parse(&original) else {
            return original;
        };
        if url.query_pairs().any(|(key, _)| key == "size") {
            let query: Vec<(String, String)> = url
                .query_pairs()
                .filter(|(key, _)| key != "size")
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect();
            url.set_query(None);
            url.query_pairs_mut()
                .extend_pairs(query)
                .append_pair("size", "24");
        }
        url.into()
    }
    pub(super) fn prepare_inventory_games(&mut self) {
        let Some(feed) = self.stores.content_inventory.get_feed(GLOBAL_FEED) else {
            return;
        };
        let games: Vec<String> = feed
            .entries
            .iter()
            .filter_map(|entry| {
                let app = entry.extra["application_id"].as_str()?;
                let application = self
                    .fetched
                    .get(&format!("presence-app:{app}"))?
                    .as_array()?
                    .iter()
                    .find(|item| item["id"] == app)?;
                canonical_game_id(application)
                    .filter(|id| id.parse::<Id>().is_ok())
                    .map(str::to_owned)
            })
            .collect();
        self.request_inventory_game_ids(games);
    }

    pub(super) fn request_inventory_game_ids(&mut self, games: Vec<String>) {
        // A failed batch: the games it asked for may be asked for again.
        if self.retry_failed_fetch("inventory-games") {
            let fetched = &self.fetched;
            self.requested
                .retain(|key| !key.starts_with("inventory-game:") || fetched.contains_key(key));
        }
        let games: Vec<_> = games
            .into_iter()
            .filter(|id| self.requested.insert(format!("inventory-game:{id}")))
            .collect();
        // 920495 batches at most twenty game IDs.
        for batch in games.chunks(20) {
            let mut url =
                reqwest::Url::parse("https://discord.com/api/v9/games").expect("constant URL");
            for id in batch {
                url.query_pairs_mut().append_pair("game_ids", id);
            }
            let _ = self.requests.send(Request::Fetch {
                key: "inventory-games".to_owned(),
                route: format!("/games?{}", url.query().unwrap_or_default()),
            });
        }
    }

    pub(super) fn inventory_games_fetched(&mut self, key: &str, body: &Value) -> bool {
        if key != "inventory-games" {
            return false;
        }
        for game in body.as_array().into_iter().flatten() {
            let Some(id) = game["id"].as_str() else {
                continue;
            };
            if let Some(url) = game_cover_url(game) {
                self.request_image(format!("game-cover:{id}"), url);
            }
            self.fetched
                .insert(format!("inventory-game:{id}"), game.clone());
        }
        true
    }

    fn inventory_game(&self, entry: &Entry) -> Option<&Value> {
        let app = entry.extra["application_id"].as_str()?;
        let application = self
            .fetched
            .get(&format!("presence-app:{app}"))?
            .as_array()?
            .iter()
            .find(|item| item["id"] == app)?;
        self.fetched.get(&format!(
            "inventory-game:{}",
            canonical_game_id(application)?
        ))
    }
    pub(super) fn inventory_popout_open(&self, id: Id) -> bool {
        self.inventory_popout
            .open
            .as_ref()
            .is_some_and(|open| open.entry.id == id)
    }

    #[cfg(feature = "capture")]
    pub(super) fn inventory_reply_editor(&self) -> Option<Entity<Editor>> {
        self.inventory_popout
            .open
            .as_ref()
            .map(|open| open.editor.clone())
    }

    pub(super) fn inventory_popout_is_open(&self) -> bool {
        self.inventory_popout.open.is_some()
    }

    pub(super) fn close_inventory_popout(&mut self) -> bool {
        self.inventory_popout.pointer.popout = false;
        self.inventory_popout.pointer.child = false;
        self.inventory_popout.toast = None;
        let Some(open) = self.inventory_popout.open.take() else {
            return false;
        };
        // The layers opened from the popout are its children and go with it.
        if self.inventory_picker_open() {
            self.picker = None;
        }
        if self.context.open.as_ref().is_some_and(|menu| {
            matches!(
                menu.target,
                super::context_menu::Target::InventoryAuthor { .. }
            )
        }) {
            self.context.open = None;
        }
        if self.profile_child_of(&open) {
            self.clear_profile_popout();
        }
        true
    }

    /// The pointer entered or left card `id` (`onMouseEnter`/`onMouseLeave` of the card's wrapper in 289287 `uy`).
    pub(super) fn inventory_card_hover(&mut self, id: Id, inside: bool, cx: &mut Context<Self>) {
        if inside {
            self.inventory_popout.pointer.enter_card(id);
        } else {
            self.inventory_popout.pointer.leave_card(id);
        }
        self.schedule_inventory_check(id, cx);
    }

    /// The pointer entered or left the open popout.
    fn inventory_popout_hover(&mut self, inside: bool, cx: &mut Context<Self>) {
        self.inventory_popout.pointer.popout = inside;
        if let Some(id) = self.inventory_open_id() {
            self.schedule_inventory_check(id, cx);
        }
    }

    /// The pointer entered or left a layer opened from the popout (its "..." menu, its emoji picker or the user
    /// popout of its header): for React those are inside the card too.
    pub(super) fn inventory_child_hover(&mut self, inside: bool, cx: &mut Context<Self>) {
        self.inventory_popout.pointer.child = inside;
        if let Some(id) = self.inventory_open_id() {
            self.schedule_inventory_check(id, cx);
        }
    }

    /// An invisible overlay for a layer opened from the popout that reports the pointer over it.
    pub(super) fn inventory_child_probe(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("inventory-child-probe")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .on_hover(
                cx.listener(|this, inside: &bool, _, cx| this.inventory_child_hover(*inside, cx)),
            )
            // `mouseenter`/`mouseleave`: a key press leaves the pointer where it is.
            .hover_listener_mode(gpui::HoverListenerMode::InputModalityIndependent)
            .into_any_element()
    }

    /// The user popout opened from the popout's header name (opened on the right, where a member row opens on the left).
    fn profile_child_of(&self, open: &Open) -> bool {
        self.profile
            .as_ref()
            .is_some_and(|profile| profile.user == open.entry.author && !profile.left)
    }

    /// A user popout of the activity popout is open.
    pub(super) fn inventory_profile_child(&self) -> bool {
        self.inventory_popout
            .open
            .as_ref()
            .is_some_and(|open| self.profile_child_of(open))
    }

    /// The emoji picker is open on the popout's add-reaction button.
    fn inventory_picker_open(&self) -> bool {
        matches!(
            self.picker.as_ref().map(|picker| &picker.target),
            Some(picker::Target::InventoryReply(_))
        )
    }

    /// The application of the entry whose "..." menu is open.
    pub(super) fn inventory_menu_application(&self) -> Option<String> {
        let open = self.inventory_popout.open.as_ref()?;
        open.entry.extra["application_id"]
            .as_str()
            .map(str::to_owned)
    }

    /// The game whose profile the "..." menu offers: a game entry's, when the game has a profile (315246 `J`).
    pub(super) fn inventory_menu_game_profile(&self) -> Option<String> {
        let open = self.inventory_popout.open.as_ref()?;
        popout_game_profile(open.entry.kind, open.entry.extra["application_id"].as_str())
            .filter(|app| self.game_profile_available(app))
            .map(str::to_owned)
    }

    fn inventory_open_id(&self) -> Option<Id> {
        self.inventory_popout
            .open
            .as_ref()
            .map(|open| open.entry.id)
    }

    fn schedule_inventory_check(&mut self, id: Id, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(HOVER_DELAY).await;
            let _ = this.update(cx, |this, cx| this.inventory_check(id, cx));
        })
        .detach();
    }

    fn inventory_check(&mut self, id: Id, cx: &mut Context<Self>) {
        match self
            .inventory_popout
            .pointer
            .step(id, self.inventory_open_id())
        {
            Step::Show => self.open_inventory_popout(id, cx),
            Step::Hide => {
                self.close_inventory_popout();
                cx.notify();
            }
            Step::Stay => {}
        }
    }

    /// `O` of 289287 `uy`: the card counts as left, and the popout goes 100ms later unless the pointer enters it again.
    pub(super) fn release_inventory_popout(&mut self, cx: &mut Context<Self>) {
        self.inventory_popout.pointer.release();
        if let Some(id) = self.inventory_open_id() {
            self.schedule_inventory_check(id, cx);
        }
    }

    /// The popout's `onRequestClose` (Escape, a press outside it, its own `closePopout`): `b && O()`, so only a popout
    /// that showed while keyboard mode was on closes. True when the popout is open, whatever it did.
    pub(super) fn request_close_inventory_popout(&mut self, cx: &mut Context<Self>) -> bool {
        let keyboard = self
            .inventory_popout
            .open
            .as_ref()
            .map(|open| open.keyboard);
        let open = request_close(keyboard, &mut self.inventory_popout.pointer);
        if keyboard == Some(true)
            && let Some(id) = self.inventory_open_id()
        {
            self.schedule_inventory_check(id, cx);
        }
        open
    }

    /// A card's title or cover opens the game's profile (322789 `Z`): the profile's dialog comes over the card, which
    /// the pointer so leaves.
    pub(super) fn open_inventory_game_profile(&mut self, app: String, cx: &mut Context<Self>) {
        self.release_inventory_popout(cx);
        self.open_game_profile(app, cx);
    }

    /// The card's click (Enter and Space on it in keyboard mode): `E || y(!0)`, it opens the popout and never closes it.
    pub(super) fn click_inventory_card(&mut self, id: Id, cx: &mut Context<Self>) {
        self.open_inventory_popout(id, cx);
    }

    pub(super) fn prepare_inventory_popout(&mut self, cx: &mut Context<Self>) {
        if self.inventory_popout.open.as_ref().is_some_and(|open| {
            Some(open.guild) != self.guild
                || Some(open.channel) != self.channel
                || self.inventory_hidden()
                || self.settings.is_some()
                || !self.show_members
        }) {
            self.close_inventory_popout();
        }
        // A layer of the popout that closed under the pointer reports no leave: the pointer is no longer over it.
        let child_open = self.inventory_picker_open()
            || self.inventory_profile_child()
            || self.context.open.as_ref().is_some_and(|menu| {
                matches!(
                    menu.target,
                    super::context_menu::Target::InventoryAuthor { .. }
                )
            });
        if self.inventory_popout.pointer.child && !child_open {
            self.inventory_child_hover(false, cx);
        }
        // `E && T && _(!0)`: keyboard mode turning on while the popout shows lets it close like a keyboard one.
        let keyboard = self.keyboard_mode();
        if let Some(open) = self.inventory_popout.open.as_mut() {
            open.keyboard |= keyboard;
        }
        let Some(open) = self.inventory_popout.open.as_ref() else {
            return;
        };
        let art = self.inventory_art(&open.entry);
        let same = match (&art, &open.palette_source) {
            (None, None) => true,
            (Some(a), Some(b)) => std::sync::Arc::ptr_eq(a, b),
            _ => false,
        };
        if !same {
            let (palette, height) = artwork_style(art.as_deref());
            if let Some(open) = self.inventory_popout.open.as_mut() {
                open.palette = palette;
                open.art_height = height;
                open.palette_source = art;
            }
        }
    }

    pub(super) fn open_inventory_popout(&mut self, id: Id, cx: &mut Context<Self>) {
        if self.inventory_popout_open(id) {
            return;
        }
        let Some((guild, channel)) = self.guild.zip(self.channel) else {
            return;
        };
        let Some(entry) = self
            .stores
            .content_inventory
            .get_feed(GLOBAL_FEED)
            .and_then(|feed| feed.entries.iter().find(|entry| entry.id == id))
            .cloned()
        else {
            return;
        };
        let Some(bounds) = self
            .tip_anchors
            .borrow()
            .get(format!("inventory-card-{id}").as_str())
            .copied()
        else {
            return;
        };
        let Some(user) = self.stores.users.get(&entry.author) else {
            return;
        };
        let name = self.guild_display_name(user);
        let avatar_url = self.inventory_avatar_url(user);
        let editor = cx.new(|cx| {
            let mut style = editor_style();
            style.size = 16.;
            style.line_height = 22.;
            style.text = "--text-default".into();
            let mut editor = Editor::new(style, cx);
            editor.set_single_line(true);
            editor.set_max_utf16(REPLY_LIMIT);
            editor.set_placeholder(dc_intl::format("0ZQw/X", &[("name", name.clone().into())]));
            editor
        });
        let events = cx.subscribe(&editor, move |this, _, event: &EditorEvent, cx| {
            match event {
                EditorEvent::Submit(text) => {
                    this.send_inventory_reply(id, text.to_owned(), true, cx)
                }
                EditorEvent::Cancel => {
                    this.request_close_inventory_popout(cx);
                }
                EditorEvent::Edited => {}
            }
            cx.notify();
        });
        let art = self.inventory_art(&entry);
        let (palette, art_height) = artwork_style(art.as_deref());
        // Another card's popout gives way: the pointer over the old popout no longer counts.
        self.close_inventory_popout();
        let keyboard = self.keyboard_mode();
        self.inventory_popout.open = Some(Open {
            keyboard,
            entry,
            guild,
            channel,
            // The canvas is inside the card's 1px border; the source anchor includes its 8px left margin.
            at: point(bounds.left() - px(17.), bounds.top() - px(1.)),
            editor,
            _events: events,
            palette,
            palette_source: art,
            art_height,
        });
        self.request_image(avatar_url.clone(), avatar_url);
        // The source's hotrail uses the same frequent-emoji list as its picker.
        let tone = self.skin_tone();
        for emoji in self.frequent_emoji().iter().take(5) {
            match emoji {
                picker::Item::Unicode(index) => {
                    let surrogates =
                        picker::toned(&dc_tokens::emoji_data::EMOJIS[usize::from(*index)], tone)
                            .surrogates;
                    self.request_emoji_image(surrogates);
                }
                picker::Item::Custom { id, animated, .. } => {
                    let ext = if *animated { "gif" } else { "webp" };
                    self.request_image(
                        format!("custom:{id}"),
                        format!("https://cdn.discordapp.com/emojis/{id}.{ext}?size=48"),
                    );
                }
            }
        }
        cx.notify();
    }

    fn inventory_art(&self, entry: &Entry) -> Option<std::sync::Arc<gpui::Image>> {
        if entry.kind == 6 {
            self.images
                .get(
                    entry.extra["media"]["image_url"]
                        .as_str()
                        .unwrap_or_default(),
                )
                .cloned()
        } else {
            if let Some(game) = self.inventory_game(entry)
                && let Some(image) = game["id"]
                    .as_str()
                    .and_then(|id| self.images.get(&format!("game-cover:{id}")))
            {
                return Some(image.clone());
            }
            self.images
                .get(&format!(
                    "app-icon:{}",
                    entry.extra["application_id"].as_str().unwrap_or_default()
                ))
                .cloned()
        }
    }

    pub(super) fn send_inventory_reply(
        &mut self,
        entry: Id,
        content: String,
        open_dm: bool,
        cx: &mut Context<Self>,
    ) {
        // A reply is on its way, or its toast still shows (the replies take no pointer then).
        if self.inventory_popout.pending.is_some() || self.inventory_popout.toast.is_some() {
            return;
        }
        let Some(open) = self.inventory_popout.open.as_ref() else {
            return;
        };
        if open.entry.id != entry
            || reply_body(0, &content, open.entry.unverified_content()).is_none()
        {
            return;
        }
        #[cfg(feature = "capture")]
        if std::env::var("CLOUDCORD_INVENTORY_SEND").as_deref() != Ok("1") {
            tracing::info!("inventory reply suppressed in capture");
            return;
        }
        let user = open.entry.author;
        let channel = self
            .stores
            .private_channels
            .iter()
            .find(|channel| channel.kind == 1 && channel.recipients == [user])
            .map(|channel| channel.id);
        let key = format!("{SEND_KEY}{}", crate::net::nonce());
        let waiting = key.clone();
        self.inventory_popout.pending = Some(Pending {
            key: key.clone(),
            user,
            content,
            entry: open.entry.unverified_content().clone(),
            open_dm,
            channel,
        });
        // 289287 `V`: an emoji reply shows "Message sending..." and takes the pointer off the replies until done.
        if !open_dm {
            self.inventory_popout.toast = Some(Toast::Sending);
        }
        // A reply whose answer never comes must not keep the popout waiting for good.
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(REPLY_TIMEOUT).await;
            let _ = this.update(cx, |this, cx| {
                if still_waiting(this.inventory_popout.pending.as_ref(), &waiting) {
                    this.inventory_popout.pending = None;
                    this.inventory_popout.toast = None;
                    cx.notify();
                }
            });
        })
        .detach();
        if channel.is_some() {
            self.post_inventory_reply();
        } else {
            let _ = self.requests.send(Request::Rest {
                key: Some(format!("{key}:dm")),
                method: reqwest::Method::POST,
                route: "/users/@me/channels".to_owned(),
                body: Some(json!({"recipients":[user.to_string()]})),
            });
        }
        cx.notify();
    }

    fn post_inventory_reply(&self) {
        let Some(pending) = self.inventory_popout.pending.as_ref() else {
            return;
        };
        let Some(channel) = pending.channel else {
            return;
        };
        let Some(body) = reply_body(channel, &pending.content, &pending.entry) else {
            return;
        };
        let _ = self.requests.send(Request::Rest {
            key: Some(pending.key.clone()),
            method: reqwest::Method::POST,
            route: format!("/channels/{channel}/messages"),
            body: Some(body),
        });
    }

    pub(super) fn inventory_reply_fetched(
        &mut self,
        key: &str,
        body: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        if !key.starts_with(SEND_KEY) {
            return false;
        }
        let Some(pending) = self.inventory_popout.pending.as_mut() else {
            return true;
        };
        if key != pending.key && key != format!("{}:dm", pending.key) {
            return true;
        }
        if body["ok"] != true {
            if let Some(message) = body["body"]["message"].as_str() {
                self.put_app_toast(message.to_owned(), false, cx);
            }
            self.inventory_popout.pending = None;
            self.inventory_popout.toast = None;
            cx.notify();
            return true;
        }
        if key.ends_with(":dm") {
            let channel = &body["body"];
            let id = channel["id"].as_str().and_then(|id| id.parse().ok());
            pending.channel = id;
            if id.is_some()
                && channel["recipients"].as_array().is_some_and(|users| {
                    users
                        .iter()
                        .any(|user| user["id"].as_str() == Some(&pending.user.to_string()))
                })
            {
                self.stores.dispatch("CHANNEL_CREATE", channel);
                self.post_inventory_reply();
            } else {
                self.inventory_popout.pending = None;
                self.inventory_popout.toast = None;
            }
        } else {
            let pending = self.inventory_popout.pending.take().unwrap();
            if pending.open_dm {
                // `openPrivateChannel` takes the window to the conversation, and the member list goes with the popout.
                self.select_home(pending.channel);
                self.close_inventory_popout();
            } else if self.inventory_popout.toast.is_some() {
                // "Message sent!", then 600ms later the toast goes and the reply counts (`onReaction`), whose
                // `closePopout` is the popout's own `onRequestClose`.
                self.inventory_popout.toast = Some(Toast::Sent);
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(600))
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        if this.inventory_popout.toast == Some(Toast::Sent) {
                            this.inventory_popout.toast = None;
                            this.request_close_inventory_popout(cx);
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
        }
        cx.notify();
        true
    }

    pub(super) fn inventory_popout_layer(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let open = self.inventory_popout.open.as_ref()?;
        let entry = &open.entry;
        let user = self.stores.users.get(&entry.author)?;
        let id = entry.id;
        let author = entry.author;
        let art = self.inventory_art(entry);
        let music = entry.kind == 6;
        let title = if music {
            &entry.extra["media"]["parent_title"]
        } else {
            &entry.extra["game_name"]
        }
        .as_str()
        .unwrap_or_default()
        .to_owned();
        let artist = entry.extra["artist"]["name"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let album_link = music
            .then(|| {
                spotify_url(
                    "album",
                    entry.extra["media"]["external_parent_id"]
                        .as_str()
                        .unwrap_or_default(),
                )
            })
            .flatten();
        let artist_link = music
            .then(|| {
                spotify_url(
                    "artist",
                    entry.extra["artist"]["external_id"]
                        .as_str()
                        .unwrap_or_default(),
                )
            })
            .flatten();
        let badge = if music {
            let count = entry
                .trait_value(12, "count")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            dc_intl::format("HtifnG", &[("count", dc_intl::Arg::Num(count as f64))])
        } else {
            entry.age_text(chrono::Utc::now().timestamp_millis())
        };
        let header = div()
            .parity("inventory-popout-header")
            .h(px(24.))
            .mb(px(16.))
            .flex()
            .items_center()
            .gap(px(16.))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .items_center()
                    // 342952 `Z`: the face pile is a picture (`span role=img`), not a button.
                    .child(
                        div().size(px(24.)).flex_none().children(
                            self.images
                                .get(&self.inventory_avatar_url(user))
                                .or_else(|| self.images.get(&self.guild_avatar_source(user).0))
                                .cloned()
                                .map(|image| img(image).size(px(24.)).rounded_full()),
                        ),
                    )
                    .child(div().w(px(8.)).flex_none())
                    .children({
                        let verb_key = if music {
                            "CcVI1T"
                        } else if entry.is_live() {
                            "vPg1JT"
                        } else {
                            "rPqqts"
                        };
                        let runs = dc_intl::format_runs(
                            verb_key,
                            &[
                                ("countOthers", dc_intl::Arg::Num(0.)),
                                ("user0", self.guild_display_name(user).to_owned().into()),
                            ],
                        );
                        // 22869: the name is `body-sm/semibold` in `text-strong` inside `clickable_7CAmDU` (pointer,
                        // underlined on hover), and opens the user popout on the default side, the right.
                        let mut trigger = Some(
                            self.profile_trigger_side(
                                format!("inventory-popout-user-{id}"),
                                author,
                                div()
                                    .id("inventory-popout-name")
                                    .text_size(px(14.))
                                    .line_height(px(18.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color("--text-strong"))
                                    .hover(|style| style.underline())
                                    .child(super::name_styles::name(
                                        format!("inventory-popout-name-{id}"),
                                        self.guild_display_name(user),
                                        self.name_styles(user, self.guild).as_ref(),
                                        super::name_styles::Display::Font,
                                    )),
                                false,
                                cx,
                            )
                            .into_any_element(),
                        );
                        // `.popoutTextSecondary_R0WNX5`: the rest of the line in `--interactive-text-default`.
                        runs.into_iter().filter_map(move |(text, tag)| {
                            if tag.as_deref() == Some("name0Hook") {
                                trigger.take()
                            } else {
                                Some(
                                    div()
                                        .text_size(px(14.))
                                        .line_height(px(18.))
                                        .font_weight(FontWeight(500.))
                                        .text_color(color("--interactive-text-default"))
                                        .child(text)
                                        .into_any_element(),
                                )
                            }
                        })
                    }),
            )
            .child(
                self.with_tip(
                    "inventory-popout-more-tip",
                    super::tooltip::Tip::text(dc_intl::t("UKOtz+"), super::tooltip::Side::Top),
                    // `.menuIcon_MVcifW`: `--interactive-text-default`, `--interactive-text-active` on hover.
                    div()
                        .id("inventory-popout-more")
                        .relative()
                        .w(px(16.))
                        .h(px(19.))
                        .child(self.anchor_probe("inventory-popout-more"))
                        .cursor_pointer()
                        .group("inventory-popout-more")
                        .child(
                            icon("more_horizontal", 16., "--interactive-text-default")
                                .group_hover("inventory-popout-more", |style| {
                                    style.text_color(color("--interactive-text-active"))
                                }),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let anchor = this
                                .tip_anchors
                                .borrow()
                                .get("inventory-popout-more")
                                .copied();
                            if let Some(anchor) = anchor {
                                this.open_context_menu(
                                    super::context_menu::Target::InventoryAuthor { user: author },
                                    point(
                                        anchor.right() + px(8.),
                                        px((f32::from(anchor.top()) + 0.5).round()),
                                    ),
                                    cx,
                                );
                            }
                        })),
                    cx,
                ),
            );
        // 289287 `cC`: a game's cover and title open its game profile when there is one (`o ?? v`, `d ?? v`); a top
        // artist's open the album on Spotify.
        let game_profile = popout_game_profile(entry.kind, entry.extra["application_id"].as_str())
            .filter(|app| self.game_profile_available(app))
            .map(str::to_owned);
        let link = match (album_link.clone(), game_profile) {
            (Some(url), _) => Some(HeroLink::Url(url)),
            (None, Some(app)) => Some(HeroLink::GameProfile(app)),
            (None, None) => None,
        };
        let follow = |link: HeroLink| {
            cx.listener(
                move |this: &mut Self, _: &gpui::ClickEvent, _: &mut Window, cx| match &link {
                    HeroLink::Url(url) => this.follow_link(url, "", cx),
                    HeroLink::GameProfile(app) => this.open_inventory_game_profile(app.clone(), cx),
                },
            )
        };
        // `.maybeClickable_R0WNX5[role=button]`: pointer, title underlined on hover.
        let title_element = div()
            .id("inventory-popout-title")
            .max_w(px(if music { 156. } else { 212. }))
            .text_size(px(16.))
            .line_height(px(20.))
            .font_weight(FontWeight(500.))
            .text_color(color("--content-inventory-overlay-text-primary"))
            .child(title)
            .when_some(link.clone(), |d, link| {
                d.cursor_pointer()
                    .hover(|s| s.underline())
                    .on_click(follow(link))
            });
        let thumbnail = div()
            .id("inventory-popout-art")
            .w(px(72.))
            .min_h(px(72.))
            .flex_none()
            .rounded(px(4.))
            .overflow_hidden()
            .children(art.map(|image| img(image).w(px(72.)).h(px(open.art_height)).rounded(px(4.))))
            // `.clickable_1AI0dL`: pointer.
            .when_some(link, |d, link| d.cursor_pointer().on_click(follow(link)));
        let hero_inner = div()
            .relative()
            .w_full()
            .flex()
            .items_center()
            .gap(px(16.))
            .child(thumbnail)
            .child(
                div()
                    .min_w(px(0.))
                    .max_w(px(212.))
                    .flex()
                    .flex_col()
                    .child(title_element)
                    .when(music, |d| {
                        d.child(
                            div()
                                .id("inventory-popout-artist")
                                .text_size(px(14.))
                                .line_height(px(18.))
                                .text_color(color("--content-inventory-overlay-text-secondary"))
                                .child(artist)
                                .when_some(artist_link, |d, url| {
                                    d.cursor_pointer().hover(|s| s.underline()).on_click(
                                        cx.listener(move |this, _, _, cx| {
                                            this.follow_link(&url, "", cx)
                                        }),
                                    )
                                }),
                        )
                    })
                    .child(
                        div()
                            .mt(px(8.))
                            .h(px(16.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(div().flex().items_center().gap(px(4.)).child(icon(
                                if music {
                                    "inventory_trophy"
                                } else {
                                    "activity_game"
                                },
                                12.,
                                "--content-inventory-overlay-text-secondary",
                            ))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .line_height(px(16.))
                                    .text_color(color("--content-inventory-overlay-text-secondary"))
                                    .child(badge),
                            ))
                            .when(!music && entry.trait_value(1,"first_time").and_then(Value::as_bool)==Some(true), |d| {
                                d.child(div().flex().items_center().gap(px(4.))
                                    .child(icon("activity_new_player",12.,"--content-inventory-overlay-text-secondary"))
                                    .child(div().text_size(px(12.)).line_height(px(16.)).text_color(color("--content-inventory-overlay-text-secondary")).child(dc_intl::t("keY6mW"))))
                            }),
                    ),
            )
            .when(music, |d| {
                d.child(div().absolute().top_0().right_0().size(px(16.)).child(icon(
                    "inventory_spotify",
                    16.,
                    "--content-inventory-overlay-text-secondary",
                )))
            });
        let steam = self.inventory_game(entry).and_then(game_steam_url);
        let hero = div()
            .parity("inventory-popout-hero")
            .p(px(8.))
            .rounded(px(8.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .bg(gpui::linear_gradient(
                45.,
                gpui::linear_color_stop(open.palette[0], 0.),
                gpui::linear_color_stop(open.palette[1], 1.),
            ))
            .child(hero_inner)
            .when_some(steam, |d, url| {
                d.child(
                    div()
                        .id("inventory-steam")
                        .h(px(32.))
                        .w_full()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(color("--control-overlay-primary-border-default"))
                        .bg(color("--control-overlay-primary-background-default"))
                        .text_color(color("--control-overlay-primary-text-default"))
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(4.))
                        .text_size(px(14.))
                        .line_height(px(18.))
                        .font_weight(FontWeight(500.))
                        .cursor_pointer()
                        .hover(|s| {
                            s.bg(color("--control-overlay-primary-background-hover"))
                                .border_color(color("--control-overlay-primary-border-hover"))
                        })
                        .child(icon(
                            "activity_steam",
                            16.,
                            "--control-overlay-primary-text-default",
                        ))
                        .child(dc_intl::t("L1N2gh"))
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.follow_link(&url, "", cx)),
                        ),
                )
            });
        let tone = self.skin_tone();
        let emoji = self
            .frequent_emoji()
            .into_iter()
            .take(5)
            .map(|item| {
                let key = hotrail_image_key(&item, tone);
                let text = item.message_text(tone);
                let picture = self
                    .images
                    .get(&key)
                    .or_else(|| self.images.get(&item.image_key(tone)))
                    .cloned();
                // 289287 `d1`: the emoji grows to 1.14 on the emoji button's spring while hovered, under a
                // "Reply with :name:" tooltip on top.
                let hover = motion::key(&("inventory-emoji", key.as_str()));
                let grown = motion::spring_from(
                    motion::key(&("inventory-emoji-scale", key.as_str())),
                    0.,
                    if motion::hovered(hover) { 1. } else { 0. },
                    motion::composer::SPRING,
                );
                let tip =
                    dc_intl::format("kilW3l", &[("emojiName", item.name().to_owned().into())]);
                let button = div()
                    .id(SharedString::from(format!("inventory-emoji-{key}")))
                    .relative()
                    .w(px(24.))
                    .h(px(32.))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .child(
                        div()
                            .size(px(24.))
                            .paint_scale(1. + 0.14 * grown, point(0.5, 0.5))
                            .children(picture.map(|image| img(image).size(px(24.)))),
                    )
                    .child(motion::hover_probe(hover))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.send_inventory_reply(id, text.clone(), false, cx)
                    }));
                self.with_tip(
                    format!("inventory-emoji-tip-{key}"),
                    super::tooltip::Tip::body(
                        super::tooltip::Body::Text(tip.into()),
                        super::tooltip::Side::Top,
                    ),
                    button,
                    cx,
                )
            })
            .collect::<Vec<_>>();
        // 289287 `dF`: the add-reaction button is the emoji button of 375499 (grey sprite, a random colored cell and
        // 1.14 scale while hovered, `active: !1` so not while its picker is open) under an "Add Reaction" tooltip.
        let (colored, sprite_scale, sprite_cell) =
            motion::composer::emoji_button_at(ADD_REACTION_BUTTON, false);
        let sprite = if colored {
            self.images
                .get(&format!("button-sprite:{sprite_cell}"))
                .cloned()
        } else {
            None
        }
        .or_else(|| self.images.get("emoji_button").cloned());
        let add_reaction = self.with_tip(
            "inventory-add-reaction-tip",
            super::tooltip::Tip::text(dc_intl::t("lfIHs4"), super::tooltip::Side::Top),
            div()
                .id("inventory-add-reaction")
                .relative()
                .size(px(18.))
                .child(self.anchor_probe("inventory-add-reaction"))
                .cursor_pointer()
                .child(
                    div()
                        .size(px(18.))
                        .paint_scale(sprite_scale, point(0.5, 0.5))
                        .children(sprite.map(|image| img(image).size(px(18.)))),
                )
                .child(motion::hover_probe(motion::composer::hover_key_at(
                    ADD_REACTION_BUTTON,
                )))
                .on_click(cx.listener(move |this, _, window, cx| {
                    let anchor = this
                        .tip_anchors
                        .borrow()
                        .get("inventory-add-reaction")
                        .copied();
                    let Some(anchor) = anchor else { return };
                    this.open_picker(
                        picker::Target::InventoryReply(id),
                        point(anchor.right(), anchor.top()),
                        window,
                        cx,
                    )
                })),
            cx,
        );
        let input = open.editor.clone();
        let focused = input.read(cx).focus_handle(cx).is_focused(window);
        let replies = div()
            .parity("inventory-popout-replies")
            .relative()
            .p(px(16.))
            .rounded_b(px(12.))
            .bg(color("--background-surface-high"))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left(px(16.))
                    .right(px(16.))
                    .h(px(1.))
                    .bg(color("--border-subtle")),
            )
            .child(
                div()
                    .h(px(48.))
                    .px(px(12.))
                    .pb(px(16.))
                    .flex()
                    .justify_between()
                    .items_center()
                    .children(emoji)
                    .child(add_reaction),
            )
            .child(
                div()
                    .parity_with_border("inventory-popout-input", 1.)
                    .id("inventory-popout-input")
                    .h(px(38.))
                    .border_1()
                    .rounded(px(8.))
                    .border_color(color(if focused {
                        "--input-border-active"
                    } else {
                        "--input-border-default"
                    }))
                    .rule(crate::ui::motion::Rule::TextField)
                    .bg(color("--input-background-default"))
                    .pl(px(15.))
                    .pr(px(12.))
                    .flex()
                    .items_center()
                    .child(div().flex_1().min_w(px(0.)).child(input.clone()))
                    .on_click(cx.listener(move |_, _, window, cx| {
                        window.focus(&input.read(cx).focus_handle(cx), cx)
                    })),
            )
            .children(self.inventory_popout.toast.map(|toast| {
                // `.toastContainer_R0WNX5`: centred 80px under the replies' bottom edge. The replies' `pointerEvents:
                // "none"` while it shows is `send_inventory_reply` refusing a second reply.
                div().absolute().inset_0().child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom(px(-80.))
                        .flex()
                        .justify_center()
                        .child(super::saved::toast_pill(
                            dc_intl::t(match toast {
                                Toast::Sending => "5z/hlE",
                                Toast::Sent => "fjcCk5",
                            })
                            .into_any_element(),
                            toast == Toast::Sent,
                            None,
                            false,
                        )),
                )
            }));
        let popup = div()
            .parity("inventory-popout")
            .id("inventory-popout")
            .w(px(348.))
            .occlude()
            .flex()
            .flex_col()
            .shadow(vec![gpui::BoxShadow {
                color: color("--opacity-black-32").into(),
                offset: point(px(0.), px(8.)),
                blur_radius: px(8.),
                spread_radius: px(0.),
                inset: false,
            }])
            // The official popout entrance (265872's default, `TRANSLATE`, from the left of the card).
            .popout(
                &format!("inventory-popout-{id}"),
                motion::PopKind::Translate,
                motion::PopSide::Left,
            )
            .on_hover(
                cx.listener(|this, inside: &bool, _, cx| this.inventory_popout_hover(*inside, cx)),
            )
            // Typing a reply or pressing Escape does not move the pointer off the popout.
            .hover_listener_mode(gpui::HoverListenerMode::InputModalityIndependent)
            // 453903 listens for presses on the whole document: one outside the card and the popout's layers asks the
            // popout to close (`system:click_outside`), and the press goes on.
            .on_mouse_down_out(
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    let on_card = this
                        .tip_anchors
                        .borrow()
                        .get(format!("inventory-entry-{id}").as_str())
                        .is_some_and(|card| card.contains(&event.position));
                    if !on_card && !this.inventory_popout.pointer.child {
                        this.request_close_inventory_popout(cx);
                    }
                }),
            )
            .child(
                div()
                    .p(px(16.))
                    .rounded_t(px(12.))
                    .bg(color("--background-surface-high"))
                    .child(header)
                    .child(hero),
            )
            .child(replies);
        Some(
            deferred(
                anchored()
                    .anchor(gpui::Anchor::TopRight)
                    .position(open.at)
                    .snap_to_window_with_margin(px(8.))
                    .child(popup),
            )
            .into_any_element(),
        )
    }
}

/// Image key for an inventory hotrail emoji: uses individual `emoji:{surrogates}` assets for
/// Unicode emoji so the popout never forces the full picker sprite sheets to load.
fn hotrail_image_key(item: &picker::Item, tone: u8) -> String {
    match item {
        picker::Item::Unicode(index) => {
            let emoji = picker::toned(&dc_tokens::emoji_data::EMOJIS[usize::from(*index)], tone);
            format!("emoji:{}", emoji.surrogates)
        }
        picker::Item::Custom { id, .. } => format!("custom:{id}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Id = 1;
    const B: Id = 2;

    #[test]
    fn the_card_shows_its_popout_after_the_pointer_stays_and_hides_it_once_gone() {
        let mut pointer = Pointer::default();
        pointer.enter_card(A);
        assert_eq!(pointer.step(A, None), Step::Show);
        assert_eq!(pointer.step(A, Some(A)), Step::Stay);
        pointer.leave_card(A);
        assert_eq!(pointer.step(A, Some(A)), Step::Hide);
        // Entering and leaving inside the delay leaves nothing to do.
        assert_eq!(pointer.step(A, None), Step::Stay);
    }

    #[test]
    fn the_popout_and_its_layers_count_as_the_card() {
        let mut pointer = Pointer::default();
        pointer.enter_card(A);
        pointer.popout = true;
        pointer.leave_card(A);
        assert_eq!(pointer.step(A, Some(A)), Step::Stay);
        pointer.popout = false;
        pointer.child = true;
        assert_eq!(pointer.step(A, Some(A)), Step::Stay);
        pointer.child = false;
        assert_eq!(pointer.step(A, Some(A)), Step::Hide);
        // Over the popout of another card the card is not hovered.
        pointer.popout = true;
        assert_eq!(pointer.step(A, Some(B)), Step::Stay);
        assert_eq!(pointer.step(B, Some(B)), Step::Stay);
    }

    #[test]
    fn a_late_leave_of_the_previous_card_keeps_the_next_one() {
        let mut pointer = Pointer::default();
        pointer.enter_card(A);
        pointer.enter_card(B);
        pointer.leave_card(A);
        assert_eq!(pointer.card, Some(B));
        assert_eq!(pointer.step(B, Some(A)), Step::Show);
        assert_eq!(pointer.step(A, Some(A)), Step::Hide);
    }

    #[test]
    fn a_released_card_closes_until_the_pointer_enters_again() {
        let mut pointer = Pointer::default();
        pointer.enter_card(A);
        pointer.popout = true;
        pointer.child = true;
        pointer.release();
        assert_eq!(pointer, Pointer::default());
        assert_eq!(pointer.step(A, Some(A)), Step::Hide);
    }

    #[test]
    fn only_a_popout_shown_in_keyboard_mode_closes_on_request() {
        let mut pointer = Pointer::default();
        pointer.enter_card(A);
        pointer.popout = true;
        assert!(request_close(Some(false), &mut pointer));
        assert_eq!(pointer.step(A, Some(A)), Step::Stay);
        assert!(request_close(Some(true), &mut pointer));
        assert_eq!(pointer.step(A, Some(A)), Step::Hide);
        assert!(!request_close(None, &mut pointer));
    }

    #[test]
    fn the_hero_opens_a_game_profile_for_played_and_playing_entries() {
        assert_eq!(popout_game_profile(1, Some("42")), Some("42"));
        assert_eq!(popout_game_profile(3, Some("42")), Some("42"));
        assert_eq!(popout_game_profile(2, Some("42")), None);
        assert_eq!(popout_game_profile(1, None), None);
    }

    #[test]
    fn the_more_menu_lists_the_official_rows() {
        use crate::ui::context_menu::{Act, Entry, inventory_author_items};
        let acts = |entries: Vec<Entry>| {
            entries
                .into_iter()
                .filter_map(|entry| match entry {
                    Entry::Row(row) => Some(row.act),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            acts(inventory_author_items(false, false, true)),
            vec![Act::Profile]
        );
        assert_eq!(
            acts(inventory_author_items(false, true, true)),
            vec![Act::Profile, Act::ViewGameProfile]
        );
        assert_eq!(
            acts(inventory_author_items(true, true, true)),
            vec![
                Act::Profile,
                Act::ViewGameProfile,
                Act::CopyId,
                Act::CopyApplicationId
            ]
        );
        assert_eq!(
            acts(inventory_author_items(true, false, false)),
            vec![Act::Profile, Act::CopyId]
        );
    }

    #[test]
    fn hotrail_uses_individual_emoji_assets_without_sprite_sheets() {
        let idx = dc_tokens::emoji_data::EMOJIS
            .iter()
            .position(|e| e.sprite.is_some() && e.has_diversity && !e.diversity_children.is_empty())
            .expect("expected a sheeted emoji with skin tones");
        let item = picker::Item::Unicode(idx as u16);
        let base_key = hotrail_image_key(&item, 0);
        assert!(base_key.starts_with("emoji:"), "got {base_key}");
        assert!(!base_key.starts_with("sprite:") && !base_key.starts_with("dsprite:"));
        let toned_key = hotrail_image_key(&item, 3);
        assert!(toned_key.starts_with("emoji:"), "got {toned_key}");
        assert_ne!(base_key, toned_key);
        let custom = picker::Item::Custom {
            id: 99,
            name: "wave".into(),
            animated: false,
        };
        assert_eq!(hotrail_image_key(&custom, 0), "custom:99");
    }

    #[test]
    fn only_the_reply_that_timed_out_is_released() {
        let pending = Pending {
            key: "inventory-reply:1".into(),
            user: 1,
            content: String::new(),
            entry: Value::Null,
            open_dm: false,
            channel: None,
        };
        assert!(still_waiting(Some(&pending), "inventory-reply:1"));
        // A newer reply keeps its own wait; a finished one has nothing left to release.
        assert!(!still_waiting(Some(&pending), "inventory-reply:0"));
        assert!(!still_waiting(None, "inventory-reply:1"));
        assert!(REPLY_TIMEOUT > Duration::ZERO);
    }

    #[test]
    fn reply_preserves_inventory_content_and_uses_utf16_limit() {
        let entry = json!({"id":"1","author_id":"3","author_type":1,"content_type":6,"extra":{"artist":{"name":"Fixture"}},"traits":[],"future_field":true});
        let parsed = Entry::from_value(&entry).unwrap();
        let body = reply_body(2, "hello", parsed.unverified_content()).unwrap();
        assert_eq!(body["content_inventory_entry"]["unverified_content"], entry);
        assert_eq!(body["content"], "hello");
        assert!(reply_body(2, &"😀".repeat(100), &entry).is_some());
        assert!(reply_body(2, &"😀".repeat(101), &entry).is_none());
        assert!(reply_body(2, " \n", &entry).is_none());
        assert_eq!(
            spotify_url("album", "abc").as_deref(),
            Some("https://open.spotify.com/album/abc?utm_source=discord&utm_medium=desktop")
        );
    }

    #[test]
    fn game_cover_and_distributor_use_canonical_metadata() {
        assert_eq!(canonical_game_id(&json!({"id":"1","type":1})), None);
        assert_eq!(canonical_game_id(&json!({"id":"1","type":5})), Some("1"));
        assert_eq!(
            canonical_game_id(
                &json!({"id":"1","type":1,"linked_games":[{"id":"2","application":{"type":5}}]})
            ),
            Some("2")
        );
        assert_eq!(
            game_cover_url(&json!({"id":"2","media":{"cover":{"type":"hash","value":"cover"}}}))
                .as_deref(),
            Some(
                "https://cdn.discordapp.com/app-icons/2/cover.webp?size=128&keep_aspect_ratio=true"
            )
        );
        let game = json!({"id":"2","media":{"cover":{"type":"url","value":"https://images-ext-1.discordapp.net/external/example/cover.jpg?format=png&width=128"}},"third_party_skus":[{"distributor":"steam","id":"20"},{"distributor":"steam","id":"21"}]});
        assert_eq!(
            game_cover_url(&game).as_deref(),
            Some(
                "https://images-ext-1.discordapp.net/external/example/cover.jpg?width=128&keep_aspect_ratio=true&format=webp"
            )
        );
        assert_eq!(
            game_steam_url(&game).as_deref(),
            Some("https://store.steampowered.com/app/20")
        );
        assert!(game_cover_url(&json!({"media":{"cover":{"type":"hash","value":""}}})).is_none());
    }
}
