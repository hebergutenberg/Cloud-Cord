//! The profile beside a DM (module 289287, `oD` → `oM` → `oE`). The account's assignment to
//! `2026-06-user-profile-sidebar-redesign` picks the layout, as `rD` does: the redesign is a 304px card
//! (`user-profile-sidebar-redesign`, measured in `design/dom/dm/loreanxavier-darker-cozy.json`), the classic panel a
//! 340px column (`user-profile-sidebar`, from the stylesheet only: no capture of it exists).
//!
//! Colours come from `profile_theme`: the sidebar wears the viewer's theme (`themeOverride`), its colours from
//! `theme_colors` or the avatar palette for a Nitro profile; any other profile draws unthemed on
//! `--chat-background-default` with its banner in `primaryColor ?? accent_color ?? avatar palette` (module 915614).

use super::profile_theme::{self, ProfileTheme};
use super::{Root, avatar_source, color, icon};
use crate::net::Request;
use crate::parity::Parity;
use crate::ui::tooltip::{Side, Tip};
use dc_markdown::Block;
use dc_state::{Id, User};
use gpui::{
    AnyElement, Context, FontWeight, Hsla, IntoElement, Rgba, ScrollHandle, SharedString, Window,
    div, hsla, img, linear_color_stop, linear_gradient, prelude::*, px, rgba,
};
use serde_json::Value;

thread_local! {
    /// The person whose DM profile is drawn: `oD`'s `c` (per mount), which keeps it up after a later read fails.
    static SHOWN_SIDEBAR: std::cell::Cell<Option<Id>> = const { std::cell::Cell::new(None) };
}

/// `lineClamp` of module 501925 (6 unless given), as the classic sidebar draws the bio.
const CLASSIC_BIO_LINES: usize = 6;

/// The space above and below each block of a bio: 4px on each side of a list item, whether it meets text or
/// another item (`ul`/`ol` `margin-block: 4px 0`, `li` `margin-bottom: 4px`; the margins between two items or a
/// nested list collapse to 4px), and none between lines of text, which are one `break-spaces` text.
pub(super) fn bio_list_gaps(blocks: &[Block]) -> Vec<(f32, f32)> {
    let listed = |block: Option<&Block>| matches!(block, Some(Block::ListItem { .. }));
    (0..blocks.len())
        .map(|at| {
            let here = listed(blocks.get(at));
            let before = at.checked_sub(1).and_then(|at| blocks.get(at));
            let top = if here || listed(before) { 4. } else { 0. };
            let bottom = if here && at + 1 == blocks.len() {
                4.
            } else {
                0.
            };
            (top, bottom)
        })
        .collect()
}

/// How far each block of a bio is indented: a list item sits inside its `ul` (`margin-inline: 16px 0`) or `ol`
/// (`margin-inline-start: calc(.4em + var(--totalCharacters) * .6em)` at 14px, `--totalCharacters` being the digits of
/// the list's last number), and a nested list adds its own 16px.
pub(super) fn bio_list_indents(blocks: &[Block]) -> Vec<f32> {
    let mut indents = vec![0.; blocks.len()];
    let mut at = 0;
    while at < blocks.len() {
        if !matches!(blocks[at], Block::ListItem { .. }) {
            at += 1;
            continue;
        }
        let end = (at..blocks.len())
            .find(|&index| !matches!(blocks[index], Block::ListItem { .. }))
            .unwrap_or(blocks.len());
        let last_number = blocks[at..end]
            .iter()
            .filter_map(|block| match block {
                Block::ListItem { number, .. } => *number,
                _ => None,
            })
            .max();
        let outer = match last_number {
            // Laid out in 1/64px units, cut down: 22.4px lands at 22.390625px.
            Some(number) => {
                let digits = number.to_string().len() as f32;
                ((0.4 * 14. + 0.6 * 14. * digits) * 64. + 1e-3).floor() / 64.
            }
            None => 16.,
        };
        for index in at..end {
            if let Block::ListItem { depth, .. } = blocks[index] {
                indents[index] = outer + 16. * f32::from(depth);
            }
        }
        at = end;
    }
    indents
}

/// A bullet as the client draws it for `list-style-position: outside` at 14px gg sans, measured on its renderer
/// against the `li`'s content box: the `disc` a filled 5px circle from x -16 and y 7, the `circle` of a nested list a
/// 6px ring of 1px from x -16.5 and y 6.5.
const DISC: (f32, f32, f32) = (-16., 7., 5.);
const CIRCLE: (f32, f32, f32) = (-16.5, 6.5, 6.);
/// The advance of the space ending a number marker ("1. "), 14px gg sans: the marker's text ends that far before
/// the `li`'s content box.
const MARKER_SPACE: f32 = 3.09375;

/// The bio a profile shows (`R` of module 501925): the changelog account's is the client's own text, "The latest
/// announcements ..." then "Catch up on past Changelogs here" with "here" linking the product blog, whatever its
/// profile says; anyone else's is theirs.
pub(super) fn shown_bio(user: Id, bio: Option<String>) -> Option<String> {
    if user != super::blocked::CHANGELOG_USER {
        return bio.map(|s| super::plugin_hooks::fake_profile_themes::visible_bio(&s).into_owned());
    }
    let mut catch_up = String::new();
    for (text, tag) in dc_intl::format_runs("RCYeBL", &[]) {
        match tag.as_deref() {
            Some("blogHook") => {
                catch_up.push_str(&format!("[{text}]({})", super::blocked::CHANGELOG_BLOG))
            }
            _ => catch_up.push_str(&text),
        }
    }
    Some(format!("{}\n\n{catch_up}", dc_intl::t("OJmNR9")))
}

/// `rP` of module 289287: the redesigned sidebar (variation 1).
pub(super) const SIDEBAR_REDESIGN: &str = "2026-06-user-profile-sidebar-redesign";
/// `r2` of module 289287: variation 1 hides "View Full Profile" in the redesigned footer.
pub(super) const HIDE_FULL_PROFILE_BUTTON: &str = "2026-04-hide-view-full-profile-button";
/// Module 643056: variations 1 and 2 enable badge management (six badges and an overflow count).
pub(super) const BADGE_MANAGEMENT: &str = "2026-08-badge-management";

/// The badges a managed list shows before its overflow count (`S.slice(0, 6)` in module 567556).
const MANAGED_BADGES: usize = 6;
/// Games the collection breadcrumb shows (`slice(0, 4)` in module 312294).
const BREADCRUMB_GAMES: usize = 4;
/// Wishlist items the breadcrumb shows (`E.slice(0, 3)`).
const BREADCRUMB_ITEMS: usize = 3;
/// `--custom-wishlist-breadcrumb-card-size` in the redesigned sidebar.
const WISHLIST_CARD: f32 = 78.;

thread_local! {
    /// The sidebar's scroller (`scrollerFade_S_xUx6`), read back for the bottom fade, per recipient.
    static SCROLL: std::cell::RefCell<(Option<Id>, ScrollHandle)> =
        std::cell::RefCell::new((None, ScrollHandle::new()));
}

fn dm_profile_scroll(user: Id) -> ScrollHandle {
    SCROLL.with(|cell| {
        let mut state = cell.borrow_mut();
        if state.0 != Some(user) {
            state.0 = Some(user);
            state.1.set_offset(gpui::point(px(0.), px(0.)));
        }
        state.1.clone()
    })
}

/// Colours of a profile card: background stops, overlay, and the tokens it resolves.
pub(super) struct Palette {
    pub theme: Option<ProfileTheme>,
    pub top: Rgba,
    pub bottom: Rgba,
    pub overlay: Hsla,
    /// `--text-default`.
    pub text: Hsla,
    /// `--interactive-text-default`, the mutuals.
    pub subtle: Hsla,
    pub themed: bool,
}

impl Palette {
    /// A token inside the card: the profile theme's resolution, or the client's own.
    pub(super) fn token(&self, name: &str) -> Rgba {
        match &self.theme {
            Some(theme) => theme.token(name),
            None => color(name),
        }
    }

    /// Badge / server-tag pill fill (`--opacity-white-24`/`40` on light custom themes).
    pub(super) fn pill_background(&self, hover: bool) -> Rgba {
        match &self.theme {
            Some(theme) => theme.pill_background(hover),
            None => color(if hover {
                "--background-mod-strong"
            } else {
                "--background-mod-subtle"
            }),
        }
    }

    /// Wishlist tile fill: `unthemed_token` when unthemed, `--background-mod-normal` on dark custom profile themes,
    /// and `--opacity-white-24` on light custom profile themes.
    pub(super) fn wishlist_tile_background(&self, unthemed_token: &str) -> Rgba {
        match &self.theme {
            Some(theme) if theme.light() => rgba(theme.tokens.color("--opacity-white-24")),
            Some(theme) => theme.token("--background-mod-normal"),
            None => color(unthemed_token),
        }
    }

    /// Widget add tile fill (`addButtonContainer_ECBSq8`).
    pub(super) fn tile_background(&self, hover: bool) -> Rgba {
        match &self.theme {
            Some(theme) => theme.tile_background(hover),
            None => color(if hover {
                "--background-mod-normal"
            } else {
                "--background-mod-subtle"
            }),
        }
    }

    /// `.profile_s3DB6Y` vertical backdrop (`top` solid for `banner_height`, then `top -> bottom`).
    pub(super) fn card_backdrop(&self, banner_height: f32) -> Option<gpui::Div> {
        let theme = self.theme.as_ref()?;
        let (start, end) = theme.card_gradient_stops();
        Some(
            div()
                .absolute()
                .inset_0()
                .rounded_t(px(16.))
                .flex()
                .flex_col()
                .child(
                    div()
                        .w_full()
                        .h(px(banner_height))
                        .flex_none()
                        .rounded_t(px(16.))
                        .bg(start),
                )
                .child(div().w_full().flex_1().bg(linear_gradient(
                    180.,
                    linear_color_stop(start, 0.),
                    linear_color_stop(end, 1.),
                ))),
        )
    }

    /// `.inner_P1YEjQ` 300px vertical overlay fade over `modal_background` (`253781.63b02f3f5d17fef5.css`),
    /// with explicit corner radii so GPUI's rectangular `overflow_hidden()` does not paint square corners.
    pub(super) fn modal_backdrop_rounded(
        &self,
        tl: f32,
        tr: f32,
        br: f32,
        bl: f32,
    ) -> Option<gpui::Div> {
        let theme = self.theme.as_ref()?;
        let (top, bottom) = theme.modal_inner_stops();
        Some(
            div()
                .absolute()
                .inset_0()
                .rounded_tl(px(tl))
                .rounded_tr(px(tr))
                .rounded_br(px(br))
                .rounded_bl(px(bl))
                .flex()
                .flex_col()
                .child(
                    div()
                        .w_full()
                        .h(px(300.))
                        .flex_none()
                        .rounded_tl(px(tl))
                        .rounded_tr(px(tr))
                        .bg(linear_gradient(
                            180.,
                            linear_color_stop(top, 0.),
                            linear_color_stop(bottom, 1.),
                        )),
                )
                .child(
                    div()
                        .w_full()
                        .flex_1()
                        .rounded_bl(px(bl))
                        .rounded_br(px(br))
                        .bg(bottom),
                ),
        )
    }
}

/// An entry of `mutual_friends`: a user object, or one wrapped as `{user}`.
pub(super) fn mutual_user(entry: &serde_json::Value) -> Option<dc_state::User> {
    let value = if entry["user"].is_object() {
        &entry["user"]
    } else {
        entry
    };
    dc_state::User::from_value(value)
}

/// Discord's snowflake epoch, for the account's creation date.
const EPOCH_MS: i64 = 1_420_070_400_000;

/// Module 743987: the snowflake's time through `An` of module 370480 (`toLocaleDateString` with a short month) in
/// the interface locale.
pub(super) fn member_since(user: Id) -> String {
    super::timestamps::short_month_date((user >> 22) as i64 + EPOCH_MS)
}

/// The sidebar's profile read (`oD`): `type: "sidebar"`, mutual friends' count unless a bot, the friends themselves
/// only in the redesign, mutual guilds always.
pub(super) fn sidebar_route(user: Id, bot: bool, redesign: bool) -> String {
    format!(
        "/users/{user}/profile?type=sidebar&with_mutual_guilds=true&with_mutual_friends={}&with_mutual_friends_count={}",
        !bot && redesign,
        !bot
    )
}

/// The games named by a profile's game widgets (`CURRENT_GAMES`, `FAVORITE_GAMES`, `PLAYED_GAMES`,
/// `WANT_TO_PLAY_GAMES`), each once, in widget order (module 312294 `eo`, after module 851767 `F`).
pub(super) fn widget_games(body: &Value) -> Vec<String> {
    let mut games: Vec<String> = Vec::new();
    for widget in body["widgets"].as_array().into_iter().flatten() {
        let data = &widget["data"];
        let kind = data["type"].as_str().unwrap_or_default();
        if !matches!(
            kind,
            "current_games" | "favorite_games" | "played_games" | "want_to_play_games"
        ) {
            continue;
        }
        for game in data["games"].as_array().into_iter().flatten() {
            if let Some(id) = game["game_id"].as_str()
                && !games.iter().any(|known| known == id)
            {
                games.push(id.to_owned());
            }
        }
    }
    games
}

/// `GET /games` takes at most twenty ids (module 920495).
pub(super) const GAMES_PER_FETCH: usize = 20;

/// The fetch key of one twenty-id batch of a profile's widget games; the first keeps the plain key.
pub(super) fn profile_games_key(user: Id, chunk: usize) -> String {
    if chunk == 0 {
        format!("profile-games:{user}")
    } else {
        format!("profile-games:{user}:{chunk}")
    }
}

/// Whether a fetch key is one of that profile's game batches.
pub(super) fn is_profile_games_key(key: &str, user: Id) -> bool {
    let base = format!("profile-games:{user}");
    key == base
        || key
            .strip_prefix(base.as_str())
            .is_some_and(|rest| rest.starts_with(':'))
}

fn games_route(ids: &[String]) -> String {
    let mut url = reqwest::Url::parse("https://discord.com/api/v9/games").expect("constant URL");
    for id in ids {
        url.query_pairs_mut().append_pair("game_ids", id);
    }
    format!("/games?{}", url.query().unwrap_or_default())
}

/// The size the collection breadcrumb asks its icons at: `getIconURL(48)` in `eo` of module 312294.
pub(super) const BREADCRUMB_ICON_SIZE: f32 = 48.;

/// A `GET /games` record's icon address (module 997013 `getIconURL`, through module 744700 `A`): only `media.icon`
/// names one. A `hash` is the application icon on the CDN (module 486020 `k`), a `url` is that address sized by module
/// 534573 `Ec`; an empty value, or any other type, has none. `side` is `kr(size * devicePixelRatio)`.
pub(super) fn game_icon_url(game: &Value, side: u32) -> Option<String> {
    let icon = &game["media"]["icon"];
    let value = icon["value"].as_str().filter(|value| !value.is_empty())?;
    match icon["type"].as_str()? {
        "hash" => {
            let id = game["id"].as_str().filter(|id| !id.is_empty())?;
            Some(super::cdn::app_icon(id, value, side))
        }
        "url" => Some(super::cdn::sized_picture(value, side)),
        _ => None,
    }
}

/// The user a `profile-games:` answer belongs to, for any of its twenty-id batches.
pub(super) fn profile_games_user(key: &str) -> Option<Id> {
    let rest = key.strip_prefix("profile-games:")?;
    rest.split(':').next()?.parse().ok()
}

/// Where the collection breadcrumb is drawn: `themeType` of the profile around it (module 996988).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BreadcrumbSurface {
    /// The profile popouts (`POPOUT`).
    Popout,
    /// The DM sidebar (`SIDEBAR`), redesigned or not.
    Sidebar { redesign: bool },
}

/// The layout values of the collection breadcrumb on one surface (`innerContainer_s6-upr` and its label).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct BreadcrumbMetrics {
    /// `padding`: 8px, `--space-12` in the sidebar that is not redesigned.
    pub pad: f32,
    /// The card's outer height: the 24px row and its padding.
    pub height: f32,
    /// The label's `body-sm/medium` (sidebar) or `body-xs/medium` (popouts) size and line height.
    pub label_size: f32,
    pub label_line: f32,
}

impl BreadcrumbSurface {
    pub(super) fn metrics(self) -> BreadcrumbMetrics {
        let pad = match self {
            Self::Sidebar { redesign: false } => 12.,
            _ => 8.,
        };
        let (label_size, label_line) = match self {
            Self::Sidebar { .. } => (14., 18.),
            Self::Popout => (12., 16.),
        };
        BreadcrumbMetrics {
            pad,
            height: BREADCRUMB_ICON_SIDE + pad * 2.,
            label_size,
            label_line,
        }
    }
}

/// `icon_s6-upr`: 24px tiles, 4px apart, `--radius-xs` corners.
pub(super) const BREADCRUMB_ICON_SIDE: f32 = 24.;
const BREADCRUMB_ICON_GAP: f32 = 4.;
const BREADCRUMB_ICON_RADIUS: f32 = 4.;

/// The breadcrumb's icons from the widget games in order and the `/games` records that have arrived (`E` of `eo`):
/// a game whose record has not arrived, or that has no icon, is left out (there is no placeholder), then the first
/// four. Each is `(id, name, icon address)`. The second value is how many games the widgets name (`d.length`).
pub(super) fn breadcrumb_icons(
    ids: &[String],
    records: &[&Value],
    side: u32,
) -> (Vec<(String, String, String)>, usize) {
    let shown = ids
        .iter()
        .filter_map(|id| {
            let game = records
                .iter()
                .find(|game| game["id"].as_str() == Some(id.as_str()))?;
            let url = game_icon_url(game, side)?;
            Some((
                id.clone(),
                game["name"].as_str().unwrap_or_default().to_owned(),
                url,
            ))
        })
        .take(BREADCRUMB_GAMES)
        .collect();
    (shown, ids.len())
}

/// `ed`'s `displayCount` and `gameCount`: the last icon shown carries "+N" (N the games not shown) when the widgets
/// name more than four games.
pub(super) fn breadcrumb_count(index: usize, shown: usize, total: usize) -> Option<usize> {
    (index + 1 == shown && total > BREADCRUMB_GAMES).then(|| total.saturating_sub(shown))
}

/// The cards `renderCards` of module 312294 makes from the widgets: one collection breadcrumb for every game widget
/// together, then one per personal widget (application widgets need their surfaces, which are not read here; clips
/// need their own experiment).
pub(super) fn widget_card_count(body: &Value) -> usize {
    let widgets = body["widgets"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let games = !widget_games(body).is_empty();
    let personal = widgets
        .iter()
        .filter(|widget| widget["data"]["type"] == "personal")
        .count();
    usize::from(games) + personal
}

/// The unowned items of a wishlist answer, in order (`items.filter(e => !e.isOwned)`), as sku ids.
pub(super) fn unowned_wishlist(body: &Value) -> Vec<String> {
    body["wishlist_items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|item| item["is_owned"] != true)
        .filter_map(|item| {
            item["sku_id"]
                .as_str()
                .or_else(|| item["sku"]["id"].as_str())
                .map(str::to_owned)
        })
        .collect()
}

/// Every item of a wishlist answer (including owned items), as `(sku_id, is_owned)`.
pub(super) fn wishlist_entries(body: &Value) -> Vec<(String, bool)> {
    body["wishlist_items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let sku = item["sku_id"]
                .as_str()
                .or_else(|| item["sku"]["id"].as_str())?
                .to_owned();
            Some((sku, item["is_owned"] == true))
        })
        .collect()
}

/// What a managed badge list shows: how many badges, and the overflow count (`D ? [S.slice(0,6)]`, `M`).
pub(super) fn managed_badges(count: usize, managed: bool) -> (usize, usize) {
    if managed {
        (
            count.min(MANAGED_BADGES),
            count.saturating_sub(MANAGED_BADGES),
        )
    } else {
        (count, 0)
    }
}

impl Root {
    pub(super) fn sidebar_redesign(&self) -> bool {
        self.stores.experiments.variant(SIDEBAR_REDESIGN) == Some(1)
    }

    fn full_profile_button_hidden(&self) -> bool {
        self.stores.experiments.variant(HIDE_FULL_PROFILE_BUTTON) == Some(1)
    }

    pub(super) fn badge_management(&self) -> bool {
        matches!(
            self.stores.experiments.variant(BADGE_MANAGEMENT),
            Some(1 | 2)
        )
    }

    /// The route `oD` reads the DM recipient's profile with.
    pub(super) fn dm_profile_route(&self, user: Id) -> String {
        let bot = self.stores.users.get(&user).is_some_and(|known| known.bot);
        sidebar_route(user, bot, self.sidebar_redesign())
    }

    /// The first two colours of the user's avatar palette, once the avatar has loaded.
    pub(super) fn avatar_palette_pair(&self, user: &User) -> Option<[u32; 2]> {
        let key = avatar_source(user).0;
        let picture = self.images.get(&key)?;
        profile_theme::palette_pair(&profile_theme::cached_palette(&key, picture))
    }

    /// The profile's theme on a surface, or `None` for an unthemed card. `sidebar` is the DM sidebar, whose theme is
    /// the viewer's (`themeOverride`).
    pub(super) fn profile_theme(
        &self,
        user: Id,
        guild: Option<Id>,
        sidebar: bool,
    ) -> Option<ProfileTheme> {
        if super::plugin_hooks::no_profile_themes::blocks(
            user,
            self.stores.current_user.as_ref().map(|me| me.id),
        ) {
            return None;
        }
        let body = self.fetched.get(&format!("profile:{user}"))?;
        let known = self
            .stores
            .users
            .get(&user)
            .or_else(|| self.stores.current_user.as_ref().filter(|me| me.id == user));
        let own_nitro = self
            .stores
            .current_user
            .as_ref()
            .is_some_and(|me| me.id == user)
            && self.premium() == dc_state::premium::PremiumType::Nitro;
        let palette = known.and_then(|known| self.avatar_palette_pair(known));
        let colours = super::plugin_hooks::fake_profile_themes::profile_colors(
            body,
            profile_theme::profile_colours_for(body, palette, guild, own_nitro),
            guild,
        )?;
        let viewer = super::theme();
        Some(ProfileTheme::new(
            colours,
            sidebar.then_some(viewer),
            viewer,
            self.pref_on("sync_profile_themes", false),
        ))
    }

    pub(super) fn profile_palette(&self, user: Id, guild: Option<Id>, sidebar: bool) -> Palette {
        match self.profile_theme(user, guild, sidebar) {
            Some(theme) => Palette {
                top: theme.primary,
                bottom: theme.secondary,
                overlay: theme.overlay.into(),
                text: theme.token("--text-default").into(),
                subtle: theme.token("--interactive-text-default").into(),
                themed: true,
                theme: Some(theme),
            },
            None => {
                let surface = color(if super::settings::client_theme::active().is_some() {
                    "--background-surface-high"
                } else {
                    "--chat-background-default"
                });
                Palette {
                    top: surface,
                    bottom: surface,
                    overlay: hsla(0., 0., 0., 0.),
                    text: color("--text-default").into(),
                    subtle: color("--interactive-text-default").into(),
                    themed: false,
                    theme: None,
                }
            }
        }
    }

    pub(super) fn dm_palette(&self, user: Id) -> Palette {
        self.profile_palette(user, None, true)
    }

    /// The banner's fill (module 915614): `primaryColor` (`themeColors[0] ?? accentColor`), else the avatar's first
    /// palette colour, `PRIMARY_800` while that loads.
    pub(super) fn profile_banner_fill(&self, user: &User, guild: Option<Id>) -> Rgba {
        let body = self.fetched.get(&format!("profile:{}", user.id));
        let no_themes = super::plugin_hooks::no_profile_themes::blocks(
            user.id,
            self.stores.current_user.as_ref().map(|me| me.id),
        );
        let listed = body.and_then(|body| {
            let theme = |profile: &Value| {
                (!no_themes)
                    .then(|| profile["theme_colors"][0].as_u64())
                    .flatten()
            };
            let for_guild = guild.is_some_and(|g| {
                body["guild_member_profile"]["guild_id"].as_str() == Some(g.to_string().as_str())
            });
            for_guild
                .then(|| theme(&body["guild_member_profile"]))
                .flatten()
                .or_else(|| theme(&body["user_profile"]))
                .or_else(|| body["user_profile"]["accent_color"].as_u64())
                .or_else(|| body["user"]["accent_color"].as_u64())
        });
        if let Some(value) = listed {
            return rgba(((value as u32) << 8) | 0xff);
        }
        match self.avatar_palette_pair(user) {
            Some([first, _]) => rgba((first << 8) | 0xff),
            None => color("--primary-800"),
        }
    }

    /// The bio as markdown in `body-sm/normal`: 14px on 18px lines, links in `--text-link` and clickable, list
    /// items behind their markers (`PROFILE_BIO_RULES` keep `list`, module 605275 `ef`).
    pub(super) fn bio(&self, bio: &str, text: Hsla, cx: &mut Context<Self>) -> impl IntoElement {
        self.bio_blocks(&dc_markdown::parse(bio), text, cx)
    }

    /// A bio's blocks one under another. A list item sits behind a disc (a circle when nested) or its number, 16px in
    /// per level, with 4px between it and what is around it (`.markup_ku1OHH ul`: `margin-block: 4px 0`,
    /// `margin-inline: 16px 0`; `li`: `margin-bottom: 4px`). The marker is drawn as for the 14px text of an embed.
    fn bio_blocks(&self, blocks: &[Block], text: Hsla, cx: &mut Context<Self>) -> gpui::Div {
        let gaps = bio_list_gaps(blocks);
        let indents = bio_list_indents(blocks);
        div()
            .flex()
            .flex_col()
            .children(blocks.iter().zip(gaps).zip(indents).map(
                |((block, (top, bottom)), indent)| {
                    let spans = super::block_spans(block).to_vec();
                    let pieces = spans
                        .iter()
                        .map(|span| self.piece(span, text, 14., 400., 18.))
                        .collect();
                    let links = super::link_runs(&spans);
                    let root = cx.weak_entity();
                    let line = crate::inline::inline(pieces, px(18.))
                        .direction(crate::inline::Direction::AutoStart)
                        .on_piece_click(move |piece, _, cx| {
                            if let Some(Some((url, _))) = links.get(piece).cloned() {
                                let _ = root
                                    .update(cx, |this, cx| this.follow_untrusted_link(&url, cx));
                            }
                        });
                    let Block::ListItem { depth, number, .. } = block else {
                        return div()
                            .mt(px(top))
                            .mb(px(bottom))
                            .child(line)
                            .into_any_element();
                    };
                    // `::marker`: "{n}. " in tabular figures ending at the content box, or the bullet.
                    let marker = match number {
                        Some(number) => div()
                            .absolute()
                            .top(px(0.))
                            .right(gpui::relative(1.))
                            .pr(px(MARKER_SPACE))
                            .whitespace_nowrap()
                            .text_size(px(14.))
                            .line_height(px(18.))
                            .font_weight(FontWeight(400.))
                            .font_features(super::voice_message::tnum())
                            .text_color(text)
                            .child(format!("{number}."))
                            .into_any_element(),
                        None => {
                            let (left, top, size) = if *depth == 0 { DISC } else { CIRCLE };
                            let bullet = div()
                                .absolute()
                                .left(px(left))
                                .top(px(top))
                                .size(px(size))
                                .rounded_full();
                            if *depth == 0 {
                                bullet.bg(text).into_any_element()
                            } else {
                                bullet.border_1().border_color(text).into_any_element()
                            }
                        }
                    };
                    div()
                        .relative()
                        .mt(px(top))
                        .mb(px(bottom))
                        .ml(px(indent))
                        .min_h(px(18.))
                        .child(marker)
                        .child(line)
                        .into_any_element()
                },
            ))
    }

    /// A forum's guidelines: markdown lines one under another, list markers left as they are parsed.
    pub(super) fn markup_lines(
        &self,
        markup: &str,
        text: Hsla,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let blocks = dc_markdown::parse(markup);
        div().flex().flex_col().children(blocks.iter().map(|block| {
            let spans = super::block_spans(block).to_vec();
            let pieces = spans
                .iter()
                .map(|span| self.piece(span, text, 14., 400., 18.))
                .collect();
            let links = super::link_runs(&spans);
            let root = cx.weak_entity();
            crate::inline::inline(pieces, px(18.))
                .direction(crate::inline::Direction::AutoStart)
                .on_piece_click(move |piece, _, cx| {
                if let Some(Some((url, _))) = links.get(piece).cloned() {
                    let _ = root.update(cx, |this, cx| this.follow_untrusted_link(&url, cx));
                }
            })
        }))
    }

    /// The bio clamped to `lines` lines, the last ending in an ellipsis when more follows (`-webkit-line-clamp` of
    /// `descriptionClamp_BcddaK` and of the `lineClamp` Text of module 501925). The clamp counts the lines of every
    /// paragraph, so the paragraphs are one text here, a line break between them. `cut` says whether lines were left
    /// out.
    pub(super) fn bio_clamped(
        &self,
        bio: &str,
        text: Hsla,
        lines: usize,
        cut: std::rc::Rc<std::cell::Cell<bool>>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let blocks = dc_markdown::parse(bio);
        // A list is a block of its own in the bio's markup: the bio is drawn block by block, and the 55px cap of
        // `maxBioHeight_BcddaK` (with View Full Bio) cuts it.
        if blocks
            .iter()
            .any(|block| matches!(block, Block::ListItem { .. }))
        {
            return self.bio_blocks(&blocks, text, cx).into_any_element();
        }
        let mut pieces: Vec<crate::inline::Piece> = Vec::new();
        let mut links = Vec::new();
        for (at, block) in blocks.iter().enumerate() {
            let spans = super::block_spans(block).to_vec();
            let block_pieces: Vec<crate::inline::Piece> = spans
                .iter()
                .map(|span| self.piece(span, text, 14., 400., 18.))
                .collect();
            // Every paragraph after the first starts on its own line, an empty or emoji-only one too: the break
            // takes the style of the first text piece found.
            if at > 0
                && let Some(first) = block_pieces
                    .iter()
                    .chain(pieces.iter())
                    .find(|piece| piece.image.is_none())
            {
                let mut gap = first.clone();
                gap.text = "\n".to_owned();
                gap.boxed = None;
                gap.hover = None;
                gap.hover_underline = false;
                gap.underline = false;
                gap.strike = false;
                gap.gradient = None;
                pieces.push(gap);
                links.push(None);
            }
            links.extend(super::link_runs(&spans));
            pieces.extend(block_pieces);
        }
        let root = cx.weak_entity();
        crate::inline::inline(pieces, px(18.))
            .line_clamp(lines, cut)
            .direction(crate::inline::Direction::AutoStart)
            .on_piece_click(move |piece, _, cx| {
                if let Some(Some((url, _))) = links.get(piece).cloned() {
                    let _ = root.update(cx, |this, cx| this.follow_untrusted_link(&url, cx));
                }
            })
            .into_any_element()
    }

    /// `avatars_NbMTpy` at size 16: up to three mutual friends, each overlapping the next by 3px (module 791556).
    pub(super) fn mutual_avatars(&self, body: Option<&serde_json::Value>) -> impl IntoElement {
        let mut users: Vec<dc_state::User> = body
            .and_then(|body| body["mutual_friends"].as_array())
            .into_iter()
            .flatten()
            .filter_map(mutual_user)
            .collect();
        users.sort_by_cached_key(|user| {
            std::cmp::Reverse(
                self.stores
                    .private_channels
                    .iter()
                    .filter(|channel| channel.kind == 1 && channel.recipients.contains(&user.id))
                    .map(|channel| channel.last_message_id)
                    .max()
                    .unwrap_or_default(),
            )
        });
        users.truncate(3);
        let last = users.len().saturating_sub(1);
        div()
            .flex()
            .items_center()
            .children(users.into_iter().enumerate().map(|(index, user)| {
                let picture = self.images.get(&avatar_source(&user).0).cloned();
                div()
                    .size(px(16.))
                    .rounded_full()
                    .when(index != last, |this| this.mr(px(-3.)))
                    .children(picture.map(|picture| img(picture).size(px(16.)).rounded_full()))
            }))
    }

    pub(super) fn mutual_guild_icons(
        &self,
        body: Option<&serde_json::Value>,
        palette: &Palette,
    ) -> impl IntoElement {
        let specs = mutual_guild_icon_specs(body, &self.stores.guilds);
        let last = specs.len().saturating_sub(1);
        let bg = palette.token("--background-surface-highest");
        div()
            .flex()
            .items_center()
            .children(specs.into_iter().enumerate().map(move |(index, spec)| {
                let picture = self.images.get(&format!("guild:{}", spec.id)).cloned();
                if picture.is_none()
                    && let Some(hash) = spec.icon_hash.as_deref()
                {
                    self.images.want(
                        format!("guild:{}", spec.id),
                        super::guild_icon_url(spec.id, hash),
                    );
                }
                div()
                    .size(px(18.))
                    .rounded(px(6.))
                    .p(px(1.))
                    .bg(bg)
                    .when(index != last, |this| this.mr(px(-3.)))
                    .child(
                        div()
                            .size(px(16.))
                            .rounded(px(5.))
                            .overflow_hidden()
                            .bg(color("--background-mod-muted"))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(8.))
                            .font_weight(FontWeight(600.))
                            .text_color(palette.text)
                            .children(picture.map(|img_arc| {
                                img(img_arc)
                                    .size(px(16.))
                                    .rounded(px(5.))
                                    .object_fit(gpui::ObjectFit::Cover)
                            }))
                            .when(!self.images.contains_key(&format!("guild:{}", spec.id)), |this| {
                                this.child(spec.acronym)
                            }),
                    )
            }))
    }

    /// `container_IqWmhA managed_IqWmhA` (module 567556): the badges in a pill, six and a "+N" overflow button when
    /// badge management is on. `None` without badges.
    pub(super) fn badge_pill(
        &self,
        place: &'static str,
        user: Id,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.badge_pill_in(place, user, self.guild, palette, cx)
    }

    pub(super) fn badge_pill_in(
        &self,
        place: &'static str,
        user: Id,
        guild: Option<Id>,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let mut badges = self.profile_badges_in(place, user, guild, cx);
        if let Some(platform) =
            self.platform_icons(user, super::plugin_hooks::PlatformPlace::Profile, cx)
        {
            badges.insert(0, platform);
        }
        if badges.is_empty() {
            return None;
        }
        // Module 567556 `e8`: `isTargetUserBot` (the user's `bot`) turns badge management off and `eJ` draws the list
        // without the `managed_IqWmhA` pill (`ea && !isTargetUserBot`): bare `container_IqWmhA` (`margin: 1px 0`).
        let bot = self.stores.users.get(&user).is_some_and(|known| known.bot);
        let (shown, overflow) = managed_badges(
            badges.len(),
            self.badge_management() && !bot && !super::plugin_hooks::equi_tweaks::show_all_badges(),
        );
        badges.truncate(shown);
        let username = self
            .stores
            .users
            .get(&user)
            .or_else(|| self.stores.current_user.as_ref().filter(|me| me.id == user))
            .map(|known| known.display_name().to_owned());
        let hover = palette.pill_background(true);
        let overflow_button = (overflow > 0).then(|| {
            // `overflowSlot_IqWmhA overflowButton_IqWmhA`: "+N" in `body-sm/normal` `text-default`; it opens the badge
            // directory (`openBadgeDirectoryModal`) for this user.
            let tip = Tip::body(
                super::tooltip::Body::Text(dc_intl::t!("eIHfGZ", overflow_count = overflow).into()),
                Side::Top,
            )
            .after(300);
            let target = div()
                .id(SharedString::from(format!("{place}-badge-overflow-{user}")))
                .h(px(20.))
                .min_w(px(20.))
                .px(px(2.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_size(px(14.))
                .line_height(px(18.))
                .text_color(palette.token("--text-default"))
                .child(dc_intl::t!("n7CiSK", count = overflow))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_badge_modal(Some(user), username.clone(), None, false, cx);
                }));
            self.with_tip(
                format!("{place}-badge-overflow-tip-{user}"),
                tip,
                target,
                cx,
            )
            .into_any_element()
        });
        Some(
            div()
                .id(SharedString::from(format!("{place}-badges-{user}")))
                .parity(match place {
                    "popout" => "popout-badges",
                    "full-profile" => "full-profile-badges",
                    "profile-editor" => "profile-editor-badges",
                    _ => "dm-profile-badges",
                })
                // `.container_IqWmhA`: 20px icons + 1px padding + 1px border = 24px outer height.
                .when(!bot, |this| {
                    this.min_h(px(24.))
                        .mx(px(-1.))
                        .px(px(3.))
                        .py(px(1.))
                        .border_1()
                        .border_color(palette.token("--border-muted"))
                        .rounded(px(8.))
                        .bg(palette.pill_background(false))
                        .hover(move |this| this.bg(hover))
                })
                .when(bot, |this| this.my(px(1.)))
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(2.))
                .children(badges)
                .children(overflow_button)
                .into_any_element(),
        )
    }

    /// Server tag chiplet matching the 24px profile badge pill border and surface.
    pub(super) fn profile_server_tag_pill(
        &self,
        tag: &dc_state::ServerTag,
        palette: &Palette,
    ) -> gpui::Div {
        let badge = tag
            .badge_url()
            .and_then(|url| self.images.get(&url).cloned());
        div()
            .h(px(24.))
            .px(px(6.))
            .border_1()
            .border_color(palette.token("--border-muted"))
            .rounded(px(8.))
            .bg(palette.pill_background(false))
            .flex()
            .items_center()
            .gap(px(4.))
            .children(badge.map(|image| img(image).size(px(14.)).rounded(px(3.))))
            .child(
                div()
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .font_weight(FontWeight(600.))
                    .text_color(palette.token("--text-default"))
                    .child(tag.tag.clone()),
            )
    }

    /// The pill as the official profiles draw it (module 534400 without `disableGuildProfile`): a press opens the
    /// server's tag card beside it. The lists (direct messages, members, voice) draw the plain chip.
    pub(super) fn profile_server_tag_button(
        &self,
        tag: &dc_state::ServerTag,
        palette: &Palette,
        key: String,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let guild = tag.guild_id;
        let anchor_key = key.clone();
        self.profile_server_tag_pill(tag, palette)
            .id(gpui::SharedString::from(key.clone()))
            .relative()
            .cursor_pointer()
            .child(self.anchor_probe(key))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                let anchor = this.tip_anchors.borrow().get(anchor_key.as_str()).copied();
                if let Some(anchor) = anchor {
                    this.open_guild_tag_popout(guild, anchor, cx);
                }
            }))
    }

    /// `displayNameRow` and `usernameAndPronounsRow` of module 465829, with the note button (module 243166) after the
    /// name in the sidebar and the bot popout (`note_visible`: shown while hovering; `None`: no note button). `large`
    /// is `displayNameSize: "lg"` (`heading-xl/semibold`, the bot profile modal of module 148540, whose names open
    /// nothing). With a guild the name is the member's (`getName(guild, channel, user)`).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn profile_names(
        &self,
        place: &'static str,
        user: &User,
        guild: Option<Id>,
        palette: &Palette,
        note_visible: Option<bool>,
        large: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let user_id = user.id;
        let body = self.fetched.get(&format!("profile:{user_id}"));
        let pronouns = body
            .and_then(|body| {
                let for_guild = guild.is_some_and(|g| {
                    body["guild_member_profile"]["guild_id"].as_str()
                        == Some(g.to_string().as_str())
                });
                for_guild
                    .then(|| {
                        body["guild_member_profile"]["pronouns"]
                            .as_str()
                            .filter(|pronouns| !pronouns.is_empty())
                    })
                    .flatten()
                    .or_else(|| body["user_profile"]["pronouns"].as_str())
            })
            .filter(|pronouns| !pronouns.is_empty())
            .map(str::to_owned);
        let has_pronouns = pronouns.is_some();
        // Not in the pinned client: UserVoiceShow (`plugin_hooks/user_voice_show.rs`).
        let voice =
            self.user_voice_indicator(user.id, super::plugin_hooks::VoicePlace::Profile, cx);
        let note = Some(self.stores.notes.text_of(user_id))
            .filter(|note| !note.is_empty())
            .map(str::to_owned);
        let note_button = {
            let (glyph, label) = match &note {
                Some(_) => ("profile_note", dc_intl::t!("gs+qcM")),
                None => ("profile_note_add", dc_intl::t!("1ZZtts")),
            };
            let text: SharedString = note.clone().unwrap_or_else(|| label.to_owned()).into();
            let tip = Tip::body(super::tooltip::Body::Text(text), Side::Top);
            let strong = palette.token("--icon-strong");
            let target = div()
                .id(SharedString::from(format!("{place}-note-{user_id}")))
                .size(px(24.))
                .p(px(4.))
                .cursor_pointer()
                .when(note_visible != Some(true), |this| this.opacity(0.))
                .child(
                    gpui::svg()
                        .path(format!("icons/{glyph}.svg"))
                        .size(px(16.))
                        .text_color(palette.token("--icon-subtle"))
                        .hover(move |this| this.text_color(strong)),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_full_profile(user_id, window, cx);
                }));
            self.with_tip(format!("{place}-note-tip-{user_id}"), tip, target, cx)
        };
        // `an` of module 289287 (a non-user bot: the system account, or a bot tagged `0000`): the names open nothing
        // (`onClickName` is unset) and there is no note button.
        let non_user_bot = user.non_user_bot();
        let display_name = self
            .smyn_first_name(
                user,
                guild,
                super::plugin_hooks::show_me_your_name::Place::ProfilePopout,
            )
            .unwrap_or_else(|| {
                if guild.is_some() {
                    self.guild_display_name(user)
                } else {
                    self.dm_display_name(user)
                }
            });
        let open = move |id: &'static str, cx: &mut Context<Self>| {
            div()
                .id(SharedString::from(format!("{place}-{id}-{user_id}")))
                .when(!non_user_bot && !large, |this| {
                    this.cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_full_profile(user_id, window, cx);
                        }))
                })
        };
        // Module 465829 `_`: the tag of `u.r(user)` (module 296948: `SYSTEM_DM` for the system account, `BOT` for a
        // bot) after the name and a space (`vertical-align: baseline`: its bottom on the 20px name's baseline, 19px
        // into the 24px line), and `isBot_C2XpHA` on the username row (8px above it, 6px between its items).
        let tag_kind = if user.system {
            Some(super::message_header::AppTag::Official)
        } else if user.bot && !super::plugin_hooks::more_user_tags_hides_bot_tag() {
            Some(super::message_header::AppTag::App {
                verified: user.verified_bot(),
            })
        } else {
            None
        };
        let strong = palette.token("--text-strong");
        let default = palette.token("--text-default");
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(if large { 32. } else { 24. }))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        open("name", cx)
                            .min_w(px(0.))
                            .text_size(px(if large { 24. } else { 20. }))
                            .line_height(px(if large { 32. } else { 24. }))
                            .font_weight(FontWeight(600.))
                            .text_color(default)
                            .flex()
                            .items_start()
                            .child(super::name_styles::name(
                                format!("{place}-name-{user_id}"),
                                display_name,
                                self.name_styles(user, guild).as_ref(),
                                super::name_styles::Display::Animated,
                            ))
                            .when_some(tag_kind, |this, kind| {
                                // The tag's bottom on the name's baseline: 3px down in the 24px line; the 32px line
                                // of `heading-xl` puts it 4px lower (GAP: not measured in a capture).
                                this.child(div().flex_none().child("\u{a0}")).child(
                                    self.app_tag_px(kind, format!("{place}-app-tag-{user_id}"), cx)
                                        .mt(px(if large { 7. } else { 3. })),
                                )
                            })
                            .children(self.more_user_tags_profile_tag(user, guild).map(|tag| {
                                div()
                                    .flex_none()
                                    .mt(px(if large { 7. } else { 3. }))
                                    .child(tag)
                            })),
                    )
                    .when(!non_user_bot && note_visible.is_some(), |this| {
                        this.child(div().flex_none().self_start().child(note_button))
                    }),
            )
            .child(
                div()
                    .when(tag_kind.is_some(), |this| this.mt(px(8.)))
                    .min_h(px(24.))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_y(px(if large { 4. } else { 2. }))
                    .gap_x(px(if has_pronouns || tag_kind.is_some() {
                        6.
                    } else {
                        9.33
                    }))
                    .text_size(px(14.))
                    .line_height(px(18.))
                    .text_color(strong)
                    // Module 297413 with `forceUsername`: concealed under Streamer Mode's Hide Personal Information.
                    .child({
                        let (shown, concealed) = self.profile_username(user);
                        self.streamer_tip(
                            format!("{place}-username-streamer-{user_id}"),
                            concealed,
                            open("username", cx).child(shown),
                            cx,
                        )
                    })
                    .children(voice)
                    .when_some(pronouns, |this, pronouns| {
                        let tip = Tip::text(dc_intl::t!("GI2A8C"), Side::Top).after(300);
                        let target = div()
                            .id(SharedString::from(format!("{place}-pronouns-{user_id}")))
                            .mr(px(2.))
                            .child(pronouns);
                        // `dotSpacer_C2XpHA`: 4px in `--text-default`, 1px of margin each side.
                        this.child(
                            div()
                                .mx(px(1.))
                                .flex_none()
                                .size(px(4.))
                                .rounded_full()
                                .bg(default),
                        )
                        .child(self.with_tip(
                            format!("{place}-pronouns-tip-{user_id}"),
                            tip,
                            target,
                            cx,
                        ))
                    })
                    .children(
                        (!super::plugin_hooks::declutter::hides_clan_tag())
                            .then_some(user.tag.as_ref())
                            .flatten()
                            .map(|tag| {
                                if let Some(url) = tag.badge_url()
                                    && !self.images.contains_key(&url)
                                {
                                    self.want_image(url.clone(), url, cx);
                                }
                                self.profile_server_tag_button(
                                    tag,
                                    palette,
                                    format!("{place}-tag-{user_id}"),
                                    cx,
                                )
                            }),
                    )
                    .children(self.badge_pill(place, user_id, palette, cx)),
            )
    }

    /// Classic DM sidebar collapsible Mutual Servers (`oR`) and Mutual Friends (`oL`) sections
    /// (modules 289287, 503062, 51943). Expanding Mutual Friends fetches `with_mutual_friends=true`
    /// if the cached sidebar profile only carried `mutual_friends_count`.
    fn classic_sidebar_mutuals(
        &mut self,
        user_id: Id,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let body = self.fetched.get(&format!("profile:{user_id}")).cloned()?;
        let server_ids: Vec<(Id, Option<String>)> = body["mutual_guilds"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|g| {
                let id = g["id"].as_str()?.parse::<Id>().ok()?;
                let nick = g["nick"].as_str().map(str::to_owned);
                Some((id, nick))
            })
            .collect();
        let friends: Vec<User> = body["mutual_friends"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(mutual_user)
            .collect();
        let friend_count = if !friends.is_empty() || body["mutual_friends"].is_array() {
            friends.len()
        } else {
            body["mutual_friends_count"].as_u64().unwrap_or(0) as usize
        };
        let server_count = server_ids.len();
        if server_count == 0 && friend_count == 0 {
            return None;
        }
        let servers_open = self.dm_mutual_servers_open;
        let friends_open = self.dm_mutual_friends_open;
        let has_friend_list = body["mutual_friends"].is_array();
        let strong: Hsla = palette.token("--text-strong").into();
        let subtle: Hsla = palette.token("--text-muted").into();
        let row_hover = palette.token("--background-mod-subtle");
        let divider = palette.token("--border-subtle");
        let dot_cutout = "--user-profile-overlay-background";

        let server_guild_ids: Vec<Id> = server_ids.iter().map(|(gid, _)| *gid).collect();
        self.prefetch_mutual_server_members(&server_guild_ids, user_id);

        let servers_section = (server_count > 0).then(|| {
            let title = dc_intl::t!("eE3oep", count = server_count as f64).to_string();
            let rows: Vec<AnyElement> = if servers_open {
                server_ids
                    .iter()
                    .filter_map(|(gid, _nick)| {
                        let known = self.stores.guilds.iter().find(|g| g.id == *gid)?;
                        let name = known.name.clone();
                        let label = dc_intl::t!("Ce2iXp", guildName = name.clone()).to_string();
                        let picture = self.images.get(&format!("guild:{gid}")).cloned();
                        let leading = div()
                            .size(px(32.))
                            .flex_none()
                            .rounded(px(10.))
                            .overflow_hidden()
                            .bg(palette.token("--background-base-lower"))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(12.))
                            .text_color(strong)
                            .when_some(picture, |d, pic| d.child(img(pic).size(px(32.))))
                            .when(self.images.get(&format!("guild:{gid}")).is_none(), |d| {
                                d.child(
                                    name.chars()
                                        .next()
                                        .unwrap_or('?')
                                        .to_uppercase()
                                        .to_string(),
                                )
                            })
                            .into_any_element();
                        let gid = *gid;
                        let details = self.mutual_server_details(
                            "dm-sidebar",
                            gid,
                            user_id,
                            subtle,
                            strong,
                            cx,
                        );
                        Some(
                            self.mutual_row(
                                SharedString::from(format!("dm-sidebar-server-{gid}")),
                                leading,
                                name,
                                strong,
                                row_hover,
                            )
                            .aria_label(label)
                            .children(details)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select(gid, None);
                                cx.notify();
                            }))
                            .into_any_element(),
                        )
                    })
                    .collect()
            } else {
                Vec::new()
            };
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .id("dm-sidebar-mutual-servers-toggle")
                        .cursor_pointer()
                        .py(px(4.))
                        .flex()
                        .items_center()
                        .justify_between()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.dm_mutual_servers_open = !this.dm_mutual_servers_open;
                            cx.notify();
                        }))
                        .child(
                            div()
                                .text_size(px(13.))
                                .font_weight(FontWeight(600.))
                                .text_color(strong)
                                .child(title),
                        )
                        .child(icon(
                            if servers_open {
                                "chevron_down"
                            } else {
                                "chevron_right"
                            },
                            14.,
                            "--interactive-icon-default",
                        )),
                )
                .children(rows)
        });

        let friends_section = (friend_count > 0).then(|| {
            let title = dc_intl::t!("5s9jl+", count = friend_count as f64).to_string();
            let rows: Vec<AnyElement> = if friends_open {
                friends
                    .into_iter()
                    .map(|friend| {
                        let (avatar_key, avatar_url) = avatar_source(&friend);
                        let picture = self.images.get(&avatar_key).cloned();
                        if picture.is_none() {
                            self.want_image(avatar_key, avatar_url, cx);
                        }
                        let status = self
                            .stores
                            .known_status(friend.id)
                            .cloned()
                            .unwrap_or_else(|| "offline".to_owned());
                        let mobile = super::plugin_hooks::mobile_status(
                            &self.stores,
                            friend.id,
                            self.stores.presence.is_mobile_online(friend.id),
                        );
                        let subtext = self.mutual_friend_subtext(friend.id);
                        let leading = div()
                            .relative()
                            .size(px(32.))
                            .children(picture.map(|pic| img(pic).size(px(32.)).rounded_full()))
                            .child(super::status_dot_40_mobile(&status, mobile, dot_cutout))
                            .into_any_element();
                        let friend_id = friend.id;
                        let friend_user = friend.clone();
                        self.mutual_row_with_subtext(
                            SharedString::from(format!("dm-sidebar-friend-{friend_id}")),
                            leading,
                            friend.display_name().to_owned(),
                            subtext,
                            strong,
                            subtle,
                            row_hover,
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.stores.users.entry(friend_id).or_insert_with(|| friend_user.clone());
                            this.open_full_profile(friend_id, window, cx);
                        }))
                        .on_mouse_down(
                            gpui::MouseButton::Right,
                            cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                this.open_context_menu(
                                    super::context_menu::Target::User {
                                        user: friend_id,
                                        guild: None,
                                    },
                                    ev.position,
                                    cx,
                                );
                            }),
                        )
                        .into_any_element()
                    })
                    .collect()
            } else {
                Vec::new()
            };
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .id("dm-sidebar-mutual-friends-toggle")
                        .cursor_pointer()
                        .py(px(4.))
                        .flex()
                        .items_center()
                        .justify_between()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.dm_mutual_friends_open = !this.dm_mutual_friends_open;
                            if this.dm_mutual_friends_open && !has_friend_list {
                                let route = format!(
                                    "/users/{user_id}/profile?type=sidebar&with_mutual_guilds=true&with_mutual_friends=true&with_mutual_friends_count=true"
                                );
                                let _ = this.requests.send(crate::net::Request::Fetch {
                                    key: format!("profile:{user_id}"),
                                    route,
                                });
                            }
                            cx.notify();
                        }))
                        .child(
                            div()
                                .text_size(px(13.))
                                .font_weight(FontWeight(600.))
                                .text_color(strong)
                                .child(title),
                        )
                        .child(icon(
                            if friends_open {
                                "chevron_down"
                            } else {
                                "chevron_right"
                            },
                            14.,
                            "--interactive-icon-default",
                        )),
                )
                .children(rows)
        });

        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .children(servers_section)
                .when(server_count > 0 && friend_count > 0, |col| {
                    col.child(div().w_full().h(px(1.)).bg(divider))
                })
                .children(friends_section)
                .into_any_element(),
        )
    }

    /// `mutuals_PXYMZ1` (module 791556): avatars and the friends' count, a dot, the servers' count; `body-xs` when both
    /// show, `body-sm` for one. Each opens the full profile on its tab.
    pub(super) fn profile_mutuals(
        &self,
        place: &'static str,
        user: Id,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let body = self.fetched.get(&format!("profile:{user}"));
        for mutual in body
            .and_then(|body| body["mutual_friends"].as_array())
            .into_iter()
            .flatten()
            .filter_map(mutual_user)
            .take(3)
        {
            let (key, url) = avatar_source(&mutual);
            if !self.images.contains_key(&key) {
                self.want_image(key, url, cx);
            }
        }
        let friends = body
            .and_then(|body| {
                body["mutual_friends"]
                    .as_array()
                    .map(Vec::len)
                    .or_else(|| body["mutual_friends_count"].as_u64().map(|n| n as usize))
            })
            .unwrap_or(0);
        let servers = body
            .and_then(|body| body["mutual_guilds"].as_array().map(Vec::len))
            .unwrap_or(0);
        let groups = super::plugin_hooks::mutual_group_dms::mutual_groups(&self.stores, user).len();
        if friends == 0 && servers == 0 && groups == 0 {
            return None;
        }
        let multi =
            usize::from(friends > 0) + usize::from(servers > 0) + usize::from(groups > 0) > 1;
        let (size, line) = if multi { (12., 16.) } else { (14., 18.) };
        let subtle = palette.subtle;
        let section = |id: String| {
            div()
                .id(SharedString::from(id))
                .py(px(4.))
                .flex()
                .items_center()
                .gap(px(4.))
                .cursor_pointer()
                .hover(|style| style.underline())
                .text_size(px(size))
                .line_height(px(line))
                .text_color(subtle)
        };
        Some(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x(px(6.))
                .gap_y(px(2.))
                .when(friends > 0, |this| {
                    this.child(
                        section(format!("{place}-mutual-friends"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.profile = None;
                                this.open_full_profile_tab(
                                    user,
                                    super::full_profile::Tab::Friends,
                                    window,
                                    cx,
                                )
                            }))
                            .child(self.mutual_avatars(body))
                            // Module 791556: the count through 837531 (`5s9jl+`).
                            .child(dc_intl::t!("5s9jl+", count = friends)),
                    )
                })
                .when(friends > 0 && (servers > 0 || groups > 0), |this| {
                    this.child(div().size(px(4.)).rounded_full().bg(subtle))
                })
                .when(servers > 0, |this| {
                    this.child(
                        section(format!("{place}-mutual-servers"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.profile = None;
                                this.open_full_profile_tab(
                                    user,
                                    super::full_profile::Tab::Servers,
                                    window,
                                    cx,
                                )
                            }))
                            .when(friends == 0, |row| {
                                row.child(self.mutual_guild_icons(body, palette))
                            })
                            // Module 791556: the count through 186272 (`eE3oep`).
                            .child(dc_intl::t!("eE3oep", count = servers)),
                    )
                })
                .when(servers > 0 && groups > 0, |this| {
                    this.child(div().size(px(4.)).rounded_full().bg(subtle))
                })
                .when(groups > 0, |this| {
                    this.child(
                        section(format!("{place}-mutual-groups"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.profile = None;
                                this.open_full_profile_tab(
                                    user,
                                    super::full_profile::Tab::GroupDms,
                                    window,
                                    cx,
                                )
                            }))
                            .child(super::plugin_hooks::mutual_group_dms::count_label(groups)),
                    )
                })
                .into_any_element(),
        )
    }

    /// Every `/games` record that has arrived for a profile's widget games, over all its batches.
    pub(super) fn profile_game_records(&self, user: Id) -> Vec<&Value> {
        let count = self
            .fetched
            .get(&format!("profile:{user}"))
            .map_or(0, |body| widget_games(body).len());
        (0..count.div_ceil(GAMES_PER_FETCH).max(1))
            .filter_map(|chunk| self.fetched.get(&profile_games_key(user, chunk)))
            .filter_map(Value::as_array)
            .flatten()
            .collect()
    }

    /// The icons of the collection breadcrumb, once their games' answer is in (`breadcrumb_icons`), and how many games
    /// the widgets name.
    fn breadcrumb_games(&self, user: Id) -> (Vec<(String, String, String)>, usize) {
        let Some(body) = self.fetched.get(&format!("profile:{user}")) else {
            return (Vec::new(), 0);
        };
        let side = super::cdn::side_for(BREADCRUMB_ICON_SIZE, super::media_image::pixel_ratio());
        breadcrumb_icons(&widget_games(body), &self.profile_game_records(user), side)
    }

    /// Asks for the game data, icons and wishlist a profile's cards need (module 312294's `x`, the wishlist read of
    /// `fw`), each once.
    pub(super) fn request_profile_cards(&mut self, user: Id) {
        // The games the request notices and the Game Friend section name (`friend_request_notice.rs`).
        self.request_friend_notice_apps(user);
        self.request_profile_commands(user);
        let Some(body) = self.fetched.get(&format!("profile:{user}")).cloned() else {
            return;
        };
        let games = widget_games(&body);
        // 920495 asks for every id, twenty at a time.
        for (chunk, ids) in games.chunks(GAMES_PER_FETCH).enumerate() {
            let key = profile_games_key(user, chunk);
            if self.requested.insert(key.clone()) {
                let _ = self.requests.send(Request::Fetch {
                    key,
                    route: games_route(ids),
                });
            }
        }
        let icon_side =
            super::cdn::side_for(BREADCRUMB_ICON_SIZE, super::media_image::pixel_ratio());
        let pictures: Vec<(String, String)> = self
            .profile_game_records(user)
            .into_iter()
            .flat_map(|game| {
                let id = game["id"].as_str().unwrap_or_default();
                let icon = game_icon_url(game, icon_side)
                    .map(|url| (super::profile_board::icon_key(id), url));
                // `getCoverURL` of module 997013 (the Board's covers, module 201438).
                let cover = super::inventory_popout::game_cover_url(game)
                    .map(|url| (super::profile_board::cover_key(id), url));
                [icon, cover]
                    .into_iter()
                    .flatten()
                    .filter(|_| !id.is_empty())
            })
            .collect();
        for (key, url) in pictures {
            self.request_image(key, url);
        }
        if let Some(url) = self
            .stores
            .users
            .get(&user)
            .and_then(|known| known.tag.as_ref())
            .and_then(|tag| tag.badge_url())
        {
            self.request_image(url.clone(), url);
        }
        // Application widgets lay out the app's widget config over the person's identity (module 886100).
        let apps: Vec<String> = super::profile_editor::save::parse_widgets(&body)
            .into_iter()
            .filter_map(|widget| match widget.data {
                super::profile_editor::save::WidgetData::Application { application_id } => {
                    Some(application_id)
                }
                _ => None,
            })
            .collect();
        for app in apps {
            self.request_app_widget(user, &app);
        }
        let widget_urls: Vec<String> = super::profile_editor::save::parse_widgets(&body)
            .into_iter()
            .flat_map(|widget| match widget.data {
                super::profile_editor::save::WidgetData::FavoriteGames { games }
                | super::profile_editor::save::WidgetData::CurrentGames { games }
                | super::profile_editor::save::WidgetData::WantToPlayGames { games }
                | super::profile_editor::save::WidgetData::PlayedGames { games } => games
                    .into_iter()
                    .flat_map(|g| {
                        let resolved = self.profile_editor_resolve_game(&g.game_id);
                        resolved.cover.into_iter().chain(resolved.icon)
                    })
                    .collect::<Vec<_>>(),
                super::profile_editor::save::WidgetData::Application { application_id } => {
                    super::profile_editor::widgets::featured_app(&application_id)
                        .map(|(_, url)| vec![url])
                        .unwrap_or_default()
                }
                _ => Vec::new(),
            })
            .collect();
        for url in widget_urls {
            self.request_image(url.clone(), url);
        }
        // `getFirstWishlistId`: the first key of `wishlist_settings`, read again when its `updated_at` moves.
        if let Some((wishlist, guard)) = super::shop::data::wishlist_read_guard(user, &body)
            && self.requested.insert(guard)
        {
            let _ = self.requests.send(Request::Fetch {
                key: format!("profile-wishlist:{user}"),
                route: super::shop::data::wishlist_route(&wishlist),
            });
        }
        if let Some(list) = self.fetched.get(&format!("profile-wishlist:{user}")) {
            let all_skus: Vec<String> = wishlist_entries(list)
                .into_iter()
                .map(|(sku, _)| sku)
                .collect();
            self.shop_need_products(&all_skus);
            self.editor_wishlist_need(&all_skus);
        }
    }

    /// The collection breadcrumb (`eo` of module 312294): "Game Collection" and up to four game icons, the last one
    /// counting the rest. Pressing it opens the full profile's Board.
    pub(super) fn game_collection(
        &self,
        place: &str,
        surface: BreadcrumbSurface,
        user: Id,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (shown, total) = self.breadcrumb_games(user);
        let body = self.fetched.get(&format!("profile:{user}"))?;
        if widget_games(body).is_empty() {
            return None;
        }
        let cards = widget_card_count(body);
        let metrics = surface.metrics();
        let count = shown.len();
        let light_card = palette
            .theme
            .map_or(super::theme() == dc_tokens::Theme::Light, |theme| {
                theme.light()
            });
        let tile = palette.token(if palette.themed {
            if light_card {
                "--opacity-black-32"
            } else {
                "--opacity-white-24"
            }
        } else {
            "--background-mod-strong"
        });
        // The tile's colour shows until the icon has loaded; the "+N" text sits over the last icon at half opacity.
        let icons = shown.into_iter().enumerate().map(|(index, (id, _, _))| {
            let rest = breadcrumb_count(index, count, total);
            let counted = rest.is_some();
            let key = super::profile_board::icon_key(&id);
            div()
                .relative()
                .size(px(BREADCRUMB_ICON_SIDE))
                .rounded(px(BREADCRUMB_ICON_RADIUS))
                .bg(tile)
                .children(self.images.get(&key).cloned().map(|picture| {
                    img(picture)
                        .size(px(BREADCRUMB_ICON_SIDE))
                        .rounded(px(BREADCRUMB_ICON_RADIUS))
                        .when(counted, |this| this.opacity(0.5))
                }))
                .children(rest.map(|rest| {
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size(px(BREADCRUMB_ICON_SIDE))
                        .rounded(px(BREADCRUMB_ICON_RADIUS))
                        .bg(hsla(0., 0., 0., 0.6))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .font_weight(FontWeight(500.))
                        .text_color(color("--neutral-9"))
                        .child(format!("+{rest}"))
                }))
        });
        let overlay = palette.token("--user-profile-overlay-background");
        let hover = palette.token("--user-profile-overlay-background-hover");
        let card = div()
            .id(SharedString::from(format!("{place}-game-collection")))
            .parity("dm-profile-game-collection")
            .relative()
            .cursor_pointer()
            .h(px(metrics.height))
            .p(px(metrics.pad))
            .rounded(px(8.))
            .bg(overlay)
            .hover(move |this| this.bg(hover))
            // `--shadow-low` on the first of several cards.
            .when(cards > 1, |this| {
                this.shadow(vec![super::shadow_low_in(light_card)])
            })
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .text_size(px(metrics.label_size))
                    .line_height(px(metrics.label_line))
                    .font_weight(FontWeight(500.))
                    .text_color(palette.token("--text-strong"))
                    .child(dc_intl::t!("JjiwFx")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(BREADCRUMB_ICON_GAP))
                    .children(icons),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.status_popout = None;
                this.open_full_profile_tab(user, super::full_profile::Tab::Board, window, cx);
            }));
        // `container_M2WrKU`: with more than one card a background card peeks 8px under the first.
        Some(
            div()
                .relative()
                .when(cards > 1, |this| this.pb(px(8.)))
                .when(cards > 1, |this| {
                    this.child(
                        div()
                            .absolute()
                            .left(px(8.))
                            .right(px(8.))
                            .bottom_0()
                            .h(px(8.))
                            .rounded_b(px(8.))
                            .bg(overlay),
                    )
                })
                .child(card)
                .into_any_element(),
        )
    }

    /// The wishlist breadcrumb (`of` of module 289287): "Wishlist", "View All" past three items, and up to three
    /// unowned items. The heading opens the full profile's Wishlist; an item opens its product.
    fn wishlist_breadcrumb(
        &mut self,
        place: &str,
        user: Id,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.stores.users.get(&user).is_some_and(|known| known.bot) {
            return None;
        }
        let items = unowned_wishlist(self.fetched.get(&format!("profile-wishlist:{user}"))?);
        if items.is_empty() {
            return None;
        }
        let me = self.stores.current_user.as_ref().map(|u| u.id);
        let is_self = Some(user) == me;
        let redesign = self.sidebar_redesign();
        let (card_size, pad, row_width) = if redesign {
            (WISHLIST_CARD, 8., 252.)
        } else {
            (90., 12., 284.)
        };
        let tile = palette.wishlist_tile_background("--background-mod-subtle");
        let tile_border = palette.token("--border-muted");
        let primary_bg = palette.token("--control-primary-background-default");
        let primary_hover = palette.token("--control-primary-background-hover");
        let primary_fg = palette.token("--control-primary-text-default");
        let more = items.len() > BREADCRUMB_ITEMS;
        let mut cards = Vec::new();
        for sku in items.into_iter().take(BREADCRUMB_ITEMS) {
            let preview = self.editor_wishlist_preview(&sku, card_size, window, cx);
            let group_id = SharedString::from(format!("{place}-wishlist-grp-{sku}"));
            let click_sku = sku.clone();
            let details_sku = sku.clone();
            cards.push(
                div()
                    .id(SharedString::from(format!("{place}-wishlist-{sku}")))
                    .group(group_id.clone())
                    .relative()
                    .size(px(card_size))
                    .flex_none()
                    .rounded(px(8.))
                    .overflow_hidden()
                    .bg(tile)
                    .shadow(vec![gpui::BoxShadow {
                        color: hsla(0., 0., 0., 0.08),
                        offset: gpui::point(px(0.), px(0.)),
                        blur_radius: px(16.),
                        spread_radius: px(0.),
                        inset: false,
                    }])
                    .cursor_pointer()
                    .children(preview)
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(tile_border),
                    )
                    .when(is_self, |card| {
                        card.child(
                            div()
                                .id(SharedString::from(format!(
                                    "{place}-wishlist-details-{sku}"
                                )))
                                .absolute()
                                .left(px(4.))
                                .right(px(4.))
                                .bottom(px(4.))
                                .h(px(28.))
                                .rounded(px(6.))
                                .bg(primary_bg)
                                .hover(move |s| s.bg(primary_hover))
                                .opacity(0.)
                                .group_hover(group_id, |s| s.opacity(1.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .text_size(px(12.))
                                .line_height(px(16.))
                                .font_weight(FontWeight(500.))
                                .text_color(primary_fg)
                                .child(dc_intl::t!("99GFiS"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.shop_open_product(&details_sku, cx);
                                })),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if is_self {
                            this.shop_open_product(&click_sku, cx);
                        } else {
                            this.shop_open_wishlist_gift(&click_sku, user, cx);
                        }
                    }))
                    .into_any_element(),
            );
        }
        let view_all = more.then(|| {
            div()
                .id(SharedString::from(format!("{place}-wishlist-all")))
                .h(px(24.))
                .px(px(8.))
                .rounded(px(8.))
                .border_1()
                .border_color(palette.token("--border-muted"))
                .bg(palette.token("--control-secondary-background-default"))
                .cursor_pointer()
                .flex()
                .items_center()
                .text_size(px(12.))
                .line_height(px(16.))
                .text_color(palette.token("--control-secondary-text-default"))
                .child(dc_intl::t!("y6PSA3"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_full_profile_tab(
                        user,
                        super::full_profile::Tab::Wishlist,
                        window,
                        cx,
                    );
                }))
        });
        // `cardsContainer_78NJ3W`: `gap: calc(50% - size * 3 / 2)` of the row (252px redesigned, 284px classic).
        let gap = (row_width / 2. - card_size * 3. / 2.).max(0.);
        Some(
            div()
                .id(SharedString::from(format!("{place}-wishlist")))
                .parity("dm-profile-wishlist")
                .p(px(pad))
                .rounded(px(8.))
                .bg(palette.token("--user-profile-overlay-background"))
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .id(SharedString::from(format!("{place}-wishlist-heading")))
                                .cursor_pointer()
                                .text_size(px(14.))
                                .line_height(px(18.))
                                .font_weight(FontWeight(500.))
                                .text_color(palette.token("--text-strong"))
                                .child(dc_intl::t!("7lZ31J"))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_full_profile_tab(
                                        user,
                                        super::full_profile::Tab::Wishlist,
                                        window,
                                        cx,
                                    );
                                })),
                        )
                        .children(view_all),
                )
                .child(div().flex().gap(px(gap)).children(cards))
                .into_any_element(),
        )
    }

    /// The 80px avatar with its status cut out of a ring the card's colour shows through (module 718019), over the
    /// banner's cut-out (`cutout` of module 915614: radius 46, `avatarOffsetX - themePadding` in, `avatarOffsetY +
    /// themePadding` up from the banner's bottom).
    fn sidebar_avatar(
        &self,
        user: &User,
        palette: &Palette,
        left: f32,
        top: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (avatar_key, avatar_url) = avatar_source(user);
        if !self.images.contains_key(&avatar_key) {
            self.want_image(avatar_key, avatar_url, cx);
        }
        let user_id = user.id;
        // Module 718019: a non-user bot's avatar has no status (`isNonUserBot()`), and in `an` (module 289287) it opens
        // nothing (`onOpenProfile` is unset).
        let non_user_bot = user.non_user_bot();
        let presence = if non_user_bot {
            super::member_avatars::HIDDEN_STATUS.to_owned()
        } else {
            self.stores.status(user_id).to_owned()
        };
        let ring = div()
            .absolute()
            .left(px(left - 6.))
            .top(px(top - 6.))
            .size(px(92.))
            .rounded_full()
            .bg(palette.top)
            .child(div().size_full().rounded_full().bg(palette.overlay));
        let avatar = div()
            .id("dm-profile-avatar")
            .parity("dm-profile-avatar")
            .absolute()
            .left(px(left))
            .top(px(top))
            .when(!non_user_bot, |this| {
                this.cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_full_profile(user_id, window, cx)
                    }))
            })
            .child(self.profile_avatar(user, &presence, cx));
        // gpui places an absolute child against its own parent, so the pair is laid over the whole header.
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .child(ring)
            .child(avatar)
    }

    /// Custom status thought bubble beside the DM sidebar avatar (`.user-profile-sidebar .container_rmCN9_` in
    /// `82171.06aa45b6c7dab2b3.css`: `inset-inline-start: 109px; top: calc(var(--custom-user-profile-banner-height) - 7px)`).
    fn sidebar_status_bubble(
        &self,
        user: &User,
        palette: &Palette,
        banner_height: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if user.non_user_bot() {
            return None;
        }
        let (left, top) = sidebar_status_bubble_origin(banner_height);
        self.status_bubble_at(
            user.id,
            None,
            palette,
            ("dm-profile-status-bubble", left, top),
            window,
            cx,
        )
    }

    /// The buttons on the sidebar's banner: the friend button and "..." (`oM`), or for a non-user bot (`an`, module
    /// 289287) only module 35241's "..." when its menu has a row: Copy User ID (module 50268) in developer mode.
    fn sidebar_banner_buttons(&self, user: &User, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if user.non_user_bot() {
            return if self.developer_mode() {
                vec![self.profile_more_button(user.id, cx)]
            } else {
                Vec::new()
            };
        }
        vec![
            self.profile_friend_button(user.id, cx),
            self.profile_more_button(user.id, cx),
        ]
    }

    pub(super) fn dm_profile_width(&self, viewport_width: f32) -> f32 {
        if viewport_width < 1132. || !self.show_dm_profile || self.dm_call_shown() {
            return 0.;
        }
        let Some(channel) = self.current_dm() else {
            return 0.;
        };
        let Some(user) = self.stores.dm_recipient(channel) else {
            return 0.;
        };
        let ignored = !self.is_blocked(user.id) && self.stores.is_ignored(user.id);
        // Not in the pinned client: BetterBlockedUsers skips the blocked person's question (`plugin_hooks.rs`).
        let gated = ((self.is_blocked(user.id) && !super::plugin_hooks::skip_blocked_prompt())
            || (ignored && !self.stores.ignore_speedbump_disabled))
            && !self.shown_blocked_profiles.contains(&user.id);
        if gated {
            return 320.;
        }
        if self.sidebar_redesign() {
            if self.fetched.contains_key(&format!("profile:{}", user.id)) {
                // `aside_HbUF2J` is as wide as its card: 8px around it, and a framed card's side margins.
                320. + 2. * self.sidebar_frame_margins(user.id, self.viewport.1).side
            } else {
                0.
            }
        } else {
            340.
        }
    }

    /// Exact width of the DM profile panel when `dm_profile()` will render `Some(_)`, or `None` when it is hidden.
    /// Mirrors `dm_profile()`'s conditions so the cached `Kind::DmProfile` region matches its root element's width.
    pub(super) fn dm_profile_region_width(
        &self,
        viewport_width: f32,
        viewport_height: f32,
    ) -> Option<f32> {
        if viewport_width < 1132. || !self.show_dm_profile || self.dm_call_shown() {
            return None;
        }
        let channel = self.current_dm()?;
        let user = self.stores.dm_recipient(channel)?;
        let ignored = !self.is_blocked(user.id) && self.stores.is_ignored(user.id);
        let gated = (self.is_blocked(user.id)
            || (ignored && !self.stores.ignore_speedbump_disabled))
            && !self.shown_blocked_profiles.contains(&user.id);
        if gated {
            return Some(320.);
        }
        let redesign = self.sidebar_redesign();
        let loaded = self.fetched.contains_key(&format!("profile:{}", user.id));
        let shown = SHOWN_SIDEBAR.get() == Some(user.id);
        if redesign && !loaded && !shown {
            return None;
        }
        if redesign {
            Some(320. + 2. * self.sidebar_frame_margins(user.id, viewport_height).side)
        } else {
            Some(340.)
        }
    }

    pub(super) fn dm_profile(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let closing =
            super::motion::side_panel::is_closing(super::motion::side_panel::Slot::DmProfile);
        if f32::from(window.viewport_size().width) < 1132.
            || (!self.show_dm_profile && !closing)
            || self.dm_call_shown()
        {
            return None;
        }
        let channel = self.current_dm()?;
        let user = self.stores.dm_recipient(channel)?.clone();
        // Blocked, or ignored while the speedbump is on: "Show Profile?" first.
        let ignored = !self.is_blocked(user.id) && self.stores.is_ignored(user.id);
        let gated = (self.is_blocked(user.id)
            || (ignored && !self.stores.ignore_speedbump_disabled))
            && !self.shown_blocked_profiles.contains(&user.id);
        if gated {
            return Some(
                div()
                    .parity("dm-profile")
                    .flex_none()
                    .w(px(320.))
                    .h_full()
                    .p(px(8.))
                    .bg(color("--background-base-lower"))
                    .child(
                        div()
                            .size_full()
                            .rounded(px(8.))
                            .bg(color("--background-base-lowest"))
                            .child(self.blocked_profile_gate(&user, ignored, cx)),
                    )
                    .into_any_element(),
            );
        }
        let redesign = self.sidebar_redesign();
        // `oD` draws nothing in the redesign until the profile has loaded (no skeleton, no jump); once drawn it stays
        // (`c`), so a later failed read shows its warning in place (module 559506).
        let loaded = self.fetched.contains_key(&format!("profile:{}", user.id));
        let shown = SHOWN_SIDEBAR.get() == Some(user.id);
        if redesign && !loaded && !shown {
            return None;
        }
        if !shown {
            SHOWN_SIDEBAR.set(Some(user.id));
        }
        self.request_profile_cards(user.id);
        if redesign {
            Some(self.dm_profile_redesign(&user, window, cx))
        } else {
            Some(self.dm_profile_classic(&user, window, cx))
        }
    }

    fn sidebar_parts(
        &mut self,
        user: &User,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> SidebarParts {
        let user_id = user.id;
        let body = self.fetched.get(&format!("profile:{user_id}"));
        let bio = shown_bio(
            user_id,
            body.and_then(|body| body["user_profile"]["bio"].as_str())
                .filter(|bio| !bio.is_empty())
                .map(str::to_owned),
        );
        let is_private = body.is_some_and(|body| body["private"] == true);
        let hovering = self.profile_effect_hovered("dm-profile");
        let names = self
            .profile_names("dm-profile", user, None, palette, Some(hovering), false, cx)
            .into_any_element();
        // `an` of module 289287: a non-user bot's sidebar is the names, the bio and Created On only.
        let non_user_bot = user.non_user_bot();
        // The redesign draws module 442228 (three lines and View Full Bio); the classic sidebar module 501925's
        // `lineClamp` of six lines.
        let redesign = self.sidebar_redesign();
        let mutuals = (!non_user_bot)
            .then(|| {
                if redesign {
                    self.profile_mutuals("dm-profile", user_id, palette, cx)
                } else {
                    self.classic_sidebar_mutuals(user_id, palette, cx)
                }
            })
            .flatten();
        let private =
            is_private.then(|| super::profile_board::private_notice(user.display_name(), palette));
        let bio = bio.and_then(|bio| {
            let strong = palette.token("--text-strong").into();
            if redesign {
                self.clamped_bio(user_id, &bio, strong, palette, cx)
            } else if self.streamer_hides_personal() {
                None
            } else {
                let cut = std::rc::Rc::new(std::cell::Cell::new(false));
                Some(self.bio_clamped(&bio, strong, CLASSIC_BIO_LINES, cut, cx))
            }
        });
        // `rK.A` heading `text-strong` over `rq.A` (module 743987) in `body-sm/normal`.
        let member_since = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .h(px(16.))
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .font_weight(FontWeight(600.))
                    .text_color(palette.token("--text-strong"))
                    // Module 289287: `a6XYD9`, `A//N4k` for a bot.
                    .child(if user.bot {
                        dc_intl::t!("A//N4k")
                    } else {
                        dc_intl::t!("a6XYD9")
                    }),
            )
            .child(
                div()
                    .text_size(px(14.))
                    .line_height(px(18.))
                    .text_color(palette.token("--text-default"))
                    .child(member_since(user_id)),
            )
            .into_any_element();
        let warning = self.profile_fetch_warning(user_id);
        if non_user_bot {
            return SidebarParts {
                warning,
                names,
                requests: Vec::new(),
                game_friends: None,
                commands: None,
                mutuals,
                private,
                bio,
                member_since,
                voice_time: None,
                connections: None,
                games: None,
                activity: Vec::new(),
                voice: None,
                wishlist: None,
            };
        }
        let connections = self.connections_row(user_id, false, cx);
        // Not in the pinned client: the VoiceStats plugin's "Voice Time" (`plugin_hooks/voice_stats.rs`).
        let voice_time = self.voice_time_section(
            user_id,
            true,
            palette.token("--text-strong").into(),
            palette.token("--text-default").into(),
        );
        let games = self.game_collection(
            "dm-profile",
            BreadcrumbSurface::Sidebar {
                redesign: self.sidebar_redesign(),
            },
            user_id,
            palette,
            cx,
        );
        let activity = self.live_activity_cards(
            user_id,
            super::live_activity::Surface::Sidebar,
            palette.text,
            palette.subtle,
            cx,
        );
        let wishlist = self.wishlist_breadcrumb("dm-profile", user_id, palette, window, cx);
        let requests = self.friend_request_notices(user, palette, cx);
        let game_friends = self.game_friends_section(user_id, palette);
        let commands = self.profile_commands_section(user_id, palette, cx);
        SidebarParts {
            warning,
            names,
            requests,
            game_friends,
            commands,
            mutuals,
            private,
            bio,
            member_since,
            voice_time,
            connections,
            games,
            activity,
            voice: self.profile_voice_card(user_id, palette, false, cx),
            wishlist,
        }
    }

    fn sidebar_effect(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
        user: Id,
        width: f32,
    ) -> Option<AnyElement> {
        self.profile_effect_sku(user).and_then(|sku| {
            let hovering = self.profile_effect_hovered("dm-profile");
            self.profile_effect_layer(
                "dm-profile",
                sku,
                super::profile_effects::Surface::profile(width, hovering),
                window,
                cx,
            )
        })
    }

    /// The redesigned sidebar (`oM` with `isRedesignEnabled`).
    fn dm_profile_redesign(
        &mut self,
        user: &User,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let user_id = user.id;
        let palette = self.dm_palette(user_id);
        let parts = self.sidebar_parts(user, &palette, window, cx);
        let banner = self.profile_banner_fill(user, None);
        // `.custom-user-profile-theme.user-profile-sidebar.user-profile-sidebar-redesign :where(.avatar)`: 14/55 with
        // the 2px theme padding, 16/57 without it.
        let (left, top) = if palette.themed {
            (14., 55.)
        } else {
            (16., 57.)
        };
        let header = div()
            .relative()
            .h(px(144.))
            .mb(px(8.))
            .child(
                div()
                    .h(px(105.))
                    .rounded_t(px(6.))
                    .overflow_hidden()
                    .relative()
                    .bg(banner)
                    .children(self.profile_banner_image(user_id).map(|image| {
                        img(image)
                            .size_full()
                            .rounded_t(px(6.))
                            .object_fit(gpui::ObjectFit::Cover)
                    }))
                    .children(self.live_banner(user_id, 300., 105., cx)),
            )
            .child(self.sidebar_avatar(user, &palette, left, top, cx))
            .children(self.sidebar_status_bubble(user, &palette, 105., window, cx));
        // `wrapper_xpwejc`: 8px from the top and the end, above the profile effect.
        let banner_buttons = div()
            .absolute()
            .top(px(8.))
            .right(px(8.))
            .flex()
            .gap(px(8.))
            .children(self.sidebar_banner_buttons(user, cx));
        let effect = self.sidebar_effect(window, cx, user_id, 300.);
        let has_cards = parts.games.is_some()
            || !parts.activity.is_empty()
            || parts.voice.is_some()
            || parts.commands.is_some()
            || parts.game_friends.is_some()
            || parts.wishlist.is_some();
        // `body_A7qlid`: 16px in from each side, 20px between sections in the redesign.
        let body = div()
            .mx(px(16.))
            .flex()
            .flex_col()
            .gap(px(20.))
            .children(parts.warning)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(parts.names)
                    .children(parts.mutuals),
            )
            .children(parts.requests)
            .children(parts.private)
            .children(parts.bio)
            .child(parts.member_since)
            .children(parts.voice_time)
            .children(parts.connections)
            .children(self.song_spotlight_profile_section(user_id, true, cx))
            .when(has_cards, |this| {
                this.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .children(parts.games)
                        .children(parts.activity)
                        .children(parts.voice)
                        .children(parts.commands)
                        .children(parts.game_friends)
                        .children(parts.wishlist),
                )
            });
        let scroll = dm_profile_scroll(user_id);
        // `scrollerFade_S_xUx6`: the last 32px of the scroller fade out until the end is reached.
        let fades =
            scroll.max_offset().y > px(0.) && -scroll.offset().y < scroll.max_offset().y - px(1.);
        let fade_to = card_end(&palette);
        let transparent = Rgba { a: 0., ..fade_to };
        let scroller = div()
            .relative()
            .flex_1()
            .min_h(px(0.))
            .child(
                div()
                    .id("dm-profile-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&scroll)
                    .on_scroll(cx.listener(|_, _, _, cx| cx.notify()))
                    .pb(px(16.))
                    .child(header)
                    .child(body),
            )
            .child(super::scrollbar::thin_vertical_fade(scroll))
            .when(fades, |this| {
                this.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .h(px(16.))
                        .bg(linear_gradient(
                            180.,
                            linear_color_stop(transparent, 0.),
                            linear_color_stop(fade_to, 1.),
                        )),
                )
            });
        // `an` draws `r7` only for the product-updates account (module 311016), which is not a non-user bot here.
        let footer = (!self.full_profile_button_hidden() && !user.non_user_bot()).then(|| {
            // `redesignFooter_YBm90d`: 72px, a secondary `md` full-width button.
            div().h(px(72.)).flex_none().p(px(16.)).child(
                div()
                    .id("dm-profile-full")
                    .parity("dm-profile-full")
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_full_profile(user_id, window, cx)
                    }))
                    .h(px(40.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(palette.token("--border-muted"))
                    .bg(palette.token("--control-secondary-background-default"))
                    .hover({
                        let hover = palette.token("--control-secondary-background-hover");
                        move |this| this.bg(hover)
                    })
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(16.))
                    .line_height(px(20.))
                    .font_weight(FontWeight(500.))
                    .text_color(palette.token("--control-secondary-text-default"))
                    .child(dc_intl::t!("+Xp3hq")),
            )
        });
        // `--shadow-border`: white at .08 in a dark theme, black in the light one.
        let light_ring = palette
            .theme
            .map_or(super::theme() == dc_tokens::Theme::Light, |theme| {
                theme.light()
            });
        // The frame of module 744808 around the redesigned sidebar card (the last child of `outer_P1YEjQ`, which
        // keeps the scaled overflows as margins and drops its ring), in windows taller than 510px.
        let window_height = f32::from(window.viewport_size().height);
        let frame_margins = self.profile_frame_margins(
            user_id,
            super::profile_frames::FrameSurface::Sidebar,
            false,
            window_height,
        );
        let framed = frame_margins.is_some();
        let margins = frame_margins.unwrap_or_default();
        let (frame_back, frame_front) = self.profile_frame_layers(
            user_id,
            304.,
            None,
            super::profile_frames::FrameSurface::Sidebar,
            window_height,
        );
        let card = div()
            .id("dm-profile-card")
            .parity("dm-profile-card")
            .on_hover(cx.listener(|this, inside: &bool, _, cx| {
                this.profile_effect_hover("dm-profile", *inside, cx);
            }))
            .relative()
            .w(px(304.))
            .flex_1()
            .min_h(px(0.))
            .flex()
            .flex_col()
            .p(px(2.))
            .rounded(px(8.))
            // `box-shadow: var(--shadow-border)`: a 1px ring outside the card, `unset` on a framed one.
            .when(!framed, |card| {
                card.shadow(vec![super::shadow_border_in(light_ring)])
            })
            // `linear-gradient(primary 105px, secondary calc(100% - 72px))`.
            .bg(linear_gradient(
                180.,
                linear_color_stop(palette.top, 0.15),
                linear_color_stop(palette.bottom, 0.88),
            ))
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .relative()
                    .rounded(px(6.))
                    .overflow_hidden()
                    .bg(palette.overlay)
                    .flex()
                    .flex_col()
                    .child(scroller)
                    .children(footer)
                    .children(effect)
                    .child(banner_buttons),
            );
        // The card's own box (the frame's containing block), stretched down the aside less its margins; the back
        // layers paint before the card and the front ones after, and none is clipped.
        let framed_card = div()
            .relative()
            .w(px(304.))
            .mt(px(margins.top))
            .mb(px(margins.bottom))
            .mx(px(margins.side))
            .flex()
            .flex_col()
            .children(frame_back)
            .child(card)
            .children(frame_front);
        div()
            .parity("dm-profile")
            .flex_none()
            .w(px(320. + 2. * margins.side))
            .h_full()
            .p(px(8.))
            .bg(color("--background-base-lower"))
            .flex()
            .justify_center()
            .child(framed_card)
            .into_any_element()
    }

    /// The margins of the redesigned sidebar's card for `user`'s frame (zero without one).
    fn sidebar_frame_margins(
        &self,
        user: Id,
        window_height: f32,
    ) -> super::profile_frames::FrameMargins {
        self.profile_frame_margins(
            user,
            super::profile_frames::FrameSurface::Sidebar,
            false,
            window_height,
        )
        .unwrap_or_default()
    }

    /// The classic sidebar (`oM` without the redesign). No capture of it exists; its numbers are the stylesheet's:
    /// 340px wide and the column's height, a 120px banner, the 80px avatar 16px in and 72px down, the bio and Member
    /// Since in one 12px overlay box 16px in, the widget and wishlist breadcrumbs 12px below with 16px sides, and a
    /// 44px footer link under a 1px `--user-profile-border` line.
    fn dm_profile_classic(
        &mut self,
        user: &User,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let user_id = user.id;
        let palette = self.dm_palette(user_id);
        let parts = self.sidebar_parts(user, &palette, window, cx);
        let banner = self.profile_banner_fill(user, None);
        let header = div()
            .relative()
            .h(px(159.))
            .mb(px(8.))
            .child(
                div()
                    .h(px(120.))
                    .overflow_hidden()
                    .relative()
                    .bg(banner)
                    .children(self.profile_banner_image(user_id).map(|image| {
                        img(image)
                            .size_full()
                            .rounded_t(px(6.))
                            .object_fit(gpui::ObjectFit::Cover)
                    }))
                    .children(self.live_banner(user_id, 340., 120., cx)),
            )
            .child(self.sidebar_avatar(user, &palette, 16., 72., cx))
            .children(self.sidebar_status_bubble(user, &palette, 120., window, cx));
        let banner_buttons = div()
            .absolute()
            .top(px(8.))
            .right(px(8.))
            .flex()
            .gap(px(8.))
            .children(self.sidebar_banner_buttons(user, cx));
        let effect = self.sidebar_effect(window, cx, user_id, 340.);
        let overlay_box = div()
            .p(px(12.))
            .rounded(px(8.))
            .bg(palette.token("--user-profile-overlay-background"))
            .flex()
            .flex_col()
            .gap(px(12.))
            .children(parts.bio.map(|bio| {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .font_weight(FontWeight(600.))
                            .text_color(palette.token("--text-strong"))
                            .child(dc_intl::t!("ZzAR2Y")),
                    )
                    .child(bio)
            }))
            .children(parts.commands)
            .children(parts.game_friends)
            .child(parts.member_since)
            .children(parts.voice_time)
            .children(parts.connections);
        let body = div()
            .mx(px(16.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .children(parts.warning)
            .child(parts.names)
            .children(parts.requests)
            .children(parts.private)
            .children(parts.activity)
            .children(parts.voice)
            .children(self.song_spotlight_profile_section(user_id, true, cx))
            .child(overlay_box);
        let footer = (!self.full_profile_button_hidden() && !user.non_user_bot()).then(|| {
            div()
                .id("dm-profile-full")
                .parity("dm-profile-full")
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_full_profile(user_id, window, cx)
                }))
                .h(px(44.))
                .flex_none()
                .border_t_1()
                .border_color(palette.token("--user-profile-border"))
                // `footerButton_YBm90d`: the secondary colour under `--profile-gradient-end`.
                .bg(card_end(&palette))
                .hover({
                    let hover = palette.token("--user-profile-overlay-background-hover");
                    move |this| this.bg(hover)
                })
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(14.))
                .line_height(px(18.))
                .text_color(palette.token("--text-strong"))
                .child(dc_intl::t!("+Xp3hq"))
        });
        let scroller = div()
            .id("dm-profile-scroll")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .pb(px(16.))
            .child(header)
            .child(body)
            .children(
                parts
                    .games
                    .map(|games| div().mt(px(12.)).mx(px(16.)).child(games)),
            )
            .children(
                parts
                    .wishlist
                    .map(|list| div().mt(px(12.)).mx(px(16.)).child(list)),
            )
            .children(parts.mutuals.map(|mutuals| {
                div()
                    .mt(px(12.))
                    .mx(px(16.))
                    .p(px(12.))
                    .rounded(px(8.))
                    .bg(palette.token("--user-profile-overlay-background"))
                    .child(mutuals)
            }));
        div()
            .id("dm-profile-card")
            .parity("dm-profile")
            .on_hover(cx.listener(|this, inside: &bool, _, cx| {
                this.profile_effect_hover("dm-profile", *inside, cx);
            }))
            .relative()
            .flex_none()
            .w(px(340.))
            .h_full()
            .bg(linear_gradient(
                180.,
                linear_color_stop(palette.top, 0.15),
                linear_color_stop(palette.bottom, 0.9),
            ))
            .child(
                div()
                    .size_full()
                    .bg(palette.overlay)
                    .flex()
                    .flex_col()
                    .child(scroller)
                    .children(footer),
            )
            .children(effect)
            .child(banner_buttons)
            .into_any_element()
    }
}

/// Origin `(left, top)` of `.user-profile-sidebar .container_rmCN9_` relative to the sidebar header.
fn sidebar_status_bubble_origin(banner_height: f32) -> (f32, f32) {
    (109., banner_height - 7.)
}

/// `--profile-gradient-end`: the overlay over the secondary colour, where the card's gradient ends.
fn card_end(palette: &Palette) -> Rgba {
    if !palette.themed {
        return palette.bottom;
    }
    let mut end = palette.bottom;
    let overlay: Rgba = palette.overlay.into();
    let keep = 1. - overlay.a;
    end.r = end.r * keep + overlay.r * overlay.a;
    end.g = end.g * keep + overlay.g * overlay.a;
    end.b = end.b * keep + overlay.b * overlay.a;
    end
}

struct SidebarParts {
    /// "Unable to load parts of profile" (module 559506, `aF` at the top of `oE`).
    warning: Option<AnyElement>,
    names: AnyElement,
    /// The friend request notices of module 477534 under the names (`friend_request_notice.rs`).
    requests: Vec<AnyElement>,
    /// The Game Friend section of module 361311.
    game_friends: Option<AnyElement>,
    /// A bot's popular commands (module 612770, `profile_commands.rs`).
    commands: Option<AnyElement>,
    mutuals: Option<AnyElement>,
    /// i?.private: the notice of module 501193 (289287), under the names.
    private: Option<AnyElement>,
    bio: Option<AnyElement>,
    member_since: AnyElement,
    voice_time: Option<AnyElement>,
    /// Not in the pinned client: ShowConnections' icons (`plugin_hooks/show_connections.rs`).
    connections: Option<AnyElement>,
    games: Option<AnyElement>,
    activity: Vec<AnyElement>,
    voice: Option<AnyElement>,
    wishlist: Option<AnyElement>,
}

/// `bannerButton_C4gRrZ`: 32px round on the banner, a 16px white icon, with custom-theme backdrop blur (675327/82171).
pub(super) fn round_button(name: &'static str) -> gpui::Div {
    round_button_themed(name, false, false)
}

pub(super) fn round_button_themed(name: &'static str, themed: bool, light: bool) -> gpui::Div {
    div()
        .size(px(32.))
        .rounded_full()
        .border_1()
        .border_color(color("--opacity-white-8"))
        .bg(color("--control-overlay-secondary-background-default"))
        .when(themed, |this| {
            this.backdrop_blur(px(if light { 24. } else { 36. }))
        })
        .flex()
        .items_center()
        .justify_center()
        .child(icon(name, 16., "--white"))
}

/// Capture only: a realistic Nitro profile for the DM's other person, shaped like the profile answer module 851767
/// reads (`premium_type`, `user_profile.theme_colors`, `badges`, `widgets`, `wishlist_settings`, mutuals), with the
/// game list and the wishlist answers it leads to. Nothing is sent; game icons are drawn locally.
#[cfg(feature = "capture")]
impl Root {
    pub fn script_experiment(&mut self, name: &str, variant: i64, cx: &mut Context<Self>) {
        self.stores.experiments.force(name, variant);
        cx.notify();
    }

    pub fn script_profile_demo(&mut self, words: &[&str], cx: &mut Context<Self>) -> String {
        let Some(user) = self
            .current_dm()
            .and_then(|dm| self.stores.dm_recipient(dm))
            .map(|known| known.id)
        else {
            return "profile demo: no DM open".to_owned();
        };
        let variant = words.first().copied().unwrap_or("themed");
        // `frame <sku>`: the profile answer carries that profile frame (collectible type 3); its product comes from
        // a `fetched frame-product:<sku>` step or the network as usual.
        if variant == "frame" {
            let key = format!("profile:{user}");
            let mut body = self
                .fetched
                .get(&key)
                .cloned()
                .unwrap_or_else(|| serde_json::json!({}));
            let sku = words.get(1).copied().unwrap_or_default();
            body["user_profile"]["collectibles"] = serde_json::json!([{"type": 3, "sku_id": sku}]);
            self.fetched.insert(key, body);
            self.request_profile_frame(user);
            cx.notify();
            return format!("profile demo: frame {sku}");
        }
        // `bio <text>`: the profile answer carries that bio (View Full Bio of module 442228); `failed`: the profile
        // read failed (module 559506).
        if variant == "bio" {
            let key = format!("profile:{user}");
            let mut body = self
                .fetched
                .get(&key)
                .cloned()
                .unwrap_or_else(|| serde_json::json!({}));
            // `<br>` stands for a line break, so a bio can have paragraphs.
            body["user_profile"]["bio"] = Value::from(
                words[1..]
                    .join(" ")
                    .replace(" <br> ", "\n")
                    .replace("<br>", "\n"),
            );
            self.fetched.insert(key, body);
            cx.notify();
            return "profile demo: bio set".to_owned();
        }
        // `commands`: the profile answer names popular commands of an application (module 612770) and the DM's
        // command index has them, as a bot's DM would.
        if variant == "commands" {
            let key = format!("profile:{user}");
            let mut body = self
                .fetched
                .get(&key)
                .cloned()
                .unwrap_or_else(|| serde_json::json!({}));
            body["application"] = serde_json::json!({
                "id": user.to_string(),
                "popular_application_command_ids": ["1300000000000000101", "1300000000000000102", "1300000000000000103"],
            });
            self.fetched.insert(key, body);
            if let Some(channel) = self.channel {
                self.fetched.insert(
                    format!("command-index:channel:{channel}"),
                    serde_json::json!({
                        "applications": [{"id": user.to_string(), "name": "Fixture App", "bot_id": user.to_string()}],
                        "application_commands": [
                            {"id": "1300000000000000101", "application_id": user.to_string(), "name": "play", "description": "Plays a song", "type": 1, "version": "1"},
                            {"id": "1300000000000000102", "application_id": user.to_string(), "name": "settings", "description": "", "type": 1, "version": "1", "options": [{"type": 1, "name": "show", "description": "x"}]},
                            {"id": "1300000000000000103", "application_id": user.to_string(), "name": "queue", "description": "Shows the queue", "type": 1, "version": "1"}
                        ]
                    }),
                );
            }
            cx.notify();
            return "profile demo: commands set".to_owned();
        }
        if variant == "failed" {
            let key = format!("profile:{user}");
            self.fetched.remove(&key);
            self.fetch_failures.insert(key, std::time::Instant::now());
            // The DM's person is a friend on the fixture account, for whom the notice never shows; `failed stranger`
            // forgets the relationship for this run only.
            if words.get(1) == Some(&"stranger") {
                self.stores.relationships.remove(&user);
            }
            cx.notify();
            return "profile demo: read failed".to_owned();
        }
        if variant == "popout" {
            // As if the name at this point of the window had been pressed (`left` opens it to the left).
            let left = words.get(1) == Some(&"left");
            let anchor = gpui::Bounds::new(
                gpui::point(px(if left { 1000. } else { 400. }), px(80.)),
                gpui::size(px(40.), px(20.)),
            );
            self.open_profile(user, anchor, left, cx);
            return "profile demo: popout open".to_owned();
        }
        let mut body = self
            .fetched
            .get(&format!("profile:{user}"))
            .cloned()
            .unwrap_or_else(|| serde_json::json!({}));
        let mutual = self
            .stores
            .users
            .values()
            .filter(|known| known.id != user)
            .take(2)
            .map(|known| serde_json::json!({"id": known.id.to_string(), "username": known.username, "avatar": known.avatar}))
            .collect::<Vec<_>>();
        let first_guild = self.stores.guilds.first().map(|guild| guild.id.to_string());
        // Seven badges, one more than a managed list shows; their pictures are drawn locally (`badge:demo-N`).
        let badge_tints = [
            0x5865f2_u32,
            0x23a55a,
            0xf0b232,
            0xeb459e,
            0x3e70dd,
            0x1abc9c,
            0xe67e22,
        ];
        let badges: Vec<Value> = (0..badge_tints.len())
            .map(|index| serde_json::json!({"id": format!("demo_{index}"), "description": format!("Demo badge {}", index + 1), "icon": format!("demo-{index}")}))
            .collect();
        let circle = |tint: u32, size: u32| {
            let picture = image::RgbaImage::from_fn(size, size, |x, y| {
                let centre = size as f32 / 2. - 0.5;
                let inside = (x as f32 - centre).hypot(y as f32 - centre) <= size as f32 / 2. - 1.;
                image::Rgba([
                    (tint >> 16) as u8,
                    (tint >> 8) as u8,
                    tint as u8,
                    if inside { 255 } else { 0 },
                ])
            });
            let mut png = Vec::new();
            let _ = picture.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png);
            std::sync::Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, png))
        };
        for (index, tint) in badge_tints.into_iter().enumerate() {
            self.images
                .insert(format!("badge:demo-{index}"), circle(tint, 40));
            self.requested.insert(format!("badge:demo-{index}"));
        }
        let themed = variant == "themed" || variant == "light";
        body["premium_type"] = serde_json::json!(if themed { 2 } else { 0 });
        body["user"] = serde_json::json!({"id": user.to_string()});
        body["user_profile"] = serde_json::json!({
            "bio": "i arrive in harmony",
            "pronouns": "he/him",
            "accent_color": 0x252539,
            "theme_colors": if variant == "light" { serde_json::json!([0xf2c6d8, 0x9fb7e8]) }
                else if themed { serde_json::json!([0x3a2a6b, 0x0f3f4a]) } else { Value::Null },
        });
        // `... frame <sku>`: the demo profile wears that profile frame (its product is read as for anyone else's).
        let frame = words
            .iter()
            .position(|word| *word == "frame")
            .and_then(|at| words.get(at + 1))
            .map(|sku| (*sku).to_owned());
        if let Some(sku) = &frame {
            body["user_profile"]["collectibles"] =
                serde_json::json!([{"type": 3, "sku_id": sku, "expires_at": null}]);
        }
        body["badges"] = Value::Array(badges);
        body["mutual_friends"] = Value::Array(mutual);
        body["mutual_friends_count"] = serde_json::json!(2);
        body["mutual_guilds"] = serde_json::json!(
            first_guild
                .iter()
                .map(|id| serde_json::json!({"id": id}))
                .collect::<Vec<_>>()
        );
        body["widgets"] = serde_json::json!([
            {"id": "1", "data": {"type": "favorite_games", "games": [
                {"game_id": "1001"}, {"game_id": "1002"}, {"game_id": "1003"}]}},
            {"id": "2", "data": {"type": "played_games", "games": [
                {"game_id": "1004"}, {"game_id": "1005"}, {"game_id": "1001"}]}}
        ]);
        body["wishlist_settings"] = serde_json::json!({"demo-wishlist": {"privacy": 0}});
        // `profile demo connections`: the Verified Connection mark of module 46937 on a verified account, the Twitter
        // colour on a verified X account, and none on an unverified one.
        if variant == "connections" {
            body["connected_accounts"] = serde_json::json!([
                {"type": "github", "id": "1", "name": "octocat", "verified": true,
                    "metadata": {"created_at": "2016-04-01T00:00:00+00:00"}},
                {"type": "twitter", "id": "2", "name": "discord", "verified": true,
                    "metadata": {"verified": "1", "followers_count": "100", "statuses_count": "10"}},
                {"type": "steam", "id": "76561198000000000", "name": "Gordon", "verified": false}
            ]);
        }
        self.fetched.insert(format!("profile:{user}"), body);
        if frame.is_some() {
            self.request_profile_frame(user);
        }
        let names = ["ULTRAKILL", "Signalis", "Hades", "Hollow Knight", "Celeste"];
        let tints = [0x7a9a3a_u32, 0xc0392b, 0xd35400, 0x34495e, 0x8e44ad];
        let games: Vec<Value> = (0..5)
            .map(|index| {
                serde_json::json!({"id": format!("100{}", index + 1), "name": names[index],
                "media": {"icon": {"type": "hash", "value": "demo"}}})
            })
            .collect();
        self.fetched
            .insert(format!("profile-games:{user}"), Value::Array(games));
        self.requested.insert(format!("profile-games:{user}"));
        for (index, tint) in tints.into_iter().enumerate() {
            let picture = image::RgbaImage::from_fn(48, 48, |x, y| {
                let edge = x < 6 || y < 6 || x > 41 || y > 41;
                let rgb = if edge { 0x202020 } else { tint };
                image::Rgba([(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, 255])
            });
            let mut png = Vec::new();
            let _ = picture.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png);
            self.images.insert(
                format!("profile-game:100{}", index + 1),
                std::sync::Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, png)),
            );
        }
        // Wishlist items: the skus named, else the first products the Shop's home answer brought (asked for here
        // when it has not been read: a second `profile demo` then finds them).
        let mut skus: Vec<String> = words.iter().skip(1).map(|sku| (*sku).to_owned()).collect();
        if skus.is_empty() {
            if self.fetched.contains_key("shop:home") {
                let mut known: Vec<String> = self.shop.products.keys().cloned().collect();
                known.sort();
                skus = known.into_iter().take(4).collect();
            } else {
                self.shop_request("shop:home", super::shop::data::shop_home_route("home"));
            }
        }
        let items: Vec<Value> = skus
            .iter()
            .map(|sku| serde_json::json!({"sku_id": sku, "is_owned": false, "sku_product_line": 1}))
            .collect();
        self.fetched.insert(
            format!("profile-wishlist:{user}"),
            serde_json::json!({"id": "demo-wishlist", "wishlist_items": items}),
        );
        self.requested.insert(format!("profile-wishlist:{user}"));
        self.request_profile_images(user);
        cx.notify();
        format!(
            "profile demo: {variant} for the DM's user, {} wishlist items",
            skus.len()
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct MutualGuildIcon {
    id: Id,
    icon_hash: Option<String>,
    acronym: String,
}

fn mutual_guild_icon_specs(
    body: Option<&serde_json::Value>,
    guilds: &[dc_state::Guild],
) -> Vec<MutualGuildIcon> {
    body.and_then(|body| body["mutual_guilds"].as_array())
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let id = entry["id"].as_str()?.parse::<Id>().ok()?;
            let guild = guilds.iter().find(|g| g.id == id);
            let icon_hash = guild.and_then(|g| g.icon.clone());
            let name = guild
                .map(|g| g.name.as_str())
                .or_else(|| entry["nick"].as_str())
                .unwrap_or("?");
            Some(MutualGuildIcon {
                id,
                icon_hash,
                acronym: dc_state::Guild::acronym_of(name),
            })
        })
        .take(3)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_games_record_names_its_icon_in_media_only() {
        // The shape `GET /games` answers with (TRAFFIC/game-fortnite.json): `icon_hash` and `media.icon`, no top-level
        // `icon`. Module 744700 reads `media.icon` alone.
        let record = json!({
            "id": "5", "name": "Game", "icon_hash": "abc",
            "media": {"icon": {"type": "hash", "value": "def"},
                      "cover": {"type": "url", "value": "https://images-ext-1.discordapp.net/external/x/https/images.igdb.com/c.jpg"}}
        });
        assert_eq!(
            game_icon_url(&record, 48).as_deref(),
            Some("https://cdn.discordapp.com/app-icons/5/def.png?size=48&keep_aspect_ratio=false")
        );
        // The pixel ratio picks the step: `kr(48 * 1.5)`.
        assert_eq!(
            game_icon_url(&record, crate::ui::cdn::side_for(BREADCRUMB_ICON_SIZE, 1.5)).as_deref(),
            Some("https://cdn.discordapp.com/app-icons/5/def.png?size=80&keep_aspect_ratio=false")
        );
        // A `url` icon (the profile editor writes these) is sized as module 534573 does.
        assert_eq!(
            game_icon_url(
                &json!({"id": "5", "media": {"icon": {"type": "url",
                    "value": "https://cdn.discordapp.com/app-icons/5/def.png?size=128"}}}),
                48
            )
            .as_deref(),
            Some("https://cdn.discordapp.com/app-icons/5/def.png?size=48")
        );
        assert_eq!(
            game_icon_url(&json!({"id": "5", "icon_hash": "abc"}), 48),
            None
        );
        assert_eq!(
            game_icon_url(
                &json!({"id": "5", "media": {"icon": {"type": "hash", "value": ""}}}),
                48
            ),
            None
        );
        assert_eq!(game_icon_url(&json!({"id": "5"}), 48), None);
        let cover = crate::ui::inventory_popout::game_cover_url(&record).expect("a cover");
        assert!(
            cover.ends_with("keep_aspect_ratio=true&format=webp"),
            "{cover}"
        );
    }

    #[test]
    fn the_popout_dump_asks_for_its_icons_at_48() {
        // design/dom/popouts/pt-member-multi-darker-cozy.json (dpr 1): Half-Life 2's icon in the breadcrumb.
        let record = json!({"id": "359510373361254400", "name": "Half-Life 2",
            "media": {"icon": {"type": "hash", "value": "45ac0bc7f739607366bca0b4dc4c7918"}}});
        assert_eq!(
            game_icon_url(&record, crate::ui::cdn::side_for(BREADCRUMB_ICON_SIZE, 1.)).as_deref(),
            Some(
                "https://cdn.discordapp.com/app-icons/359510373361254400/45ac0bc7f739607366bca0b4dc4c7918.png?size=48&keep_aspect_ratio=false"
            )
        );
    }

    #[test]
    fn breadcrumb_icons_leave_out_games_without_one() {
        let ids: Vec<String> = ["1", "2", "3", "4", "5", "6", "7"]
            .iter()
            .map(|id| (*id).to_owned())
            .collect();
        let icon = |id: &str| {
            json!({"id": id, "name": format!("G{id}"),
            "media": {"icon": {"type": "hash", "value": "h"}}})
        };
        // Game 2 has no icon and game 7's record has not arrived: neither has a tile, and no placeholder is drawn.
        let records = [
            icon("1"),
            json!({"id": "2", "name": "G2", "media": {}}),
            icon("3"),
            icon("4"),
            icon("5"),
            icon("6"),
        ];
        let refs: Vec<&Value> = records.iter().collect();
        let (shown, total) = breadcrumb_icons(&ids, &refs, 48);
        assert_eq!(total, 7);
        let shown_ids: Vec<&str> = shown.iter().map(|(id, _, _)| id.as_str()).collect();
        assert_eq!(shown_ids, ["1", "3", "4", "5"]);
        assert_eq!(shown[0].1, "G1");
        // Nothing has arrived yet: the label alone.
        assert!(breadcrumb_icons(&ids, &[], 48).0.is_empty());
        // "+N" on the last icon only, past four games: the games not shown.
        assert_eq!(breadcrumb_count(3, 4, 7), Some(3));
        assert_eq!(breadcrumb_count(2, 4, 7), None);
        assert_eq!(breadcrumb_count(3, 4, 4), None);
        // Fewer icons than games (some without one): the count is on the last icon there is.
        assert_eq!(breadcrumb_count(1, 2, 6), Some(4));
        // The dump's row: four icons for eleven games, "+7".
        assert_eq!(breadcrumb_count(3, 4, 11), Some(7));
    }

    #[test]
    fn breadcrumb_layout_follows_its_surface() {
        // `innerContainer_s6-upr` in the popout dump: 268x40 with 8px padding, the label body-xs/medium (16px tall).
        let popout = BreadcrumbSurface::Popout.metrics();
        assert_eq!(
            popout,
            BreadcrumbMetrics {
                pad: 8.,
                height: 40.,
                label_size: 12.,
                label_line: 16.
            }
        );
        // The sidebar's label is body-sm/medium; the sidebar that is not redesigned pads with `--space-12`.
        assert_eq!(
            BreadcrumbSurface::Sidebar { redesign: true }.metrics(),
            BreadcrumbMetrics {
                pad: 8.,
                height: 40.,
                label_size: 14.,
                label_line: 18.
            }
        );
        assert_eq!(
            BreadcrumbSurface::Sidebar { redesign: false }.metrics(),
            BreadcrumbMetrics {
                pad: 12.,
                height: 48.,
                label_size: 14.,
                label_line: 18.
            }
        );
        // `icons_s6-upr`: four 24px tiles 4px apart make the dump's 108px.
        assert_eq!(4. * BREADCRUMB_ICON_SIDE + 3. * BREADCRUMB_ICON_GAP, 108.);
        assert_eq!(BREADCRUMB_ICON_RADIUS, 4.);
    }

    #[test]
    fn a_games_answer_names_its_profile() {
        assert_eq!(profile_games_user("profile-games:7"), Some(7));
        assert_eq!(profile_games_user("profile-games:7:2"), Some(7));
        assert_eq!(profile_games_user("profile:7"), None);
        assert_eq!(profile_games_user("profile-games:"), None);
    }

    #[test]
    fn widget_games_are_fetched_twenty_at_a_time() {
        let ids: Vec<String> = (0..45).map(|n| (1000 + n).to_string()).collect();
        let routes: Vec<String> = ids.chunks(GAMES_PER_FETCH).map(games_route).collect();
        assert_eq!(routes.len(), 3);
        assert_eq!(routes[0].matches("game_ids=").count(), 20);
        assert_eq!(routes[2].matches("game_ids=").count(), 5);
        assert!(routes[1].starts_with("/games?game_ids=1020&"));
        assert_eq!(profile_games_key(7, 0), "profile-games:7");
        assert_eq!(profile_games_key(7, 2), "profile-games:7:2");
        assert!(is_profile_games_key("profile-games:7", 7));
        assert!(is_profile_games_key("profile-games:7:1", 7));
        assert!(!is_profile_games_key("profile-games:70", 7));
    }

    #[test]
    fn member_since_reads_the_snowflake() {
        // An account created on 29 October 2021 in the capture.
        assert!(member_since(903_350_000_000_000_000).ends_with("2021"));
    }

    #[test]
    fn the_sidebar_reads_its_profile_as_od_does() {
        assert_eq!(
            sidebar_route(7, false, true),
            "/users/7/profile?type=sidebar&with_mutual_guilds=true&with_mutual_friends=true&with_mutual_friends_count=true"
        );
        assert!(
            sidebar_route(7, false, false)
                .contains("with_mutual_friends=false&with_mutual_friends_count=true")
        );
        assert!(
            sidebar_route(7, true, true)
                .contains("with_mutual_friends=false&with_mutual_friends_count=false")
        );
    }

    #[test]
    fn managed_badges_show_six_and_count_the_rest() {
        assert_eq!(managed_badges(7, true), (6, 1));
        assert_eq!(managed_badges(4, true), (4, 0));
        assert_eq!(managed_badges(7, false), (7, 0));
    }

    #[test]
    fn game_widgets_merge_into_one_breadcrumb() {
        let body = json!({"widgets": [
            {"data": {"type": "favorite_games", "games": [{"game_id": "1"}, {"game_id": "2"}]}},
            {"data": {"type": "played_games", "games": [{"game_id": "2"}, {"game_id": "3"}]}},
            {"data": {"type": "personal", "header": "x", "sections": []}},
            {"data": {"type": "application", "application_id": "9"}}
        ]});
        assert_eq!(widget_games(&body), ["1", "2", "3"]);
        assert_eq!(widget_card_count(&body), 2);
        assert_eq!(widget_card_count(&json!({})), 0);
    }

    #[test]
    fn the_wishlist_breadcrumb_leaves_owned_items_out() {
        let list = json!({"wishlist_items": [
            {"sku_id": "1", "is_owned": false},
            {"sku_id": "2", "is_owned": true},
            {"sku": {"id": "3"}}
        ]});
        assert_eq!(unowned_wishlist(&list), ["1", "3"]);
        assert_eq!(
            wishlist_entries(&list),
            vec![
                ("1".to_owned(), false),
                ("2".to_owned(), true),
                ("3".to_owned(), false)
            ]
        );
    }

    /// A list in a bio is its own block: 4px around each item and none between plain lines (`.markup_ku1OHH`).
    #[test]
    fn bio_list_items_take_their_list_margins() {
        let blocks = dc_markdown::parse("about me\n- one\n  - nested\n- two\nbye\nend");
        assert!(matches!(
            blocks[1],
            Block::ListItem {
                depth: 0,
                number: None,
                ..
            }
        ));
        assert!(matches!(blocks[2], Block::ListItem { depth: 1, .. }));
        assert_eq!(
            bio_list_gaps(&blocks),
            [(0., 0.), (4., 0.), (4., 0.), (4., 0.), (4., 0.), (0., 0.)]
        );
        let list = dc_markdown::parse("- a\n- b");
        assert_eq!(bio_list_gaps(&list), [(4., 0.), (4., 4.)]);
        let numbered = dc_markdown::parse("1. a\n2. b");
        assert!(matches!(
            numbered[1],
            Block::ListItem {
                number: Some(2),
                ..
            }
        ));
    }

    /// Measured on the official renderer with the bio's markup (`bio_qjJ3Wv markup_ku1OHH`, `body-sm/normal`, 14px gg
    /// sans): `ul` content at 16px and a nested `ul` at 32px, an `ol` of one-digit numbers at 14px and of two-digit
    /// numbers at 22.390625px (22.4px computed, laid out in 1/64px); the disc's ink at x -16..-11 and y 7..12 of the item, the nested circle's at x -16.5..-10.5
    /// and y 6.5..12.5, and "1. " 14.875px wide in tabular figures, its space 3.09375px.
    #[test]
    fn bio_list_markers_sit_where_the_client_draws_them() {
        let indents = |markup| bio_list_indents(&dc_markdown::parse(markup));
        let bulleted = "about me\n- one\n  - nested\n- two\nbye";
        assert_eq!(indents(bulleted), [0., 16., 32., 16., 0.]);
        assert_eq!(indents("1. a\n2. b"), [14., 14.]);
        assert_eq!(indents("9. nine\n- ten"), [22.390625, 22.390625]);
        assert_eq!(indents("1. a\n  - b"), [14., 30.]);
        assert_eq!(DISC, (-16., 7., 5.));
        assert_eq!(CIRCLE, (-16.5, 6.5, 6.));
        assert_eq!(MARKER_SPACE, 3.09375);
    }

    /// A bio's line breaks are lines on the profile (`.markup_ku1OHH`: `white-space: break-spaces`; the bio rules of
    /// module 605275 have no `newline` or `paragraph`): `bio` and `bio_clamped` draw one line per source line, a blank
    /// line too, and a link on each line stays a link.
    #[test]
    fn a_bio_with_line_breaks_renders_one_line_each() {
        let bio = "https://stellic.cc/x\nhttps://frozi.lol/aching\n\nhttps://www.frail.lol/v.j";
        let blocks = dc_markdown::parse(bio);
        let lines: Vec<String> = blocks
            .iter()
            .map(|block| {
                super::super::block_spans(block)
                    .iter()
                    .map(|span| span.text.as_str())
                    .collect()
            })
            .collect();
        assert_eq!(
            lines,
            [
                "https://stellic.cc/x",
                "https://frozi.lol/aching",
                "",
                "https://www.frail.lol/v.j"
            ]
        );
        for at in [0, 1, 3] {
            let spans = super::super::block_spans(&blocks[at]);
            let links = super::super::link_runs(spans);
            assert!(links.iter().all(Option::is_some), "line {at} is one link");
        }
        // A list keeps one item per line.
        let list = dc_markdown::parse("- item\n- item\n- item");
        assert_eq!(list.len(), 3);
        assert!(
            list.iter()
                .all(|block| matches!(block, dc_markdown::Block::ListItem { depth: 0, .. }))
        );
    }

    #[test]
    fn the_changelog_account_shows_the_client_bio() {
        assert_eq!(
            shown_bio(7, Some("mine".to_owned())).as_deref(),
            Some("mine")
        );
        assert_eq!(shown_bio(7, None), None);
        let bio = shown_bio(super::super::blocked::CHANGELOG_USER, None).unwrap();
        assert!(
            bio.starts_with("The latest announcements and updates about what's new at Discord")
        );
        assert!(bio.ends_with(
            "\n\nCatch up on past Changelogs [here](https://discord.com/category/product)"
        ));
    }

    #[test]
    fn experiments_pick_the_sidebar_layout() {
        let mut assignments = dc_state::experiments::Assignments::default();
        assert_eq!(assignments.variant(SIDEBAR_REDESIGN), None);
        assignments.force(SIDEBAR_REDESIGN, 1);
        assert_eq!(assignments.variant(SIDEBAR_REDESIGN), Some(1));
    }

    #[test]
    fn mutual_guild_icons_take_top_three_with_acronym_fallback() {
        let g1 = dc_state::Guild {
            id: 10,
            name: "Alpha Beta".into(),
            icon: Some("h10".into()),
            ..dc_state::Guild::default()
        };
        let g2 = dc_state::Guild {
            id: 20,
            name: "Gamma Delta".into(),
            icon: None,
            ..dc_state::Guild::default()
        };
        let body = json!({
            "mutual_guilds": [
                {"id": "10"},
                {"id": "20"},
                {"id": "30", "nick": "Unknown Guild"},
                {"id": "40"}
            ]
        });
        let specs = mutual_guild_icon_specs(Some(&body), &[g1, g2]);
        assert_eq!(
            specs,
            vec![
                MutualGuildIcon {
                    id: 10,
                    icon_hash: Some("h10".into()),
                    acronym: "AB".into()
                },
                MutualGuildIcon {
                    id: 20,
                    icon_hash: None,
                    acronym: "GD".into()
                },
                MutualGuildIcon {
                    id: 30,
                    icon_hash: None,
                    acronym: "UG".into()
                },
            ]
        );
    }

    #[test]
    fn sidebar_status_bubble_origin_matches_discord_sidebar_css() {
        // Redesign: 300px inner card, 105px banner, 144px header + 8px margin = 152px before body.
        let (left, top) = sidebar_status_bubble_origin(105.);
        assert_eq!((left, top), (109., 98.));
        assert!(left + 181. <= 300.);
        assert!(top + 54. <= 144. + 8.);

        // Classic: 340px card, 120px banner, 159px header + 8px margin = 167px before body.
        let (left, top) = sidebar_status_bubble_origin(120.);
        assert_eq!((left, top), (109., 113.));
        assert!(left + 181. <= 340.);
        assert!(top + 54. <= 159. + 8.);
    }

    #[test]
    fn dm_sidebar_presence_lookup_reads_custom_status_across_scopes() {
        let mut store = dc_state::presence::PresenceStore::default();
        store.dispatch(
            "PRESENCE_UPDATE",
            &json!({
                "guild_id": "999",
                "user": {"id": "42"},
                "status": "dnd",
                "activities": [{
                    "type": 4,
                    "name": "Custom Status",
                    "state": "under control yall dw",
                    "emoji": {"name": "\u{1f7e2}"}
                }]
            }),
        );
        let presence = store.get(42, None).expect("presence across scopes");
        let custom = presence.custom().expect("custom status activity");
        assert_eq!(custom["state"].as_str(), Some("under control yall dw"));
    }
}
