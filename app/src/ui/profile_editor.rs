//! The profile editor ("Edit Profiles" in User Settings), module 927071's editor shell: a 1184 wide full-height
//! layer with the profile styles panel (242 wide) on the left, the live profile preview in the middle and the
//! widgets column on the right. Measured in `design/dom/settings/profile-editor-darker-cozy.json` and
//! `profile-editor-preview-nitro-darker-cozy.json`.
//!
//! Every change is held as a pending change of the open profile (`save.rs`), shown at once in the preview, and
//! written when the save bar's button is pressed (module 631670, 159001 and 207803 build the requests).

mod activity;
pub(super) mod colour;
mod geometry;
mod panel;
mod picker;
mod preview;
pub(in crate::ui) use preview::random_prompt;
pub(super) mod save;
mod servers;
mod styles;
mod upload;
pub(super) mod widgets;
mod wishlist;

use super::motion::Posed as _;
use super::shop::data::{self as shop_data, Product};
use super::{Root, SANS, color, kerning};
use crate::editor::{Editor, EditorEvent};
use crate::net::Request;
use crate::parity::Parity;
use dc_state::{Id, User};
use gpui::{
    AnyElement, Context, Entity, FontWeight, IntoElement, SharedString, Subscription, Window,
    anchored, deferred, div, hsla, img, prelude::*, px,
};
use save::{Equipped, Pending, UserWidget, Write};
use serde_json::Value;

pub(super) const FETCH_PREFIX: &str = "pedit:";
/// `DismissibleContent.USER_PROFILE_PREMIUM_AND_SHOP_ENTRY_POINTS` (module 554146).
pub(super) const UPSELL_CONTENT: u16 = 458;
/// `DismissibleContent.DISPLAY_NAME_STYLES_FLYWHEEL_NEW_BADGE_PROFILE_PAGE` (module 554146).
pub(super) const NAME_STYLES_NEW_CONTENT: u16 = 774;

/// The left panel shows the profile's own styles, or the Nitro preview ("Preview Nitro").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    Main,
    Nitro,
}

/// The tabs of the widgets column (`tabBarItem_y4ZEM5`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tab {
    Board,
    Activity,
    Wishlist,
}

/// A collectible kind a picker edits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Nameplate,
    Decoration,
    Effect,
    Frame,
}

impl Kind {
    /// `CollectiblesItemType` of module 575593 as the shop data reads it.
    pub(super) fn item_kind(self) -> i64 {
        match self {
            Self::Decoration => shop_data::KIND_AVATAR_DECORATION,
            Self::Effect => shop_data::KIND_PROFILE_EFFECT,
            Self::Nameplate => shop_data::KIND_NAMEPLATE,
            Self::Frame => shop_data::KIND_PROFILE_FRAME,
        }
    }
}

/// What the profile has on it now, read from the account's user and its profile payload.
#[derive(Clone, Debug, Default)]
pub(super) struct Saved {
    pub bio: String,
    pub pronouns: String,
    pub banner: Option<String>,
    pub accent_color: Option<u32>,
    pub theme_colors: Option<[u32; 2]>,
    pub equipped: Equipped,
    pub widgets: Vec<UserWidget>,
}

pub(super) struct Open {
    /// `None` edits the main profile; `Some` a server profile.
    pub(super) guild: Option<Id>,
    pub(in crate::ui) pending: Pending,
    saved: Saved,
    mode: Mode,
    tab: Tab,
    picker: Option<picker::State>,
    banner_color: Option<colour::State>,
    styles: Option<styles::State>,
    /// The Nitro preview's choices (never saved): name style, theme colours, banner preset.
    trying: styles::Trying,
    name: Entity<Editor>,
    pronouns: Entity<Editor>,
    bio: Entity<Editor>,
    select_open: bool,
    tag_select_open: bool,
    pub(super) badge_customize_open: bool,
    pub(super) wishlist_suggestions_dismissed: bool,
    tag_search: Entity<Editor>,
    board_widgets: Vec<UserWidget>,
    widget_modal: Option<widgets::ModalState>,
    game_picker: Option<widgets::GamePickerState>,
    widget_comment_editors: std::collections::HashMap<String, Entity<Editor>>,
    widget_confirm_remove: Option<usize>,
    /// Module 224360: whether the "Suggested for you" aside was dismissed.
    suggestions_dismissed: bool,
    panel_collapsed: bool,
    upsell_closed: bool,
    /// The Nitro dialog of a picker's footer upsell (module 393027 from 571827) is up for this kind.
    item_upsell: Option<Kind>,
    /// The per-server profile upsell (module 63473) is up (`servers.rs`).
    guild_upsell: bool,
    /// Preview Avatar Actions popout menu (module 641318 `B`: Change Avatar / Change Decoration).
    avatar_menu_open: bool,
    /// The status bubble's prompt, drawn once per open from the prompt list (module 645507).
    prompt: &'static str,
    /// The editor's sizes for the window it is drawn in (`geometry.rs`), updated every frame.
    geometry: geometry::Geometry,
    /// Harness only: the widget suggestions' `maxWidgetOptions` in place of the account's experiment.
    #[cfg(feature = "capture")]
    suggestions: Option<usize>,
    saving: bool,
    error: Option<String>,
    owned: Vec<Product>,
    offers: Vec<Product>,
    /// The pictures chosen for the avatar and the banner, decoded for the preview.
    avatar_image: Option<std::sync::Arc<gpui::Image>>,
    /// The other profiles' pending changes while one is open (`getPendingChanges(guildId)`).
    stashed: std::collections::HashMap<Option<Id>, Pending>,
    banner_image: Option<std::sync::Arc<gpui::Image>>,
    pub(super) _events: Vec<Subscription>,
    /// The bio's in-place edit (927071): what it was when the field took the focus, for Escape.
    bio_edit: BioEdit,
    /// Focus, blur, Enter and Escape on the bio field, watched once the editor is drawn in a window.
    bio_watch: Vec<Subscription>,
}

impl Open {
    pub(super) fn has_changes(&self) -> bool {
        !self.pending.is_empty()
    }
}

/// `GET /users/{id}/profile` as the editor (`u7` of module 927071) asks it: `type: "modal"`, `withMutualGuilds`,
/// `withMutualFriendsCount` and not `withMutualFriends`, in the query order of `fetchProfile` (module 803306).
fn profile_route(user: Id, guild: Option<Id>) -> String {
    let mut route = format!(
        "/users/{user}/profile?type=modal&with_mutual_guilds=true&with_mutual_friends=false&with_mutual_friends_count=true"
    );
    if let Some(guild) = guild {
        route.push_str(&format!("&guild_id={guild}"));
    }
    route
}

/// `GET /collectibles-purchases` with `variants_return_style` set to `VARIANTS_GROUP` (module 110676).
pub(super) const PURCHASES_ROUTE: &str =
    "/users/@me/collectibles-purchases?variants_return_style=2";
/// `GET /collectibles-categories/v2` as `en` of module 110676 asks it.
pub(super) const CATEGORIES_ROUTE: &str =
    "/collectibles-categories/v2?variants_return_style=2&include_bundles=true";

pub(super) fn profile_field_style(
    size: f32,
    lh: f32,
    weight: f32,
    text: gpui::Hsla,
    placeholder: gpui::Hsla,
) -> crate::editor::EditorStyle {
    let mut font = super::editor_style().font;
    font.weight = FontWeight(weight);
    crate::editor::EditorStyle {
        font,
        size,
        line_height: lh,
        text: text.into(),
        placeholder: placeholder.into(),
        placeholder_italic: true,
        caret: text.into(),
        ..super::editor_style()
    }
}

/// The name, pronouns and bio fields: one line, and Enter leaves the text where it is (the field commits it, as
/// 927071's in-place editors do, rather than sending and clearing it like a message box).
pub(super) fn configure_profile_field(editor: &mut Editor) {
    editor.set_single_line(true);
    editor.set_keeps_text(true);
}

/// The bio field is the multi-line Slate editor of module 786826, not a one-line input: a bio keeps its line breaks
/// when it is loaded, Shift+Enter starts a new line, and Enter alone never does (927071 `onInputKeyDown`: Enter
/// without Shift commits the edit, any other key goes to the editor). A newline, a paste or a deletion each change
/// the bio, and committing keeps the text in the field.
pub(super) fn configure_bio_editor(editor: &mut Editor) {
    editor.set_single_line(false);
    editor.set_enter_inserts_newline(false);
    editor.set_keeps_text(true);
    editor.set_reports_all_edits(true);
}

/// The bio as committed (927071 `tC` `onCommit`: `bio: e.trim()`), with `String.prototype.trim`'s white space:
/// line terminators, tab, vertical tab, form feed, the BOM and the space separators.
pub(super) fn committed_bio(text: &str) -> &str {
    const SPACE: [char; 14] = [
        '\t', '\n', '\u{b}', '\u{c}', '\r', ' ', '\u{a0}', '\u{1680}', '\u{2028}', '\u{2029}', '\u{202f}',
        '\u{205f}', '\u{3000}', '\u{feff}',
    ];
    text.trim_matches(|character: char| {
        SPACE.contains(&character) || ('\u{2000}'..='\u{200a}').contains(&character)
    })
}

/// The bio to keep pending for what the field holds: the committed text, or nothing when it is the saved bio.
pub(super) fn pending_bio(text: &str, saved: &str) -> Option<String> {
    let bio = committed_bio(text);
    (bio != saved).then(|| bio.to_owned())
}

/// The bio field's edit (927071 `tC`'s in-place editor): it begins when the field takes the focus, Enter or the
/// focus leaving commits it (`handleCommit`), and Escape cancels it (`handleCancel`), the bio going back to what it
/// was when the edit began.
#[derive(Debug, Default)]
pub(super) struct BioEdit {
    started: Option<String>,
}

impl BioEdit {
    /// The field took the focus, holding the committed bio (`handleStartEditing`: `setEditedValue(value)`).
    pub(super) fn start(&mut self, committed: &str) {
        if self.started.is_none() {
            self.started = Some(committed.to_owned());
        }
    }

    /// Enter or a blur: the edit ends and what was typed stays. `false` when no edit was open.
    pub(super) fn commit(&mut self) -> bool {
        self.started.take().is_some()
    }

    /// Escape: the edit ends; the bio it began with, to put back.
    pub(super) fn cancel(&mut self) -> Option<String> {
        self.started.take()
    }

    pub(super) fn editing(&self) -> bool {
        self.started.is_some()
    }
}

impl Root {
    /// Whether the bio field has the keyboard: its Escape cancels the edit (927071 `onInputKeyDown` stops the
    /// key there) instead of closing the editor.
    pub(super) fn profile_editor_bio_focused(&self, window: &Window, cx: &gpui::App) -> bool {
        use gpui::Focusable as _;
        self.profile_editor
            .as_ref()
            .is_some_and(|open| open.bio.read(cx).focus_handle(cx).is_focused(window))
    }
}

/// The bio's length cap (290386): 190 characters, 300 in variation 1 of the account's experiment.
const BIO_MAX_LENGTH_EXPERIMENT: &str = "2026-08-user-bio-max-length";

pub(super) fn bio_max_length(variant: Option<i64>) -> usize {
    if variant == Some(1) { 300 } else { 190 }
}

/// Whether a bio is over the cap, counted as JavaScript counts `length` (UTF-16 code units).
pub(super) fn bio_too_long(bio: &str, max_length: usize) -> bool {
    bio.encode_utf16().count() > max_length
}

/// 836602 `canSubmit`: the pending bio of the profile open and of the main profile (kept aside while a server
/// profile is open) are within the cap.
pub(super) fn bios_fit(
    pending: &Pending,
    stashed: &std::collections::HashMap<Option<Id>, Pending>,
    max_length: usize,
) -> bool {
    std::iter::once(pending)
        .chain(stashed.get(&None))
        .filter_map(|pending| pending.bio.as_deref())
        .all(|bio| !bio_too_long(bio, max_length))
}

/// The bio field's error (927071 `tb`): "Must be {maxLength} characters or fewer in length." over the typed text
/// while editing, else over the committed bio. The text is never cut.
pub(super) fn bio_length_error(bio: &str, max_length: usize) -> Option<String> {
    bio_too_long(bio, max_length).then(|| {
        dc_intl::format(
            "ICT5S6",
            &[("maxLength", dc_intl::Arg::Num(max_length as f64))],
        )
    })
}

impl Root {
    /// Watches the bio field's focus and keys once a window draws the editor: focus begins an edit, Enter commits
    /// it and leaves the field, Escape puts the bio back and leaves the field, and any blur ends it (927071
    /// `onInputKeyDown`, `onBlur`).
    pub(super) fn profile_editor_watch_bio(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = self.profile_editor.as_ref() else {
            return;
        };
        if !open.bio_watch.is_empty() {
            return;
        }
        use gpui::Focusable as _;
        let bio = open.bio.clone();
        let handle = bio.read(cx).focus_handle(cx);
        let watch = vec![
            cx.on_focus(&handle, window, |this, _, cx| {
                if let Some(open) = this.profile_editor.as_mut() {
                    let committed = open
                        .pending
                        .bio
                        .clone()
                        .unwrap_or_else(|| open.saved.bio.clone());
                    open.bio_edit.start(&committed);
                }
                cx.notify();
            }),
            cx.on_blur(&handle, window, |this, _, cx| {
                if let Some(open) = this.profile_editor.as_mut() {
                    open.bio_edit.commit();
                }
                cx.notify();
            }),
            cx.subscribe_in(
                &bio,
                window,
                |this, editor, event: &EditorEvent, window, cx| {
                    let Some(open) = this.profile_editor.as_mut() else {
                        return;
                    };
                    match event {
                        EditorEvent::Submit(_) => {
                            open.bio_edit.commit();
                            window.blur(cx);
                        }
                        EditorEvent::Cancel => {
                            if let Some(before) = open.bio_edit.cancel() {
                                open.pending.bio = pending_bio(&before, &open.saved.bio);
                                editor.update(cx, |editor, _| editor.set_text(&before));
                            }
                            window.blur(cx);
                        }
                        EditorEvent::Edited => {}
                    }
                    cx.notify();
                },
            ),
        ];
        if let Some(open) = self.profile_editor.as_mut() {
            open.bio_watch = watch;
        }
    }

    /// The editor on one profile (the main one or a server's) and, when given, one tab: Edit Per-server Profile and
    /// Edit Main Profile (module 822775), and your own full profile in editing mode (module 927071 `e_ = "edit"`).
    pub(super) fn open_profile_editor_for(
        &mut self,
        guild: Option<Id>,
        tab: Option<Tab>,
        cx: &mut Context<Self>,
    ) {
        self.open_profile_editor(cx);
        if guild.is_some() {
            self.profile_editor_select_guild(guild, cx);
        }
        if let (Some(tab), Some(open)) = (tab, self.profile_editor.as_mut()) {
            open.tab = tab;
        }
        cx.notify();
    }

    pub(super) fn open_profile_editor(&mut self, cx: &mut Context<Self>) {
        let Some(me) = self.stores.current_user.clone() else {
            return;
        };
        let user_id = me.id;
        let field = |size: f32, lh: f32, weight: f32, placeholder: &str, cx: &mut Context<Self>| {
            cx.new(|cx| {
                let style = profile_field_style(
                    size,
                    lh,
                    weight,
                    hsla(0., 0., 1., 0.96),
                    color("--text-muted").into(),
                );
                let mut editor = Editor::new(style, cx);
                configure_profile_field(&mut editor);
                editor.set_placeholder(placeholder.to_owned());
                editor
            })
        };
        let name = field(24., 32., 600., dc_intl::tr("Display name"), cx);
        let pronouns = field(14., 18., 400., dc_intl::tr("Add pronouns"), cx);
        let bio = field(
            14.,
            18.,
            400.,
            dc_intl::tr("Share a fun fact about yourself"),
            cx,
        );
        bio.update(cx, |editor, _| configure_bio_editor(editor));
        let tag_search = cx.new(|cx| {
            let style = profile_field_style(
                14.,
                18.,
                400.,
                color("--text-default").into(),
                color("--input-placeholder-text-default").into(),
            );
            let mut editor = Editor::new(style, cx);
            editor.set_single_line(true);
            editor.set_placeholder(dc_intl::t!("5h0QOP").to_owned());
            editor
        });
        name.update(cx, |editor, _| editor.set_text(me.display_name()));
        let events = vec![
            cx.subscribe(&name, |this, editor, event: &EditorEvent, cx| {
                if matches!(event, EditorEvent::Edited) {
                    let text = editor.read(cx).text().to_owned();
                    this.profile_editor_set_name(text);
                }
                cx.notify();
            }),
            cx.subscribe(&pronouns, |this, editor, event: &EditorEvent, cx| {
                if matches!(event, EditorEvent::Edited) {
                    let text = editor.read(cx).text().to_owned();
                    if let Some(open) = this.profile_editor.as_mut() {
                        open.pending.pronouns = (text != open.saved.pronouns).then_some(text);
                    }
                }
                cx.notify();
            }),
            cx.subscribe(&bio, |this, editor, event: &EditorEvent, cx| {
                if matches!(event, EditorEvent::Edited)
                    && let Some(open) = this.profile_editor.as_mut()
                {
                    open.pending.bio = pending_bio(editor.read(cx).text(), &open.saved.bio);
                }
                cx.notify();
            }),
            cx.subscribe(&tag_search, |_, _, event: &EditorEvent, cx| {
                if matches!(event, EditorEvent::Edited) {
                    cx.notify();
                }
            }),
        ];
        let guild = None;
        self.profile_editor = Some(Open {
            guild,
            pending: Pending::new(guild),
            saved: Saved::default(),
            mode: Mode::Main,
            tab: Tab::Board,
            picker: None,
            banner_color: None,
            styles: None,
            trying: styles::Trying::default(),
            name,
            pronouns,
            bio,
            select_open: false,
            tag_select_open: false,
            badge_customize_open: false,
            wishlist_suggestions_dismissed: false,
            tag_search,
            board_widgets: Vec::new(),
            widget_modal: None,
            game_picker: None,
            widget_comment_editors: std::collections::HashMap::new(),
            widget_confirm_remove: None,
            suggestions_dismissed: false,
            panel_collapsed: false,
            upsell_closed: false,
            item_upsell: None,
            guild_upsell: false,
            avatar_menu_open: false,
            prompt: preview::random_prompt(),
            geometry: geometry::Geometry::of(1280., 720.),
            #[cfg(feature = "capture")]
            suggestions: None,
            saving: false,
            error: None,
            owned: Vec::new(),
            offers: Vec::new(),
            avatar_image: None,
            stashed: std::collections::HashMap::new(),
            banner_image: None,
            _events: events,
            bio_edit: BioEdit::default(),
            bio_watch: Vec::new(),
        });
        if let Some(cached) = self.fetched.get(&format!("profile:{user_id}")).cloned() {
            self.profile_editor_apply_profile(&cached, true, cx);
        }
        for (key, route) in [
            (
                format!("{FETCH_PREFIX}profile"),
                profile_route(user_id, guild),
            ),
            (
                format!("{FETCH_PREFIX}purchases"),
                PURCHASES_ROUTE.to_owned(),
            ),
            (
                format!("{FETCH_PREFIX}categories"),
                CATEGORIES_ROUTE.to_owned(),
            ),
            (
                format!("{FETCH_PREFIX}outbox"),
                activity::outbox_route(user_id),
            ),
            (
                format!("{FETCH_PREFIX}wishlistprofile"),
                shop_data::own_profile_route(user_id),
            ),
            (
                format!("{FETCH_PREFIX}gifts"),
                wishlist::gifts_route(user_id),
            ),
        ] {
            let _ = self.requests.send(Request::Fetch { key, route });
        }
        cx.notify();
    }

    pub(super) fn close_profile_editor(&mut self, cx: &mut Context<Self>) {
        self.profile_editor = None;
        self.better_image_editor_profile_discarded();
        cx.notify();
    }

    /// Escape closes the innermost thing: a picker, the select, the Nitro preview, then the editor.
    pub(super) fn profile_editor_escape(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(open) = self.profile_editor.as_mut() else {
            return false;
        };
        if open.guild_upsell {
            open.guild_upsell = false;
        } else if open.widget_confirm_remove.is_some() {
            open.widget_confirm_remove = None;
        } else if open.game_picker.is_some() {
            open.game_picker = None;
        } else if open.widget_modal.is_some() {
            open.widget_modal = None;
        } else if open.picker.is_some() {
            open.picker = None;
        } else if open.banner_color.is_some() {
            open.banner_color = None;
        } else if open.styles.is_some() {
            open.styles = None;
        } else if open.badge_customize_open {
            open.badge_customize_open = false;
        } else if open.tag_select_open {
            open.tag_select_open = false;
        } else if open.select_open {
            open.select_open = false;
        } else if open.mode == Mode::Nitro {
            open.mode = Mode::Main;
        } else {
            self.profile_editor = None;
            self.better_image_editor_profile_discarded();
        }
        cx.notify();
        true
    }

    fn profile_editor_set_name(&mut self, text: String) {
        let Some(open) = self.profile_editor.as_mut() else {
            return;
        };
        let current = self
            .stores
            .current_user
            .as_ref()
            .map(|user| user.display_name().to_owned())
            .unwrap_or_default();
        let value = (!text.is_empty() && text != current).then_some(text);
        match open.guild {
            None => open.pending.global_name = value.map(Some),
            Some(_) => open.pending.nickname = value.map(Some),
        }
    }

    pub(in crate::ui) fn profile_editor_snapshot_preset(
        &self,
        cx: &gpui::App,
    ) -> Option<crate::plugins::profile_sets::ProfilePreset> {
        let open = self.profile_editor.as_ref()?;
        Some(crate::plugins::profile_sets::ProfilePreset {
            name: String::new(),
            global_name: open.name.read(cx).text().trim().to_owned(),
            pronouns: open.pronouns.read(cx).text().trim().to_owned(),
            bio: open.bio.read(cx).text().to_owned(),
            accent_color: open
                .pending
                .accent_color
                .flatten()
                .or(open.saved.accent_color),
            theme_colors: open
                .pending
                .theme_colors
                .flatten()
                .or(open.saved.theme_colors),
            avatar_uri: open
                .pending
                .avatar
                .as_ref()
                .and_then(|o| o.as_ref().map(|p| p.image_uri.clone())),
            banner_uri: open
                .pending
                .banner
                .as_ref()
                .and_then(|o| o.as_ref().map(|p| p.image_uri.clone())),
        })
    }

    pub(in crate::ui) fn profile_editor_apply_preset(
        &mut self,
        preset: &crate::plugins::profile_sets::ProfilePreset,
        cx: &mut Context<Self>,
    ) {
        let (name_ed, bio_ed, pro_ed, guild_key) = {
            let Some(open) = self.profile_editor.as_mut() else {
                return;
            };
            let guild_key = open.guild.map(|id| id.to_string()).unwrap_or_default();
            open.pending.bio = (preset.bio != open.saved.bio).then(|| preset.bio.clone());
            open.bio_edit = BioEdit::default();
            open.pending.pronouns =
                (preset.pronouns != open.saved.pronouns).then(|| preset.pronouns.clone());
            open.pending.accent_color =
                (preset.accent_color != open.saved.accent_color).then_some(preset.accent_color);
            open.pending.theme_colors =
                (preset.theme_colors != open.saved.theme_colors).then_some(preset.theme_colors);
            if let Some(uri) = &preset.avatar_uri {
                open.pending.avatar = Some(Some(save::Picked {
                    image_uri: uri.clone(),
                    description: None,
                    avatar_id: None,
                }));
                open.avatar_image = super::unread_dms::decode_data_image(uri);
            }
            if let Some(uri) = &preset.banner_uri {
                open.pending.banner = Some(Some(save::Picked {
                    image_uri: uri.clone(),
                    description: None,
                    avatar_id: None,
                }));
                open.banner_image = super::unread_dms::decode_data_image(uri);
            }
            (
                open.name.clone(),
                open.bio.clone(),
                open.pronouns.clone(),
                guild_key,
            )
        };
        if let Some(uri) = &preset.avatar_uri {
            self.better_image_editor_note_pending("AVATAR", &guild_key, Some(uri));
        }
        if let Some(uri) = &preset.banner_uri {
            self.better_image_editor_note_pending("BANNER", &guild_key, Some(uri));
        }
        name_ed.update(cx, |editor, _| editor.set_text(&preset.global_name));
        bio_ed.update(cx, |editor, _| editor.set_text(&preset.bio));
        pro_ed.update(cx, |editor, _| editor.set_text(&preset.pronouns));
        self.profile_editor_set_name(preset.global_name.clone());
        cx.notify();
    }

    /// The answer to a request of this editor.
    pub(super) fn profile_editor_fetched(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(body) = self.fetched.get(key).cloned() else {
            return;
        };
        let what = key.strip_prefix(FETCH_PREFIX).unwrap_or_default();
        match what {
            "outbox" | "apps" => self.profile_editor_activity_fetched(what),
            "wishlistprofile" | "wishlist" | "gifts" => self.profile_editor_wishlist_fetched(what),
            _ => {}
        }
        let Some(open) = self.profile_editor.as_mut() else {
            return;
        };
        match what {
            "profile" => {
                if body["refused"] == true {
                    return;
                }
                self.profile_editor_apply_profile(&body, false, cx);
                return;
            }
            "purchases" => {
                open.owned = body
                    .as_array()
                    .map(|list| list.iter().filter_map(shop_data::parse_product).collect())
                    .unwrap_or_default();
            }
            "categories" => {
                open.offers = body["categories"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .flat_map(|category| shop_data::parse_category(category).products)
                    .collect();
            }
            "save" => {
                let ok = body["ok"] == true || body["refused"] == true;
                open.saving = false;
                if ok {
                    self.profile_editor_commit_save(&body["body"], cx);
                } else {
                    let is_guild = open.guild.is_some();
                    let guild_tag_err = body["body"]["errors"]["guild_tag"]
                        .as_array()
                        .and_then(|a| a.first())
                        .and_then(|v| v.as_str());
                    let msg = profile_save_error_message(is_guild, guild_tag_err);
                    open.error = Some(msg.clone());
                    self.put_app_toast(msg, false, cx);
                }
            }
            _ => {}
        }
        cx.notify();
    }

    pub(super) fn profile_editor_apply_profile(
        &mut self,
        body: &Value,
        initial: bool,
        cx: &mut Context<Self>,
    ) {
        if body["refused"] == true || body["ok"] == false {
            return;
        }
        let Some(guild) = self.profile_editor.as_ref().map(|open| open.guild) else {
            return;
        };
        // `USER_PROFILE_FETCH_SUCCESS` fills the one `UserProfileStore` every surface reads: the badges, the
        // effect and the theme of the main profile are the account's own profile there too.
        if guild.is_none()
            && let Some(me) = self.stores.current_user.as_ref().map(|user| user.id)
        {
            if !initial {
                self.fetched.insert(format!("profile:{me}"), body.clone());
            }
            self.request_profile_images(me);
        }
        let main_widgets = guild
            .and_then(|_| self.stores.current_user.as_ref().map(|u| u.id))
            .and_then(|me| self.fetched.get(&format!("profile:{me}")))
            .filter(|main| main["widgets"].is_array())
            .map(save::parse_widgets);
        let parsed_widgets = if body["widgets"].is_array() {
            Some(save::parse_widgets(body))
        } else {
            main_widgets
        };
        let Some(open) = self.profile_editor.as_mut() else {
            return;
        };
        let color = |value: &Value| value.as_u64().map(|number| number as u32);
        let for_guild = guild.is_some_and(|g| {
            body["guild_member_profile"]["guild_id"].as_str() == Some(g.to_string().as_str())
        });
        let profile = if for_guild {
            &body["guild_member_profile"]
        } else {
            &body["user_profile"]
        };
        open.saved.bio = profile["bio"].as_str().unwrap_or_default().to_owned();
        open.saved.pronouns = profile["pronouns"].as_str().unwrap_or_default().to_owned();
        open.saved.banner = profile["banner"]
            .as_str()
            .or_else(|| {
                guild
                    .is_none()
                    .then(|| body["user"]["banner"].as_str())
                    .flatten()
            })
            .map(str::to_owned);
        open.saved.accent_color = color(&profile["accent_color"]).or_else(|| {
            guild
                .is_none()
                .then(|| color(&body["user"]["accent_color"]))
                .flatten()
        });
        open.saved.theme_colors = profile["theme_colors"]
            .as_array()
            .and_then(|list| Some([color(list.first()?)?, color(list.get(1)?)?]));
        open.saved.equipped = Equipped::default();
        for entry in profile["collectibles"]
            .as_array()
            .into_iter()
            .flatten()
            .chain(
                guild
                    .is_none()
                    .then(|| body["collectibles"].as_array())
                    .flatten()
                    .into_iter()
                    .flatten(),
            )
        {
            let sku = entry["sku_id"].as_str().and_then(|sku| sku.parse().ok());
            match entry["type"].as_i64() {
                Some(1) => open.saved.equipped.profile_effect = sku,
                Some(3) => open.saved.equipped.profile_frame = sku,
                _ => {}
            }
        }
        if open.saved.equipped.profile_effect.is_none() {
            open.saved.equipped.profile_effect = dc_state::profile_effects::Equipped::from_profile(
                body,
                guild,
                super::profile_effects::wall_now_ms(),
            )
            .map(|effect| effect.sku_id);
        }
        if let Some(widgets) = parsed_widgets {
            if open.pending.widgets.is_none() {
                open.board_widgets = widgets.clone();
            }
            open.saved.widgets = widgets;
        }
        let bio = open
            .pending
            .bio
            .as_deref()
            .unwrap_or(&open.saved.bio)
            .to_owned();
        let pronouns = open
            .pending
            .pronouns
            .as_deref()
            .unwrap_or(&open.saved.pronouns)
            .to_owned();
        let game_ids = widgets::widget_game_ids(&open.board_widgets);
        let (bio_field, pronoun_field) = (open.bio.clone(), open.pronouns.clone());
        bio_field.update(cx, |editor, _| editor.set_text(&bio));
        pronoun_field.update(cx, |editor, _| editor.set_text(&pronouns));
        if !game_ids.is_empty() {
            self.request_games(&game_ids);
        }
        cx.notify();
    }

    fn profile_editor_commit_save(&mut self, response_body: &Value, _cx: &mut Context<Self>) {
        let Some(open) = self.profile_editor.as_mut() else {
            return;
        };
        let guild = open.guild;
        let pending = std::mem::replace(&mut open.pending, Pending::new(guild));
        if let Some(bio) = &pending.bio {
            open.saved.bio = bio.clone();
        }
        if let Some(pronouns) = &pending.pronouns {
            open.saved.pronouns = pronouns.clone();
        }
        if let Some(banner) = &pending.banner
            && banner.is_none()
        {
            open.saved.banner = None;
        }
        if let Some(accent) = pending.accent_color {
            open.saved.accent_color = accent;
        }
        if let Some(theme) = pending.theme_colors {
            open.saved.theme_colors = theme;
        }
        if let Some(effect) = pending.profile_effect {
            open.saved.equipped.profile_effect = effect;
        }
        if let Some(frame) = pending.profile_frame {
            open.saved.equipped.profile_frame = frame;
        }
        if pending.widgets.is_some() {
            let server_widgets = response_body["widgets"]
                .is_array()
                .then(|| save::parse_widgets(response_body))
                .filter(|list| !list.is_empty());
            let committed =
                server_widgets.unwrap_or_else(|| save::saveable_widgets(&open.board_widgets));
            open.saved.widgets = committed.clone();
            open.board_widgets = committed;
        }
        open.saving = false;
        open.error = None;
        open.widget_confirm_remove = None;
        open.game_picker = None;
        let saved_snapshot = open.saved.clone();
        let saved_widgets = open.saved.widgets.clone();
        let badges_changed =
            pending.badge_display_order.is_some() || pending.badge_hidden_badges.is_some();

        let new_tag = pending.primary_guild_id.map(|choice| {
            choice.and_then(|guild_id| {
                let guild = self.stores.guilds.iter().find(|g| g.id == guild_id)?;
                let (tag, badge) = guild.selectable_server_tag()?;
                Some(dc_state::ServerTag {
                    guild_id,
                    badge: badge.map(str::to_owned),
                    tag: tag.to_owned(),
                })
            })
        });

        let Some(me_id) = self.stores.current_user.as_ref().map(|user| user.id) else {
            return;
        };
        if let Some(user) = self.stores.current_user.as_mut() {
            if guild.is_none()
                && let Some(name) = &pending.global_name
            {
                user.global_name = name.clone();
            }
            if guild.is_none()
                && let Some(decoration) = pending.avatar_decoration
            {
                user.avatar_decoration = decoration.map(|sku_id| {
                    Box::new(dc_state::collectibles::AvatarDecoration {
                        sku_id,
                        asset: None,
                        expires_at: None,
                    })
                });
            }
            if guild.is_none()
                && let Some(plate) = pending.nameplate
            {
                user.nameplate = plate.map(|sku_id| dc_state::collectibles::Nameplate {
                    sku_id,
                    label: String::new(),
                    palette: String::new(),
                });
            }
            if guild.is_none()
                && let Some(styles) = &pending.display_name_styles
            {
                user.display_name_styles = styles.clone().map(Box::new);
            }
            if let Some(tag) = &new_tag {
                user.tag = tag.clone();
            }
            self.stores.users.insert(me_id, user.clone());
        }
        if let Some(guild_id) = guild
            && let Some(mut member) = self.stores.members.get(guild_id, me_id).cloned()
        {
            let mut dirty = false;
            if let Some(nick) = &pending.nickname {
                member.nick = nick.clone();
                dirty = true;
            }
            if let Some(decoration) = &pending.avatar_decoration {
                member.avatar_decoration = decoration.map(|sku_id| {
                    dc_state::collectibles::AvatarDecoration {
                        sku_id,
                        asset: None,
                        expires_at: None,
                    }
                });
                dirty = true;
            }
            if dirty {
                self.stores.members.upsert(guild_id, member);
            }
        }

        for key in [format!("profile:{me_id}"), format!("{FETCH_PREFIX}profile")] {
            let entry = self
                .fetched
                .entry(key)
                .or_insert_with(|| serde_json::json!({}));
            apply_saved_to_profile_json(entry, guild, &pending, &saved_snapshot, &new_tag);
        }

        if pending.widgets.is_some() {
            let game_ids = widgets::widget_game_ids(&saved_widgets);
            if !game_ids.is_empty() {
                let games_key = format!("profile-games:{me_id}");
                let entries: Vec<Value> = game_ids
                    .iter()
                    .filter_map(|id| self.profile_editor_known_game_value(id))
                    .collect();
                if !entries.is_empty() {
                    let slot = self
                        .fetched
                        .entry(games_key.clone())
                        .or_insert_with(|| Value::Array(Vec::new()));
                    if !slot.is_array() {
                        *slot = Value::Array(Vec::new());
                    }
                    if let Some(arr) = slot.as_array_mut() {
                        for record in entries {
                            let rid = record["id"].as_str().unwrap_or_default();
                            if !arr
                                .iter()
                                .any(|existing| existing["id"].as_str() == Some(rid))
                            {
                                arr.push(record);
                            }
                        }
                    }
                }
                self.requested.remove(&games_key);
                self.request_games(&game_ids);
            }
            self.request_profile_cards(me_id);
        }
        if pending.primary_guild_id.is_some() {
            self.request_profile_images(me_id);
        }
        if badges_changed {
            self.requested.remove(&super::badge_modal::catalog_key("me"));
            self.request_badge_catalog(me_id);
            let _ = self.requests.send(Request::Fetch {
                key: super::profile::profile_key(me_id),
                route: profile_route(me_id, None),
            });
        }
        self.better_image_editor_profile_saved(guild);
    }

    /// `true` when the editor opened a premium-gated choice without Nitro (the official shows its upsell).
    pub(super) fn profile_editor_premium(&self) -> bool {
        self.account_premium() == dc_state::premium::PremiumType::Nitro
    }

    /// Sends every request the pending changes need (`USER_PROFILE_SETTINGS_SUBMIT`). A change that needs Nitro
    /// opens the Nitro page instead for an account without it.
    pub(super) fn profile_editor_save(&mut self, cx: &mut Context<Self>) {
        let premium = self.profile_editor_premium();
        let Some(open) = self.profile_editor.as_mut() else {
            return;
        };
        if open.saving || open.pending.is_empty() {
            return;
        }
        if !self.profile_editor_can_submit() {
            return;
        }
        let Some(open) = self.profile_editor.as_mut() else {
            return;
        };
        if open.pending.needs_premium() && !premium {
            self.open_nitro(cx);
            return;
        }
        let writes: Vec<Write> = open.pending.writes(&open.saved.equipped);
        open.saving = true;
        open.error = None;
        let last = writes.len().saturating_sub(1);
        for (index, write) in writes.into_iter().enumerate() {
            let _ = self.requests.send(Request::Rest {
                key: (index == last).then(|| format!("{FETCH_PREFIX}save")),
                method: write.method,
                route: write.route,
                body: Some(write.body),
            });
        }
        cx.notify();
    }

    pub(super) fn profile_editor_bio_max_length(&self) -> usize {
        bio_max_length(self.stores.experiments.variant(BIO_MAX_LENGTH_EXPERIMENT))
    }

    /// 836602 `canSubmit`: no pending bio, of the main profile or of the server profile open, is over the cap. The
    /// save bar's Save is disabled and the save does nothing while one is.
    pub(super) fn profile_editor_can_submit(&self) -> bool {
        let Some(open) = self.profile_editor.as_ref() else {
            return false;
        };
        bios_fit(
            &open.pending,
            &open.stashed,
            self.profile_editor_bio_max_length(),
        )
    }

    /// The bio field's error row, if the bio is over the cap: the typed text while the field is being edited, the
    /// committed bio otherwise.
    pub(super) fn profile_editor_bio_error(&self, cx: &gpui::App) -> Option<String> {
        let open = self.profile_editor.as_ref()?;
        let bio = if open.bio_edit.editing() {
            open.bio.read(cx).text().to_owned()
        } else {
            open.pending
                .bio
                .clone()
                .unwrap_or_else(|| open.saved.bio.clone())
        };
        bio_length_error(&bio, self.profile_editor_bio_max_length())
    }

    /// The account's user with the pending choices applied: what the preview, the message row and the member row
    /// draw.
    pub(super) fn profile_editor_user(&self) -> User {
        let mut user = self.stores.current_user.clone().unwrap_or_default();
        let Some(open) = self.profile_editor.as_ref() else {
            return user;
        };
        if let Some(Some(name)) = &open.pending.global_name {
            user.global_name = Some(name.clone());
        }
        if let Some(decoration) = &open.pending.avatar_decoration {
            user.avatar_decoration = decoration.map(|sku_id| {
                Box::new(dc_state::collectibles::AvatarDecoration {
                    sku_id,
                    asset: None,
                    expires_at: None,
                })
            });
        } else if let Some(guild) = open.guild
            && let Some(member_deco) = self
                .stores
                .members
                .get(guild, user.id)
                .and_then(|member| member.avatar_decoration.clone())
        {
            user.avatar_decoration = Some(Box::new(member_deco));
        }
        if let Some(plate) = &open.pending.nameplate {
            user.nameplate = plate.map(|sku_id| dc_state::collectibles::Nameplate {
                sku_id,
                label: String::new(),
                palette: String::new(),
            });
        }
        if let Some(styles) = open
            .trying
            .styles
            .as_ref()
            .filter(|_| open.mode == Mode::Nitro)
        {
            user.display_name_styles = Some(Box::new(styles.clone()));
        } else if let Some(styles) = &open.pending.display_name_styles {
            user.display_name_styles = styles.clone().map(Box::new);
        }
        if let Some(choice) = open.pending.primary_guild_id {
            user.tag = choice.and_then(|guild_id| {
                let guild = self.stores.guilds.iter().find(|g| g.id == guild_id)?;
                let (tag, badge) = guild.selectable_server_tag()?;
                Some(dc_state::ServerTag {
                    guild_id,
                    badge: badge.map(str::to_owned),
                    tag: tag.to_owned(),
                })
            });
        }
        user
    }

    pub(super) fn profile_editor_layer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let viewport = window.viewport_size();
        let panel_collapsed = self.profile_editor.as_ref()?.panel_collapsed;
        let geometry = geometry::Geometry::of_with_collapse(
            f32::from(viewport.width),
            f32::from(viewport.height),
            panel_collapsed,
        );
        self.profile_editor.as_mut()?.geometry = geometry;
        self.profile_editor_watch_bio(window, cx);
        let user = self.profile_editor_user();
        self.profile_editor_request_art(&user);
        // `modalHeaderButtons_ZhNJfE`: 8px from the top (below the title bar under 785px) and the right.
        let close = div()
            .id("profile-editor-close")
            .absolute()
            .top(px(geometry.close_top()))
            .right(px(8.))
            .child(
                div()
                    .id("profile-editor-close-button")
                    .size(px(32.))
                    .rounded(px(8.))
                    .bg(color("--control-secondary-background-default"))
                    .hover(|style| style.bg(color("--control-secondary-background-hover")))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .child(super::icon(
                        "modal_close",
                        16.,
                        "--control-secondary-text-default",
                    ))
                    .on_click(cx.listener(|this, _, _, cx| this.close_profile_editor(cx))),
            );
        // `UserProfileModalV2` (module 927071) is on the legacy modal root (`root__KoJTP` in the capture, `EO` in
        // module 935462): the scrim fades in on `hP`, the editor from opacity 0 and `scale(.7)` over 200 ms. Its box
        // follows the window (`geometry.rs`).
        let pose =
            super::motion::legacy_modal_pose("profile-editor", "profile-editor-layer", false);
        let panel = if panel_collapsed {
            None
        } else {
            let panel = self.profile_editor_panel(&user, window, cx);
            Some(if geometry.panel_over {
                div()
                    .absolute()
                    .top_0()
                    .right_0()
                    .h_full()
                    .child(panel)
                    .into_any_element()
            } else {
                panel
            })
        };
        let expand = panel_collapsed.then(|| {
            div()
                .id("profile-editor-expand")
                .absolute()
                .top(px(geometry.close_top()))
                .right(px(48.))
                .size(px(32.))
                .rounded(px(8.))
                .backdrop_blur(px(4.))
                .bg(color("--control-secondary-background-default"))
                .hover(|style| style.bg(color("--control-secondary-background-hover")))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .child(super::icon(
                    "profile_editor_collapse",
                    16.,
                    "--control-secondary-text-default",
                ))
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(open) = this.profile_editor.as_mut() {
                        open.panel_collapsed = false;
                    }
                    cx.notify();
                }))
        });
        let stage = self.profile_editor_stage(&user, window, cx);
        // A frame's crest rises over the editor's top edge (`inner_P1YEjQ` of the modal clips nothing), so a framed
        // editor leaves its children unclipped; the panel, the one child reaching its rounded corners, rounds itself.
        let framed = self.profile_editor_framed(window);
        let radius = geometry.radius;
        let panel_slot = move |panel: AnyElement| {
            panel_slot(panel).when(framed, |slot| {
                slot.rounded_tl(px(radius))
                    .rounded_bl(px(radius))
                    .overflow_hidden()
            })
        };
        let root = div()
            .parity("profile-editor")
            .id("profile-editor")
            .posed(pose)
            .occlude()
            .absolute()
            .left(px(geometry.left))
            .top(px(geometry.top))
            .w(px(geometry.width))
            .h(px(geometry.height))
            .rounded(px(geometry.radius))
            .when(!framed, |root| root.overflow_hidden())
            .bg(color("--background-base-lower"))
            .flex()
            .font_family(SANS)
            .font_features(kerning())
            .on_click(|_, _, cx| cx.stop_propagation());
        let root = if geometry.panel_over {
            root.child(stage).children(panel.map(panel_slot))
        } else {
            root.children(panel.map(panel_slot)).child(stage)
        };
        let root = root
            .children(expand)
            .child(close)
            .children(self.profile_editor_banner_popout(cx))
            .children(self.profile_editor_badge_popout(cx))
            .children(self.profile_editor_server_list(cx))
            .children(self.profile_editor_tag_select_popout(cx))
            .children(self.profile_editor_game_picker_popout(cx))
            .children(self.profile_editor_widget_modal(cx))
            .children(self.profile_editor_remove_widget_modal(window, cx));
        // Over the whole window, not only the editor's box.
        let guild_upsell = self.profile_editor_guild_upsell_layer(cx);
        let layer = deferred(
            div()
                .id("profile-editor-layer")
                .occlude()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .bg(pose.dim(color("--background-scrim")))
                .on_click(cx.listener(|this, _, _, cx| this.close_profile_editor(cx)))
                .child(root)
                .children(guild_upsell),
        )
        .with_priority(2)
        .into_any_element();
        Some(layer)
    }

    /// `ee` of module 560296: the "Amp up your profile" card shows until `USER_PROFILE_PREMIUM_AND_SHOP_ENTRY_POINTS`
    /// is dismissed in the account's `dismissed_contents` (or closed in this session).
    pub(super) fn profile_editor_upsell_shown(&self) -> bool {
        let Some(open) = self.profile_editor.as_ref() else {
            return false;
        };
        open.mode != Mode::Nitro
            && !open.upsell_closed
            && !self.stores.content_dismissed(UPSELL_CONTENT)
    }

    /// The upsell's close (`Dr(..., {dismissAction: USER_DISMISS})`): the content's bit in `dismissed_contents`, a
    /// settings-proto write that a harness run holds back.
    pub(super) fn profile_editor_dismiss_upsell(&mut self) {
        if let Some(open) = self.profile_editor.as_mut() {
            open.upsell_closed = true;
        }
        self.dismiss_profile_content(UPSELL_CONTENT);
    }

    /// Sets a dismissible content's bit and sends the settings patch (`markAsDismissed`).
    pub(super) fn dismiss_profile_content(&mut self, content: u16) {
        if self.stores.content_dismissed(content) {
            return;
        }
        let patch = self.stores.dismiss_content(content);
        if patch.is_empty() || crate::storage::settings_writes_blocked() {
            return;
        }
        let _ = self.requests.send(Request::Rest {
            key: None,
            method: reqwest::Method::PATCH,
            route: "/users/@me/settings-proto/1".into(),
            body: Some(serde_json::json!({"settings": patch})),
        });
    }

    /// The banner colour popout over the editor, and the click-away layer that closes it.
    fn profile_editor_banner_popout(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let geometry = self.profile_editor.as_ref()?.geometry;
        self.profile_editor.as_ref()?.banner_color.as_ref()?;
        // The layer fills the editor, so the popout is placed in the editor's own coordinates: 10px right of the
        // Banner Color tile, level with its top (`animatorRight_98D4cN` in the banner-color capture).
        let tile = self
            .tip_anchors
            .borrow()
            .get("profile-editor-tile-banner")
            .copied();
        let (x, y) = match tile {
            // The probe fills the tile inside its 1px border.
            Some(tile) => banner_popout_origin(
                (f32::from(tile.right()) + 1., f32::from(tile.top()) - 1.),
                (geometry.left, geometry.top),
                (geometry.width, geometry.height),
            ),
            None => (
                if geometry.panel_over {
                    (geometry.width - geometry.panel_width - 280.).max(8.)
                } else {
                    235.
                },
                (geometry.system_bar + 332.)
                    .min(geometry.height - 260.)
                    .max(8.),
            ),
        };
        let popout = self.profile_editor_colour_popout(x, y, cx)?;
        Some(
            gpui::deferred(
                div()
                    .id("profile-editor-colour-away")
                    .absolute()
                    .inset_0()
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(open) = this.profile_editor.as_mut() {
                            open.banner_color = None;
                        }
                        cx.notify();
                    }))
                    .child(popout),
            )
            .with_priority(3)
            .into_any_element(),
        )
    }

    /// Seeds session badge order from the signed-in user's profile badges when uninitialized.
    pub(super) fn seed_badge_customization(&mut self) {
        if let Some(open) = self
            .profile_editor
            .as_ref()
            .filter(|ed| ed.guild.is_none())
        {
            if let Some(order) = &open.pending.badge_display_order {
                self.context.badge_display_order = order.clone();
            }
            if let Some(hidden) = &open.pending.badge_hidden_badges {
                self.context.badge_hidden_badges = hidden.clone();
            }
        }
        if !self.context.badge_display_order.is_empty() {
            return;
        }
        let Some(me_id) = self.stores.current_user.as_ref().map(|user| user.id) else {
            return;
        };
        let Some(body) = self.fetched.get(&format!("profile:{me_id}")) else {
            return;
        };
        let mut ids = Vec::new();
        for (index, badge) in super::profile::display_badges(body, None)
            .into_iter()
            .enumerate()
        {
            let bid = badge["id"]
                .as_str()
                .and_then(super::badge_modal::catalog_id)
                .unwrap_or(index as u64 + 1);
            if !ids.contains(&bid) {
                ids.push(bid);
            }
        }
        if ids.contains(&super::badge_modal::STAFF) {
            ids = super::badge_modal::reorder_badge_ids(&ids, super::badge_modal::STAFF, 0);
        }
        self.context.badge_display_order = ids;
    }

    /// The "Customize your badges" popout over the editor (module 567556 / 927071).
    fn profile_editor_badge_popout(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let open = self.profile_editor.as_ref()?;
        if !open.badge_customize_open || open.guild.is_some() {
            return None;
        }
        let geometry = open.geometry;
        let is_nitro = self.profile_editor_premium();
        let me_id = self.stores.current_user.as_ref().map(|user| user.id)?;
        let order: Vec<u64> = open
            .pending
            .badge_display_order
            .as_ref()
            .unwrap_or(&self.context.badge_display_order)
            .clone();
        let hidden: Vec<u64> = open
            .pending
            .badge_hidden_badges
            .as_ref()
            .unwrap_or(&self.context.badge_hidden_badges)
            .clone();

        #[derive(Clone)]
        struct BadgeItem {
            bid: u64,
            icon_hash: String,
            label: String,
            orig: usize,
        }

        let all_items: Vec<BadgeItem> = self
            .fetched
            .get(&format!("profile:{me_id}"))
            .map(|body| {
                super::profile::display_badges(body, None)
                    .into_iter()
                    .enumerate()
                    .filter_map(|(index, badge)| {
                        let icon_hash = badge["icon"].as_str()?.to_owned();
                        let id = badge["id"].as_str().unwrap_or_default();
                        let bid = super::badge_modal::catalog_id(id).unwrap_or(index as u64 + 1);
                        let label = super::badge_modal::badge_description(
                            body,
                            id,
                            badge["description"].as_str().unwrap_or_default(),
                        );
                        Some(BadgeItem {
                            bid,
                            icon_hash,
                            label,
                            orig: index,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();

        for item in &all_items {
            let key = format!("badge:{}", item.icon_hash);
            if !self.images.contains_key(&key) {
                self.want_image(key, super::cdn::badge_icon(&item.icon_hash), cx);
            }
        }

        let mut visible: Vec<BadgeItem> = Vec::new();
        let mut hidden_items: Vec<BadgeItem> = Vec::new();
        for item in all_items {
            if item.bid != super::badge_modal::STAFF && hidden.contains(&item.bid) {
                hidden_items.push(item);
            } else {
                visible.push(item);
            }
        }
        visible.sort_by_key(|item| {
            let is_staff = item.bid == super::badge_modal::STAFF;
            let order_pos = if order.is_empty() {
                usize::MAX
            } else {
                order
                    .iter()
                    .position(|&entry| entry == item.bid)
                    .unwrap_or(usize::MAX - 1)
            };
            (!is_staff, order_pos, item.orig)
        });
        let visible_len = visible.len();
        let visible_ids: Vec<u64> = visible.iter().map(|b| b.bid).collect();
        let min_move_idx = usize::from(
            visible
                .first()
                .is_some_and(|b| b.bid == super::badge_modal::STAFF),
        );
        let subtitle = if is_nitro {
            dc_intl::t!("VHaYM7")
        } else {
            dc_intl::t!("7Qs/YX")
        };

        let badge_row = |idx: usize, item: BadgeItem, is_hidden: bool| -> AnyElement {
            let bid = item.bid;
            let is_staff = bid == super::badge_modal::STAFF;
            let key = format!("badge:{}", item.icon_hash);
            let picture = self.images.get(&key).cloned();
            let can_up = !is_hidden && is_nitro && !is_staff && idx > min_move_idx;
            let can_down = !is_hidden && is_nitro && !is_staff && idx + 1 < visible_len;
            let base_order = visible_ids.clone();
            let label = item.label.clone();
            let menu_label = item.label.clone();
            let hide_icon = if is_hidden { "clips_eye" } else { "eye_slash" };
            div()
                .id(SharedString::from(format!("pe-badge-row-{bid}-{is_hidden}")))
                .px(px(8.))
                .py(px(6.))
                .rounded(px(6.))
                .hover(|s| s.bg(color("--interactive-background-hover")))
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .size(px(20.))
                        .flex_none()
                        .when(is_hidden, |d| d.opacity(0.45))
                        .children(picture.map(|pic| img(pic).size(px(20.)))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .text_size(px(13.))
                        .line_height(px(18.))
                        .font_weight(FontWeight(500.))
                        .text_color(color(if is_hidden {
                            "--text-muted"
                        } else {
                            "--text-strong"
                        }))
                        .child(label),
                )
                .when(can_up, |row| {
                    let order_up = base_order.clone();
                    row.child(
                        div()
                            .id(SharedString::from(format!("pe-badge-up-{bid}")))
                            .size(px(24.))
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|s| s.bg(color("--background-mod-strong")))
                            .child(super::icon(
                                "discover_select_chevron_up",
                                12.,
                                "--interactive-icon-default",
                            ))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let next = super::badge_modal::reorder_badge_ids(
                                    &order_up,
                                    bid,
                                    idx.saturating_sub(1),
                                );
                                this.context.badge_display_order = next.clone();
                                if let Some(ed) = this.profile_editor.as_mut() {
                                    ed.pending.badge_display_order = Some(next);
                                }
                                cx.notify();
                            })),
                    )
                })
                .when(can_down, |row| {
                    let order_down = base_order.clone();
                    row.child(
                        div()
                            .id(SharedString::from(format!("pe-badge-down-{bid}")))
                            .size(px(24.))
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|s| s.bg(color("--background-mod-strong")))
                            .child(super::icon(
                                "chevron_down",
                                12.,
                                "--interactive-icon-default",
                            ))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let next =
                                    super::badge_modal::reorder_badge_ids(&order_down, bid, idx + 1);
                                this.context.badge_display_order = next.clone();
                                if let Some(ed) = this.profile_editor.as_mut() {
                                    ed.pending.badge_display_order = Some(next);
                                }
                                cx.notify();
                            })),
                    )
                })
                .when(!is_staff, |row| {
                    row.child(
                        div()
                            .id(SharedString::from(format!("pe-badge-vis-{bid}")))
                            .size(px(24.))
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|s| s.bg(color("--background-mod-strong")))
                            .child(super::icon(hide_icon, 14., "--interactive-icon-default"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.seed_badge_customization();
                                if is_hidden {
                                    this.context.badge_hidden_badges.retain(|&id| id != bid);
                                    if !this.context.badge_display_order.contains(&bid) {
                                        this.context.badge_display_order.push(bid);
                                    }
                                } else {
                                    if !this.context.badge_hidden_badges.contains(&bid) {
                                        this.context.badge_hidden_badges.push(bid);
                                    }
                                    this.context.badge_display_order.retain(|&id| id != bid);
                                }
                                let next_hidden = this.context.badge_hidden_badges.clone();
                                let next_order = this.context.badge_display_order.clone();
                                if let Some(ed) = this.profile_editor.as_mut() {
                                    ed.pending.badge_hidden_badges = Some(next_hidden);
                                    ed.pending.badge_display_order = Some(next_order);
                                }
                                cx.notify();
                            })),
                    )
                })
                .child(
                    div()
                        .id(SharedString::from(format!("pe-badge-more-{bid}")))
                        .size(px(24.))
                        .rounded(px(4.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(|s| s.bg(color("--background-mod-strong")))
                        .child(super::icon(
                            "more_dots",
                            14.,
                            "--interactive-icon-default",
                        ))
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                this.open_badge_customization_menu(
                                    bid,
                                    menu_label.clone(),
                                    ev.position,
                                    cx,
                                );
                            }),
                        ),
                )
                .into_any_element()
        };

        let empty_badges = visible.is_empty() && hidden_items.is_empty();
        let list_body: AnyElement = if empty_badges {
            div()
                .p(px(12.))
                .rounded(px(8.))
                .bg(color("--background-surface-high"))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(10.))
                .child(
                    div()
                        .text_center()
                        .text_size(px(13.))
                        .line_height(px(18.))
                        .text_color(color("--text-muted"))
                        .child(dc_intl::t!("VT02mI")),
                )
                .child(
                    div()
                        .id("pe-badge-view-directory")
                        .h(px(30.))
                        .px(px(12.))
                        .rounded(px(6.))
                        .bg(color("--control-primary-background-default"))
                        .hover(|s| s.bg(color("--control-primary-background-hover")))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .text_size(px(13.))
                        .line_height(px(16.))
                        .font_weight(FontWeight(500.))
                        .text_color(color("--control-primary-text-default"))
                        .child(dc_intl::t!("fN2how"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(open) = this.profile_editor.as_mut() {
                                open.badge_customize_open = false;
                            }
                            this.open_badge_modal(None, None, None, true, cx);
                        })),
                )
                .into_any_element()
        } else {
            let visible_rows: Vec<AnyElement> = visible
                .into_iter()
                .enumerate()
                .map(|(i, item)| badge_row(i, item, false))
                .collect();
            let hidden_rows: Vec<AnyElement> = hidden_items
                .into_iter()
                .enumerate()
                .map(|(i, item)| badge_row(i, item, true))
                .collect();
            div()
                .id("pe-badge-scroll")
                .min_h_0()
                .flex_1()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(2.))
                .children(visible_rows)
                .when(!hidden_rows.is_empty(), |col| {
                    col.child(
                        div()
                            .my(px(4.))
                            .h(px(1.))
                            .bg(color("--border-subtle")),
                    )
                    .children(hidden_rows)
                })
                .into_any_element()
        };

        let panel = div()
            .id("profile-editor-badge-popout")
            .occlude()
            .w(px(300.))
            .max_h(px(460.))
            .p(px(12.))
            .rounded(px(8.))
            .bg(color("--background-surface-higher"))
            .border_1()
            .border_color(color("--border-subtle"))
            .shadow(vec![super::shadow_high()])
            .flex()
            .flex_col()
            .gap(px(10.))
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_start()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .line_height(px(18.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color("--text-strong"))
                                    .child(dc_intl::t!("PXIyjF")),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .line_height(px(16.))
                                    .text_color(color("--text-muted"))
                                    .child(subtitle),
                            ),
                    )
                    .child(
                        div()
                            .id("pe-badge-popout-close")
                            .size(px(24.))
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|s| s.bg(color("--interactive-background-hover")))
                            .child(super::icon("x_small", 16., "--interactive-icon-default"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(open) = this.profile_editor.as_mut() {
                                    open.badge_customize_open = false;
                                }
                                cx.notify();
                            })),
                    ),
            )
            .when(!is_nitro && !empty_badges, |col| {
                col.child(
                    div()
                        .p(px(8.))
                        .rounded(px(6.))
                        .bg(color("--background-surface-high"))
                        .border_1()
                        .border_color(color("--border-subtle"))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .text_size(px(12.))
                                .line_height(px(16.))
                                .text_color(color("--text-default"))
                                .child(dc_intl::t!("cKIIzk")),
                        )
                        .child(
                            div()
                                .id("pe-badge-get-nitro")
                                .h(px(26.))
                                .px(px(10.))
                                .rounded(px(6.))
                                .bg(color("--control-primary-background-default"))
                                .hover(|s| s.bg(color("--control-primary-background-hover")))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .text_size(px(12.))
                                .line_height(px(16.))
                                .font_weight(FontWeight(600.))
                                .text_color(color("--control-primary-text-default"))
                                .child(dc_intl::t!("pj0XBN"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.profile_editor = None;
                                    this.close_settings(cx);
                                    this.open_purchase(true, cx);
                                })),
                        ),
                )
            })
            .child(list_body);

        let anchor = self
            .tip_anchors
            .borrow()
            .get("profile-editor-badge-edit")
            .copied();
        let pos = anchor.map_or_else(
            || {
                gpui::point(
                    px(geometry.left + geometry.panel_width + geometry.padding + 16.),
                    px(geometry.top + geometry.content_top() + 300.),
                )
            },
            |bounds| gpui::point(bounds.left(), bounds.bottom() + px(6.)),
        );
        Some(
            deferred(
                anchored()
                    .anchor(gpui::Anchor::TopLeft)
                    .position(pos)
                    .snap_to_window_with_margin(px(8.))
                    .child(panel.on_mouse_down_out(cx.listener(
                        |this, event: &gpui::MouseDownEvent, _, cx| {
                            if this.context.open.is_some() {
                                return;
                            }
                            if let Some(open) = this.profile_editor.as_mut() {
                                open.badge_customize_open = false;
                            }
                            if event.button != gpui::MouseButton::Right {
                                cx.stop_propagation();
                            }
                            cx.notify();
                        },
                    ))),
            )
            .with_priority(4)
            .into_any_element(),
        )
    }

    /// The saved profile's banner picture, once the account's profile and the picture arrived.
    pub(super) fn profile_editor_saved_banner(&self) -> Option<std::sync::Arc<gpui::Image>> {
        let open = self.profile_editor.as_ref()?;
        if matches!(open.pending.banner, Some(None)) {
            return None;
        }
        let me = self.stores.current_user.as_ref()?.id;
        let guild = open.guild;
        let body = guild
            .and_then(|_| self.fetched.get(&format!("{FETCH_PREFIX}profile")))
            .or_else(|| self.fetched.get(&format!("profile:{me}")))?;
        let (key, _) = super::profile_art::banner_source(me, guild, body)?;
        self.images.get(&key).cloned()
    }

    /// Asks for the art the preview needs: the avatar decoration of the pending choice.
    fn profile_editor_request_art(&mut self, user: &User) {
        if let Some(url) = user.tag.as_ref().and_then(|tag| tag.badge_url()) {
            self.request_image(url.clone(), url);
        }
        if let Some(decoration) = user.avatar_decoration.as_deref() {
            let side = super::cdn::side_for(144., self.ui_scale.get());
            self.decoration_static_image_sync(decoration, side);
            self.decoration_animated_image_sync(decoration, side, true);
        }
    }
}

/// Mutate a cached `profile:{me}` / `pedit:profile` payload in-place so reopening Profile Editor or Full Profile reflects saved edits immediately.
fn apply_saved_to_profile_json(
    root: &mut Value,
    guild: Option<Id>,
    pending: &Pending,
    saved: &Saved,
    tag: &Option<Option<dc_state::ServerTag>>,
) {
    if !root.is_object() {
        *root = serde_json::json!({});
    }
    let section_key = if guild.is_some() {
        "guild_member_profile"
    } else {
        "user_profile"
    };
    if !root[section_key].is_object() {
        root[section_key] = serde_json::json!({});
    }
    if let Some(guild_id) = guild {
        root[section_key]["guild_id"] = serde_json::json!(guild_id.to_string());
    }
    if pending.bio.is_some() {
        root[section_key]["bio"] = serde_json::json!(saved.bio);
    }
    if pending.pronouns.is_some() {
        root[section_key]["pronouns"] = serde_json::json!(saved.pronouns);
    }
    if pending.accent_color.is_some() {
        root[section_key]["accent_color"] = serde_json::json!(saved.accent_color);
        if guild.is_none() {
            if !root["user"].is_object() {
                root["user"] = serde_json::json!({});
            }
            root["user"]["accent_color"] = serde_json::json!(saved.accent_color);
        }
    }
    if pending.theme_colors.is_some() {
        root[section_key]["theme_colors"] = match saved.theme_colors {
            Some([a, b]) => serde_json::json!([a, b]),
            None => Value::Null,
        };
    }
    if matches!(pending.banner, Some(None)) {
        root[section_key]["banner"] = Value::Null;
    }
    if guild.is_none()
        && let Some(name) = &pending.global_name
    {
        if !root["user"].is_object() {
            root["user"] = serde_json::json!({});
        }
        root["user"]["global_name"] = serde_json::json!(name);
    }
    if let Some(choice) = tag {
        if !root["user"].is_object() {
            root["user"] = serde_json::json!({});
        }
        root["user"]["primary_guild"] = match choice {
            Some(t) => serde_json::json!({
                "identity_guild_id": t.guild_id.to_string(),
                "identity_enabled": true,
                "tag": t.tag,
                "badge": t.badge,
            }),
            None => serde_json::json!({
                "identity_guild_id": null,
                "identity_enabled": false,
            }),
        };
    }
    if pending.widgets.is_some() {
        root["widgets"] = Value::Array(save::widgets_to_json(&saved.widgets));
    }
}

/// The panel's place in the editor's row.
fn panel_slot(panel: AnyElement) -> gpui::Div {
    div().h_full().flex_none().child(panel)
}

/// A body-sm label above a panel group (`label_Z5MObs`).
pub(super) fn label(text: &'static str) -> gpui::Div {
    div()
        .text_size(px(14.))
        .line_height(px(18.))
        .font_weight(FontWeight(500.))
        .text_color(color("--text-strong"))
        .child(text)
}

/// A text run of the editor with the sizes of the design system.
pub(super) fn text(
    value: impl Into<SharedString>,
    size: f32,
    line_height: f32,
    weight: f32,
    tint: &str,
) -> gpui::Div {
    div()
        .text_size(px(size))
        .line_height(px(line_height))
        .font_weight(FontWeight(weight))
        .text_color(color(tint))
        .child(value.into())
}

#[cfg(feature = "capture")]
impl Root {
    /// Harness step `profile-editor <command>`: drives the editor without a pointer. `open`, `close`, `bio <text>`, `nitro`,
    /// `main`, `inject <file>`, `suggestions <n>`, `preset <name>`, `pick <nameplate|decoration|effect|frame> [sku]`, `banner-color`, `styles`,
    /// `font <id>`, `effect <id>`, `colors <hex>...`, `custom-color <hex>`. Nothing is sent to the network.
    pub(crate) fn script_profile_editor(
        &mut self,
        rest: &[&str],
        cx: &mut Context<Self>,
    ) -> String {
        match rest {
            ["open"] => self.open_profile_editor(cx),
            ["close"] => self.close_profile_editor(cx),
            // `bio <text>`: the bio field holds that text as if typed, `<br>` standing for a line break.
            ["bio", text @ ..] => {
                if let Some(bio) = self.profile_editor.as_ref().map(|open| open.bio.clone()) {
                    let text = text.join(" ").replace(" <br> ", "\n").replace("<br>", "\n");
                    bio.update(cx, |editor, cx| {
                        editor.set_text(&text);
                        cx.emit(EditorEvent::Edited);
                    });
                }
            }
            ["nitro"] | ["main"] => {
                if let Some(open) = self.profile_editor.as_mut() {
                    if rest[0] == "nitro" {
                        open.mode = Mode::Nitro;
                        open.tab = Tab::Activity;
                        open.trying.start();
                    } else {
                        open.mode = Mode::Main;
                        open.tab = Tab::Board;
                    }
                }
            }
            ["preset", name] => {
                if let Some(index) = styles::PRESETS
                    .iter()
                    .position(|preset| preset.name == *name)
                    && let Some(open) = self.profile_editor.as_mut()
                {
                    open.trying.set_preset(index);
                }
            }
            ["pick", kind, sku @ ..] => {
                let kind = match *kind {
                    "nameplate" => Kind::Nameplate,
                    "decoration" => Kind::Decoration,
                    "effect" => Kind::Effect,
                    _ => Kind::Frame,
                };
                // `nitro` takes the first item of "Exclusive to Nitro" (the footer upsell of module 571827).
                let sku = match sku.first().copied() {
                    Some("nitro") => {
                        let premium = self.profile_editor_premium();
                        self.profile_editor
                            .as_ref()
                            .and_then(|open| picker::first_nitro_sku(open, kind, premium))
                    }
                    other => other.and_then(|sku| sku.parse().ok()),
                };
                self.profile_editor_script_pick(kind, sku, cx);
            }
            // `item-upsell <decoration|effect|nameplate>`: the Nitro dialog of the picker's footer link (393027).
            ["item-upsell", kind] => {
                if let Some(open) = self.profile_editor.as_mut() {
                    open.item_upsell = Some(match *kind {
                        "nameplate" => Kind::Nameplate,
                        "effect" => Kind::Effect,
                        _ => Kind::Decoration,
                    });
                }
            }
            // `fake-avatars`: the account and its open server profile both seem to have an avatar, so the server
            // profile's tile offers Reset to Default (module 487233). Local only; nothing is sent.
            ["fake-avatars"] => {
                let hash = "0".repeat(32);
                let me = self.stores.current_user.as_mut().map(|me| {
                    me.avatar = Some(hash.clone());
                    me.clone()
                });
                if let (Some(me), Some(guild)) =
                    (me, self.profile_editor.as_ref().and_then(|open| open.guild))
                {
                    let roles = self
                        .stores
                        .members
                        .get(guild, me.id)
                        .map(|member| member.roles.clone())
                        .unwrap_or_default();
                    self.stores.dispatch(
                        "GUILD_MEMBER_UPDATE",
                        &serde_json::json!({
                            "guild_id": guild.to_string(),
                            "user": {"id": me.id.to_string(), "username": me.username},
                            "roles": roles.iter().map(|role| role.to_string()).collect::<Vec<_>>(),
                            "avatar": hash,
                        }),
                    );
                }
            }
            // `try-it-out`: "Reimagine your profile with Nitro" (module 536015), whose callers are the legacy
            // profile settings and the design system's playground.
            ["try-it-out"] => self.open_try_it_out_upsell(cx),
            // `guild <id>`: the open editor switches to that server's profile, as its profile select does.
            ["guild", id] => {
                let Ok(id) = id.parse() else {
                    return format!("profile-editor: bad guild id {id}");
                };
                self.profile_editor_select_guild(Some(id), cx);
            }
            ["tab", which] => {
                if let Some(open) = self.profile_editor.as_mut() {
                    open.tab = match *which {
                        "activity" => Tab::Activity,
                        "wishlist" => Tab::Wishlist,
                        _ => Tab::Board,
                    };
                }
            }
            // `inject <file>`: answers the open editor's profile fetch with a JSON payload read from the file, as
            // `GET /users/@me/profile` would (the harness account's own profile is bare).
            ["inject", path] => {
                let body = std::fs::read_to_string(path)
                    .ok()
                    .and_then(|text| serde_json::from_str::<Value>(&text).ok());
                let Some(body) = body else {
                    return format!("profile-editor: cannot read {path}");
                };
                let key = format!("{FETCH_PREFIX}profile");
                self.fetched.insert(key.clone(), body);
                self.profile_editor_fetched(&key, cx);
            }
            // `suggestions <n>`: the widget board as `2026-09-profile-widget-empty-state-suggestions` with
            // `maxWidgetOptions` n (0 restores the account's own assignment).
            ["suggestions", count] => {
                if let Some(open) = self.profile_editor.as_mut() {
                    open.suggestions = count.parse().ok().filter(|count| *count > 0);
                }
            }
            ["banner-color"] => self.profile_editor_script_banner(cx),
            ["styles"] => self.profile_editor_script_styles(cx),
            ["font", id] => self.profile_editor_script_style(|state| {
                state.font = id.parse().unwrap_or(state.font);
            }),
            ["effect", id] => self.profile_editor_script_style(|state| {
                state.effect = id.parse().unwrap_or(state.effect);
                state.colors.clear();
            }),
            // `server <id>` edits that server's profile, `server first` the first server of the rail, `server list`
            // opens the select, `server main` goes back to the main profile.
            ["server", which] => {
                let guild = match *which {
                    "main" => None,
                    "list" => {
                        if let Some(open) = self.profile_editor.as_mut() {
                            open.select_open = true;
                        }
                        self.profile_editor.as_ref().and_then(|open| open.guild)
                    }
                    "first" => self.stores.guilds.first().map(|guild| guild.id),
                    id => id.parse().ok(),
                };
                self.profile_editor_select_guild(guild, cx);
                if *which == "list"
                    && let Some(open) = self.profile_editor.as_mut()
                {
                    open.select_open = true;
                }
            }
            ["light"] => self.profile_editor_script_style(|state| state.light = true),
            ["colors", hex @ ..] => {
                let colors: Vec<u32> = hex
                    .iter()
                    .filter_map(|value| u32::from_str_radix(value.trim_start_matches('#'), 16).ok())
                    .collect();
                self.profile_editor_script_style(|state| state.colors = colors);
            }
            ["tag-open"] => {
                if let Some(open) = self.profile_editor.as_mut()
                    && open.guild.is_none()
                {
                    open.tag_select_open = true;
                }
                self.profile_editor_request_tag_art();
            }
            ["tag-pick", which @ ..] => {
                let choice = match which {
                    ["none"] | ["clear"] => None,
                    ["first"] | [] => self
                        .profile_editor_eligible_tags()
                        .first()
                        .map(|entry| entry.0),
                    [id] => id.parse().ok(),
                    _ => None,
                };
                self.profile_editor_pick_tag(choice, cx);
            }
            ["browse-widgets"] | ["widget-modal"] => {
                self.profile_editor_open_widget_modal(cx);
            }
            ["widget-modal-tab", which] => {
                if let Some(modal) = self
                    .profile_editor
                    .as_mut()
                    .and_then(|open| open.widget_modal.as_mut())
                {
                    modal.tab = if *which == "stats" {
                        widgets::ModalTab::GameStats
                    } else {
                        widgets::ModalTab::Interests
                    };
                }
            }
            ["widget-modal-search", query @ ..] => {
                if let Some(search) = self
                    .profile_editor
                    .as_ref()
                    .and_then(|open| open.widget_modal.as_ref())
                    .map(|modal| modal.search.clone())
                {
                    let text = query.join(" ");
                    search.update(cx, |editor, _| editor.set_text(&text));
                }
            }
            ["add-widget", kind] => {
                if let Some(data) = widgets::widget_data_from_script(kind) {
                    self.profile_editor_prepend_widget(data, cx);
                } else {
                    return format!("profile-editor: unknown widget kind {kind}");
                }
            }
            ["game-picker", index] => {
                if let Ok(idx) = index.parse::<usize>() {
                    self.profile_editor_open_game_picker(idx, cx);
                }
            }
            ["add-game", index, game_id] => {
                if let Ok(idx) = index.parse::<usize>() {
                    self.profile_editor_add_game_to_widget(idx, (*game_id).to_owned(), cx);
                }
            }
            ["remove-widget", index] => {
                if let Ok(idx) = index.parse::<usize>() {
                    self.profile_editor_remove_widget_now(idx, cx);
                }
            }
            // `confirm-remove <index>`: Remove Widget (module 380035) for that Board widget, as its trash button opens it.
            ["confirm-remove", index] => {
                if let (Ok(idx), Some(open)) =
                    (index.parse::<usize>(), self.profile_editor.as_mut())
                {
                    open.widget_confirm_remove = Some(idx);
                }
                cx.notify();
            }
            // `avatar-standin <hash>`: the account's avatar hash for this run only (the fixture account has none), so the
            // tile's delete button can be framed.
            ["avatar-standin", hash] => {
                if let Some(me) = self.stores.current_user.as_mut() {
                    me.avatar = Some((*hash).to_owned());
                }
                cx.notify();
            }
            // `avatar` prints the avatar tile's delete button (module 487233): none, remove or reset.
            ["avatar"] => {
                let shown = match self.profile_editor_avatar_affordance() {
                    None => "none",
                    Some(true) => "reset",
                    Some(false) => "remove",
                };
                return format!("profile-editor: avatar affordance {shown}");
            }
            ["save"] => self.profile_editor_save(cx),
            ["reset"] => self.profile_editor_reset(cx),
            ["dismiss-upsell"] => self.profile_editor_dismiss_upsell(),
            ["guild-upsell"] => self.profile_editor_open_guild_upsell(cx),
            _ => return format!("profile-editor: unknown command {rest:?}"),
        }
        cx.notify();
        format!("profile-editor: {}", rest.join(" "))
    }

    fn profile_editor_script_pick(&mut self, kind: Kind, sku: Option<u64>, cx: &mut Context<Self>) {
        self.profile_editor_pick(kind, cx);
        if let Some(picker) = self
            .profile_editor
            .as_mut()
            .and_then(|open| open.picker.as_mut())
            && sku.is_some()
        {
            picker.choice = sku;
        }
    }

    fn profile_editor_script_banner(&mut self, cx: &mut Context<Self>) {
        self.profile_editor_open_banner_color(cx);
    }

    fn profile_editor_script_styles(&mut self, cx: &mut Context<Self>) {
        self.profile_editor_open_styles(cx);
    }

    fn profile_editor_script_style(&mut self, change: impl FnOnce(&mut styles::State)) {
        if let Some(state) = self
            .profile_editor
            .as_mut()
            .and_then(|open| open.styles.as_mut())
        {
            change(state);
            state.refit();
        }
    }
}

/// Module 974504 (`E` / `f`): resolves the save-notice error message (`s35OuK` for guild with
/// `errors.guild_tag[0]` precedence, `84MExs` for main profile).
pub(super) fn profile_save_error_message(is_guild: bool, guild_tag_error: Option<&str>) -> String {
    if is_guild {
        if let Some(tag_err) = guild_tag_error.filter(|s| !s.trim().is_empty()) {
            return tag_err.to_owned();
        }
        return dc_intl::t("s35OuK").to_owned();
    }
    dc_intl::t("84MExs").to_owned()
}

/// The banner colour popout's origin in the editor's coordinates, from the tile's window-space top-right corner and the
/// editor's window-space origin and size: 10px right of the tile and level with it, kept inside the editor.
fn banner_popout_origin(
    (tile_right, tile_top): (f32, f32),
    (editor_left, editor_top): (f32, f32),
    (editor_width, editor_height): (f32, f32),
) -> (f32, f32) {
    // `customColorPicker_BorJ2C` at 254x314 in the banner-color capture.
    let (width, height) = (254., 314.);
    let x = (tile_right + 10. - editor_left).min(editor_width - width).max(0.);
    let y = (tile_top - editor_top).min(editor_height - height).max(0.);
    (x, y)
}

#[cfg(test)]
mod tests {
    use super::{
        BioEdit, Pending, banner_popout_origin, bio_length_error, bio_max_length, bio_too_long,
        bios_fit, committed_bio, pending_bio, profile_route, profile_save_error_message,
    };

    /// 290386 caps the bio at 190 (300 in variation 1), counted in UTF-16 units as JavaScript's `length`, and
    /// 927071 `tb` reports it with ICT5S6 rather than cutting the text.
    #[test]
    fn a_bio_over_the_cap_is_an_error_not_a_cut() {
        assert_eq!(bio_max_length(None), 190);
        assert_eq!(bio_max_length(Some(0)), 190);
        assert_eq!(bio_max_length(Some(1)), 300);
        assert!(!bio_too_long(&"a".repeat(190), 190));
        assert!(bio_too_long(&"a".repeat(191), 190));
        // An emoji outside the BMP is two units: 95 of them fill the cap, 96 go over.
        assert!(!bio_too_long(&"\u{1f600}".repeat(95), 190));
        assert!(bio_too_long(&"\u{1f600}".repeat(96), 190));
        // Two-byte UTF-8 characters are one unit each.
        assert!(!bio_too_long(&"\u{e9}".repeat(190), 190));
        assert_eq!(bio_length_error(&"a".repeat(190), 190), None);
        assert_eq!(
            bio_length_error(&"a".repeat(301), 300).as_deref(),
            Some("Must be 300 characters or fewer in length.")
        );
    }

    /// 836602 `canSubmit` looks at the open profile's pending bio and the main profile's, stashed while a server
    /// profile is open; another server's stashed bio does not block the save.
    #[test]
    fn save_is_blocked_while_the_open_or_main_bio_is_over_the_cap() {
        let guild: u64 = 7;
        let with_bio = |guild, bio: Option<String>| {
            let mut pending = Pending::new(guild);
            pending.bio = bio;
            pending
        };
        let long = Some("a".repeat(191));
        let mut stashed = std::collections::HashMap::new();
        assert!(bios_fit(&with_bio(None, None), &stashed, 190));
        let full = Some("a".repeat(190));
        assert!(bios_fit(&with_bio(None, full), &stashed, 190));
        assert!(!bios_fit(&with_bio(None, long.clone()), &stashed, 190));
        assert!(bios_fit(&with_bio(None, long.clone()), &stashed, 300));
        stashed.insert(Some(8), with_bio(Some(8), long.clone()));
        assert!(bios_fit(&with_bio(Some(guild), None), &stashed, 190));
        stashed.insert(None, with_bio(None, long));
        assert!(!bios_fit(&with_bio(Some(guild), None), &stashed, 190));
    }

    /// 927071's in-place edit: Escape puts back the bio the edit began with, Enter or a blur keeps what was typed,
    /// and the field taking the focus again while an edit is open does not move its starting point.
    #[test]
    fn escape_puts_the_bio_back_and_enter_keeps_it() {
        let mut edit = BioEdit::default();
        assert!(!edit.started.is_some());
        assert_eq!(edit.cancel(), None);
        edit.start("before");
        edit.start("typed meanwhile");
        assert!(edit.started.is_some());
        assert_eq!(edit.cancel().as_deref(), Some("before"));
        assert!(!edit.started.is_some());
        edit.start("before");
        assert!(edit.commit());
        assert!(!edit.commit());
        assert_eq!(edit.cancel(), None);
        // What the field holds becomes the pending bio, trimmed; the saved bio is no change.
        assert_eq!(pending_bio(" a\nb \n", "old").as_deref(), Some("a\nb"));
        assert_eq!(pending_bio("old\n", "old"), None);
    }

    /// 927071 `onCommit` trims the bio as `String.prototype.trim` does; the line breaks inside it stay.
    #[test]
    fn a_bio_is_trimmed_at_its_ends_and_keeps_its_lines() {
        assert_eq!(
            committed_bio("- item\n- item\n- item"),
            "- item\n- item\n- item"
        );
        assert_eq!(committed_bio("\n  one\n\ntwo \n\n"), "one\n\ntwo");
        assert_eq!(committed_bio("\u{feff}\u{a0}\u{3000}hi\u{2028}\t"), "hi");
        assert_eq!(committed_bio(" \n "), "");
        // Not JavaScript white space: U+0085 and a zero-width space stay.
        assert_eq!(committed_bio("\u{85}hi\u{200b}"), "\u{85}hi\u{200b}");
    }

    #[test]
    fn banner_popout_sits_beside_its_tile() {
        // The banner-color capture: tile [65, 365, 208, 42], editor [48, 0, 1184, 720], popout at 283,365.
        let (x, y) = banner_popout_origin((273., 365.), (48., 0.), (1184., 720.));
        assert_eq!((x + 48., y), (283., 365.));
        // Near the editor's bottom the popout stays inside it.
        let (_, y) = banner_popout_origin((273., 600.), (48., 0.), (1184., 720.));
        assert_eq!(y, 720. - 314.);
    }

    #[test]
    fn profile_save_notice_974504_error_precedence() {
        assert!(!dc_intl::t("84MExs").is_empty());
        assert!(!dc_intl::t("s35OuK").is_empty());
        assert_eq!(
            profile_save_error_message(false, None),
            dc_intl::t("84MExs")
        );
        assert_eq!(profile_save_error_message(true, None), dc_intl::t("s35OuK"));
        assert_eq!(
            profile_save_error_message(true, Some("Tag already taken")),
            "Tag already taken"
        );
    }

    /// The editor asks for its profile as `u7` of module 927071 does: the modal type with mutual guilds and the mutual
    /// friends' count.
    #[test]
    fn the_editor_fetches_the_modal_profile() {
        assert_eq!(
            profile_route(7, None),
            "/users/7/profile?type=modal&with_mutual_guilds=true&with_mutual_friends=false&with_mutual_friends_count=true"
        );
        assert!(profile_route(7, Some(9)).ends_with("&guild_id=9"));
    }
}

// gpui's test context comes with the capture feature's `test-support`.
#[cfg(all(test, feature = "capture"))]
mod bio_editor_tests {
    use super::{EditorEvent, committed_bio, configure_bio_editor, configure_profile_field};
    use crate::editor::{Editor, EditorStyle};
    use gpui::{AppContext as _, Focusable as _};
    use std::cell::RefCell;
    use std::rc::Rc;

    fn style() -> EditorStyle {
        EditorStyle {
            font: gpui::font("Arial"),
            size: 14.,
            line_height: 18.,
            text: gpui::white().into(),
            placeholder: gpui::white().into(),
            placeholder_italic: false,
            selection: gpui::black().into(),
            caret: gpui::white().into(),
        }
    }

    /// Enter in the name or pronouns field keeps what was typed there.
    #[gpui::test]
    fn enter_keeps_the_name_and_pronouns(cx: &mut gpui::TestAppContext) {
        let (editor, cx) = cx.add_window_view(|_, cx| {
            let mut editor = Editor::new(style(), cx);
            configure_profile_field(&mut editor);
            editor.set_text("Display Name");
            editor
        });
        cx.update(|window, cx| window.focus(&editor.focus_handle(cx), cx));
        cx.run_until_parked();
        cx.simulate_keystrokes("enter");
        editor.update(cx, |editor, _| assert_eq!(editor.text(), "Display Name"));
    }

    /// A bio with line breaks loads as it is (a one-line field turns them into spaces), Shift+Enter adds a line and
    /// reports the edit, and Enter alone adds nothing.
    #[gpui::test]
    fn the_bio_field_keeps_and_takes_line_breaks(cx: &mut gpui::TestAppContext) {
        let (editor, cx) = cx.add_window_view(|_, cx| {
            let mut editor = Editor::new(style(), cx);
            configure_bio_editor(&mut editor);
            editor.set_text("- item\n- item");
            editor
        });
        let seen: Rc<RefCell<Vec<String>>> = Rc::default();
        let submits = Rc::new(RefCell::new(0));
        let (recorded, submitted) = (seen.clone(), submits.clone());
        let _subscription = cx.update(|window, cx| {
            window.focus(&editor.focus_handle(cx), cx);
            cx.subscribe(
                &editor,
                move |editor, event: &EditorEvent, cx| match event {
                    EditorEvent::Edited => recorded
                        .borrow_mut()
                        .push(committed_bio(editor.read(cx).text()).to_owned()),
                    EditorEvent::Submit(_) => *submitted.borrow_mut() += 1,
                    EditorEvent::Cancel => {}
                },
            )
        });
        cx.run_until_parked();
        editor.update(cx, |editor, _| assert_eq!(editor.text(), "- item\n- item"));

        cx.simulate_keystrokes("shift-enter");
        cx.simulate_input("- item");
        editor.update(cx, |editor, _| {
            assert_eq!(editor.text(), "- item\n- item\n- item");
        });
        assert_eq!(
            seen.borrow().first().map(String::as_str),
            Some("- item\n- item")
        );
        assert_eq!(
            seen.borrow().last().map(String::as_str),
            Some("- item\n- item\n- item")
        );

        cx.simulate_keystrokes("enter");
        editor.update(cx, |editor, _| {
            assert_eq!(editor.text(), "- item\n- item\n- item");
        });
        assert_eq!(*submits.borrow(), 1);

        let flat = cx.new(|cx| {
            let mut editor = Editor::new(style(), cx);
            editor.set_single_line(true);
            editor.set_text("- item\n- item");
            editor
        });
        flat.update(cx, |editor, _| assert_eq!(editor.text(), "- item - item"));
    }
}
