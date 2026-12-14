//! The expression picker's emoji tab (`emoji-picker-tab-panel`), measured in
//! `design/dom/pickers/emoji-composer-darker-cozy.json`: tabs, the search field, the skin tone button and a Unicode shortcut
//! over a 48px category rail and a 448px list of 32px section headings and rows of nine 48px cells, with the hovered
//! emoji named in a 48px inspector. Unicode emoji are cells of the sprite sheet (module 617057, `spriteIndex`).

mod availability;
mod nitro_packs;
use availability::Availability;
mod sort;
pub(super) use sort::PickerSort;
#[cfg(all(test, feature = "capture"))]
mod window_tests;

use super::actions::FRECENCY_KEY;
use super::motion::{PopKind, PopSide, Popout as _};
use super::{Root, color, editor_style};
use crate::editor::{Editor, EditorEvent};
use crate::net::Request;
use crate::parity::Parity;
use crate::ui::motion::Transitions as _;
use dc_state::Id;
use dc_state::frecency::{Frecency, Kind, Usage};
use dc_tokens::emoji_data::{CATEGORIES, EMOJIS};
use gpui::{
    AnyElement, Bounds, Context, Entity, Focusable, FontWeight, IntoElement, ListAlignment,
    ListOffset, ListState, MouseDownEvent, Pixels, Point, SharedString, Subscription, Window,
    deferred, div, img, list, prelude::*, px, svg,
};
use std::collections::HashSet;

const COLUMNS: usize = 9;
const CELL: f32 = 48.;
const HEADING: f32 = 32.;
const SECTION_GAP: f32 = 12.;
pub(super) const PICKER_WIDTH: f32 = 498.;
pub(super) const PICKER_HEIGHT: f32 = 486.;
/// The reaction picker has no tabs but a taller list (`design/dom/pickers/emoji-reaction-darker-cozy.json`).
const REACTION_HEIGHT: f32 = 509.;
const GIFT_HEIGHT: f32 = 557.;
/// Popouts keep this far from the window's edges when nudged (`nudgeTopAlignment`, module 623646).
const EDGE: f32 = 12.;

/// What module 121681 tracks for an account with no emoji history, once each.
const DEFAULT_EMOJI: [&str; 10] = [
    "thumbsup",
    "eyes",
    "laughing",
    "watermelon",
    "fork_and_knife",
    "yum",
    "weary",
    "tired_face",
    "poop",
    "100",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    Composer,
    /// The forward dialog's optional message.
    ForwardNote,
    /// Any other text field with its own emoji button (New Thread, Create Channel, the profile popout).
    Field,
    InventoryReply(Id),
    Reaction {
        channel: Id,
        message: Id,
    },
    /// Server Profile's trait emoji button, by trait index.
    Trait(u8),
    /// The emoji button of the "Set your status" modal (`EmojiIntention.STATUS`).
    StatusEmoji,
    /// "Upload a Sound"'s Related Emoji.
    SoundEmoji,
    /// "Upload a file"'s Related Emoji (stickers).
    StickerEmoji,
    /// Onboarding's answer or task dialog.
    OnboardingEmoji,
    /// Server Web Page's reason to join, by position.
    ReasonEmoji(u8),
    /// Poll creation modal answer emoji, by answer row index.
    PollAnswer(usize),
    /// "Add emoji confetti" of Gift Nitro (module 354972, `EmojiIntention.GIFT`).
    GiftConfetti,
    /// Forum Tag Editor modal (`950989`, `EmojiIntention.COMMUNITY_CONTENT`).
    ForumTagEmoji,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Item {
    /// An index into `EMOJIS`.
    Unicode(u16),
    Custom {
        id: Id,
        name: String,
        animated: bool,
    },
}

impl Item {
    pub(super) fn message_text(&self, tone: u8) -> String {
        match self {
            Self::Unicode(index) => toned(&EMOJIS[usize::from(*index)], tone)
                .surrogates
                .to_owned(),
            Self::Custom { id, name, animated } => {
                format!("<{}:{name}:{id}>", if *animated { "a" } else { "" })
            }
        }
    }
    pub(super) fn name(&self) -> &str {
        match self {
            Item::Unicode(index) => EMOJIS[usize::from(*index)].names[0],
            Item::Custom { name, .. } => name,
        }
    }

    /// `allNamesString` of module 7584 (`N` of module 690521): every name of a Unicode emoji that has several
    /// (":grinning: :grinning_face:"), else the one.
    fn all_names(&self) -> String {
        match self {
            Item::Unicode(index) if EMOJIS[usize::from(*index)].names.len() > 1 => {
                format!(":{}:", EMOJIS[usize::from(*index)].names.join(": :"))
            }
            _ => format!(":{}:", self.name()),
        }
    }

    /// Image key in `Root::images`, in the chosen skin tone (0 none, 1-5 the five tones).
    pub(super) fn image_key(&self, tone: u8) -> String {
        match self {
            Item::Unicode(index) => {
                let base = &EMOJIS[usize::from(*index)];
                let emoji = toned(base, tone);
                // Tone variants live on the diversity sheet with their base.
                match emoji.sprite {
                    Some(sprite) if base.has_diversity => format!("dsprite:{sprite}"),
                    Some(sprite) => format!("sprite:{sprite}"),
                    None => format!("emoji:{}", emoji.surrogates),
                }
            }
            Item::Custom { id, .. } => format!("custom:{id}"),
        }
    }
}

/// `diversitySurrogate`: an emoji with skin tones shows the chosen one's variant.
pub(super) fn toned(
    emoji: &'static dc_tokens::emoji_data::Emoji,
    tone: u8,
) -> &'static dc_tokens::emoji_data::Emoji {
    if tone == 0 || !emoji.has_diversity {
        return emoji;
    }
    emoji
        .diversity_children
        .get(usize::from(tone) - 1)
        .map_or(emoji, |child| &EMOJIS[usize::from(*child)])
}

/// The most favourite emoji an account keeps (`V4` of module 554375).
const FAVORITES_MAX: usize = 250;

/// The "Oh no!" alert of a 251st favourite is open.
static FAVORITES_FULL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The skin tone kept between sessions (`emoji.skin_tone` in storage.json).
pub(super) fn stored_tone() -> u8 {
    crate::storage::get("emoji.skin_tone")
        .and_then(|value| value.as_u64())
        .map_or(0, |tone| tone.min(5) as u8)
}

/// The tone index (0 none, 1-5) of an account's `diversitySurrogate`, or of the local fallback while the account has
/// none. An unknown surrogate is the default tone, like a missing entry of the official tone list.
pub(super) fn resolve_tone(account: Option<&str>, fallback: u8) -> u8 {
    match account {
        Some(surrogate) => dc_proto::settings::DIVERSITY_SURROGATES
            .iter()
            .position(|known| *known == surrogate)
            .map_or(0, |index| index as u8 + 1),
        None => fallback.min(5),
    }
}

/// The surrogate the account stores for a tone index: empty for the default tone.
pub(super) fn tone_surrogate(tone: u8) -> &'static str {
    usize::from(tone)
        .checked_sub(1)
        .and_then(|index| dc_proto::settings::DIVERSITY_SURROGATES.get(index))
        .copied()
        .unwrap_or("")
}

const CELL_LOOKAHEAD_BEFORE: usize = 1;
const CELL_LOOKAHEAD_AFTER: usize = 2;
const DEFAULT_LIST_VIEWPORT_HEIGHT: f32 = 460.;

fn is_emoji_cell_key(key: &str) -> bool {
    key.starts_with("sprite:") || key.starts_with("dsprite:")
}

/// Tracks readiness of the `GVCELLS2` emoji cell packs and which visible cell keys are in flight.
#[derive(Default)]
pub(super) struct CellLoadState {
    pub(super) ready: bool,
    pending: HashSet<String>,
}

impl CellLoadState {
    pub(super) fn reset(&mut self) {
        self.ready = false;
        self.pending.clear();
    }

    pub(super) fn mark_ready(&mut self) {
        self.ready = true;
    }

    pub(super) fn mark_loaded(&mut self, key: &str) {
        self.pending.remove(key);
    }

    /// Returns unique missing `sprite:` / `dsprite:` keys from `candidates` and records them as
    /// pending. Returns empty while the pack index is not ready.
    pub(super) fn take_missing(
        &mut self,
        candidates: impl IntoIterator<Item = String>,
        has_image: impl Fn(&str) -> bool,
    ) -> Vec<String> {
        if !self.ready {
            return Vec::new();
        }
        let mut missing = Vec::new();
        for key in candidates {
            if !is_emoji_cell_key(&key) || has_image(&key) || !self.pending.insert(key.clone()) {
                continue;
            }
            missing.push(key);
        }
        missing
    }
}

fn picker_row_height(row: &Row) -> f32 {
    match row {
        Row::Heading(_) => HEADING,
        Row::Cells { last, .. } => CELL + if *last { SECTION_GAP } else { 0. },
    }
}

fn visible_row_range(
    rows: &[Row],
    top_ix: usize,
    offset_in_item: f32,
    viewport_height: f32,
) -> std::ops::Range<usize> {
    if rows.is_empty() {
        return 0..0;
    }
    let top = top_ix.min(rows.len() - 1);
    let start = top.saturating_sub(CELL_LOOKAHEAD_BEFORE);
    let mut covered = -offset_in_item.max(0.);
    let mut end = top;
    while end < rows.len() && covered < viewport_height {
        covered += picker_row_height(&rows[end]);
        end += 1;
    }
    start..end.saturating_add(CELL_LOOKAHEAD_AFTER).min(rows.len())
}

impl Root {
    /// Requests the `GVCELLS2` pack index once per load/eviction cycle.
    pub(super) fn ensure_emoji_sheet(&mut self) {
        if self.requested.insert("emoji-sheet".to_owned()) {
            self.emoji_cells.reset();
            let _ = self.requests.send(Request::EmojiSheet);
        }
    }

    /// Batches missing visible `sprite:` / `dsprite:` cells into a single `Request::EmojiCells`.
    pub(super) fn request_emoji_cells(&mut self, candidates: impl IntoIterator<Item = String>) {
        let images = &self.images;
        let missing = self
            .emoji_cells
            .take_missing(candidates, |key| images.contains_key(key));
        if !missing.is_empty() {
            let _ = self.requests.send(Request::EmojiCells(missing));
        }
    }

    /// Requests missing cells for rows in `range` plus the hovered item and skin-tone button.
    pub(super) fn request_picker_cells_in_range(&mut self, range: std::ops::Range<usize>) {
        let packs_active = self.nitro_packs_active();
        let tone = self.skin_tone();
        let Some(picker) = self.picker.as_ref() else {
            return;
        };
        if picker.tab != Tab::Emoji || (picker.show_emoji_packs && packs_active) {
            return;
        }
        let start = range.start.min(picker.rows.len());
        let end = range.end.min(picker.rows.len());
        // A large account can have tens of thousands of server emojis. Only request artwork
        // in the virtual list's visible range, even while the Unicode sheets are loading.
        let mut candidates = Vec::new();
        let mut images = Vec::new();
        let mut collect = |item: &Item| {
            let key = item.image_key(tone);
            if is_emoji_cell_key(&key) {
                candidates.push(key);
            } else if !self.images.contains_key(&key) {
                match item {
                    Item::Custom { id, animated, .. } => {
                        let ext = if *animated { "gif" } else { "webp" };
                        images.push((
                            key,
                            format!("https://cdn.discordapp.com/emojis/{id}.{ext}?size=48"),
                        ));
                    }
                    Item::Unicode(index) => {
                        let emoji = toned(&EMOJIS[usize::from(*index)], tone);
                        if let Some(file) = dc_tokens::emoji_file(emoji.surrogates) {
                            images.push((
                                key,
                                format!("{}/assets/{file}", dc_proto::pin::WEBAPP_ORIGIN),
                            ));
                        }
                    }
                }
            }
        };
        for row in &picker.rows[start..end] {
            if let Row::Cells {
                section,
                start: item_start,
                ..
            } = *row
            {
                let items = picker.sections[section].visible_items(picker.columns);
                let item_end = (item_start + picker.columns).min(items.len());
                for item in &items[item_start..item_end] {
                    collect(item);
                }
            }
        }
        if let Some(hovered) = picker.highlighted() {
            collect(hovered);
        }
        if let Some(clap) = dc_tokens::emoji_by_name("clap") {
            let clap = toned(clap, tone);
            if let Some(sprite) = clap.sprite {
                candidates.push(format!("dsprite:{sprite}"));
            } else if !self
                .images
                .contains_key(&format!("emoji:{}", clap.surrogates))
            {
                self.request_emoji_image(clap.surrogates);
            }
        }
        for (key, url) in images {
            self.request_image(key, url);
        }
        if self.emoji_cells.ready {
            self.request_emoji_cells(candidates);
        }
    }

    /// Requests missing cells for the emoji picker's currently visible rows plus lookahead.
    pub(super) fn request_visible_picker_cells(&mut self) {
        let Some(range) = self.picker.as_ref().map(|picker| {
            let top = picker.list.logical_scroll_top();
            let measured_h = f32::from(picker.list.viewport_bounds().size.height);
            let viewport_h = if measured_h > 0. {
                measured_h
            } else {
                DEFAULT_LIST_VIEWPORT_HEIGHT
            };
            visible_row_range(
                &picker.rows,
                top.item_ix,
                f32::from(top.offset_in_item),
                viewport_h,
            )
        }) else {
            return;
        };
        self.request_picker_cells_in_range(range);
    }

    /// The default skin tone: the account's synced `textAndImages.diversitySurrogate`, else the one kept locally.
    pub(super) fn skin_tone(&self) -> u8 {
        resolve_tone(self.stores.diversity_surrogate(), self.skin_tone_fallback)
    }

    /// Picks a default skin tone: written to the account's settings, and kept locally for as long as they are not
    /// there (offline, or before READY).
    pub(super) fn set_skin_tone(&mut self, tone: u8) {
        self.skin_tone_fallback = tone;
        crate::storage::set("emoji.skin_tone", serde_json::json!(tone));
        let patch = self.stores.set_diversity_surrogate(tone_surrogate(tone));
        self.send_proto_patch(patch);
    }
}

#[derive(Clone, Debug)]
enum SectionIcon {
    Category(&'static str),
    Guild(Id),
    Pack {
        id: String,
        representative_emoji_id: Option<Id>,
    },
}

#[derive(Clone, Debug)]
struct Section {
    availability: Availability,
    key: String,
    label: String,
    icon: SectionIcon,
    items: Vec<Item>,
}

impl Section {
    fn is_unicode(&self) -> bool {
        matches!(self.icon, SectionIcon::Category(key) if CATEGORIES.iter().any(|(category, _, _)| key == *category))
    }
}

#[derive(Clone, Copy, Debug)]
enum Row {
    Heading(usize),
    Cells {
        section: usize,
        start: usize,
        last: bool,
    },
}

/// The expression picker's tabs (`navList_58b0l2`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Tab {
    Gifs,
    Stickers,
    MoreStickers,
    #[default]
    Emoji,
    Files,
}

pub(crate) struct Picker {
    // Left-edge drag: pointer origin, starting width and available space at the anchored right edge.
    resize: Option<(f32, f32, f32)>,
    pub(super) width: f32,
    columns: usize,
    pub target: Target,
    pub tab: Tab,
    sort: PickerSort,
    /// The window position the picker opens from: the composer's emoji button, or the hover bar's react button.
    pub anchor: Point<Pixels>,
    search: Entity<Editor>,
    _search_events: Subscription,
    sections: Vec<Section>,
    /// The unfiltered sections, which the category rail always lists.
    all: Vec<Section>,
    rows: Vec<Row>,
    list: ListState,
    collapsed: HashSet<String>,
    /// A position, not an emoji id. The same emoji may also be in Favorites and Frequently Used.
    hovered: Option<(usize, usize)>,
    rail: gpui::ScrollHandle,
    last_rail_section: std::cell::Cell<Option<usize>>,
    /// Super Reactions on: reactions go out as bursts (`type=1`).
    burst: bool,
    /// `2026-09-default-emojis`: showing the `"Nitro Emoji Packs"` catalog inside the picker (`eo`).
    pub(super) show_emoji_packs: bool,
    pub(super) expanded_pack_ids: HashSet<String>,
    /// Module 148361 (`EmojiPickerNitroUpsellOverlay`): inline Nitro upsell overlay inside the picker.
    pub(super) inline_nitro_upsell: Option<EmojiPickerUpsellType>,
}

/// Module 148361 (`t` priority order): analytics upsell kind for the inline emoji picker Nitro overlay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub(crate) enum EmojiPickerUpsellType {
    ReactionEmojiClicked,
    FloatingUpsell,
    TopServerEmojiClicked,
    NewlyAddedEmojiClicked,
    EmojiClicked,
}

/// Module 148361: resolves the inline emoji picker upsell analytics type in exact official priority.
#[allow(dead_code)]
pub(crate) fn classify_emoji_picker_upsell(
    is_reaction: bool,
    has_emoji: bool,
    is_top_guild_emoji: bool,
    is_newly_added_emoji: bool,
) -> EmojiPickerUpsellType {
    if is_reaction {
        EmojiPickerUpsellType::ReactionEmojiClicked
    } else if !has_emoji {
        EmojiPickerUpsellType::FloatingUpsell
    } else if is_top_guild_emoji {
        EmojiPickerUpsellType::TopServerEmojiClicked
    } else if is_newly_added_emoji {
        EmojiPickerUpsellType::NewlyAddedEmojiClicked
    } else {
        EmojiPickerUpsellType::EmojiClicked
    }
}

impl Picker {
    fn show_section(&mut self, section: usize) {
        let Some(row) = self
            .rows
            .iter()
            .position(|row| matches!(row, Row::Heading(index) if *index == section))
        else {
            return;
        };
        self.hovered = first_cell(&self.rows[row..]);
        self.list.scroll_to(ListOffset {
            item_ix: row,
            offset_in_item: px(0.),
        });
    }

    fn searching(&self) -> bool {
        self.sections
            .first()
            .is_some_and(|section| section.key == "search")
    }

    fn highlighted(&self) -> Option<&Item> {
        let (section, item) = self.hovered?;
        self.sections
            .get(section)?
            .visible_items(self.columns)
            .get(item)
    }

    fn reset_highlight(&mut self) {
        self.hovered = first_cell(&self.rows);
    }

    /// The search field's focus handle.
    pub(super) fn search_handle(&self, cx: &gpui::App) -> gpui::FocusHandle {
        self.search.read(cx).focus_handle(cx)
    }

    #[cfg(feature = "capture")]
    pub fn search(&self) -> Entity<Editor> {
        self.search.clone()
    }
}

fn first_cell(rows: &[Row]) -> Option<(usize, usize)> {
    rows.iter().find_map(|row| match *row {
        Row::Cells { section, start, .. } => Some((section, start)),
        Row::Heading(_) => None,
    })
}

/// Module 822123 accepts a bare name, a leading colon and a complete shortcode.
fn picker_query(text: &str) -> &str {
    let text = text.trim();
    let text = text.strip_prefix(':').unwrap_or(text);
    text.strip_suffix(':').unwrap_or(text).trim()
}

fn match_rank(name: &str, query: &str) -> Option<u8> {
    if name == query {
        Some(0)
    } else if name.starts_with(query) {
        Some(1)
    } else if name.contains(query) {
        Some(2)
    } else {
        None
    }
}

/// `Nu` in module 822123.
fn category_label(category: &str) -> &'static str {
    match category {
        "people" => "People",
        "nature" => "Nature",
        "food" => "Food",
        "activity" => "Activities",
        "travel" => "Travel",
        "objects" => "Objects",
        "symbols" => "Symbols",
        "flags" => "Flags",
        _ => "",
    }
}

fn category_icon(category: &str) -> &'static str {
    match category {
        "recent" => "picker_cat_recent",
        // `TrophyIcon`.
        "top_guild_emoji" => "inventory_trophy",
        // `StarIcon`.
        "favorites" => "clips_star",
        "people" => "picker_cat_people",
        "nature" => "picker_cat_nature",
        "food" => "picker_cat_food",
        "activity" => "picker_cat_activity",
        "travel" => "picker_cat_travel",
        "objects" => "picker_cat_objects",
        "symbols" => "picker_cat_symbols",
        _ => "picker_cat_flags",
    }
}

pub(super) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or_default()
}

fn unicode_matches(query: &str) -> impl Iterator<Item = (u8, u16)> + '_ {
    let end = CATEGORIES
        .last()
        .map_or(EMOJIS.len(), |(_, _, end)| usize::from(*end));
    EMOJIS[..end]
        .iter()
        .enumerate()
        .filter_map(move |(index, emoji)| {
            let rank = if emoji.surrogates == query {
                0
            } else {
                emoji
                    .names
                    .iter()
                    .filter_map(|name| match_rank(name, query))
                    .min()?
            };
            Some((rank, index as u16))
        })
}

fn rows_of(
    sections: &[Section],
    collapsed: &HashSet<String>,
    headings: bool,
    columns: usize,
) -> Vec<Row> {
    let mut rows = Vec::new();
    for (section, entry) in sections.iter().enumerate() {
        if entry.items.is_empty() {
            continue;
        }
        if headings {
            rows.push(Row::Heading(section));
        }
        if collapsed.contains(&entry.key) {
            continue;
        }
        let count = entry.grid_len(columns).div_ceil(columns);
        for chunk in 0..count {
            rows.push(Row::Cells {
                section,
                start: chunk * columns,
                last: chunk + 1 == count,
            });
        }
    }
    rows
}

/// Module 554375 `x`: what `favoriteEmojis` keeps of an emoji, its id when custom, else the name of its base emoji
/// (a skin tone variant counts as the emoji it varies).
pub(super) fn favorite_key(kind: &super::emoji_popout::Kind) -> Option<String> {
    match kind {
        super::emoji_popout::Kind::Custom { id, .. } => Some(id.to_string()),
        super::emoji_popout::Kind::Standard(surrogates) => {
            let bare = |text: &str| text.replace('\u{fe0f}', "");
            let wanted = bare(surrogates);
            let index = EMOJIS
                .iter()
                .position(|emoji| bare(emoji.surrogates) == wanted)?;
            let base = EMOJIS
                .iter()
                .find(|emoji| emoji.diversity_children.contains(&(index as u16)))
                .unwrap_or(&EMOJIS[index]);
            base.names.first().map(|name| (*name).to_owned())
        }
    }
}

/// The `favoriteEmojis` key of a picker emoji: a custom one's id, a unicode one's first name.
pub(super) fn item_favorite_key(item: &Item) -> String {
    match item {
        Item::Custom { id, .. } => id.to_string(),
        Item::Unicode(index) => EMOJIS[usize::from(*index)].names[0].to_owned(),
    }
}

/// Module 690521 `Ez` at 32: `getEmojiURL` (486020) asks the CDN for the size at the screen's scale, the first of
/// module 776231's sizes that holds it.
pub(super) fn emoji_image_link(id: Id, animated: bool, scale: f32) -> String {
    const SIZES: [u32; 31] = [
        16, 20, 22, 24, 28, 32, 40, 44, 48, 56, 60, 64, 80, 96, 100, 128, 160, 240, 256, 300, 320,
        480, 512, 600, 640, 1024, 1280, 1536, 2048, 3072, 4096,
    ];
    let wanted = 32. * scale.max(1.);
    let size = SIZES
        .iter()
        .copied()
        .find(|size| wanted <= *size as f32)
        .unwrap_or(4096);
    let animated = if animated { "&animated=true" } else { "" };
    format!("https://cdn.discordapp.com/emojis/{id}.webp?size={size}{animated}")
}

impl Root {
    /// `favoriteEmojis.emojis`: this session's list once it changed, else the account's settings as fetched.
    pub(super) fn favorite_emoji_keys(&self) -> Vec<String> {
        if let Some(list) = self.emoji_favorites.as_ref() {
            return list.clone();
        }
        self.fetched
            .get(FRECENCY_KEY)
            .and_then(|body| body["settings"].as_str())
            .map(dc_proto::frecency::favorite_emojis)
            .unwrap_or_default()
    }

    /// The Favorites section: the favourites this account can use, in their order.
    pub(super) fn favorite_emoji_items(&self) -> Vec<Item> {
        self.favorite_emoji_keys()
            .iter()
            .filter_map(|key| self.emoji_lookup(key))
            .collect()
    }

    /// Whether the menu's emoji is a favourite: `None` when this account cannot use it (no row then).
    pub(super) fn emoji_favorited(&self, key: &str) -> Option<bool> {
        self.emoji_lookup(key)?;
        Some(self.favorite_emoji_keys().iter().any(|known| known == key))
    }

    /// `V4` and `Sw` of module 554375: the emoji joins the favourites (250 at most) or leaves them; the list, without
    /// what no longer resolves, goes to the account's settings whole.
    pub(super) fn toggle_favorite_emoji(&mut self, key: &str) {
        if self.emoji_favorites.is_none() && !self.frecency_arrived() {
            return;
        }
        let mut list: Vec<String> = self
            .favorite_emoji_keys()
            .into_iter()
            .filter(|known| self.emoji_lookup(known).is_some())
            .collect();
        if let Some(at) = list.iter().position(|known| known == key) {
            list.remove(at);
        } else if list.len() < FAVORITES_MAX {
            list.push(key.to_owned());
        } else {
            // `V4`: at 250 the alert of module 579872 says so and nothing changes.
            FAVORITES_FULL.store(true, std::sync::atomic::Ordering::Relaxed);
            return;
        }
        if !crate::storage::settings_writes_blocked() {
            let patch = dc_proto::frecency::favorite_emojis_patch(&list);
            let _ = self.requests.send(Request::Rest {
                key: None,
                method: reqwest::Method::PATCH,
                route: "/users/@me/settings-proto/2".to_owned(),
                body: Some(serde_json::json!({"settings": patch})),
            });
        }
        self.emoji_favorites = Some(list);
    }

    /// Reorders two favorite emojis when DragFavoriteEmotes drops `from_key` onto `to_key`.
    pub(super) fn reorder_favorite_emoji(
        &mut self,
        from_key: &str,
        to_key: &str,
        cx: &mut Context<Self>,
    ) {
        if self.emoji_favorites.is_none() && !self.frecency_arrived() {
            return;
        }
        let current: Vec<String> = self
            .favorite_emoji_keys()
            .into_iter()
            .filter(|known| self.emoji_lookup(known).is_some())
            .collect();
        let Some(reordered) =
            super::plugin_hooks::drag_favorite_emotes::apply_reorder(current, from_key, to_key)
        else {
            return;
        };
        if !crate::storage::settings_writes_blocked() {
            let patch = dc_proto::frecency::favorite_emojis_patch(&reordered);
            let _ = self.requests.send(Request::Rest {
                key: None,
                method: reqwest::Method::PATCH,
                route: "/users/@me/settings-proto/2".to_owned(),
                body: Some(serde_json::json!({"settings": patch})),
            });
        }
        self.emoji_favorites = Some(reordered);
        self.refresh_open_picker(cx);
        cx.notify();
    }

    pub(super) fn emoji_lookup(&self, key: &str) -> Option<Item> {
        if let Ok(id) = key.parse::<u64>() {
            if let Some(emoji) = self
                .stores
                .guilds
                .iter()
                .flat_map(|guild| &guild.emojis)
                .find(|emoji| emoji.id == id && emoji.available)
            {
                return Some(Item::Custom {
                    id,
                    name: emoji.name.clone(),
                    animated: emoji.animated,
                });
            }
            if nitro_packs::experiment_enabled(self)
                && let Some(emoji) = self
                    .resolved_emoji_packs()
                    .emoji(key)
                    .filter(|emoji| emoji.available)
            {
                return nitro_packs::pack_item(emoji);
            }
        }
        let index = dc_tokens::emoji_data::NAMES
            .binary_search_by(|(name, _)| (*name).cmp(key))
            .ok()?;
        Some(Item::Unicode(dc_tokens::emoji_data::NAMES[index].1))
    }

    /// `eA.frequently`: emoji picker uses, with this session's on top.
    pub(super) fn frequent_emoji(&self) -> Vec<Item> {
        let frecency = self.emoji_frecency();
        frecency
            .frequently(now_ms(), |key| self.emoji_lookup(key).is_some())
            .iter()
            .filter_map(|key| self.emoji_lookup(key))
            .collect()
    }

    /// The emoji frecency: the account's stored history, or the defaults, with this session's uses on top.
    pub(super) fn emoji_frecency(&self) -> Frecency {
        let mut frecency = Frecency::new(Kind::Emoji);
        let stored = self
            .fetched
            .get(FRECENCY_KEY)
            .and_then(|body| body["settings"].as_str())
            .map(|settings| {
                dc_proto::frecency::emoji_map(settings, dc_proto::frecency::EMOJI_FRECENCY)
            })
            .unwrap_or_default();
        let now = now_ms();
        if stored.is_empty() {
            for name in DEFAULT_EMOJI {
                frecency.track(name, now);
            }
        } else {
            frecency.overwrite(
                stored
                    .into_iter()
                    .map(|(key, item)| {
                        (
                            key,
                            Usage {
                                total_uses: item.total_uses,
                                recent_uses: item.recent_uses,
                            },
                        )
                    })
                    .collect(),
            );
        }
        for (name, at) in &self.emoji_used {
            frecency.track(name, *at);
        }
        frecency
    }

    fn picker_sections(&self, query: &str) -> Vec<Section> {
        let target = self
            .picker
            .as_ref()
            .map_or(Target::Composer, |picker| picker.target);
        let sort = self
            .picker
            .as_ref()
            .map_or(PickerSort::Default, |picker| picker.sort);
        let mut sections = self.picker_sections_for(target, query, sort);
        if let Some(picker) = &self.picker
            && picker_query(query).is_empty()
        {
            let expanded: HashSet<_> = picker
                .all
                .iter()
                .filter(|s| s.availability == Availability::Preview { expanded: true })
                .map(|s| &s.key)
                .collect();
            for section in &mut sections {
                if let Availability::Preview { expanded: open } = &mut section.availability {
                    *open = expanded.contains(&section.key);
                }
            }
        }
        sections
    }

    fn picker_guild(&self, target: Target) -> Option<Id> {
        match target {
            Target::Reaction { channel, .. } => self.guild_of_channel(channel),
            Target::InventoryReply(_) | Target::StatusEmoji | Target::GiftConfetti => None,
            Target::SoundEmoji
            | Target::StickerEmoji
            | Target::OnboardingEmoji
            | Target::ReasonEmoji(_)
            | Target::Trait(_) => self
                .server_settings
                .as_ref()
                .map(|open| open.guild)
                .or(self.guild),
            _ => self.guild,
        }
    }

    fn picker_sections_for(&self, target: Target, query: &str, sort: PickerSort) -> Vec<Section> {
        let query = picker_query(query);
        let active = self.picker_guild(target);
        // Module 822123 walks flattened server folders, moving the current server to the front.
        let mut ids = self.guild_ids();
        if let Some(index) = ids.iter().position(|id| Some(*id) == active) {
            ids[..=index].rotate_right(1);
        }
        let external = nitro_packs::intention_allows_packs(target);
        let guilds = ids
            .iter()
            .copied()
            .filter(|id| external || Some(*id) == active)
            .filter_map(|id| self.stores.guild(id));
        let declutter_emoji = super::plugin_hooks::declutter::hides_unavailable_emoji_picker();
        let packs_enabled = nitro_packs::experiment_enabled(self)
            && nitro_packs::intention_allows_packs(target)
            && (!declutter_emoji || self.stores.account.premium_type.is_some_and(|p| p > 0));
        let pack_store = packs_enabled.then(|| self.resolved_emoji_packs());
        let locked = self.picker_locks(target, pack_store.as_ref());
        let is_locked = |item: &Item| {
            matches!(item,
            Item::Custom { id, animated, .. } if locked(*id, *animated))
        };
        let custom_allowed = |emoji: &dc_state::GuildEmoji| {
            emoji.available
                && super::plugin_hooks::whitelisted_emojis::allows_custom_emoji(emoji.id)
                && (!declutter_emoji || !locked(emoji.id, emoji.animated))
        };
        let custom = |emoji: &dc_state::GuildEmoji| Item::Custom {
            id: emoji.id,
            name: emoji.name.clone(),
            animated: emoji.animated,
        };
        if !query.is_empty() {
            let lowered = query.to_lowercase().replace(' ', "_");
            let mut seen = HashSet::new();
            let mut ranked = Vec::new();
            for emoji in guilds.flat_map(|guild| &guild.emojis) {
                if let Some(rank) = match_rank(&emoji.name.to_lowercase(), &lowered)
                    && custom_allowed(emoji)
                    && seen.insert(emoji.id)
                {
                    ranked.push((rank, custom(emoji)));
                }
            }
            if let Some(store) = pack_store.as_ref() {
                for emoji in store.indexable_pack_emojis(true) {
                    if let Some(rank) = match_rank(&emoji.name.to_lowercase(), &lowered)
                        && let Some(item @ Item::Custom { id, .. }) = nitro_packs::pack_item(emoji)
                        && super::plugin_hooks::whitelisted_emojis::allows_custom_emoji(id)
                        && seen.insert(id)
                    {
                        ranked.push((rank, item));
                    }
                }
            }
            for (rank, index) in unicode_matches(&lowered) {
                let e = &EMOJIS[usize::from(index)];
                if super::plugin_hooks::whitelisted_emojis::allows_unicode_emoji(
                    e.surrogates,
                    e.names[0],
                ) {
                    ranked.push((rank, Item::Unicode(index)));
                }
            }
            // A substring from another server must not steal Enter from an exact name.
            ranked.sort_by_key(|(rank, _)| *rank);
            let mut results = Section {
                availability: Default::default(),
                key: "search".to_owned(),
                label: String::new(),
                icon: SectionIcon::Category("recent"),
                items: ranked.into_iter().map(|(_, item)| item).collect(),
            };
            if target.checks_locks() {
                results.partition(is_locked, false);
            }
            return vec![results];
        }
        let item_allowed = |item: &Item| -> bool {
            match item {
                Item::Custom { id, animated, .. } => {
                    (external
                        || active
                            .and_then(|id| self.stores.guild(id))
                            .is_some_and(|g| g.has_emoji(*id)))
                        && super::plugin_hooks::whitelisted_emojis::allows_custom_emoji(*id)
                        && (!declutter_emoji || !locked(*id, *animated))
                }
                Item::Unicode(index) => {
                    let e = &EMOJIS[usize::from(*index)];
                    super::plugin_hooks::whitelisted_emojis::allows_unicode_emoji(
                        e.surrogates,
                        e.names[0],
                    )
                }
            }
        };
        // `EmojiStore.categories`: Favorites (when there are any), then Frequently Used, the servers, the unicode
        // categories.
        let mut sections = Vec::new();
        // `TOP_GUILD_EMOJI` comes first (module 121681's category order), for a picker that belongs to a server and
        // not for reactions (module 316884).
        if !matches!(target, Target::Reaction { .. })
            && let Some(guild) = self.picker_guild(target)
        {
            let items: Vec<Item> = self
                .top_guild_emoji(guild)
                .into_iter()
                .filter(|item| item_allowed(item))
                .collect();
            if !items.is_empty() {
                let name = self
                    .stores
                    .guilds
                    .iter()
                    .find(|g| g.id == guild)
                    .map(|g| g.name.clone())
                    .unwrap_or_default();
                sections.push(Section {
                    availability: Default::default(),
                    key: "top_guild_emoji".to_owned(),
                    label: format!("Top Emoji in {name}"),
                    icon: SectionIcon::Category("top_guild_emoji"),
                    items,
                });
            }
        }
        let favorites: Vec<Item> = self
            .favorite_emoji_items()
            .into_iter()
            .filter(|item| item_allowed(item))
            .collect();
        if !favorites.is_empty() {
            sections.push(Section {
                availability: Default::default(),
                key: "favorites".to_owned(),
                label: dc_intl::t("y3LQCG").to_owned(),
                icon: SectionIcon::Category("favorites"),
                items: favorites,
            });
        }
        let recent = if matches!(target, Target::Reaction { .. }) {
            self.frequent_reactions()
                .iter()
                .filter_map(|key| self.emoji_lookup(key))
                .collect()
        } else {
            self.frequent_emoji()
        };
        let frequent: Vec<Item> = recent
            .into_iter()
            .filter(|item| item_allowed(item))
            .collect();
        if !frequent.is_empty() {
            sections.push(Section {
                availability: Default::default(),
                key: "recent".to_owned(),
                label: dc_intl::t("5TvaSm").to_owned(),
                icon: SectionIcon::Category("recent"),
                items: frequent,
            });
        }
        if let Some(store) = pack_store.as_ref() {
            sections.extend(nitro_packs::pinned_pack_sections(store));
        }
        for guild in guilds {
            let mut items: Vec<_> = guild
                .emojis
                .iter()
                .filter(|emoji| custom_allowed(emoji))
                .map(custom)
                .collect();
            items.sort_by(|left, right| left.name().cmp(right.name()));
            if !items.is_empty() {
                sections.push(Section {
                    availability: Default::default(),
                    key: format!("guild:{}", guild.id),
                    label: guild.name.clone(),
                    icon: SectionIcon::Guild(guild.id),
                    items,
                });
            }
        }
        for (category, start, end) in CATEGORIES {
            let items: Vec<Item> = (*start..*end)
                .map(Item::Unicode)
                .filter(|item| item_allowed(item))
                .collect();
            if !items.is_empty() {
                sections.push(Section {
                    availability: Default::default(),
                    key: (*category).to_owned(),
                    label: dc_intl::tr(category_label(category)).to_owned(),
                    icon: SectionIcon::Category(category),
                    items,
                });
            }
        }
        self.sort_picker_sections(&mut sections, target, sort);
        if target.checks_locks() {
            let preview = !self
                .account_premium()
                .has(dc_state::premium::Feature::EmojisEverywhere);
            for section in &mut sections {
                if !section.is_unicode() {
                    section.partition(is_locked, preview);
                }
            }
        }
        sections
    }

    pub(super) fn open_picker(
        &mut self,
        target: Target,
        anchor: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Flush the old channel's popouts before opening a picker on the new one. If the
        // change and the click shared a frame, the next render used to dismiss both.
        self.dismiss_layers_on_navigation(cx);
        if self
            .picker
            .as_ref()
            .is_some_and(|open| open.target == target)
        {
            self.picker = None;
            cx.notify();
            return;
        }
        self.ensure_emoji_sheet();
        // Module 347209 asks when the pointer enters the emoji button; the picker opening is the moment this client
        // knows of for every target.
        if !matches!(target, Target::Reaction { .. })
            && let Some(guild) = self.picker_guild(target)
        {
            self.top_emoji_fetch(guild);
        }
        let search = cx.new(|cx| {
            let mut editor = Editor::new(editor_style(), cx);
            editor.set_reports_all_edits(true);
            editor.set_placeholder(
                match target {
                    Target::Composer
                    | Target::ForwardNote
                    | Target::Field
                    | Target::Trait(_)
                    | Target::StatusEmoji
                    | Target::SoundEmoji
                    | Target::StickerEmoji
                    | Target::OnboardingEmoji
                    | Target::GiftConfetti
                    | Target::ForumTagEmoji
                    | Target::ReasonEmoji(_)
                    | Target::PollAnswer(_) => dc_intl::t("KgK5qg"),
                    Target::Reaction { .. } | Target::InventoryReply(_) => dc_intl::t("6any2A"),
                }
                .to_owned(),
            );
            editor
        });
        let events = cx.subscribe(&search, |this, editor, event: &EditorEvent, cx| {
            match event {
                EditorEvent::Edited => {
                    let query = editor.read(cx).text().to_owned();
                    this.refresh_picker(&query);
                }
                // Enter picks the first result.
                EditorEvent::Submit(_) => {
                    // The highlighted cell, which the arrows and the pointer move (118057); the first result
                    // until one is.
                    if let Some(picker) = this.picker.as_mut() {
                        if let Some((section, _)) = picker.highlighted_preview() {
                            picker.toggle_preview(section);
                        } else if let Some(item) = picker.highlighted().cloned() {
                            this.choose_emoji(item, false, cx);
                        }
                    }
                }
                EditorEvent::Cancel => this.picker = None,
            }
            cx.notify();
        });
        if nitro_packs::experiment_enabled(self) && nitro_packs::intention_allows_packs(target) {
            self.ensure_emoji_packs();
        } else {
            self.sync_emoji_packs();
        }
        let sort = if matches!(target, Target::Composer | Target::Reaction { .. }) {
            PickerSort::stored()
        } else {
            PickerSort::Default
        };
        let sections = self.picker_sections_for(target, "", sort);
        let collapsed = HashSet::new();
        let rows = rows_of(&sections, &collapsed, true, COLUMNS);
        let list = ListState::new(rows.len(), ListAlignment::Top, px(400.));
        {
            let weak = cx.weak_entity();
            list.set_scroll_handler(move |event, _, cx| {
                let range = event
                    .visible_range
                    .start
                    .saturating_sub(CELL_LOOKAHEAD_BEFORE)
                    ..event.visible_range.end.saturating_add(CELL_LOOKAHEAD_AFTER);
                weak.update(cx, |this, _| {
                    this.request_picker_cells_in_range(range);
                })
                .ok();
            });
        }
        let hovered = first_cell(&rows);
        // Not in the pinned client: SuperReactionTweaks' `superReactByDefault` (`plugin_hooks/super_reaction_tweaks.rs`).
        let burst = matches!(target, Target::Reaction { .. }) && self.super_react_by_default();
        self.picker = Some(Picker {
            resize: None,
            width: PICKER_WIDTH,
            columns: COLUMNS,
            target,
            tab: Tab::Emoji,
            sort,
            anchor,
            search: search.clone(),
            _search_events: events,
            all: sections.clone(),
            sections,
            rows,
            list,
            collapsed,
            hovered,
            rail: gpui::ScrollHandle::new(),
            last_rail_section: std::cell::Cell::new(None),
            burst,
            show_emoji_packs: false,
            expanded_pack_ids: HashSet::new(),
            inline_nitro_upsell: None,
        });
        window.focus(&search.read(cx).focus_handle(cx), cx);
        cx.notify();
    }

    /// The composer's GIF and sticker buttons, and the tab bar: open the picker on `tab`, or close it when that tab
    /// is already showing.
    pub(super) fn open_picker_tab(
        &mut self,
        tab: Tab,
        anchor: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(picker) = self.picker.as_ref()
            && picker.target == Target::Composer
        {
            if picker.tab == tab {
                self.picker = None;
                cx.notify();
            } else {
                self.set_picker_tab(tab, window, cx);
            }
            return;
        }
        self.open_picker(Target::Composer, anchor, window, cx);
        self.set_picker_tab(tab, window, cx);
    }

    pub(super) fn set_picker_tab(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(picker) = self.picker.as_mut() {
            picker.tab = tab;
        }
        match tab {
            Tab::Gifs => self.ensure_gifs(window, cx),
            Tab::Stickers => self.ensure_stickers(window, cx),
            Tab::MoreStickers => self.more_stickers_ensure_images(),
            Tab::Files => self.favorite_anything_ensure_images(),
            Tab::Emoji => {
                self.ensure_emoji_sheet();
                self.request_visible_picker_cells();
                if let Some(picker) = self.picker.as_ref() {
                    window.focus(&picker.search.read(cx).focus_handle(cx), cx);
                }
            }
        }
        cx.notify();
    }

    /// The open picker's sections again, for its current search (after a favourite changed).
    pub(super) fn refresh_open_picker(&mut self, cx: &gpui::App) {
        let Some(picker) = self.picker.as_ref() else {
            return;
        };
        let anchor = picker.anchor_in_grid();
        let query = picker.search.read(cx).text().to_owned();
        self.refresh_picker(&query);
        if let Some(picker) = self.picker.as_mut() {
            picker.restore_grid(anchor);
        }
        if !picker_query(&query).is_empty() {
            // The rail lists the unfiltered sections, which gained or lost Favorites.
            let all = self.picker_sections("");
            if let Some(picker) = self.picker.as_mut() {
                picker.all = all;
            }
        }
    }

    fn refresh_picker(&mut self, query: &str) {
        let sections = self.picker_sections(query);
        let Some(picker) = self.picker.as_mut() else {
            return;
        };
        let headings = picker_query(query).is_empty();
        picker.rows = rows_of(&sections, &picker.collapsed, headings, picker.columns);
        picker.reset_highlight();
        if headings {
            picker.all.clone_from(&sections);
        }
        picker.sections = sections;
        picker.list.reset(picker.rows.len());
    }

    fn toggle_section(&mut self, key: &str) {
        let Some(picker) = self.picker.as_mut() else {
            return;
        };
        if !picker.collapsed.remove(key) {
            picker.collapsed.insert(key.to_owned());
        }
        let top = picker.list.logical_scroll_top();
        picker.rows = rows_of(&picker.sections, &picker.collapsed, true, picker.columns);
        picker.list.reset(picker.rows.len());
        // Collapsing a heading must not jump back to the beginning of a long server list.
        if let Some(section) = picker.sections.iter().position(|entry| entry.key == key)
            && let Some(row) = picker
                .rows
                .iter()
                .position(|row| matches!(row, Row::Heading(ix) if *ix == section))
        {
            picker.hovered = first_cell(&picker.rows[row..]);
            picker.list.scroll_to(if top.item_ix < row {
                top
            } else {
                ListOffset {
                    item_ix: row,
                    offset_in_item: px(0.),
                }
            });
        }
    }

    fn jump_to_section(&mut self, section: usize, cx: &mut Context<Self>) {
        let searching = self
            .picker
            .as_ref()
            .is_some_and(|picker| !picker.search.read(cx).text().is_empty());
        if searching {
            // A category clears the search, as the rail lists the full picker.
            if let Some(search) = self.picker.as_ref().map(|picker| picker.search.clone()) {
                search.update(cx, |editor, _| editor.set_text(""));
            }
            self.refresh_picker("");
        }
        let Some(picker) = self.picker.as_mut() else {
            return;
        };
        if let Some(entry) = picker.sections.get(section)
            && picker.collapsed.remove(&entry.key)
        {
            picker.rows = rows_of(&picker.sections, &picker.collapsed, true, picker.columns);
            picker.list.reset(picker.rows.len());
        }
        picker.show_section(section);
    }

    /// A click on an emoji: into the composer, or onto the message. Shift keeps the picker open.
    fn choose_emoji(&mut self, item: Item, keep_open: bool, cx: &mut Context<Self>) {
        let Some((target, burst)) = self
            .picker
            .as_ref()
            .map(|picker| (picker.target, picker.burst))
        else {
            return;
        };
        let (text, reaction) = match &item {
            Item::Unicode(index) => {
                let surrogates = toned(&EMOJIS[usize::from(*index)], self.skin_tone()).surrogates;
                (surrogates.to_owned(), surrogates.to_owned())
            }
            Item::Custom { id, name, animated } => (
                format!("<{}:{name}:{id}>", if *animated { "a" } else { "" }),
                format!("{name}:{id}"),
            ),
        };
        // Module 148361 (`EmojiPickerNitroUpsellOverlay`): locked custom/animated emojis show the
        // inline bottom-anchored Nitro pink-gradient overlay inside the picker instead of closing it.
        if target.checks_locks()
            && let Item::Custom { id, animated, .. } = &item
            && self.picker_item_locked(*id, *animated)
        {
            let is_reaction = matches!(target, Target::Reaction { .. });
            if let Some(p) = self.picker.as_mut() {
                p.inline_nitro_upsell = Some(classify_emoji_picker_upsell(
                    is_reaction,
                    true,
                    false,
                    false,
                ));
            }
            cx.notify();
            return;
        }
        let usage_key = match &item {
            Item::Unicode(_) => item.name().to_owned(),
            Item::Custom { id, .. } => id.to_string(),
        };
        match target {
            Target::InventoryReply(entry) => {
                self.send_inventory_reply(entry, text.clone(), false, cx)
            }
            Target::Composer => {
                self.emoji_used.push((usage_key, now_ms()));
                self.composer
                    .update(cx, |editor, cx| editor.insert(&text, cx));
            }
            Target::ForwardNote => {
                self.emoji_used.push((usage_key, now_ms()));
                if let Some(note) = self.forward.as_ref().map(super::forward::Forward::note) {
                    note.update(cx, |editor, cx| editor.insert(&text, cx));
                }
            }
            Target::Field => {
                self.emoji_used.push((usage_key, now_ms()));
                if let Some(editor) = self.picker_field.clone() {
                    editor.update(cx, |editor, cx| editor.insert(&text, cx));
                }
            }
            Target::SoundEmoji => {
                self.emoji_used.push((usage_key, now_ms()));
                match &item {
                    // A unicode emoji goes by its characters here (module 122998's `emojiName`).
                    Item::Unicode(_) => self.set_sound_emoji(None, reaction.clone(), cx),
                    Item::Custom { id, name, .. } => {
                        self.set_sound_emoji(Some(id.to_string()), name.clone(), cx)
                    }
                }
            }
            Target::StatusEmoji => {
                self.emoji_used.push((usage_key, now_ms()));
                let emoji = match &item {
                    Item::Unicode(_) => super::status_menu::StatusEmoji {
                        id: 0,
                        name: reaction.clone(),
                        animated: false,
                    },
                    Item::Custom { id, name, animated } => super::status_menu::StatusEmoji {
                        id: *id,
                        name: name.clone(),
                        animated: *animated,
                    },
                };
                self.set_status_emoji(emoji, cx);
            }
            Target::OnboardingEmoji => {
                self.emoji_used.push((usage_key, now_ms()));
                match &item {
                    Item::Unicode(_) => {
                        self.set_onboarding_emoji(None, Some(reaction.clone()), false, cx)
                    }
                    Item::Custom { id, name, animated } => self.set_onboarding_emoji(
                        Some(id.to_string()),
                        Some(name.clone()),
                        *animated,
                        cx,
                    ),
                }
            }
            Target::ForumTagEmoji => {
                self.emoji_used.push((usage_key, now_ms()));
                match &item {
                    Item::Unicode(_) => self.set_forum_tag_emoji(None, Some(reaction.clone()), cx),
                    Item::Custom { id, name, .. } => {
                        self.set_forum_tag_emoji(Some(id.to_string()), Some(name.clone()), cx)
                    }
                }
            }
            Target::ReasonEmoji(index) => {
                self.emoji_used.push((usage_key, now_ms()));
                // The listing keeps a reason's emoji by its characters; a custom emoji cannot be one.
                if let Item::Unicode(_) = &item {
                    self.landing_set_reason_emoji(usize::from(index), Some(reaction.clone()), cx);
                }
            }
            Target::PollAnswer(index) => {
                self.emoji_used.push((usage_key, now_ms()));
                let emoji = match &item {
                    Item::Unicode(_) => super::composer_plus::PollEmoji {
                        id: None,
                        name: reaction.clone(),
                        animated: false,
                    },
                    Item::Custom { id, name, animated } => super::composer_plus::PollEmoji {
                        id: Some(*id),
                        name: name.clone(),
                        animated: *animated,
                    },
                };
                self.set_poll_answer_emoji(index, Some(emoji), cx);
            }
            Target::StickerEmoji => {
                self.emoji_used.push((usage_key, now_ms()));
                match &item {
                    // Module 759886 keeps a unicode emoji by its characters, a custom one by id and name.
                    Item::Unicode(_) => self.set_sticker_emoji(None, Some(reaction.clone()), cx),
                    Item::Custom { id, name, .. } => {
                        self.set_sticker_emoji(Some(id.to_string()), Some(name.clone()), cx)
                    }
                }
            }
            Target::Trait(index) => {
                self.emoji_used.push((usage_key, now_ms()));
                let emoji = match &item {
                    Item::Unicode(index) => super::server_settings::TraitEmoji {
                        id: None,
                        name: Some(EMOJIS[usize::from(*index)].names[0].to_owned()),
                        animated: false,
                    },
                    Item::Custom { id, name, animated } => super::server_settings::TraitEmoji {
                        id: Some(id.to_string()),
                        name: Some(name.clone()),
                        animated: *animated,
                    },
                };
                self.set_trait_emoji(usize::from(index), emoji, cx);
            }
            Target::GiftConfetti => {
                // Module 354972 keeps the emoji (its characters or its custom id) and shows the name with its
                // underscores as spaces.
                self.emoji_used.push((usage_key, now_ms()));
                let (glyph, name, id) = match &item {
                    Item::Unicode(index) => (
                        Some(reaction.clone()),
                        EMOJIS[usize::from(*index)].names[0].to_owned(),
                        None,
                    ),
                    Item::Custom { id, name, .. } => (None, name.clone(), Some(*id)),
                };
                self.set_gift_confetti(glyph, name, id);
            }
            Target::Reaction { channel, message } => {
                self.reactions_used.push((usage_key, now_ms()));
                self.send_and_apply_reaction(
                    channel,
                    message,
                    super::menu::ReactionOp {
                        emoji: reaction,
                        add: true,
                        location: "Message Reaction Picker",
                        burst,
                    },
                    cx,
                );
            }
        }
        if !keep_open {
            self.picker = None;
        }
        if refocus_composer_after_emoji(target, keep_open) {
            self.keys.pending_composer_focus = true;
        }
        cx.notify();
    }

    fn picker_guild_icon(&self, id: Id, name: &str, size: f32) -> AnyElement {
        let picture = self.images.get(&format!("guild:{id}")).cloned();
        let base = div()
            .size(px(size))
            .flex_none()
            .rounded(px(4.))
            .overflow_hidden();
        if let Some(picture) = picture {
            return base.child(img(picture).size(px(size))).into_any_element();
        }
        let acronym: String = dc_state::Guild::acronym_of(name).chars().take(3).collect();
        let font = super::channel_guild_icon::acronym_size(acronym.chars().count()) * size / 24.;
        base.bg(color("--background-base-low"))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(font))
            .line_height(px(size))
            .font_weight(FontWeight(600.))
            .text_color(color("--text-default"))
            .child(acronym)
            .into_any_element()
    }

    fn picker_heading(&self, section: usize, sticky: bool, cx: &mut Context<Self>) -> AnyElement {
        let Some(picker) = self.picker.as_ref() else {
            return div().into_any_element();
        };
        let entry = &picker.sections[section];
        let collapsed = picker.collapsed.contains(&entry.key);
        let key = entry.key.clone();
        let sticky_tag = if sticky { "sticky" } else { "row" };
        let pack_remove = match &entry.icon {
            SectionIcon::Pack { id, .. } => {
                let pack_id = id.clone();
                Some(
                    div()
                        .id(SharedString::from(format!(
                            "picker-pack-remove-{section}-{sticky_tag}"
                        )))
                        .px(px(8.))
                        .h(px(22.))
                        .rounded(px(6.))
                        .bg(color("--control-secondary-background-default"))
                        .border_1()
                        .border_color(color("--control-secondary-border-default"))
                        .hover(|style| style.bg(color("--control-secondary-background-hover")))
                        .flex()
                        .items_center()
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .font_weight(FontWeight(500.))
                        .text_color(color("--control-secondary-text-default"))
                        .cursor_pointer()
                        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.toggle_pin_emoji_pack(&pack_id, false, window, cx);
                        }))
                        .child(dc_intl::t("2zxYCx")),
                )
            }
            _ => None,
        };
        let icon_element = match &entry.icon {
            SectionIcon::Category(category) => svg()
                .path(format!("icons/{}.svg", category_icon(category)))
                .size(px(16.))
                .flex_none()
                .text_color(color("--text-default"))
                .into_any_element(),
            SectionIcon::Guild(guild) => self.picker_guild_icon(*guild, &entry.label, 16.),
            SectionIcon::Pack { .. } => svg()
                .path("icons/nitro_wheel.svg")
                .size(px(16.))
                .flex_none()
                .text_color(color("--text-default"))
                .into_any_element(),
        };
        div()
            .id(SharedString::from(format!(
                "picker-heading-{section}-{sticky_tag}"
            )))
            .h(px(HEADING))
            .w_full()
            .pl(px(8.))
            .pr(px(4.))
            .bg(super::settings::client_theme::solid(
                "--background-surface-high",
            ))
            .flex()
            .items_center()
            .justify_between()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.toggle_section(&key);
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .min_w(px(0.))
                    .text_color(color("--text-default"))
                    .child(icon_element)
                    .child(
                        div()
                            .ml(px(4.))
                            .text_size(px(14.))
                            .line_height(px(18.))
                            .font_weight(FontWeight(600.))
                            .min_w(px(0.))
                            .truncate()
                            .child(entry.label.clone()),
                    )
                    .child(
                        svg()
                            .path("icons/picker_collapse.svg")
                            .size(px(16.))
                            .flex_none()
                            .ml(px(4.))
                            .text_color(color("--text-default"))
                            .when(collapsed, |this| {
                                this.with_transformation(gpui::Transformation::rotate(
                                    gpui::radians(std::f32::consts::FRAC_PI_2),
                                ))
                            }),
                    ),
            )
            .children(pack_remove)
            .into_any_element()
    }

    fn picker_row(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(picker) = self.picker.as_ref() else {
            return div().into_any_element();
        };
        match picker.rows.get(index).copied() {
            Some(Row::Heading(section)) => self.picker_heading(section, false, cx),
            Some(Row::Cells {
                section,
                start,
                last,
            }) => {
                let is_favorites = picker
                    .sections
                    .get(section)
                    .is_some_and(|s| s.key == "favorites");
                let drag_favorites =
                    is_favorites && super::plugin_hooks::drag_favorite_emotes::on();
                let items = picker.sections[section].visible_items(picker.columns);
                let end = (start + picker.columns).min(items.len());
                div()
                    .h(px(CELL + if last { SECTION_GAP } else { 0. }))
                    .pl(px(8.))
                    .flex()
                    .items_start()
                    .children(items[start..end].iter().enumerate().map(|(offset, item)| {
                        let position = (section, start + offset);
                        let selected = picker.hovered == Some(position);
                        let picture = self.images.get(&item.image_key(self.skin_tone())).cloned();
                        let chosen = item.clone();
                        let menu_item = item.clone();
                        let fav_key = drag_favorites.then(|| item_favorite_key(item));
                        let locked = picker.sections[section].locked(start + offset);
                        div()
                            .id(SharedString::from(format!("picker-cell-{index}-{offset}")))
                            .relative()
                            .size(px(CELL))
                            .p(px(4.))
                            .rounded(px(4.))
                            .cursor_pointer()
                            .when(selected, |this| {
                                this.debug_selector(|| "picker-highlighted-cell".into())
                                    .bg(color("--interactive-background-selected"))
                            })
                            .when_some(fav_key, |this, key| {
                                use super::plugin_hooks::drag_favorite_emotes::{
                                    DraggedFavoriteEmote, FavoriteEmoteDragGhost,
                                };
                                let drop_key = key.clone();
                                let drag = DraggedFavoriteEmote {
                                    key: key.clone(),
                                    label: key,
                                };
                                this.on_drag(drag, |drag, _, _, cx| {
                                    cx.new(|_| FavoriteEmoteDragGhost {
                                        label: drag.label.clone(),
                                    })
                                })
                                .drag_over::<DraggedFavoriteEmote>(|style, _, _, _| {
                                    style.bg(color("--background-mod-strong"))
                                })
                                .on_drop(cx.listener(
                                    move |this, dragged: &DraggedFavoriteEmote, _, cx| {
                                        this.reorder_favorite_emoji(&dragged.key, &drop_key, cx);
                                    },
                                ))
                            })
                            .on_hover(cx.listener(move |this, inside: &bool, _, cx| {
                                if *inside && let Some(picker) = this.picker.as_mut() {
                                    picker.hovered = Some(position);
                                    cx.notify();
                                }
                            }))
                            .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                                if event.modifiers().alt {
                                    this.toggle_favorite_emoji(&item_favorite_key(&chosen));
                                    this.refresh_open_picker(cx);
                                    cx.notify();
                                } else {
                                    this.choose_emoji(chosen.clone(), event.modifiers().shift, cx);
                                }
                            }))
                            // `expression-picker` (module 233503) under a right press.
                            .on_mouse_up(
                                gpui::MouseButton::Right,
                                cx.listener(move |this, event: &gpui::MouseUpEvent, _, cx| {
                                    this.context.picker_emoji = Some(menu_item.clone());
                                    this.open_context_menu(
                                        super::context_menu::Target::PickerEmoji,
                                        event.position,
                                        cx,
                                    );
                                    cx.stop_propagation();
                                }),
                            )
                            .children(picture.map(|picture| {
                                let art = img(picture)
                                    .size(px(40.))
                                    .when(locked, |img| img.opacity(0.45));
                                // An animated emoji plays under the pointer only (module 565645: hover or
                                // interaction); the renderer advances the frames of an identified image.
                                if selected {
                                    art.id(SharedString::from(format!(
                                        "picker-art-{index}-{offset}"
                                    )))
                                    .into_any_element()
                                } else {
                                    art.into_any_element()
                                }
                            }))
                            .when(locked, |this| {
                                this.child(
                                    div()
                                        .absolute()
                                        .right(px(2.))
                                        .bottom(px(2.))
                                        .size(px(16.))
                                        .rounded_full()
                                        .bg(color("--background-base-lowest"))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            svg()
                                                .path("icons/sticker_tier_lock.svg")
                                                .size(px(10.))
                                                .text_color(color("--text-muted")),
                                        ),
                                )
                            })
                    }))
                    .when(last, |row| {
                        row.when_some(
                            picker.sections[section].preview_expanded(picker.columns),
                            |row, expanded| {
                                row.child(self.picker_preview_button(
                                    section,
                                    items.len(),
                                    expanded,
                                    cx,
                                ))
                            },
                        )
                    })
                    .into_any_element()
            }
            None => div().into_any_element(),
        }
    }

    /// An arrow, Home or End over the emoji grid (module 118057): the highlighted cell moves and the list follows it.
    pub(super) fn emoji_grid_key(&mut self, key: &str, ctrl: bool, cx: &mut Context<Self>) -> bool {
        let Some(picker) = self.picker.as_mut() else {
            return false;
        };
        // The rows of cells, as (row of the list, section, first item, cells).
        let cells: Vec<(usize, usize, usize, usize)> = picker
            .rows
            .iter()
            .enumerate()
            .filter_map(|(index, row)| match row {
                Row::Cells { section, start, .. } => Some((
                    index,
                    *section,
                    *start,
                    (picker.sections[*section].grid_len(picker.columns) - start)
                        .min(picker.columns),
                )),
                Row::Heading(_) => None,
            })
            .collect();
        let lengths: Vec<usize> = cells.iter().map(|cell| cell.3).collect();
        let at = picker.hovered.and_then(|(selected, item)| {
            cells
                .iter()
                .enumerate()
                .find_map(|(row, &(_, section, start, len))| {
                    (section == selected && (start..start + len).contains(&item))
                        .then(|| (row, item - start))
                })
        });
        let Some(to) = (match at {
            Some(at) => super::keyboard::grid_step(&lengths, at, key, ctrl),
            None => super::keyboard::grid_first(&lengths),
        }) else {
            // Left at the first cell stays with the caret; the other keys at an end do nothing.
            return !(at == Some((0, 0)) && key == "left") && at.is_some();
        };
        let (row, section, start, _) = cells[to.0];
        picker.hovered = Some((section, start + to.1));
        super::keyboard::reveal_row(&picker.list, row);
        cx.notify();
        true
    }

    fn picker_rail(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(picker) = self.picker.as_ref() else {
            return div().into_any_element();
        };
        let packs_active = self.nitro_packs_active();
        let light = super::theme() == dc_tokens::Theme::Light;
        let top_row = picker.list.logical_scroll_top().item_ix;
        let searching = picker.searching();
        let current = picker
            .rows
            .get(top_row)
            .filter(|_| !searching)
            .map(|row| match row {
                Row::Heading(section) | Row::Cells { section, .. } => *section,
            });
        let changed = picker.last_rail_section.replace(current) != current;
        let mut shortcut = None;
        let mut children: Vec<AnyElement> = Vec::new();
        if packs_active {
            children.push(self.nitro_packs_rail_button(cx));
        }
        for (index, section) in picker.all.iter().enumerate() {
            let selected = current == Some(index);
            let is_pack = matches!(section.icon, SectionIcon::Pack { .. });
            let prev_is_pack =
                index > 0 && matches!(picker.all[index - 1].icon, SectionIcon::Pack { .. });
            let next_is_pack = picker
                .all
                .get(index + 1)
                .is_some_and(|next| matches!(next.icon, SectionIcon::Pack { .. }));
            if is_pack && !prev_is_pack && index > 0 {
                children.push(
                    div()
                        .w_full()
                        .h(px(1.))
                        .my(px(8.))
                        .flex_none()
                        .bg(color("--border-subtle"))
                        .into_any_element(),
                );
            }
            // Separators and the pack browser are extra children, not categories.
            let rail_item = children.len();
            if selected && changed {
                picker.rail.scroll_to_item(rail_item);
            }
            if shortcut.is_none() && section.is_unicode() {
                shortcut = Some((index, rail_item));
            }
            let group = SharedString::from(format!("picker-rail-{index}"));
            let inner = match &section.icon {
                SectionIcon::Category(category) => svg()
                    .path(format!("icons/{}.svg", category_icon(category)))
                    .size(px(24.))
                    .flex_none()
                    .text_color(if selected {
                        color("--interactive-text-active")
                    } else {
                        color("--interactive-text-default")
                    })
                    .group_hover(group.clone(), |style| {
                        style.text_color(color("--interactive-text-hover"))
                    })
                    .into_any_element(),
                SectionIcon::Guild(guild) => self.picker_guild_icon(*guild, &section.label, 24.),
                SectionIcon::Pack {
                    representative_emoji_id,
                    ..
                } => {
                    let picture = representative_emoji_id
                        .and_then(|id| self.images.get(&format!("custom:{id}")).cloned());
                    div()
                        .size(px(24.))
                        .rounded(px(4.))
                        .overflow_hidden()
                        .flex()
                        .items_center()
                        .justify_center()
                        .children(picture.map(|picture| img(picture).size(px(24.))))
                        .when(representative_emoji_id.is_none(), |this| {
                            this.child(
                                svg()
                                    .path("icons/nitro_wheel.svg")
                                    .size(px(18.))
                                    .text_color(color("--icon-default")),
                            )
                        })
                        .into_any_element()
                }
            };
            let mb = if section.key == "recent" && !next_is_pack {
                8.
            } else {
                2.
            };
            let item = div()
                .id(SharedString::from(format!("picker-rail-item-{index}")))
                .group(group)
                .relative()
                .flex_none()
                .size(px(32.))
                .p(px(4.))
                .mb(px(mb))
                .rounded(px(if is_pack { 8. } else { 4. }))
                .cursor_pointer()
                .when(selected && !is_pack, |this| {
                    this.bg(color("--background-base-low"))
                })
                .when(selected && is_pack, |this| {
                    this.child(
                        img(nitro_packs::button_gradient_image(light))
                            .id(SharedString::from(format!("picker-rail-pack-bg-{index}")))
                            .absolute()
                            .inset_0()
                            .rounded(px(8.))
                            .size(px(32.)),
                    )
                })
                .when(!selected, |this| {
                    this.hover(|style| style.bg(color("--interactive-background-hover")))
                })
                .when(matches!(section.icon, SectionIcon::Category(_)), |this| {
                    this.rule(crate::ui::motion::Rule::PickerCategory)
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.jump_to_section(index, cx);
                    cx.notify();
                }))
                .when(selected, |this| {
                    // `item__o8_Xq selected`: an 8 by 24 white pill, its left half outside the rail.
                    this.child(
                        div()
                            .absolute()
                            .left(px(-8.))
                            .top(px(4.))
                            .w(px(4.))
                            .h(px(24.))
                            .rounded_r(px(4.))
                            .bg(color("--interactive-text-active")),
                    )
                })
                .child(inner);
            children.push(
                self.with_tip(
                    SharedString::from(format!("picker-rail-tip-{index}")),
                    super::tooltip::Tip::body(
                        super::tooltip::Body::Text(section.label.clone().into()),
                        super::tooltip::Side::Right,
                    ),
                    item,
                    cx,
                )
                .into_any_element(),
            );
            let last_guild = matches!(section.icon, SectionIcon::Guild(_))
                && picker.all.get(index + 1).is_some_and(Section::is_unicode);
            if last_guild || (is_pack && !next_is_pack && index + 1 < picker.all.len()) {
                children.push(
                    div()
                        .w_full()
                        .h(px(1.))
                        .my(px(8.))
                        .flex_none()
                        .bg(color("--border-subtle"))
                        .into_any_element(),
                );
            }
        }
        // Both Phoenix rails and modules 279548 / 262177 expose a pinned Unicode shortcut.
        // Measure the real first Unicode child so extra pack separators and resizes are accounted for.
        let shortcut = shortcut.filter(|&(index, child)| {
            index >= 7
                && picker.rail.bounds_for_item(child).is_none_or(|bounds| {
                    bounds.bottom() + picker.rail.offset().y > picker.rail.bounds().bottom()
                })
        });
        let bg = super::settings::client_theme::solid("--background-base-lower");
        div()
            .relative()
            .w(px(48.))
            .flex_none()
            .h_full()
            .rounded_bl(px(7.))
            .bg(bg)
            .overflow_hidden()
            .child(
                div()
                    .id("picker-rail")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&picker.rail)
                    .pt(px(8.))
                    .px(px(8.))
                    .flex()
                    .flex_col()
                    .children(children),
            )
            .when_some(shortcut, |rail, (section, child)| {
                let button = div()
                    .id("emoji-rail-jump-to-unicode")
                    .debug_selector(|| "picker-unicode-shortcut".into())
                    .size(px(32.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(|style| style.bg(color("--interactive-background-hover")))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(super::icon("reaction", 24., "--interactive-text-default"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.jump_to_section(section, cx);
                        if let Some(picker) = &this.picker {
                            picker.rail.scroll_to_top_of_item(child);
                            picker.last_rail_section.set(Some(section));
                        }
                        cx.notify();
                    }));
                rail.child(
                    div()
                        .absolute()
                        .bottom_0()
                        .left_0()
                        .right_0()
                        .occlude()
                        .bg(bg)
                        .border_t_1()
                        .border_color(color("--border-subtle"))
                        .p(px(8.))
                        .child(self.with_tip(
                            "picker-unicode-shortcut",
                            super::tooltip::Tip::body(
                                super::tooltip::Body::Text(dc_intl::t("dT0ctw").into()),
                                super::tooltip::Side::Right,
                            ),
                            button,
                            cx,
                        )),
                )
            })
            .into_any_element()
    }

    fn picker_inspector(&self) -> AnyElement {
        let Some(picker) = self.picker.as_ref() else {
            return div().into_any_element();
        };
        let hovered = picker.highlighted();
        let preview = picker
            .highlighted_preview()
            .map(|(_, expanded)| availability::preview_label(expanded));
        div()
            .h(px(48.))
            .flex_none()
            .rounded_br(px(7.))
            .px(px(16.))
            .bg(super::settings::client_theme::solid(
                "--background-base-lower",
            ))
            .border_t_1()
            .border_color(color("--border-normal"))
            .flex()
            .items_center()
            .when_some(preview, |this, text| this.child(text))
            .when_some(hovered, |this, item| {
                let picture = match item {
                    Item::Unicode(index) => {
                        let surrogates = EMOJIS[usize::from(*index)].surrogates;
                        self.images
                            .get(&item.image_key(self.skin_tone()))
                            .or_else(|| self.images.get(&format!("emoji:{surrogates}")))
                            .cloned()
                    }
                    Item::Custom { .. } => {
                        self.images.get(&item.image_key(self.skin_tone())).cloned()
                    }
                };
                let favorite = picker
                    .all
                    .iter()
                    .find(|s| s.key == "favorites")
                    .is_some_and(|s| s.items.contains(item));
                let position = picker
                    .hovered
                    .and_then(|(index, offset)| Some((picker.sections.get(index)?, offset)));
                let locked = position.is_some_and(|(section, index)| section.locked(index));
                let pack = match item {
                    Item::Custom { id, .. } if self.nitro_packs_active() => self
                        .resolved_emoji_packs()
                        .pack_for_emoji(&id.to_string())
                        .map(|pack| pack.name.clone()),
                    _ => None,
                };
                let guild = match item {
                    Item::Custom { id, .. } if pack.is_none() => match position {
                        Some((
                            Section {
                                icon: SectionIcon::Guild(guild),
                                ..
                            },
                            _,
                        )) => self.stores.guild(*guild),
                        _ => self.stores.guilds.iter().find(|guild| guild.has_emoji(*id)),
                    },
                    _ => None,
                };
                this.child(div().size(px(28.)).flex_none().children(
                    picture.map(|picture| img(picture).id("picker-inspector-art").size(px(28.))),
                ))
                .child(if let Some(pack) = pack {
                    let (prefix, suffix) = nitro_packs::inspector_pack_parts(&pack);
                    div()
                        .ml(px(8.))
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_size(px(15.))
                                .line_height(px(18.))
                                .font_weight(FontWeight(600.))
                                .text_color(color("--text-default"))
                                .truncate()
                                .child(format!(":{}:", item.name())),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .text_size(px(12.))
                                .line_height(px(16.))
                                .font_weight(FontWeight(400.))
                                .text_color(color("--text-subtle"))
                                .when(!prefix.is_empty(), |this| this.child(prefix))
                                .child(
                                    svg()
                                        .path("icons/nitro_wheel.svg")
                                        .size(px(10.))
                                        .flex_none()
                                        .text_color(color("--text-subtle")),
                                )
                                .child(suffix),
                        )
                        .into_any_element()
                } else if let Some(guild) = guild {
                    div()
                        .ml(px(8.))
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_size(px(15.))
                                .line_height(px(18.))
                                .font_weight(FontWeight(600.))
                                .text_color(color("--text-default"))
                                .truncate()
                                .child(item.all_names()),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .text_size(px(12.))
                                .line_height(px(16.))
                                .text_color(color("--text-subtle"))
                                .child(self.picker_guild_icon(guild.id, &guild.name, 14.))
                                .child(div().min_w(px(0.)).truncate().child(guild.name.clone())),
                        )
                        .into_any_element()
                } else {
                    div()
                        .ml(px(8.))
                        .text_size(px(16.))
                        .line_height(px(20.))
                        .font_weight(FontWeight(600.))
                        .text_color(color("--text-default"))
                        .min_w(px(0.))
                        .truncate()
                        .child(item.all_names())
                        .into_any_element()
                })
                .when(favorite, |row| {
                    row.child(
                        div()
                            .flex_none()
                            .ml(px(6.))
                            .debug_selector(|| "picker-favorite-star".into())
                            .child(super::icon("clips_star", 16., "--yellow-300")),
                    )
                })
                .when(locked, |row| {
                    row.child(div().flex_none().ml(px(6.)).child(super::icon(
                        "sticker_tier_lock",
                        14.,
                        "--text-muted",
                    )))
                })
            })
            .into_any_element()
    }

    pub(super) fn move_expression_edge(
        &mut self,
        event: &gpui::MouseMoveEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((start, width, max)) = self.picker.as_ref().and_then(|p| p.resize) else {
            return false;
        };
        if event.pressed_button != Some(gpui::MouseButton::Left) {
            return self.release_expression_edge(cx);
        }
        let next = (width + start - f32::from(event.position.x)).clamp(320_f32.min(max), max);
        if self.expression_width != next {
            self.expression_width = next;
            cx.notify();
        }
        cx.stop_propagation();
        true
    }

    pub(super) fn release_expression_edge(&mut self, cx: &mut Context<Self>) -> bool {
        if self.picker.as_mut().and_then(|p| p.resize.take()).is_none() {
            return false;
        }
        if !crate::storage::is_capture_run() {
            crate::storage::set(
                "expression-picker-width",
                serde_json::json!(self.expression_width),
            );
        }
        cx.stop_propagation();
        cx.notify();
        true
    }

    fn picker_upload_guild(&self, target: Target) -> Option<Id> {
        if !matches!(target, Target::Composer | Target::Reaction { .. }) {
            return None;
        }
        let guild = self.stores.guild(self.picker_guild(target)?)?;
        dc_state::permissions::can_in_guild(
            guild,
            self.stores.me()?,
            dc_state::permissions::CREATE_GUILD_EXPRESSIONS,
        )
        .then_some(guild.id)
    }

    /// The picker hands one file to Emoji Studio. Unlike bulk upload in settings this
    /// always goes through the preview and waits for an explicit submission.
    fn picker_upload_button(&self, guild: Id, cx: &mut Context<Self>) -> AnyElement {
        let button = div()
            .id("picker-upload")
            .debug_selector(|| "picker-upload".into())
            .size(px(30.))
            .rounded(px(8.))
            .cursor_pointer()
            .flex()
            .items_center()
            .justify_center()
            .hover(|style| style.bg(color("--background-mod-subtle")))
            .child(super::icon("plus_large", 20., "--interactive-text-default"))
            .on_click(cx.listener(move |_, _, _, cx| {
                let picked = cx.prompt_for_paths(gpui::PathPromptOptions {
                    files: true,
                    directories: false,
                    multiple: false,
                    prompt: None,
                });
                cx.spawn(async move |this, cx| {
                    if let Ok(Ok(Some(paths))) = picked.await
                        && let Some(path) = paths.first()
                    {
                        let _ = this.update(cx, |this, cx| {
                            this.picker = None;
                            this.skin_menu = false;
                            this.open_emoji_studio_path(Some(guild), path, cx);
                            cx.notify();
                        });
                    }
                })
                .detach();
            }));
        self.with_tip(
            "picker-upload-tip",
            super::tooltip::Tip::body(
                super::tooltip::Body::Text(dc_intl::t("iMJO37").into()),
                super::tooltip::Side::Top,
            ),
            button,
            cx,
        )
        .into_any_element()
    }

    pub(super) fn picker_layer(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let composer = matches!(self.picker.as_ref()?.target, Target::Composer);
        let viewport = window.viewport_size();
        let right = self
            .tip_anchors
            .borrow()
            .get("composer-box")
            .map_or(f32::from(viewport.width) - 8., |bounds| {
                f32::from(bounds.right()) + 1.
            })
            - 24.;
        let max_width = (right.min(f32::from(viewport.width) - EDGE) - EDGE).max(1.);
        let width = if composer {
            self.expression_width
                .clamp(320_f32.min(max_width), max_width)
        } else {
            PICKER_WIDTH
        };
        let picker = self.picker.as_mut()?;
        picker.width = width;
        let columns = (((width - 66.) / CELL).floor() as usize).max(1);
        if picker.columns != columns {
            let anchor = picker.anchor_in_grid();
            picker.columns = columns;
            picker.rows = rows_of(
                &picker.sections,
                &picker.collapsed,
                !picker.searching(),
                columns,
            );
            picker.list.reset(picker.rows.len());
            picker.reset_highlight();
            picker.restore_grid(anchor);
        }
        self.resize_sticker_columns(width);
        self.request_visible_picker_cells();
        let picker = self.picker.as_ref()?;
        if self.nitro_packs_active() && self.nitro_packs_needs_sync() {
            cx.spawn(async move |this, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.sync_emoji_packs();
                    let query = this
                        .picker
                        .as_ref()
                        .map(|picker| picker.search.read(cx).text().to_owned())
                        .unwrap_or_default();
                    let all = this.picker_sections("");
                    if let Some(picker) = this.picker.as_mut() {
                        picker.all = all;
                    }
                    this.refresh_picker(&query);
                    cx.notify();
                });
            })
            .detach();
        }
        let viewing_packs = picker.show_emoji_packs && self.nitro_packs_active();
        let inventory_reply = matches!(picker.target, Target::InventoryReply(_));
        // Composer: the right edge 32px in from the window's, the bottom 8px above the composer.
        // Reactions: beside the hover bar, kept inside the window.
        let reaction = matches!(
            picker.target,
            Target::Reaction { .. } | Target::InventoryReply(_)
        );
        // The status emoji's picker opens to the left of its button, top-aligned like a reaction's, without the tabs.
        let status_target = matches!(picker.target, Target::StatusEmoji);
        let trait_target = matches!(
            picker.target,
            Target::Trait(_)
                | Target::SoundEmoji
                | Target::StickerEmoji
                | Target::OnboardingEmoji
                | Target::GiftConfetti
                | Target::ForumTagEmoji
                | Target::ReasonEmoji(_)
                | Target::PollAnswer(_)
        );
        // Gift Nitro's confetti picker: a title block over the search field, 117 down to the list, 392 of list and
        // the 48px inspector (design/dom/dm/gift-step2-confetti-picker-darker-cozy.json: 408 to 908, 0 to 557).
        let gift_confetti = matches!(picker.target, Target::GiftConfetti);
        // Neither the reaction picker nor a trait's has the tab bar (`design/dom/popouts/trait-emoji-darker-cozy.json`).
        let tabless = reaction || trait_target || status_target;
        let height = if gift_confetti {
            GIFT_HEIGHT
        } else if tabless {
            REACTION_HEIGHT
        } else {
            PICKER_HEIGHT
        };
        // Composer: the right edge 32px in from the window's, the bottom at the anchor (8px above the composer).
        // Reactions: 8px left of the button, top-aligned, then nudged up to stay 12px inside the window.
        let (left, top) = if inventory_reply {
            // 289287.dF: top/right of the 18px button, inverted and shifted into the viewport.
            let above = f32::from(picker.anchor.y) - height - 8.;
            let top = if above >= 0. {
                above
            } else {
                f32::from(picker.anchor.y) + 18. + 8.
            };
            (
                f32::from(picker.anchor.x) - PICKER_WIDTH,
                top.clamp(0., (f32::from(viewport.height) - height).max(0.)),
            )
        } else if trait_target {
            // Trait emoji: the left edge at the button's, above it, held inside the window (0 in the capture).
            let top = (f32::from(picker.anchor.y) - 8. - height)
                .clamp(0., (f32::from(viewport.height) - height).max(0.));
            (f32::from(picker.anchor.x), top)
        } else if reaction || status_target {
            (
                f32::from(picker.anchor.x) - PICKER_WIDTH - 8.,
                f32::from(picker.anchor.y).min(f32::from(viewport.height) - EDGE - height),
            )
        } else {
            (right - width, f32::from(picker.anchor.y) - height)
        };
        let left = left.clamp(EDGE, (f32::from(viewport.width) - width - EDGE).max(EDGE));
        // The gift picker's box (border included) starts one pixel above the window in the capture: its content
        // is at 0 and the clamp is on the content.
        let top = if gift_confetti {
            top - 1.
        } else if trait_target {
            top
        } else {
            top.max(EDGE)
        };
        let rows = self.picker_rows(cx);
        let current = self
            .picker
            .as_ref()
            .map(|picker| picker.tab)
            .unwrap_or_default();
        let tab = |id: &'static str, label: &'static str, which: Tab| {
            let selected = current == which;
            div()
                .id(id)
                .on_click(
                    cx.listener(move |this, _, window, cx| this.set_picker_tab(which, window, cx)),
                )
                .h(px(30.))
                .px(px(12.))
                .rounded(px(8.))
                .flex()
                .items_center()
                .cursor_pointer()
                .text_size(px(14.))
                .line_height(px(14.))
                .font_weight(FontWeight(600.))
                .text_color(if selected {
                    color("--text-strong")
                } else {
                    color("--text-default")
                })
                .when(selected, |this| this.bg(color("--background-mod-normal")))
                .when(!selected, |this| {
                    this.hover(|style| style.bg(color("--background-mod-subtle")))
                })
                .child(label)
        };
        let mut tabs = vec![
            tab("picker-tab-gifs", "GIFs", Tab::Gifs),
            tab("picker-tab-stickers", "Stickers", Tab::Stickers),
        ];
        if super::plugin_hooks::more_stickers::on() {
            tabs.push(tab(
                "picker-tab-more-stickers",
                "Stickers+",
                Tab::MoreStickers,
            ));
        }
        tabs.push(tab("picker-tab-emoji", "Emoji", Tab::Emoji));
        if super::plugin_hooks::favorite_anything::on() {
            tabs.push(tab("picker-tab-files", "Files", Tab::Files));
        }
        let show_sort = matches!(picker.target, Target::Composer | Target::Reaction { .. })
            && current == Tab::Emoji
            && !viewing_packs;
        let upload = self
            .picker_upload_guild(picker.target)
            .filter(|_| current == Tab::Emoji && !viewing_packs);
        let search = picker.search.clone();
        let focused = search.read(cx).focus_handle(cx).is_focused(window);
        let header = div()
            .h(px(53.))
            .when(inventory_reply, |d| {
                d.ml(px(-1.))
                    .w(px(500.))
                    .border_b_1()
                    .border_color(color("--border-subtle"))
            })
            .px(px(16.))
            .pb(px(12.))
            .flex()
            .gap(px(12.))
            .child(
                div()
                    .debug_selector(|| "picker-search".into())
                    .flex_1()
                    .min_w(px(0.))
                    .h(px(40.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(if focused {
                        color("--input-border-active")
                    } else {
                        color("--input-border-default")
                    })
                    .rule(crate::ui::motion::Rule::TextField)
                    .bg(color("--input-background-default"))
                    .pl(px(4.))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        div()
                            .size(px(30.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                svg()
                                    .path("icons/picker_search.svg")
                                    .size(px(16.))
                                    .text_color(color("--input-text-default")),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .pr(px(12.))
                            .child(search.clone()),
                    )
                    .when(!search.read(cx).text().is_empty(), |field| {
                        field.child(
                            div()
                                .id("picker-clear-search")
                                .debug_selector(|| "picker-clear-search".into())
                                .size(px(28.))
                                .mr(px(4.))
                                .flex_none()
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(6.))
                                .hover(|style| style.bg(color("--interactive-background-hover")))
                                .child(super::icon("close", 16., "--interactive-text-default"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    if let Some(picker) = &this.picker {
                                        picker.search.update(cx, |editor, _| editor.set_text(""));
                                        window.focus(&picker.search.read(cx).focus_handle(cx), cx);
                                    }
                                    this.refresh_picker("");
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .when(reaction, |this| {
                // `label_pfW0SY`: the Super Reactions toggle, a 32px circle.
                let burst = self.picker.as_ref().is_some_and(|picker| picker.burst);
                this.child(
                    div()
                        .id("picker-super-reactions")
                        .mt(px(4.))
                        .size(px(32.))
                        .p(px(6.))
                        .rounded_full()
                        .cursor_pointer()
                        .bg(if burst {
                            color("--control-primary-background-default")
                        } else {
                            color("--background-base-lowest")
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            // Module 32605 (`z`): non-Nitro user clicking Super Reactions opens BurstReactionModal upsell.
                            let has_nitro = this.stores.account.premium_type.is_some_and(|p| p > 0);
                            if !has_nitro {
                                this.open_burst_reaction_upsell_modal(cx);
                                return;
                            }
                            if let Some(picker) = this.picker.as_mut() {
                                picker.burst = !picker.burst;
                            }
                            cx.notify();
                        }))
                        .child(
                            svg()
                                .path("icons/picker_super_reaction.svg")
                                .size(px(20.))
                                .text_color(color("--icon-default")),
                        ),
                )
            })
            .child({
                // `diversitySelector_eHzdRB`: the clap in the current tone; open, the six tones drop below it.
                let clap = dc_tokens::emoji_by_name("clap");
                // The bare clap is a diversity sheet cell; its tones load as files (`emoji:` keys).
                let tone_image = |tone: u8| {
                    let emoji = clap.map(|emoji| toned(emoji, tone))?;
                    match emoji.sprite {
                        Some(sprite) => self.images.get(&format!("dsprite:{sprite}")).cloned(),
                        None => self
                            .images
                            .get(&format!("emoji:{}", emoji.surrogates))
                            .cloned(),
                    }
                };
                let open = self.skin_menu;
                div()
                    .id("picker-skin-tone")
                    .relative()
                    .mt(px(1.))
                    .size(px(38.))
                    .p(px(7.))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| {
                        // A button: the click takes focus from the search field.
                        window.blur(cx);
                        this.skin_menu = !this.skin_menu;
                        if let Some(clap) = dc_tokens::emoji_by_name("clap") {
                            for tone in 1..=5u8 {
                                let surrogates = toned(clap, tone).surrogates;
                                if let Some(file) = dc_tokens::emoji_file(surrogates) {
                                    this.request_image(
                                        format!("emoji:{surrogates}"),
                                        format!("{}/assets/{file}", dc_proto::pin::WEBAPP_ORIGIN),
                                    );
                                }
                            }
                        }
                        cx.notify();
                    }))
                    .children(
                        tone_image(self.skin_tone()).map(|picture| img(picture).size(px(24.))),
                    )
                    .when(open, |this| {
                        this.child(
                            deferred(
                                div()
                                    .id("picker-skin-tones")
                                    .occlude()
                                    .on_mouse_down_out(cx.listener(
                                        |this, event: &gpui::MouseDownEvent, _, cx| {
                                            if this.skin_menu {
                                                this.skin_menu = false;
                                                if event.button != gpui::MouseButton::Right {
                                                    cx.stop_propagation();
                                                }
                                                cx.notify();
                                            }
                                        },
                                    ))
                                    .absolute()
                                    .left(px(-1.))
                                    .top(px(-1.))
                                    .w(px(40.))
                                    .rounded(px(4.))
                                    .border_1()
                                    .border_color(color("--border-subtle"))
                                    .bg(color("--background-surface-higher"))
                                    .children((0..6u8).map(|tone| {
                                        div()
                                            .id(SharedString::from(format!("skin-tone-{tone}")))
                                            .size(px(38.))
                                            .p(px(7.))
                                            .cursor_pointer()
                                            .hover(|style| {
                                                style.bg(color("--interactive-background-hover"))
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.skin_menu = false;
                                                this.set_skin_tone(tone);
                                                // The visible emoji switch to their tone variants.
                                                this.request_visible_picker_cells();
                                                cx.notify();
                                            }))
                                            .children(
                                                tone_image(tone)
                                                    .map(|picture| img(picture).size(px(24.))),
                                            )
                                    })),
                            )
                            .with_priority(1),
                        )
                    })
            })
            .when(tabless && show_sort, |header| {
                header.child(div().mt(px(5.)).child(self.picker_sort_button(cx)))
            })
            .when_some(upload.filter(|_| tabless), |header, guild| {
                header.child(div().mt(px(5.)).child(self.picker_upload_button(guild, cx)))
            });
        // `customGiftContent_gYY06b`: the title (body-md/semibold) and its line (body-sm/normal, 38px together), 10px
        // above the 468px search field, which has no tone selector or Add Emoji button beside it.
        let header = if gift_confetti {
            div()
                .flex_none()
                .px(px(16.))
                .pb(px(12.))
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .text_color(color("--text-default"))
                        .child(
                            div()
                                .text_size(px(16.))
                                .line_height(px(20.))
                                .font_weight(FontWeight(600.))
                                .child("Add emoji confetti"),
                        )
                        .child(
                            div()
                                .text_size(px(14.))
                                .line_height(px(18.))
                                .child("This will play when your friend opens their gift"),
                        ),
                )
                .child(
                    div()
                        .h(px(40.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(if focused {
                            color("--input-border-active")
                        } else {
                            color("--input-border-default")
                        })
                        .rule(crate::ui::motion::Rule::TextField)
                        .bg(color("--input-background-default"))
                        .pl(px(4.))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .child(
                            div()
                                .size(px(30.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    svg()
                                        .path("icons/picker_search.svg")
                                        .size(px(16.))
                                        .text_color(color("--input-text-default")),
                                ),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .pr(px(12.))
                                .child(search.clone()),
                        ),
                )
        } else {
            header
        };
        let sticky = picker
            .rows
            .get(picker.list.logical_scroll_top().item_ix)
            .map(|row| match row {
                Row::Heading(section) | Row::Cells { section, .. } => *section,
            })
            .filter(|_| !picker.searching());
        let body = div()
            .relative()
            .flex_1()
            .min_h(px(0.))
            .child(rows)
            .child(self.picker_scrollbar())
            .children(sticky.map(|section| {
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right(px(8.))
                    .child(self.picker_heading(section, true, cx))
            }));
        let panel = if viewing_packs {
            self.nitro_packs_panel(tabless, cx)
        } else {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h(px(0.))
                .child(header)
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_h(px(0.))
                        .child(self.picker_rail(cx))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .flex()
                                .flex_col()
                                .child(body)
                                .child(self.picker_inspector()),
                        ),
                )
                .into_any_element()
        };
        Some(
            deferred(
                div()
                    .parity_with_border("emoji-picker", if inventory_reply { 0. } else { 1. })
                    .id("emoji-picker")
                    // The reaction picker is a popout with `animation: FADE` on the left (`animatorLeft fade` in
                    // design/dom/pickers/emoji-reaction); the composer's picker has no animator in its capture
                    // (pickers/emoji-composer), so it appears at once.
                    .when(reaction && !inventory_reply, |this| {
                        this.popout("emoji-picker", PopKind::Fade, PopSide::Left)
                    })
                    .occlude()
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .w(px(width))
                    .h(px(height))
                    .pt(px(16.))
                    .rounded(px(8.))
                    .border_1()
                    .when(inventory_reply, |d| d.border_0())
                    .border_color(color("--border-subtle"))
                    .bg(super::settings::client_theme::solid(
                        "--background-surface-high",
                    ))
                    .shadow(vec![super::shadow_high()])
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .on_mouse_down_out(cx.listener(|this, event: &MouseDownEvent, _, cx| {
                        // A press on the composer's own buttons is their toggle (the popout ignores its reference
                        // element), not a dismissal followed by a click that opens it again.
                        let on_tools =
                            event.button == gpui::MouseButton::Left
                                && matches!(
                                    this.picker.as_ref().map(|picker| &picker.target),
                                    Some(Target::Composer)
                                )
                                && this.tip_anchors.borrow().get("composer-box").is_some_and(
                                    |bounds| on_composer_tools(*bounds, event.position),
                                );
                        // The closing press goes no further for non-right presses; right-clicks retarget in one click.
                        if !on_tools
                            && this.press_outside(super::keyboard::Layer::Picker, cx)
                            && event.button != gpui::MouseButton::Right
                        {
                            cx.stop_propagation();
                        }
                    }))
                    .when(!tabless, |this| {
                        this.child(
                            div()
                                .px(px(16.))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .children(tabs)
                                .when(show_sort, |bar| {
                                    bar.child(div().flex_1()).child(self.picker_sort_button(cx))
                                })
                                .when_some(upload, |bar, guild| {
                                    bar.child(self.picker_upload_button(guild, cx))
                                }),
                        )
                    })
                    .child(match current {
                        Tab::Gifs => self.gif_panel(window, cx),
                        Tab::Stickers => self.sticker_panel(window, cx),
                        Tab::MoreStickers => self.more_stickers_panel(window, cx),
                        Tab::Emoji => panel,
                        Tab::Files => self.favorite_anything_files_panel(window, cx),
                    })
                    .when(composer, |panel| {
                        panel.child(
                            div()
                                .id("expression-resize-edge")
                                .absolute()
                                .left_0()
                                .top_0()
                                .bottom_0()
                                .w(px(6.))
                                .block_mouse_except_scroll()
                                .cursor(gpui::CursorStyle::ResizeLeftRight)
                                .on_mouse_down(
                                    gpui::MouseButton::Left,
                                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                        if let Some(picker) = &mut this.picker {
                                            picker.resize = Some((
                                                f32::from(event.position.x),
                                                width,
                                                max_width,
                                            ));
                                        }
                                        cx.stop_propagation();
                                    }),
                                ),
                        )
                    })
                    .children(picker.inline_nitro_upsell.map(|_| {
                        // Module 148361 + 335588 + 632150 (`.container_IM8diO`): scrim + bottom-anchored
                        // Nitro pink/green gradient upsell overlay (`0+11FF`, `dURIzS`), Nitro Squad
                        // upsell row (`BkJYQ5` + 3x 20px affinity avatars + chevron), and 2-button footer
                        // (`ZnqyZ2` "View All Nitro Perks" + `pj0XBN` "Get Nitro").
                        let (grad_start, grad_end) = nitro_upsell_gradient_stops(true, false);
                        div()
                            .id("picker-inline-nitro-upsell-scrim")
                            .occlude()
                            .absolute()
                            .inset_0()
                            .bg(gpui::rgba(0x00000099))
                            .flex()
                            .flex_col()
                            .justify_end()
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                if let Some(p) = this.picker.as_mut() {
                                    p.inline_nitro_upsell = None;
                                }
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .id("picker-inline-nitro-upsell-sheet")
                                    .relative()
                                    .w_full()
                                    .rounded_t(px(12.))
                                    .bg(color("--background-base-low"))
                                    .overflow_hidden()
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .on_click(|_, _, cx| cx.stop_propagation())
                                    .child(
                                        div()
                                            .w_full()
                                            .px(px(24.))
                                            .pt(px(28.))
                                            .pb(px(12.))
                                            .bg(gpui::linear_gradient(
                                                180.,
                                                gpui::linear_color_stop(grad_start, 0.),
                                                gpui::linear_color_stop(grad_end, 1.),
                                            ))
                                            .flex()
                                            .flex_col()
                                            .items_center()
                                            .child(
                                                div()
                                                    .id("picker-inline-nitro-upsell-close")
                                                    .absolute()
                                                    .top(px(12.))
                                                    .right(px(12.))
                                                    .size(px(28.))
                                                    .rounded(px(6.))
                                                    .cursor_pointer()
                                                    .hover(|s| {
                                                        s.bg(color("--background-mod-subtle"))
                                                    })
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        if let Some(p) = this.picker.as_mut() {
                                                            p.inline_nitro_upsell = None;
                                                        }
                                                        cx.notify();
                                                    }))
                                                    .child(super::icon(
                                                        "modal_close",
                                                        16.,
                                                        "--interactive-text-active",
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .size(px(48.))
                                                    .rounded_full()
                                                    .bg(gpui::rgba(0xeb459e33))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .child(super::icon(
                                                        "nitro_wheel",
                                                        26.,
                                                        "--white",
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .mt(px(14.))
                                                    .mb(px(8.))
                                                    .max_w(px(260.))
                                                    .text_center()
                                                    .text_size(px(18.))
                                                    .line_height(px(22.))
                                                    .font_weight(FontWeight(700.))
                                                    .text_color(color("--text-strong"))
                                                    .child(dc_intl::t("0+11FF")),
                                            )
                                            .child(
                                                div()
                                                    .max_w(px(360.))
                                                    .text_center()
                                                    .text_size(px(13.))
                                                    .line_height(px(18.))
                                                    .text_color(color("--text-muted"))
                                                    .child(dc_intl::t("dURIzS")),
                                            )
                                            // Module 335588 + 632150: Nitro Squad upsell row (`BkJYQ5`)
                                            .child(
                                                div()
                                                    .id("picker-nitro-squad-upsell-row")
                                                    .mt(px(14.))
                                                    .w_full()
                                                    .px(px(16.))
                                                    .py(px(12.))
                                                    .rounded(px(10.))
                                                    .bg(color("--background-mod-muted"))
                                                    .hover(|s| {
                                                        s.bg(color("--background-mod-subtle"))
                                                    })
                                                    .cursor_pointer()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(12.))
                                                    .child(
                                                        div().flex().items_center().children(
                                                            [
                                                                ("M", 0x5865f2ffu32),
                                                                ("K", 0xeb459effu32),
                                                                ("A", 0x57f287ffu32),
                                                            ]
                                                            .into_iter()
                                                            .enumerate()
                                                            .map(|(idx, (ch, bg_hex))| {
                                                                div()
                                                                    .size(px(20.))
                                                                    .rounded_full()
                                                                    .bg(gpui::rgba(bg_hex))
                                                                    .border_1()
                                                                    .border_color(color(
                                                                        "--background-base-low",
                                                                    ))
                                                                    .when(idx < 2, |d| {
                                                                        d.mr(px(-5.))
                                                                    })
                                                                    .flex()
                                                                    .items_center()
                                                                    .justify_center()
                                                                    .text_size(px(10.))
                                                                    .font_weight(FontWeight(700.))
                                                                    .text_color(color("--white"))
                                                                    .child(ch)
                                                            }),
                                                        ),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex_1()
                                                            .min_w_0()
                                                            .text_size(px(12.))
                                                            .line_height(px(16.))
                                                            .font_weight(FontWeight(500.))
                                                            .text_color(color("--text-default"))
                                                            .child(dc_intl::t("BkJYQ5")),
                                                    )
                                                    .child(super::icon(
                                                        "bot_chevron_small_right",
                                                        16.,
                                                        "--interactive-icon-default",
                                                    ))
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.picker = None;
                                                        this.open_settings_section(
                                                            "Subscriptions",
                                                            cx,
                                                        );
                                                        cx.notify();
                                                    })),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .w_full()
                                            .px(px(24.))
                                            .pt(px(8.))
                                            .pb(px(20.))
                                            .flex()
                                            .flex_col()
                                            .gap(px(8.))
                                            .child(
                                                div()
                                                    .id("picker-inline-nitro-upsell-view-all")
                                                    .w_full()
                                                    .h(px(36.))
                                                    .rounded(px(8.))
                                                    .bg(color(
                                                        "--control-secondary-background-default",
                                                    ))
                                                    .hover(|s| {
                                                        s.bg(color(
                                                            "--control-secondary-background-hover",
                                                        ))
                                                    })
                                                    .cursor_pointer()
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .text_size(px(14.))
                                                    .font_weight(FontWeight(500.))
                                                    .text_color(color(
                                                        "--control-secondary-text-default",
                                                    ))
                                                    .child(dc_intl::t("ZnqyZ2"))
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.picker = None;
                                                        this.open_nitro(cx);
                                                    })),
                                            )
                                            .child(
                                                div()
                                                    .id("picker-inline-nitro-upsell-cta")
                                                    .w_full()
                                                    .h(px(38.))
                                                    .rounded(px(8.))
                                                    .bg(gpui::rgba(0xeb459eff))
                                                    .cursor_pointer()
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .gap(px(8.))
                                                    .text_size(px(14.))
                                                    .font_weight(FontWeight(600.))
                                                    .text_color(color("--white"))
                                                    .child(super::icon(
                                                        "nitro_wheel",
                                                        16.,
                                                        "--white",
                                                    ))
                                                    .child(dc_intl::t("pj0XBN"))
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.picker = None;
                                                        this.open_nitro(cx);
                                                    })),
                                            ),
                                    ),
                            )
                    }))
                    // The activity popout's picker is one of its portals: the pointer over it stays on the card. Last,
                    // so no part of the picker hides it from the pointer.
                    .when(inventory_reply, |d| d.child(self.inventory_child_probe(cx))),
            )
            // Over Forum Tag Editor (6), "Set your status" (5), and Shop gift checkout / Create Poll modals (3).
            .with_priority(if matches!(picker.target, Target::ForumTagEmoji) {
                7
            } else if status_target
                || matches!(picker.target, Target::PollAnswer(_))
                || (self.shop.fiat_checkout.is_some() && gift_confetti)
            {
                5
            } else {
                1
            })
            .into_any_element(),
        )
    }

    /// The thin scroll bar over the emoji list's right edge (`thin_tqapBM`, as the sticker list draws it): a 4px
    /// thumb 2px from the edge, at least 36px painted, draggable and track-clickable.
    fn picker_scrollbar(&self) -> impl IntoElement {
        let Some(picker) = self.picker.as_ref() else {
            return div().into_any_element();
        };
        let row_height = |row: &Row| match row {
            Row::Heading(_) => HEADING,
            Row::Cells { last, .. } => CELL + if *last { SECTION_GAP } else { 0. },
        };
        let heights: Vec<f32> = picker.rows.iter().map(row_height).collect();
        let top = picker.list.logical_scroll_top();
        let before: f32 = heights[..top.item_ix.min(heights.len())].iter().sum();
        let total: f32 = heights.iter().sum();
        let offset = before + f32::from(top.offset_in_item);
        let list_for_jump = picker.list.clone();
        let scroll_to_px: std::rc::Rc<dyn Fn(f32)> = std::rc::Rc::new(move |target: f32| {
            let mut acc = 0.0f32;
            for (ix, &h) in heights.iter().enumerate() {
                if acc + h > target || ix + 1 == heights.len() {
                    list_for_jump.scroll_to(ListOffset {
                        item_ix: ix,
                        offset_in_item: px((target - acc).max(0.)),
                    });
                    return;
                }
                acc += h;
            }
        });
        super::scrollbar::list_vertical(
            picker.list.clone(),
            super::scrollbar::PICKER_THIN,
            false,
            Some((total, offset)),
            Some(scroll_to_px),
        )
        .into_any_element()
    }

    fn picker_rows(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(picker) = self.picker.as_ref() else {
            return div().into_any_element();
        };
        if picker.rows.is_empty() {
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(16.))
                .line_height(px(20.))
                .text_color(color("--text-muted"))
                .child(dc_intl::t("IxxiKF"))
                .into_any_element();
        }
        list(
            picker.list.clone(),
            cx.processor(|this, index, _, cx| this.picker_row(index, cx)),
        )
        .size_full()
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{EMOJIS, favorite_key, resolve_tone, tone_surrogate, unicode_matches};
    use crate::ui::emoji_popout::Kind;

    #[test]
    fn favorite_keys_follow_module_554375() {
        let standard = |text: &str| favorite_key(&Kind::Standard(text.to_owned()));
        assert_eq!(standard("\u{1f44d}").as_deref(), Some("thumbsup"));
        // A skin tone counts as its base emoji.
        assert_eq!(standard("\u{1f44d}\u{1f3fd}").as_deref(), Some("thumbsup"));
        // The variation selector is not part of the match.
        assert_eq!(standard("\u{2764}\u{fe0f}"), standard("\u{2764}"));
        let custom = Kind::Custom {
            id: 42,
            name: "blob".to_owned(),
        };
        assert_eq!(favorite_key(&custom).as_deref(), Some("42"));
        assert_eq!(standard("plain text"), None);
    }

    #[test]
    fn the_account_tone_wins_and_the_local_one_is_only_a_fallback() {
        // Read: the synced surrogate maps to its index, whatever the local value says.
        assert_eq!(resolve_tone(Some("\u{1f3fd}"), 5), 3);
        assert_eq!(resolve_tone(Some("\u{1f3fb}"), 0), 1);
        // The account chose the default tone: the stale local tone does not come back.
        assert_eq!(resolve_tone(Some(""), 4), 0);
        // Fallback: the account has none.
        assert_eq!(resolve_tone(None, 4), 4);
        assert_eq!(resolve_tone(None, 9), 5);
    }

    #[test]
    fn tones_are_written_as_their_modifier_surrogate() {
        assert_eq!(tone_surrogate(0), "");
        assert_eq!(tone_surrogate(1), "\u{1f3fb}");
        assert_eq!(tone_surrogate(5), "\u{1f3ff}");
        assert_eq!(tone_surrogate(6), "");
        for tone in 0..=5 {
            assert_eq!(resolve_tone(Some(tone_surrogate(tone)), 0), tone);
        }
    }
    #[test]
    fn search_ranks_exact_then_prefix_then_contains() {
        let mut ranked: Vec<_> = unicode_matches("joy").collect();
        ranked.sort_by_key(|(rank, _)| *rank);
        let found: Vec<_> = ranked.into_iter().map(|(_, index)| index).collect();
        assert_eq!(EMOJIS[usize::from(found[0])].names[0], "joy");
        assert!(
            found
                .iter()
                .any(|index| EMOJIS[usize::from(*index)].names.contains(&"joy_cat"))
        );
        assert!(unicode_matches("zzzz_nothing").next().is_none());
    }
}

/// The width the composer's button strip (gift, GIF, sticker, emoji, apps: five 32px buttons) takes at its right end.
const COMPOSER_TOOLS_WIDTH: f32 = 5. * 32.;

/// Whether a press lands on the composer's button strip.
fn on_composer_tools(composer: Bounds<Pixels>, position: Point<Pixels>) -> bool {
    composer.contains(&position) && position.x >= composer.right() - px(COMPOSER_TOOLS_WIDTH + 8.)
}

impl Root {
    /// Module 579872 `show` as `V4` calls it: a small modal, title "Oh no!", the limit as its subtitle, one primary
    /// "Okay".
    pub(super) fn favorites_full_modal(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        use gpui::{IntoElement, ParentElement, div};
        if !FAVORITES_FULL.load(std::sync::atomic::Ordering::Relaxed) {
            return None;
        }
        let close = |_: &mut Root, _: &mut Window, _: &mut Context<Root>| {
            FAVORITES_FULL.store(false, std::sync::atomic::Ordering::Relaxed);
        };
        let spec = super::modal::Spec {
            id: "favorites-full-alert",
            title: dc_intl::tr("Oh no!").into(),
            subtitle: Some(
                div()
                    .child(format!(
                        "You cannot have more than {FAVORITES_MAX} favorites."
                    ))
                    .into_any_element(),
            ),
            body: None,
            buttons: vec![super::modal::button(
                "favorites-full-okay",
                dc_intl::tr("Okay"),
                super::modal::Tone::Primary,
                close,
            )],
            close: Box::new(close),
        };
        Some(super::modal::render_small(spec, cx))
    }

    #[cfg(feature = "capture")]
    pub(crate) fn script_picker_upsell(
        &mut self,
        arg: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> String {
        if arg.trim() == "close" {
            if let Some(p) = self.picker.as_mut() {
                p.inline_nitro_upsell = None;
            }
            self.picker = None;
            cx.notify();
            return "picker-upsell: closed".to_owned();
        }
        self.open_picker(
            Target::Composer,
            gpui::point(px(640.), px(640.)),
            window,
            cx,
        );
        if let Some(p) = self.picker.as_mut() {
            p.inline_nitro_upsell = Some(EmojiPickerUpsellType::EmojiClicked);
        }
        cx.notify();
        "picker-upsell: opened".to_owned()
    }
}

/// Whether inserting an emoji should focus the main composer on the next frame (even if it was unfocused before
/// opening the picker). Shift-click (`keep_open`) leaves focus inside the picker.
fn refocus_composer_after_emoji(target: Target, keep_open: bool) -> bool {
    matches!(target, Target::Composer) && !keep_open
}

/// Module 335588: returns `(start, end)` gradient stops for the Nitro bottom-sheet upsell
/// (`nitro-pink` when `is_emoji_picker_overlay || use_nitro_gradient`, else `green`).
pub(crate) fn nitro_upsell_gradient_stops(
    is_emoji_picker_overlay: bool,
    use_nitro_gradient: bool,
) -> (gpui::Rgba, gpui::Rgba) {
    if is_emoji_picker_overlay || use_nitro_gradient {
        (gpui::rgba(0xeb459e55), gpui::rgba(0x00000000))
    } else {
        (gpui::rgba(0x23a55a55), gpui::rgba(0x00000000))
    }
}

#[cfg(test)]
mod toggle_tests {
    use super::*;
    use gpui::point;

    #[test]
    fn an_empty_emoji_category_has_no_header_or_cells() {
        let sections = [
            Section {
                availability: Default::default(),
                key: "recent".to_owned(),
                label: "Frequently Used".to_owned(),
                icon: SectionIcon::Category("recent"),
                items: Vec::new(),
            },
            Section {
                availability: Default::default(),
                key: "guild:1".to_owned(),
                label: "Server".to_owned(),
                icon: SectionIcon::Guild(1),
                items: vec![Item::Unicode(0)],
            },
        ];
        assert!(matches!(
            rows_of(&sections, &HashSet::new(), true, 8).as_slice(),
            [
                Row::Heading(1),
                Row::Cells {
                    section: 1,
                    start: 0,
                    last: true
                }
            ]
        ));
    }

    #[test]
    fn nitro_bottom_sheet_335588_squad_and_gradient_intl() {
        for key in ["BkJYQ5", "ZnqyZ2", "pj0XBN", "0+11FF", "dURIzS"] {
            assert!(dc_intl::has_key(key), "missing 335588 key {key}");
        }
        assert_ne!(
            nitro_upsell_gradient_stops(true, false),
            nitro_upsell_gradient_stops(false, false)
        );
        assert_eq!(
            nitro_upsell_gradient_stops(false, true),
            nitro_upsell_gradient_stops(true, false)
        );
    }

    #[test]
    fn only_the_button_strip_of_the_composer_is_a_toggle_press() {
        let composer = Bounds::new(point(px(384.), px(655.)), gpui::size(px(888.), px(56.)));
        assert!(on_composer_tools(composer, point(px(1202.), px(683.))));
        assert!(!on_composer_tools(composer, point(px(700.), px(683.))));
        assert!(!on_composer_tools(composer, point(px(1202.), px(300.))));
    }

    #[test]
    fn emoji_picker_upsell_148361_priority_and_intl() {
        assert_eq!(
            classify_emoji_picker_upsell(true, true, true, true),
            EmojiPickerUpsellType::ReactionEmojiClicked
        );
        assert_eq!(
            classify_emoji_picker_upsell(false, false, true, true),
            EmojiPickerUpsellType::FloatingUpsell
        );
        assert_eq!(
            classify_emoji_picker_upsell(false, true, true, true),
            EmojiPickerUpsellType::TopServerEmojiClicked
        );
        assert_eq!(
            classify_emoji_picker_upsell(false, true, false, true),
            EmojiPickerUpsellType::NewlyAddedEmojiClicked
        );
        assert_eq!(
            classify_emoji_picker_upsell(false, true, false, false),
            EmojiPickerUpsellType::EmojiClicked
        );
        assert_eq!(
            dc_intl::t("0+11FF"),
            "Take your emoji game to the next level"
        );
        assert!(dc_intl::t("dURIzS").contains("Nitro"));
    }

    #[test]
    fn emoji_insert_refocuses_composer_only_when_closing_composer_picker() {
        assert!(refocus_composer_after_emoji(Target::Composer, false));
        assert!(!refocus_composer_after_emoji(Target::Composer, true));
        assert!(!refocus_composer_after_emoji(Target::ForwardNote, false));
        assert!(!refocus_composer_after_emoji(Target::Field, false));
        assert!(!refocus_composer_after_emoji(
            Target::Reaction {
                channel: 1,
                message: 2,
            },
            false,
        ));
    }

    #[test]
    fn cell_load_state_deduplicates_batches_and_resets_on_failure() {
        let mut state = super::CellLoadState::default();
        let mut loaded = std::collections::HashSet::from(["sprite:1".to_owned()]);

        // Suppressed until the pack index reports ready, without recording pending keys.
        assert!(
            state
                .take_missing(["sprite:0".to_owned(), "dsprite:2".to_owned()], |k| {
                    loaded.contains(k)
                })
                .is_empty()
        );

        state.mark_ready();
        let batch = state.take_missing(
            [
                "sprite:0".to_owned(),
                "sprite:1".to_owned(), // already loaded
                "sprite:0".to_owned(), // duplicate in same batch
                "dsprite:2".to_owned(),
                "emoji:😀".to_owned(), // non-cell key ignored
                "custom:42".to_owned(), // non-cell key ignored
            ],
            |k| loaded.contains(k),
        );
        assert_eq!(batch, vec!["sprite:0", "dsprite:2"]);

        // Repeated call while still in flight yields nothing.
        assert!(
            state
                .take_missing(["sprite:0".to_owned(), "dsprite:2".to_owned()], |k| {
                    loaded.contains(k)
                })
                .is_empty()
        );

        // Once loaded and later evicted from `images`, the key can be requested again.
        state.mark_loaded("sprite:0");
        loaded.insert("sprite:0".to_owned());
        assert!(
            state
                .take_missing(["sprite:0".to_owned()], |k| loaded.contains(k))
                .is_empty()
        );
        loaded.remove("sprite:0");
        assert_eq!(
            state.take_missing(["sprite:0".to_owned()], |k| loaded.contains(k)),
            vec!["sprite:0"]
        );

        // Failure/stale reset clears both ready and pending keys.
        state.reset();
        assert!(!state.ready);
        assert!(
            state
                .take_missing(["dsprite:2".to_owned()], |k| loaded.contains(k))
                .is_empty()
        );
        state.mark_ready();
        assert_eq!(
            state.take_missing(["dsprite:2".to_owned()], |k| loaded.contains(k)),
            vec!["dsprite:2"]
        );
    }

    #[test]
    fn visible_row_range_includes_lookahead_and_clamps() {
        assert_eq!(super::visible_row_range(&[], 0, 0., 340.), 0..0);
        let rows = vec![
            super::Row::Heading(0), // 32
            super::Row::Cells { section: 0, start: 0, last: false }, // 48
            super::Row::Cells { section: 0, start: 9, last: true },  // 60
            super::Row::Heading(1), // 32
            super::Row::Cells { section: 1, start: 0, last: false }, // 48
            super::Row::Cells { section: 1, start: 9, last: false }, // 48
            super::Row::Cells { section: 1, start: 18, last: false }, // 48
            super::Row::Cells { section: 1, start: 27, last: false }, // 48
            super::Row::Cells { section: 1, start: 36, last: false }, // 48
            super::Row::Cells { section: 1, start: 45, last: false }, // 48
            super::Row::Cells { section: 1, start: 54, last: false }, // 48
            super::Row::Cells { section: 1, start: 63, last: true },  // 60
        ];
        // Viewport 150px at top covers rows 0..4 (32+48+60+32 = 172 >= 150), plus 2 lookahead -> 0..6.
        assert_eq!(super::visible_row_range(&rows, 0, 0., 150.), 0..6);
        // Scrolled to row 4: 1 lookahead before (3), covers 4..8 (192 >= 150), +2 after -> 3..10.
        assert_eq!(super::visible_row_range(&rows, 4, 0., 150.), 3..10);
        // Near the end: clamped to rows.len().
        assert_eq!(super::visible_row_range(&rows, 10, 0., 150.), 9..12);
    }
}
