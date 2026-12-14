//! Where keyboard focus is, and where it goes.
//!
//! Official rules this follows:
//! - The composer takes focus when a channel opens, when editing a message ends, and when the last dialog closes:
//!   module 699344 `componentDidUpdate` blurs the text area while `isEditing` or `hasModalOpen` and focuses it again
//!   the moment both are false.
//! - A printable key typed with nothing focused moves focus to the composer and the key lands in it: the
//!   `TEXTAREA_FOCUS` bind in module 82038 (skips modifier, function, media, arrow and page keys, Ctrl and Meta
//!   combos, and any press while a dialog or a settings layer is open or a text field has focus).
//! - A popout or menu returns focus to what had it when it closes (the focus lock of the official layers).
//! - Escape runs `y()` of module 92960: the top overlay, then the pending edit, reply, scheduled draft or sticker
//!   preview, then it marks the channel read and scrolls to the newest message.

use super::{Facts, Route, route_where};
use crate::editor::is_field;
use crate::ui::Root;
use dc_state::Id;
use gpui::{Context, FocusHandle, Focusable, KeyDownEvent, Keystroke, Window};

/// Whether a key press with nothing focused starts typing in the composer (module 82038).
pub(super) fn starts_typing(keystroke: &Keystroke) -> bool {
    let held = &keystroke.modifiers;
    let altgr = held.control && held.alt && keystroke.key_char.is_some();
    if (held.control && !altgr) || held.platform || held.function {
        return false;
    }
    match keystroke.key.as_str() {
        "space" | "enter" | "backspace" | "delete" => true,
        // Tab from nowhere focuses the composer without typing anything.
        "tab" => !held.shift && !held.alt,
        key if key.chars().count() == 1 => !held.alt || altgr || keystroke.key_char.is_some(),
        _ => {
            (!held.alt || altgr)
                && keystroke
                    .key_char
                    .as_deref()
                    .is_some_and(|s| !s.is_empty() && s.chars().any(|c| !c.is_control()))
        }
    }
}

/// Module 82038: Enter and Space belong to a focused button, link, tab or menu item; and once keyboard mode is on,
/// anything focused other than the page itself keeps every key but letters and digits.
pub(super) fn type_to_focus_allowed(
    keystroke: &Keystroke,
    on_control: bool,
    keyboard_mode: bool,
) -> bool {
    if !on_control {
        return true;
    }
    let key = keystroke.key.as_str();
    if matches!(key, "enter" | "space") {
        return false;
    }
    if !keyboard_mode {
        return true;
    }
    let text = keystroke.key_char.as_deref().unwrap_or(key);
    !text.is_empty() && text.chars().all(char::is_alphanumeric)
}

/// The text a press types: the platform's own character when it has one, else the key itself.
pub(super) fn typed_text(keystroke: &Keystroke) -> Option<String> {
    if let Some(text) = keystroke.key_char.as_ref() {
        return Some(text.clone());
    }
    match keystroke.key.as_str() {
        "space" => Some(" ".to_owned()),
        "enter" if keystroke.modifiers.shift => Some("\n".to_owned()),
        key if key.chars().count() == 1 && !keystroke.modifiers.alt => {
            Some(if keystroke.modifiers.shift {
                key.to_uppercase()
            } else {
                key.to_owned()
            })
        }
        _ => None,
    }
}

/// What the Escape chain sees of the chat (module 92960 `y` and its helpers `D` and `b`).
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct EscapeState {
    pub channel_open: bool,
    pub search_results: bool,
    pub editing: bool,
    pub reply: bool,
    pub scheduled_draft: bool,
    pub sticker_preview: bool,
    pub create_thread_panel: bool,
    pub sidebar_open: bool,
    pub has_more_after: bool,
    pub unread: bool,
    pub at_bottom: bool,
    pub voice_chat_open: bool,
}

/// What one Escape press does, in the order the official chain reaches it. At most the effects of one stage are set,
/// except the last stage, where marking read and scrolling to the newest message go together.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct EscapeEffects {
    pub close_search: bool,
    pub end_edit: bool,
    pub cancel_reply: bool,
    pub clear_scheduled: bool,
    pub remove_sticker: bool,
    pub close_sidebar: bool,
    pub jump_to_present: bool,
    pub mark_read: bool,
    pub scroll_to_present: bool,
    pub close_voice_chat: bool,
}

impl EscapeEffects {
    pub fn any(self) -> bool {
        self != Self::default()
    }
}

/// The Escape chain below the overlays (an open dialog, popout or menu has already taken the key by then).
pub(super) fn escape_effects(state: EscapeState) -> EscapeEffects {
    let mut effects = EscapeEffects::default();
    if !state.channel_open {
        return effects;
    }
    if state.search_results {
        effects.close_search = true;
    } else if state.editing {
        effects.end_edit = true;
    } else if state.reply {
        effects.cancel_reply = true;
    } else if state.scheduled_draft {
        effects.clear_scheduled = true;
    } else if state.sticker_preview {
        effects.remove_sticker = true;
    } else if state.create_thread_panel {
        effects.close_sidebar = true;
    } else {
        effects.jump_to_present = state.has_more_after;
        effects.mark_read = state.unread;
        let acted = effects.jump_to_present || effects.mark_read;
        if acted || !state.sidebar_open {
            if !acted && state.at_bottom && state.voice_chat_open {
                effects.close_voice_chat = true;
            } else {
                effects.scroll_to_present = true;
            }
        } else {
            effects.close_sidebar = true;
        }
    }
    effects
}

/// The layers a window has open, with the focus each of them took over from.
#[derive(Debug)]
pub(crate) struct FocusStack<T> {
    saved: Vec<T>,
}

impl<T> Default for FocusStack<T> {
    fn default() -> Self {
        Self { saved: Vec::new() }
    }
}

impl<T: Clone> FocusStack<T> {
    /// Called once per frame with the number of layers open now and the focus the frame before ended with. A layer
    /// that opened remembers that focus; when layers closed, the one that was under the earliest of them comes back.
    pub fn observe(&mut self, layers: usize, before: &T) -> Option<T> {
        let mut restored = None;
        while self.saved.len() < layers {
            self.saved.push(before.clone());
        }
        while self.saved.len() > layers {
            restored = self.saved.pop();
        }
        restored
    }

    #[cfg(test)]
    pub fn depth(&self) -> usize {
        self.saved.len()
    }
}

/// What had focus.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) enum Anchor {
    #[default]
    Nothing,
    Composer,
    Edit,
    Root,
    Other(FocusHandle),
}

/// Where focus goes when a layer closes and gives back what it took over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Restore {
    Composer,
    Edit,
    Handle,
    /// The window's own handle: what had focus is the page itself or is not drawn here, and the layer's own field
    /// is gone. A focus handle that is not drawn receives no keys.
    Window,
    Keep,
}

pub(super) fn restore_target(anchor: &Anchor, composer_reachable: bool, editing: bool) -> Restore {
    match anchor {
        Anchor::Composer if composer_reachable => Restore::Composer,
        Anchor::Edit if editing => Restore::Edit,
        Anchor::Edit if composer_reachable => Restore::Composer,
        Anchor::Edit => Restore::Keep,
        Anchor::Other(_) => Restore::Handle,
        Anchor::Composer | Anchor::Root | Anchor::Nothing => Restore::Window,
    }
}

/// A row of a menu had focus at the start of the frame and no menu is open any more: the row is not drawn.
pub(super) fn menu_row_focus_is_gone(menu_open: bool, row_had_focus: bool) -> bool {
    row_had_focus && !menu_open
}

/// The field focused when the last frame was built is still focused, and that frame did not draw it inside the window.
pub(super) fn field_is_undrawn(still_focused: bool, drawn_in_window: bool) -> bool {
    still_focused && !drawn_in_window
}

/// Whether the focused composer, not drawn in the last frame, gets a redraw: only the first time for that focus.
pub(super) fn redraw_undrawn_composer<T: PartialEq>(redrawn: Option<&T>, focused: &T) -> bool {
    redrawn != Some(focused)
}

/// Whether the composer is still focused on an undrawn frame during a transient channel switch and
/// should refresh for one frame rather than losing focus or overriding a deliberate focus change.
/// A read-only composer (`canFocus: false`) never comes back: its text area is drawn as a placeholder without the
/// field, so the focus it kept from the channel before would hold every key until a click. It falls back like any
/// other undrawn field, and the window takes the keys.
pub(super) fn keep_undrawn_composer_focus(
    still_focused: bool,
    drawn_in_window: bool,
    is_composer: bool,
    composer_reachable: bool,
    composer_disabled: bool,
    layer_count: usize,
) -> bool {
    field_is_undrawn(still_focused, drawn_in_window)
        && is_composer
        && composer_reachable
        && !composer_disabled
        && layer_count == 0
}

/// Whether a full-window / page-replacing view hides the chat column on the active route (`Root::render`).
#[allow(clippy::too_many_arguments)]
pub(super) fn composer_page_blocked(
    fullscreen: bool,
    discover: bool,
    nitro_open: bool,
    quests: bool,
    shop: bool,
    guild_guide_open: bool,
    channel_browser_open: bool,
    screening_pending: bool,
    lurking: bool,
    member_view_active: bool,
    voice_view: bool,
    guild: Option<Id>,
    channel: Option<Id>,
) -> bool {
    fullscreen
        || discover
        || (guild.is_none() && channel.is_none() && nitro_open)
        || quests
        || shop
        || (guild.is_some() && guild_guide_open)
        || (guild.is_some() && channel_browser_open)
        || screening_pending
        || lurking
        || member_view_active
        || voice_view
}

/// Fullscreen call or inline video overlays occlude and/or unmount the chat column, so the composer cannot be reached.
pub(super) fn composer_blocked_by_fullscreen(
    call_fullscreen: bool,
    in_call: bool,
    video_fullscreen: bool,
) -> bool {
    (call_fullscreen && in_call) || video_fullscreen
}

/// Whether `self.composer` is drawn inside a non-chat page route: the docked voice/Stage chat panel
/// (`voice_view.rs` / `stage.rs`) or the Browse Channels preview sidebar (`channel_browser/preview.rs`).
/// `occluded` covers the earlier full-page branches in `Root::render` plus fullscreen overlays.
#[allow(clippy::too_many_arguments)]
pub(super) fn side_composer_drawn(
    occluded: bool,
    guild: Option<Id>,
    channel: Option<Id>,
    guild_guide_open: bool,
    channel_browser_open: bool,
    screening_pending: bool,
    voice_view: bool,
    stage_view: bool,
    voice_chat_docked: bool,
    onboarding_blocked: bool,
) -> bool {
    if occluded || guild.is_none() || channel.is_none_or(|id| id == 0) {
        return false;
    }
    if voice_view || stage_view {
        return !onboarding_blocked && voice_chat_docked;
    }
    if guild_guide_open {
        return false;
    }
    channel_browser_open && !screening_pending
}

/// Whether a one-shot `pending_composer_focus` request (channel switch or closing emoji insert) may move focus to
/// the composer on the current frame. A picker or other popout opened in the same frame
/// already owns focus, even though it does not count as a modal.
pub(super) fn pending_composer_takes_focus(
    pending: bool,
    layers: usize,
    editing: bool,
    composer_drawn: bool,
) -> bool {
    pending && layers == 0 && !editing && composer_drawn
}

/// Where a field that just took focus gives it back: what had focus before it (the focus lock of module 315710
/// keeps `document.activeElement` from when it mounted). `None` when nothing new is to be kept: the field is not a
/// newcomer, or focus came from the field itself.
pub(super) fn field_return<H: PartialEq, A: Clone>(
    kept: Option<&H>,
    field: &H,
    before: &A,
    before_handle: Option<&H>,
) -> Option<A> {
    if kept == Some(field) || before_handle == Some(field) {
        return None;
    }
    Some(before.clone())
}

/// Whether the message box gives up focus: a dialog is open, or the box is not drawn.
pub(super) fn blurs_composer(anchor: &Anchor, modal: bool, reachable: bool) -> bool {
    matches!(anchor, Anchor::Composer) && (modal || !reachable)
}

/// What a frame saw of the things that decide whether the composer takes focus.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Seen {
    pub layers: usize,
    pub modals: usize,
    pub editing: bool,
    pub replying: bool,
    pub files: usize,
    pub channel: Option<Id>,
}

/// Whether the composer takes focus between two frames: nothing is open over the chat and nothing is being edited,
/// and either the last dialog closed, an edit ended (saved or cancelled), the channel changed, a reply ended (sent or
/// cancelled) or files were attached. Module 699344 gives the first two; the others follow from the text area being
/// mounted anew or focused by its handlers.
pub(super) fn composer_returns(before: Seen, now: Seen) -> bool {
    now.layers == 0
        && !now.editing
        && ((before.modals > 0 && now.modals == 0)
            || (before.editing && !now.editing)
            || before.channel != now.channel
            || (before.replying && !now.replying)
            || now.files > before.files)
}

/// Whether the inline edit box should take focus on this frame: an edit just started, or an active edit moved into
/// view with a channel switch (module 699344 pairs this with `composer_returns`).
pub(super) fn edit_starts(before: Seen, now: Seen) -> bool {
    now.editing && (!before.editing || before.channel != now.channel)
}

/// Keyboard bookkeeping that lives between frames.
#[derive(Default)]
pub(in crate::ui) struct State {
    stack: FocusStack<Anchor>,
    anchor: Anchor,
    seen: Seen,
    /// The open picker's search field, as of the last frame.
    picker_search: Option<FocusHandle>,
    /// The last input was the keyboard: rings show on focused controls only then.
    pub(in crate::ui) keyboard_modality: bool,
    /// One top popover layer already closed on the current mouse press (`capture_any_mouse_down` resets it).
    pub(in crate::ui) outside_closed_this_press: bool,
    /// Which popout each open popout was opened from, and where the cards of the popouts that can parent another
    /// were last drawn (`layers::Links`).
    pub(in crate::ui) links: super::layers::Links,
    /// The server before the current one, for `TOGGLE_PREVIOUS_GUILD`.
    pub(super) previous_guild: Option<Id>,
    pub(super) current_guild: Option<Id>,
    switch_recovery: Option<gpui::Subscription>,
    pub(super) last_step: Option<std::time::Instant>,
    /// The Keyboard Shortcuts help, while it is open.
    pub(super) help: Option<super::help::Help>,
    pub(super) explainer: super::explainer::Explainer,
    /// The focus stops of lists and controls, and the groups the arrow keys move in.
    pub(in crate::ui) stops: super::Stops,
    /// Set when switching into a channel/DM so the composer receives focus on sync even for fast A -> B -> A switches.
    pub(in crate::ui) pending_composer_focus: bool,
    /// The channel whose editor still has to appear in the painted focus tree.
    opening_editor: Option<Id>,
    /// The last text field that took focus, with what had focus before it: where focus goes back when the field's
    /// popout or dialog closes without giving it back itself.
    field_return: Option<(FocusHandle, Anchor)>,
    /// The composer, focused and not drawn, already redrawn once to give it a frame to be drawn in: it is not redrawn
    /// again until it is drawn or focus moves.
    undrawn_composer_redrawn: Option<FocusHandle>,
}

impl Root {
    /// A settings layer is open: the official `LayerStore` has entries.
    pub(in crate::ui) fn layers_open(&self) -> bool {
        self.settings.is_some()
            || self.server_settings.is_some()
            || self.channel_settings.is_some()
            || self.profile_editor.is_some()
    }

    /// Dialogs and menus: what a key goes to before the global table.
    pub(in crate::ui) fn modal_open(&self) -> usize {
        usize::from(self.layers_open())
            + [
                self.quick_switcher.is_some(),
                self.image_crop.select.is_some(),
                self.image_crop.crop.is_some(),
                self.image_crop.confirm.is_some(),
                self.emoji_studio_open(),
                self.forum_demo_open(),
                self.role_verify_open(),
                self.safety_tools_open(),
                self.invite_accept_open(),
                self.monetization_modal_open(),
                self.command_permissions_open(),
                self.menu.is_some(),
                self.context.open.is_some(),
                self.plus_menu,
                self.too_long.is_some(),
                self.confirm_delete.is_some(),
                self.menu_extra.reactions_confirm.is_some(),
                self.confirm_pin.is_some(),
                self.confirm_unpin.is_some(),
                self.leaving.is_some(),
                self.leave_guild.is_some(),
                self.destructive.is_some(),
                self.logout_confirm,
                self.rail_folders.settings.is_some(),
                self.account_switcher_open(),
                self.settings_extra.has_dialog(),
                self.add_server.is_some(),
                self.birthday_modal_open(),
                self.group_dm.is_some(),
                self.forward.is_some(),
                self.invite.is_some(),
                self.create_channel.is_some(),
                // Report Issue: its first step has no field, so a letter typed there must not reach
                // the composer behind it.
                self.report_issue.is_some(),
                self.report_modal_visible(),
                self.member_action.is_some(),
                self.group_edit.is_some(),
                self.group_leave.is_some(),
                self.group_transfer_owner.is_some(),
                self.security_actions.is_some(),
                self.sent_edit.is_some(),
                self.upload_error.is_some(),
                self.shop.modal.is_some(),
                self.screening.is_some(),
                self.inventory.about,
                self.thread_modal,
                self.guild_notifications.is_some(),
                self.channel_status.is_some(),
                self.boost_apply_open(),
                self.follow.is_some(),
                self.start_stage.is_some(),
                self.stage_welcome.is_some(),
                self.stage_end_confirm.is_some(),
                self.voice_alert.is_some(),
                self.publish_confirm.is_some(),
                self.full_profile.is_some(),
                self.custom_status.is_some(),
                self.custom_reminder.is_some(),
                self.modify_attachment.is_some(),
                self.view_reactions.is_some(),
                self.badge_modal.is_some(),
                self.app_storefront_visible(),
                self.frames_announcement,
                self.spotify_actions.premium_dialog,
                self.polls.modal_open(),
                self.search_filters.is_some(),
                self.lightbox.is_some(),
                self.clips_modal_open(),
                self.poll.is_some(),
                self.schedule.modal.is_some(),
                self.snooze_menu.is_some(),
                self.friend_menu.is_some(),
                self.confirm_remove_friend.is_some(),
                self.friend_nickname.is_some(),
                self.favorite_nickname.is_some(),
                self.reorder_hint.is_some(),
                self.profile_menu_can_render(),
                self.remediation.is_some(),
                self.file_menu.is_some(),
                self.audio_menu.is_some(),
                self.camera_error.is_some(),
                self.go_live.is_some(),
                self.activity_shelf.is_some(),
                self.guild_events.is_some(),
                self.keys.help.is_some(),
                self.keys.explainer.open,
                // Not in the pinned client: MessageLoggerEnhanced's log view
                // (`plugin_hooks/message_logger_enhanced.rs`).
                super::super::plugin_hooks::message_logger_enhanced_view_open(),
            ]
            .into_iter()
            .filter(|open| *open)
            .count()
            + self.overlay_modal_count()
    }

    /// Everything that sits over the page and gives focus back when it closes: dialogs and menus plus popouts.
    fn layer_count(&self) -> usize {
        self.modal_open()
            + [
                self.picker.is_some(),
                self.picker
                    .as_ref()
                    .is_some_and(|picker| picker.tab == super::super::picker::Tab::Gifs)
                    && self.gifs.is_some(),
                self.pins_open.is_some(),
                self.inbox.is_some(),
                self.status_popout.is_some(),
                self.profile.is_some(),
                self.role_picker.is_some(),
                self.notify_open,
                self.submenu.is_some(),
                self.skin_menu,
                self.thread_browser.is_some(),
                self.guild_menu,
                self.mentions_filter_open,
                // The Apps launcher's focus lock gives focus back to what had it (module 315710).
                self.slash.launcher.is_some(),
            ]
            .into_iter()
            .filter(|open| *open)
            .count()
    }

    /// Whether the chat column with its composer is what the window shows.
    pub(in crate::ui) fn composer_reachable(&self) -> bool {
        let Some(channel) = self.channel else {
            return false;
        };
        let member_view_active = self
            .member_view
            .as_ref()
            .is_some_and(|view| Some(view.guild) == self.guild);
        if composer_page_blocked(
            composer_blocked_by_fullscreen(
                self.vv.fullscreen,
                self.call.is_some(),
                self.video_hub.borrow().fullscreen.is_some(),
            ),
            self.discover_active(),
            self.nitro_open,
            self.quests_active(),
            self.shop_active(),
            self.guild_guide_open,
            self.channel_browser_open,
            self.screening_pending(),
            self.is_lurking_current_guild(),
            member_view_active,
            self.voice_view_open() || self.stage_view_open(),
            self.guild,
            self.channel,
        ) {
            return false;
        }
        if self
            .current_channel()
            .is_some_and(dc_state::Channel::is_forum)
        {
            return false;
        }
        let blocked_dm = self
            .current_dm()
            .and_then(|dm| self.stores.dm_recipient(dm))
            .is_some_and(|user| self.is_blocked(user.id));
        !blocked_dm && channel != 0
    }

    /// Whether `self.composer` is actually painted on the active route, either in the main chat column or in a
    /// side-panel route (docked voice/Stage chat or Browse Channels preview).
    pub(in crate::ui) fn composer_drawn(&self) -> bool {
        if self.composer_reachable() {
            return true;
        }
        if self.vv.fullscreen
            && self.call.is_some()
            && self.voice_chat_docked()
            && self.video_hub.borrow().fullscreen.is_none()
        {
            return true;
        }
        let member_view_active = self
            .member_view
            .as_ref()
            .is_some_and(|view| Some(view.guild) == self.guild);
        let occluded = composer_blocked_by_fullscreen(
            self.vv.fullscreen,
            self.call.is_some(),
            self.video_hub.borrow().fullscreen.is_some(),
        ) || self.discover_active()
            || self.quests_active()
            || self.shop_active()
            || self.message_requests_active()
            || self.library_active()
            || member_view_active
            || self.onboarding_flow_active();
        let onboarding_blocked =
            !self.guild_guide_open && !self.channel_browser_open && self.onboarding_blocked();
        side_composer_drawn(
            occluded,
            self.guild,
            self.current_channel().map(|channel| channel.id),
            self.guild_guide_open,
            self.channel_browser_open,
            self.screening_pending(),
            self.voice_view_open(),
            self.stage_view_open(),
            self.voice_chat_docked(),
            onboarding_blocked,
        )
    }

    /// Whether any host that renders `live_activity_cards_picked` (and thus `distributor_menu`) is currently open.
    fn distributor_menu_can_render(&self) -> bool {
        self.profile.is_some()
            || self.full_profile.is_some()
            || self.status_popout.is_some()
            || self.settings.is_some()
            || self.dm_profile_width(self.viewport.0) > 0.
            || self.overlay.shown.is_some()
            || self.hover_popout.any_shown()
    }

    /// Drops orphaned modal or popout state that cannot paint on the active route so `modal_open` never blurs the
    /// composer invisibly.
    fn prune_unrenderable_modals(&mut self) {
        self.drop_unseen_call_popups();
        if self.vv.invite_suggestions_open
            && self.call.is_none()
            && self.guild.zip(self.channel).is_none()
        {
            self.vv.invite_suggestions_open = false;
        }
        if self.thread_modal && self.current_guild().is_none() {
            self.thread_modal = false;
        }
        if self.modify_attachment.is_some() && !self.modify_attachment_valid() {
            self.modify_attachment = None;
        }
        self.prune_poll_voters();
        self.prune_game_shop_popover();
        self.shop.game_servers.prune_plans_modal();
        if self.profile_menu.is_some() && !self.profile_menu_can_render() {
            self.profile_menu = None;
        }
        self.sync_distributor_menu_to_hover_popout();
        if self.distributor_menu.is_some() && !self.distributor_menu_can_render() {
            self.distributor_menu = None;
            self.distributor_menu_hover_owner = None;
        }
        if let Some(state) = self.guild_space_nux
            && self.guild.is_some()
            && self.guild != Some(state.guild_id)
        {
            self.guild_space_nux = None;
        }
        if self
            .library
            .launch_menu
            .as_ref()
            .is_some_and(|menu| !super::super::library::has_multiple_launch_options(&menu.options))
        {
            self.library.launch_menu = None;
        }
        let has_quest = |id: &str| self.quests.store.quests.iter().any(|quest| quest.id == id);
        if self
            .quests
            .menus
            .menu
            .as_ref()
            .is_some_and(|open| !has_quest(&open.quest_id))
        {
            self.quests.menus.menu = None;
        }
        if self
            .quests
            .menus
            .disclosure
            .as_ref()
            .is_some_and(|disc| !has_quest(&disc.quest_id))
        {
            self.quests.menus.disclosure = None;
        }
        if self
            .quests
            .split_modal
            .as_ref()
            .is_some_and(|state| !has_quest(&state.quest_id))
        {
            self.quests.split_modal = None;
        }
        if let Some(open) = self.follow.as_ref()
            && !self
                .stores
                .guilds
                .iter()
                .any(|guild| guild.channels.iter().any(|ch| ch.id == open.channel))
        {
            self.follow = None;
        }
    }

    pub(in crate::ui) fn focus_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.composer_disabled() {
            return;
        }
        let handle = self.composer.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
    }

    fn anchor_now(&self, window: &Window, cx: &mut Context<Self>) -> Anchor {
        let Some(focused) = window.focused(cx) else {
            return Anchor::Nothing;
        };
        if focused == self.composer.read(cx).focus_handle(cx) {
            return Anchor::Composer;
        }
        if self
            .editing
            .as_ref()
            .is_some_and(|(_, editor)| focused == editor.read(cx).focus_handle(cx))
        {
            return Anchor::Edit;
        }
        if focused == self.focus {
            return Anchor::Root;
        }
        Anchor::Other(focused)
    }

    fn restore_anchor(&mut self, anchor: &Anchor, window: &mut Window, cx: &mut Context<Self>) {
        match restore_target(anchor, self.composer_drawn(), self.editing.is_some()) {
            Restore::Composer => self.focus_composer(window, cx),
            Restore::Edit => {
                if let Some((_, editor)) = self.editing.as_ref() {
                    let handle = editor.read(cx).focus_handle(cx);
                    window.focus(&handle, cx);
                }
            }
            Restore::Handle => {
                if let Anchor::Other(handle) = anchor {
                    window.focus(handle, cx);
                }
            }
            Restore::Window => window.focus(&self.focus, cx),
            Restore::Keep => {}
        }
    }

    /// Called at the start of every frame, before the tree is built: moves focus where the rules above say after
    /// whatever the last input changed.
    pub(in crate::ui) fn sync_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.prune_unrenderable_modals();
        // A click on a menu row focuses the row; when that click closed the menu (or replaced it with a dialog) the
        // row is no longer drawn, and a focus handle that is not drawn receives no keys, Escape included.
        if menu_row_focus_is_gone(
            self.menu.is_some() || self.context.open.is_some() || self.plus_menu,
            self.keys.stops.menu_had_focus.get(),
        ) {
            window.focus(&self.focus, cx);
        }
        let layers = self.layer_count();
        let composer_drawn = self.composer_drawn();
        let composer_tab = layers == 0 && composer_drawn;
        self.composer
            .update(cx, |editor, cx| editor.set_tab_stop(composer_tab, cx));
        if let Some((_, editor)) = self.editing.as_ref() {
            editor.update(cx, |editor, cx| editor.set_tab_stop(layers == 0, cx));
        }
        let now = Seen {
            layers,
            modals: self.modal_open(),
            editing: self.editing.is_some(),
            replying: self.replying.is_some(),
            files: self.pending_files.len(),
            channel: self.channel,
        };
        let before = self.keys.seen;
        let pending_composer = std::mem::take(&mut self.keys.pending_composer_focus);
        if before.channel != now.channel || pending_composer {
            self.keys.opening_editor = now.channel;
        }
        if now.modals > 0 || now.editing || now.layers > 0 {
            self.keys.opening_editor = None;
        }
        let anchor_before = self.keys.anchor.clone();
        let restore = self.keys.stack.observe(layers, &anchor_before);
        let mut target = restore;
        if (composer_returns(before, now) && self.composer_reachable())
            || pending_composer_takes_focus(
                pending_composer,
                now.layers,
                now.editing,
                composer_drawn,
            )
        {
            target = Some(Anchor::Composer);
        } else if layers == 0 && edit_starts(before, now) {
            target = Some(Anchor::Edit);
        }
        if let Some(anchor) = target {
            self.restore_anchor(&anchor, window, cx);
        } else if self.picker.is_none()
            && matches!(&anchor_before, Anchor::Other(handle)
                if self.keys.picker_search.as_ref() == Some(handle)
                    && window.focused(cx).as_ref() == Some(handle))
        {
            // The picker closed in the same frame as a full-window layer opened (for example Emoji Studio): its
            // search field is gone and the layer count did not change, so nothing gave focus back. A focus handle that is
            // not drawn receives no keys, so Escape would never reach the new layer; the window's own handle takes them.
            window.focus(&self.focus, cx);
        } else if blurs_composer(&self.anchor_now(window, cx), now.modals > 0, composer_drawn) {
            // The text area is blurred while a dialog, menu or settings layer is open (699344 `componentDidUpdate`
            // `hasModalOpen`); otherwise it would keep its caret and take what is typed under the layer. A text area
            // that is not drawn (a channel where the user cannot talk, a page without a chat) must not keep focus
            // either: a focused element that is not in the tree receives no keys, shortcuts included.
            window.focus(&self.focus, cx);
        } else if layers > before.layers
            && matches!(anchor_before, Anchor::Other(_))
            // A layer that put its own field in focus (the picker's search) keeps it.
            && !matches!(self.anchor_now(window, cx), Anchor::Other(handle) if is_field(&handle))
        {
            // A layer has just opened over a focused control of the page below. That control may not be drawn under
            // the layer, and a focus handle that is not drawn receives no keys, so Escape would never reach the layer.
            // The window's own handle takes the keys; the stack above gives the control its focus back on close.
            window.focus(&self.focus, cx);
        }
        if self.keys.current_guild != self.guild {
            // `getLastSelectedGuildId`: the server left last, whatever was opened since.
            if let Some(left) = self.keys.current_guild {
                self.keys.previous_guild = Some(left);
            }
            self.keys.current_guild = self.guild;
        }
        self.keys.seen = now;
        self.keys.picker_search = self.picker.as_ref().map(|picker| picker.search_handle(cx));
        self.keys.anchor = self.anchor_now(window, cx);
        if let Anchor::Other(field) = &self.keys.anchor
            && is_field(field)
            && let Some(back) = field_return(
                self.keys.field_return.as_ref().map(|(kept, _)| kept),
                field,
                &anchor_before,
                match &anchor_before {
                    Anchor::Other(handle) => Some(handle),
                    _ => None,
                },
            )
        {
            self.keys.field_return = Some((field.clone(), back));
        }
        self.watch_undrawn_focus(window, cx);
        // Channel changes can render a placeholder first. Like FOCUS_CHANNEL_TEXT_AREA
        // (699344), verify the channel again after the new editor has mounted.
        if let Some(channel) = self.keys.opening_editor {
            cx.on_next_frame(window, move |this, window, cx| {
                this.finish_opening_editor(channel, window, cx);
            });
        }
    }

    /// The popups of the call (its tile and bar menus, the soundboard tip, the invite suggestions) where no call is
    /// drawn: the main window shows another page, or the call is in its own window.
    pub(in crate::ui) fn drop_unseen_call_popups(&mut self) {
        let drawn_here = !self.call_popped_out()
            && (self.voice_view_open() || self.vv.fullscreen || self.dm_call_shown());
        if drawn_here {
            return;
        }
        self.vv.soundboard_nux_preview = false;
        self.vv.invite_suggestions_open = false;
        if !self.call_popped_out() {
            self.vv.menu = None;
        }
    }

    /// A focus handle (a text field, a row, a button) keeps focus after whatever drew it is gone (a closed launcher, a page the call's Full Screen
    /// covers). A focus handle that is not drawn receives no keys: Escape, the shortcuts and typing all stop. The
    /// official popouts and dialogs hold a focus lock (module 315710) that, when they unmount with focus inside, gives
    /// focus back on the next animation frame to what had it when they opened, if that is still on the page; else
    /// focus is on the body and the keys reach the document. Once the frame built now is drawn, a field still focused
    /// but not in it gives focus back the same way. The inline edit box is left alone: its row can scroll out of a
    /// virtual list and come back.
    fn watch_undrawn_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        // Nothing focused (`blur`, a closed window's focus): the keys would reach no element of the view. The page
        // itself (the body) has them in the official client; here the window's own handle does.
        let Some(focused) = window.focused(cx) else {
            window.focus(&self.focus, cx);
            return;
        };
        if focused == self.focus {
            return;
        }
        if self
            .editing
            .as_ref()
            .is_some_and(|(_, editor)| focused == editor.read(cx).focus_handle(cx))
        {
            return;
        }
        cx.on_next_frame(window, move |this, window, cx| this.settle_undrawn_focus(focused, window, cx));
    }

    /// The frame after `focused` took focus: a field no longer drawn gives the keys back to the window (or, for the
    /// composer during a channel switch, gets one more frame).
    pub(in crate::ui) fn settle_undrawn_focus(
        &mut self,
        focused: gpui::FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let still = window.focused(cx).as_ref() == Some(&focused);
        let drawn = self.focus.contains_focused(window, cx);
        if !field_is_undrawn(still, drawn) {
            self.keys.undrawn_composer_redrawn = None;
            return;
        }
        if keep_undrawn_composer_focus(
            still,
            drawn,
            focused == self.composer.read(cx).focus_handle(cx),
            self.composer_drawn(),
            self.composer_disabled(),
            self.layer_count(),
        ) {
            // One redraw for a channel switch that draws the new chat a frame later. Redrawing again each frame
            // would never stop while the composer stays out of the tree.
            if redraw_undrawn_composer(self.keys.undrawn_composer_redrawn.as_ref(), &focused) {
                crate::latency::mark("focus.undrawn_composer.redraw");
                self.keys.undrawn_composer_redrawn = Some(focused);
                window.refresh();
                return;
            }
            // Still absent after a redraw: give the keys to the root until the composer returns.
        }
        crate::latency::mark("focus.undrawn_field.moved");
        self.keys.undrawn_composer_redrawn = None;
        let back = self
            .keys
            .field_return
            .take()
            .filter(|(field, _)| *field == focused)
            .map(|(_, anchor)| anchor);
        if let Some(anchor) = back {
            self.restore_anchor(&anchor, window, cx);
        }
        // `isConnected`: what had focus must still be drawn, or the window takes it.
        let gone = window.focused(cx).as_ref() == Some(&focused)
            || !self.focus.contains_focused(window, cx);
        if gone {
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    fn finish_opening_editor(&mut self, channel: Id, window: &mut Window, cx: &mut Context<Self>) {
        if self.keys.opening_editor != Some(channel) || self.channel != Some(channel) {
            return;
        }
        let composer = self.composer.read(cx).focus_handle(cx);
        if self.modal_open() > 0 || self.editing.is_some()
            || window.focused(cx).is_some_and(|handle| {
                handle != composer && handle != self.focus && self.focus.contains(&handle, window)
            })
        {
            // A dialog or another live control took focus after navigation.
            self.keys.opening_editor = None;
            return;
        }
        if !self.focus.contains(&composer, window) || !self.composer_drawn() || self.composer_disabled() {
            // A later render can supply the missing editor. Never spin a refresh loop.
            return;
        }
        self.keys.opening_editor = None;
        if !composer.is_focused(window) {
            window.focus(&composer, cx);
            cx.notify();
        }
    }

    /// Ends the inline edit without saving and gives the composer focus (Escape in the edit box, module 91624 and
    /// `endEditMessage`).
    pub(in crate::ui) fn end_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing = None;
        self.focus_composer(window, cx);
        cx.notify();
    }

    pub(in crate::ui) fn cancel_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.replying = None;
        self.focus_composer(window, cx);
        cx.notify();
    }

    fn escape_state(&self, window: &Window) -> EscapeState {
        let unread = self.channel.is_some_and(|channel| {
            self.stores.is_unread(channel)
                && !self
                    .stores
                    .read_states
                    .states
                    .get(&channel)
                    .is_some_and(|state| state.manual)
        });
        EscapeState {
            channel_open: self.channel.is_some() && self.composer_reachable_or_voice(),
            search_results: self
                .search
                .as_ref()
                .is_some_and(|search| search.shown.is_some()),
            editing: self.editing.is_some(),
            reply: self.replying.is_some(),
            // Scheduled drafts and sticker previews are not kept in this client.
            scheduled_draft: false,
            sticker_preview: false,
            create_thread_panel: self.new_thread.is_some(),
            // The sidebar of module 92960 (`getSidebarState`): a forum post open beside its forum's list is the
            // `VIEW_CHANNEL` sidebar of the forum.
            sidebar_open: self.new_thread.is_some() || self.post_sidebar_open(window),
            has_more_after: self.window_detached(),
            unread,
            at_bottom: self.list.is_scrolled_to_end().unwrap_or(true),
            voice_chat_open: self.voice_chat_docked(),
        }
    }

    fn post_sidebar_open(&self, window: &Window) -> bool {
        self.forum_post_in_split(window)
    }

    fn composer_reachable_or_voice(&self) -> bool {
        self.composer_reachable() || self.voice_chat_docked()
    }

    /// Escape below the overlays, or Shift+Page Down: module 92960. True when something happened.
    pub(in crate::ui) fn escape_chain(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let effects = escape_effects(self.escape_state(window));
        if !effects.any() {
            return false;
        }
        if effects.close_search {
            self.clear_search(cx);
        }
        if effects.end_edit {
            self.end_edit(window, cx);
        }
        if effects.cancel_reply {
            self.cancel_reply(window, cx);
        }
        if effects.close_sidebar {
            if self.new_thread.is_some() {
                self.new_thread = None;
            } else if self.post_sidebar_open(window)
                && let (Some(guild), Some(forum)) = (self.guild, self.open_post_forum())
            {
                // `closeChannelSidebar(forum)`: the post closes and its forum's list stays, as the post's X does.
                self.select(guild, Some(forum));
            }
        }
        if effects.mark_read {
            self.mark_current_read(cx);
        }
        if effects.jump_to_present {
            // `jumpToPresent(channelId, 30)` in module 92960 under-fills tall viewports;
            // use `INITIAL_PAGE` so returning to the bottom leaves no leading skeleton gap.
            self.jump_to_present_with(dc_state::message_window::INITIAL_PAGE);
        }
        if effects.scroll_to_present {
            self.list.scroll_to_end();
        }
        if effects.close_voice_chat
            && let Some(call) = self.call.as_ref()
        {
            let channel = call.channel;
            self.vv.chat_open.remove(&channel);
        }
        cx.notify();
        true
    }

    /// A key arrives with nothing focused (or a control that does not use it): it starts typing in the composer.
    fn type_to_composer(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        // A read-only text area cannot take focus (`canFocus: false`), and a global paste into it does nothing.
        if !self.composer_reachable() || self.composer_disabled() {
            return false;
        }
        self.focus_composer(window, cx);
        // The platform delivers the character after this key down, but the composer's input handler only exists once
        // the next frame is drawn, so the character is put in here instead.
        let text = typed_text(keystroke);
        let enter =
            keystroke.key == "enter" && !keystroke.modifiers.shift && !keystroke.modifiers.alt;
        self.composer.update(cx, |composer, cx| {
            if enter {
                composer.submit(cx);
            } else if let Some(text) = text {
                composer.insert(&text, cx);
            }
        });
        cx.notify();
        window.refresh();
        true
    }

    /// The dispatch path is already built when the key arrives. If the focused field
    /// disappeared, the window listener would miss the first shortcut before focus repair.
    pub(in crate::ui) fn watch_server_shortcuts(&mut self, window: &Window, cx: &mut Context<Self>) {
        let id = window.window_handle().window_id();
        let weak = cx.weak_entity();
        self.keys.switch_recovery = Some(cx.intercept_keystrokes(move |event, window, cx| {
            let key = &event.keystroke;
            if window.window_handle().window_id() != id || !key.modifiers.control
                || key.modifiers.alt || key.modifiers.platform
                || !(key.key == "tab" || matches!(key.key.as_bytes(), [b'1'..=b'9']))
            {
                return;
            }
            let Some(root) = weak.upgrade() else { return };
            if root.read(cx).focus.contains_focused(window, cx) {
                return;
            }
            root.update(cx, |this, cx| {
                if this.modal_open() > 0 || this.is_recording_shortcut() {
                    return;
                }
                window.focus(&this.focus, cx);
                let down = KeyDownEvent {
                    keystroke: key.clone(),
                    is_held: false,
                    prefer_character_input: false,
                };
                if this.recent_dm_key_down(key, cx) || this.keyboard_key(&down, window, cx) {
                    cx.stop_propagation();
                }
            });
        }));
    }

    /// The root's key handler calls this first for every key. True when the key was used.
    pub(in crate::ui) fn keyboard_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let keystroke = &event.keystroke;
        if self.keyboard_explainer_key(keystroke, cx) {
            if self.keys.explainer.open {
                // The source's Tab listener opens lazily without cancelling the browser's
                // normal focus advance. Escape returns to that next stop when it closes.
                self.tab_key(keystroke, window, cx);
                self.keys.anchor = self.anchor_now(window, cx);
            }
            return true;
        }
        let typing = window.focused(cx).is_some_and(|handle| is_field(&handle));
        if super::stops::enables_keyboard_mode(keystroke, typing) {
            self.keys.set_modality(true);
            cx.notify();
        }
        if self.keys.help.is_some() && self.keyboard_help_key(keystroke.key.as_str(), cx) {
            return true;
        }
        // The picker's search field keeps focus while the arrows move over its grid.
        if self.picker.is_some()
            && matches!(
                keystroke.key.as_str(),
                "up" | "down" | "left" | "right" | "home" | "end"
            )
            && self.grid_key(keystroke, cx)
        {
            return true;
        }
        if !typing && self.stops_key(keystroke, window, cx) {
            return true;
        }
        if !typing
            && let Some(focused) = window.focused(cx)
            && self.message_key(keystroke, &focused, window, cx)
        {
            return true;
        }
        // An open autocomplete gets Tab before the browser-style tab order.
        if keystroke.key == "tab" && typing && self.composer_key(keystroke, false, window, cx) {
            return true;
        }
        if self.tab_key(keystroke, window, cx) {
            return true;
        }
        let facts = Facts {
            layers: self.layers_open(),
            modal: self.modal_open() > 0,
            typing,
        };
        // Not in the pinned client: QuickReply (`plugin_hooks/quick_reply.rs`) and ChannelTabs.
        if self.channel_tabs_key(keystroke, facts.layers || facts.modal, cx) {
            return true;
        }
        if self.quick_reply_key(keystroke, facts.layers || facts.modal, window, cx) {
            return true;
        }
        // Read only for a key that matches a bind.
        let bound = |entry: &super::Entry, combo: &super::Combo| {
            self.kb_layout_binds()
                .bound(entry.source, combo.ctrl, combo.alt, combo.shift, &combo.key)
        };
        match route_where(keystroke, facts, bound) {
            Route::Global(hit) => {
                // Plain Escape reaches the chain after the overlays have had it (the end of the root handler).
                if hit.bind == "esc" {
                    return false;
                }
                self.run_shortcut(hit, event.is_held, window, cx)
            }
            Route::Swallow => true,
            Route::Typing if !event.is_held => {
                let on_control = matches!(self.anchor_now(window, cx), Anchor::Other(_));
                if !type_to_focus_allowed(keystroke, on_control, self.keys.keyboard_modality) {
                    return false;
                }
                self.type_to_composer(keystroke, window, cx)
            }
            Route::Typing | Route::Overlay | Route::Input | Route::Pass => false,
        }
    }

    /// For the harness: which element has focus, by name and kind.
    #[cfg(feature = "capture")]
    pub fn focus_report(&self, window: &Window, cx: &mut Context<Self>) -> String {
        match self.anchor_now(window, cx) {
            Anchor::Nothing => "focus=none kind=none".to_owned(),
            Anchor::Composer => "focus=composer kind=text-field".to_owned(),
            Anchor::Edit => "focus=message-edit kind=text-field".to_owned(),
            Anchor::Root => "focus=window kind=root".to_owned(),
            Anchor::Other(handle) => {
                let kind = if is_field(&handle) {
                    "text-field"
                } else {
                    "element"
                };
                let name = self.field_name(&handle, cx);
                format!("focus={name} kind={kind}")
            }
        }
    }

    #[cfg(feature = "capture")]
    fn field_name(&self, handle: &FocusHandle, cx: &Context<Self>) -> String {
        if let Some(name) = self.keys.stops.describe(handle) {
            return name;
        }
        if self.quick_switcher.is_some() && is_field(handle) {
            return "quick-switcher-search".to_owned();
        }
        if self.picker.is_some() && is_field(handle) {
            return "picker-search".to_owned();
        }
        if self
            .search
            .as_ref()
            .is_some_and(|search| search.field.read(cx).focus_handle(cx) == *handle)
        {
            return "channel-search".to_owned();
        }
        format!("{handle:?}")
    }
}

/// The step that a mouse press ends keyboard modality (rings hide for pointer focus).
impl State {
    pub(in crate::ui) fn pointer_used(&mut self) {
        self.opening_editor = None;
        self.set_modality(false);
        self.outside_closed_this_press = false;
    }

    pub(in crate::ui) fn keyboard_mode_is_on(&self) -> bool {
        self.keyboard_modality
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stroke(source: &'static str) -> Keystroke {
        Keystroke::parse(source).unwrap()
    }

    #[test]
    fn printable_keys_start_typing() {
        assert!(starts_typing(&stroke("a")));
        assert!(starts_typing(&stroke("shift-a")));
        assert!(starts_typing(&stroke("space")));
        assert!(starts_typing(&stroke("enter")));
        assert!(starts_typing(&stroke("backspace")));
        assert!(starts_typing(&stroke("1")));
        assert!(starts_typing(&stroke("/")));
    }

    #[test]
    fn navigation_modifier_and_function_keys_do_not() {
        for key in [
            "up", "down", "left", "right", "pageup", "pagedown", "home", "end", "f5", "escape",
            "ctrl-a", "shift", "control",
        ] {
            assert!(!starts_typing(&stroke(key)), "{key}");
        }
        assert!(!starts_typing(&stroke("alt-a")));
    }

    #[test]
    fn the_typed_text_is_the_key_or_its_shifted_form() {
        assert_eq!(typed_text(&stroke("a")).as_deref(), Some("a"));
        assert_eq!(typed_text(&stroke("shift-a")).as_deref(), Some("A"));
        assert_eq!(typed_text(&stroke("space")).as_deref(), Some(" "));
        assert_eq!(typed_text(&stroke("shift-enter")).as_deref(), Some("\n"));
        assert_eq!(typed_text(&stroke("enter")), None);
        assert_eq!(typed_text(&stroke("a->ä")).as_deref(), Some("ä"));
    }

    fn open() -> EscapeState {
        EscapeState {
            channel_open: true,
            ..EscapeState::default()
        }
    }

    #[test]
    fn escape_ends_an_edit_before_anything_else() {
        let effects = escape_effects(EscapeState {
            editing: true,
            reply: true,
            unread: true,
            ..open()
        });
        assert_eq!(
            effects,
            EscapeEffects {
                end_edit: true,
                ..EscapeEffects::default()
            }
        );
    }

    #[test]
    fn escape_cancels_a_reply_after_the_edit_and_before_marking_read() {
        let effects = escape_effects(EscapeState {
            reply: true,
            unread: true,
            ..open()
        });
        assert_eq!(
            effects,
            EscapeEffects {
                cancel_reply: true,
                ..EscapeEffects::default()
            }
        );
    }

    #[test]
    fn escape_closes_search_results_first() {
        let effects = escape_effects(EscapeState {
            search_results: true,
            editing: true,
            ..open()
        });
        assert!(effects.close_search && !effects.end_edit);
    }

    #[test]
    fn escape_marks_read_and_scrolls_to_the_newest_message() {
        let effects = escape_effects(EscapeState {
            unread: true,
            ..open()
        });
        assert!(effects.mark_read && effects.scroll_to_present && !effects.cancel_reply);
    }

    #[test]
    fn escape_in_a_read_channel_only_scrolls() {
        let effects = escape_effects(open());
        assert_eq!(
            effects,
            EscapeEffects {
                scroll_to_present: true,
                ..EscapeEffects::default()
            }
        );
    }

    #[test]
    fn escape_closes_the_voice_chat_when_already_at_the_bottom() {
        let effects = escape_effects(EscapeState {
            at_bottom: true,
            voice_chat_open: true,
            ..open()
        });
        assert!(effects.close_voice_chat && !effects.scroll_to_present);
        let effects = escape_effects(EscapeState {
            at_bottom: true,
            voice_chat_open: true,
            unread: true,
            ..open()
        });
        assert!(effects.mark_read && effects.scroll_to_present && !effects.close_voice_chat);
    }

    #[test]
    fn escape_with_a_side_panel_and_nothing_to_read_closes_the_panel() {
        let effects = escape_effects(EscapeState {
            sidebar_open: true,
            ..open()
        });
        assert_eq!(
            effects,
            EscapeEffects {
                close_sidebar: true,
                ..EscapeEffects::default()
            }
        );
    }

    #[test]
    fn escape_without_a_channel_does_nothing() {
        assert!(!escape_effects(EscapeState::default()).any());
    }

    fn seen() -> Seen {
        Seen {
            channel: Some(1),
            ..Seen::default()
        }
    }

    #[test]
    fn the_composer_takes_focus_when_an_edit_ends() {
        let editing = Seen {
            editing: true,
            ..seen()
        };
        assert!(composer_returns(editing, seen()));
        assert!(!composer_returns(editing, editing));
    }

    #[test]
    fn the_composer_waits_while_something_is_still_open() {
        let editing = Seen {
            editing: true,
            ..seen()
        };
        let open = Seen {
            layers: 1,
            modals: 1,
            ..seen()
        };
        assert!(!composer_returns(editing, open));
        assert!(composer_returns(open, seen()));
        assert!(!composer_returns(seen(), seen()));
    }

    #[test]
    fn the_composer_takes_focus_when_the_channel_changes() {
        let other = Seen {
            channel: Some(2),
            ..seen()
        };
        assert!(composer_returns(seen(), other));
    }

    #[test]
    fn the_composer_takes_focus_when_a_reply_ends_or_a_file_is_attached() {
        let replying = Seen {
            replying: true,
            ..seen()
        };
        assert!(composer_returns(replying, seen()));
        let attached = Seen { files: 1, ..seen() };
        assert!(composer_returns(seen(), attached));
        assert!(!composer_returns(attached, seen()));
    }

    #[test]
    fn a_focused_control_keeps_enter_and_space_and_in_keyboard_mode_every_non_alphanumeric_key() {
        let enter = stroke("enter");
        let space = stroke("space");
        let letter = stroke("a");
        let dash = stroke("-");
        assert!(!type_to_focus_allowed(&enter, true, false));
        assert!(!type_to_focus_allowed(&space, true, true));
        assert!(type_to_focus_allowed(&letter, true, true));
        assert!(type_to_focus_allowed(&dash, true, false));
        assert!(!type_to_focus_allowed(&dash, true, true));
        assert!(type_to_focus_allowed(&enter, false, true));
    }

    #[test]
    fn only_the_message_box_is_blurred_under_a_dialog() {
        assert!(blurs_composer(&Anchor::Composer, true, true));
        assert!(!blurs_composer(&Anchor::Composer, false, true));
        assert!(!blurs_composer(&Anchor::Edit, true, true));
        assert!(!blurs_composer(&Anchor::Root, true, true));
        assert!(!blurs_composer(&Anchor::Nothing, true, true));
    }

    #[test]
    fn a_closing_layer_returns_focus_to_the_window_when_nothing_drawn_had_it() {
        assert_eq!(restore_target(&Anchor::Root, true, false), Restore::Window);
        assert_eq!(
            restore_target(&Anchor::Nothing, false, false),
            Restore::Window
        );
        // A message box that is not drawn (Home, a forum) cannot take focus back.
        assert_eq!(
            restore_target(&Anchor::Composer, false, false),
            Restore::Window
        );
        assert_eq!(
            restore_target(&Anchor::Composer, true, false),
            Restore::Composer
        );
        assert_eq!(restore_target(&Anchor::Edit, true, true), Restore::Edit);
        assert_eq!(
            restore_target(&Anchor::Edit, true, false),
            Restore::Composer
        );
        assert_eq!(restore_target(&Anchor::Edit, false, false), Restore::Keep);
    }

    #[test]
    fn a_field_gives_focus_back_to_what_had_it_when_it_took_it() {
        // The launcher's search takes focus from the composer: the composer is kept.
        assert_eq!(
            field_return(None, &"launcher", &"composer", None),
            Some("composer")
        );
        // Frames later the same field is still focused: what was kept stays.
        assert_eq!(
            field_return(
                Some(&"launcher"),
                &"launcher",
                &"launcher",
                Some(&"launcher")
            ),
            None
        );
        // Another field takes over from the first: it gives focus back to that one.
        assert_eq!(
            field_return(Some(&"launcher"), &"picker", &"launcher", Some(&"launcher")),
            Some("launcher")
        );
    }

    #[test]
    fn a_field_left_undrawn_gives_up_focus_only_if_it_kept_it() {
        assert!(field_is_undrawn(true, false));
        assert!(!field_is_undrawn(true, true));
        // Something else took focus since the frame was built: that is its own business.
        assert!(!field_is_undrawn(false, false));
    }

    #[test]
    fn a_menu_row_that_had_focus_is_gone_with_its_menu() {
        assert!(menu_row_focus_is_gone(false, true));
        assert!(!menu_row_focus_is_gone(true, true));
        assert!(!menu_row_focus_is_gone(false, false));
    }

    #[test]
    fn an_undrawn_message_box_gives_up_focus() {
        assert!(blurs_composer(&Anchor::Composer, false, false));
    }

    #[test]
    fn a_closing_layer_gives_back_the_focus_it_took() {
        let mut stack: FocusStack<&str> = FocusStack::default();
        assert_eq!(stack.observe(0, &"composer"), None);
        assert_eq!(stack.observe(1, &"composer"), None);
        // The overlay moved focus to its own field; the next frame's "before" is that field.
        assert_eq!(stack.observe(2, &"search"), None);
        assert_eq!(stack.depth(), 2);
        assert_eq!(stack.observe(1, &"other"), Some("search"));
        assert_eq!(stack.observe(1, &"other"), None);
        assert_eq!(stack.observe(0, &"search"), Some("composer"));
    }

    #[test]
    fn two_layers_closing_together_return_the_earliest_focus() {
        let mut stack: FocusStack<&str> = FocusStack::default();
        stack.observe(1, &"composer");
        stack.observe(2, &"menu");
        assert_eq!(stack.observe(0, &"x"), Some("composer"));
    }

    #[test]
    fn pointer_used_resets_outside_closed_this_press_latch() {
        let mut state = State::default();
        assert!(!state.outside_closed_this_press);
        state.outside_closed_this_press = true;
        state.pointer_used();
        assert!(!state.outside_closed_this_press);
    }

    #[test]
    fn the_edit_box_takes_focus_when_edit_begins_or_channel_switches() {
        let same_before = Seen {
            channel: Some(10),
            modals: 1,
            ..Seen::default()
        };
        let same_now = Seen {
            channel: Some(10),
            editing: true,
            ..Seen::default()
        };
        assert!(!composer_returns(same_before, same_now));
        assert!(edit_starts(same_before, same_now));

        let switched_now = Seen {
            channel: Some(20),
            editing: true,
            ..Seen::default()
        };
        assert!(edit_starts(same_now, switched_now));

        assert!(!edit_starts(same_now, same_now));
    }

    #[test]
    fn starts_typing_and_focus_allow_unicode_turkish_and_windows_altgr() {
        let mut turkish = Keystroke::parse("ğ").unwrap();
        turkish.key_char = Some("ğ".to_owned());
        assert!(starts_typing(&turkish));
        assert!(type_to_focus_allowed(&turkish, true, true));

        let mut altgr = Keystroke::parse("ctrl-alt-q").unwrap();
        altgr.key_char = Some("@".to_owned());
        assert!(starts_typing(&altgr));

        let ctrl_only = Keystroke::parse("ctrl-a").unwrap();
        assert!(!starts_typing(&ctrl_only));
    }

    #[test]
    fn undrawn_composer_focus_does_not_steal_intentional_focus_or_loop_when_drawn() {
        // Focus moved deliberately to another control (e.g. top-right search bar): never steal back.
        assert!(!keep_undrawn_composer_focus(false, false, true, true, false, 0));
        assert!(!field_is_undrawn(false, false));

        // Composer is focused and drawn in the window: no refresh loop.
        assert!(!keep_undrawn_composer_focus(true, true, true, true, false, 0));
        assert!(!field_is_undrawn(true, true));

        // Composer is still focused across a transient channel-switch undrawn frame: keep it.
        assert!(keep_undrawn_composer_focus(true, false, true, true, false, 0));
        // It is redrawn once for that focus, not on every frame after.
        assert!(redraw_undrawn_composer(None, &1));
        assert!(!redraw_undrawn_composer(Some(&1), &1));
        assert!(redraw_undrawn_composer(Some(&1), &2));

        // Overlay open or composer unreachable (e.g. forum view): let normal fallback run.
        assert!(!keep_undrawn_composer_focus(true, false, true, true, false, 1));
        assert!(!keep_undrawn_composer_focus(true, false, true, false, false, 0));
    }

    /// A switch (Ctrl+1..9, Ctrl+Tab, a click) into a channel the account may not send in leaves the composer focused
    /// from the channel before, but the read-only text area draws no field. Kept, that focus is on nothing drawn and
    /// the next Ctrl switch, typing and every shortcut reach no handler until a click; it must fall back instead.
    #[test]
    fn a_read_only_composer_does_not_keep_the_focus_it_had_before_the_switch() {
        assert!(!keep_undrawn_composer_focus(true, false, true, true, true, 0));
        // Writable again on the next switch: the transient undrawn frame keeps it as before.
        assert!(keep_undrawn_composer_focus(true, false, true, true, false, 0));
    }

    #[test]
    fn call_and_video_fullscreen_block_composer_reachability_for_escape_routing() {
        assert!(composer_blocked_by_fullscreen(true, true, false));
        assert!(!composer_blocked_by_fullscreen(true, false, false));
        assert!(composer_blocked_by_fullscreen(false, false, true));
        assert!(!composer_blocked_by_fullscreen(false, true, false));

        // While fullscreen makes composer_reachable() == false, focus blurs back to Root so Escape works
        // and watch_undrawn_focus does not spin window.refresh().
        assert!(blurs_composer(&Anchor::Composer, false, false));
        assert!(!keep_undrawn_composer_focus(true, false, true, false, false, 0));
    }

    #[test]
    fn stale_guild_and_nitro_flags_do_not_block_visible_dm_composer() {
        assert!(!composer_page_blocked(
            false,
            false,
            true,
            false,
            false,
            true,
            true,
            false,
            false,
            false,
            false,
            None,
            Some(99),
        ));
        assert!(composer_page_blocked(
            false,
            false,
            false,
            false,
            false,
            true,
            false,
            false,
            false,
            false,
            false,
            Some(1),
            Some(99),
        ));
        assert!(composer_page_blocked(
            false,
            false,
            false,
            false,
            false,
            false,
            false,
            false,
            false,
            true,
            false,
            None,
            Some(99),
        ));
    }

    #[test]
    fn docked_voice_and_stage_chat_keep_composer_focus_unless_blocked() {
        let docked_voice = side_composer_drawn(
            false,
            Some(1),
            Some(10),
            false,
            false,
            false,
            true,
            false,
            true,
            false,
        );
        assert!(docked_voice);
        assert!(!blurs_composer(&Anchor::Composer, false, docked_voice));
        // A modal still blurs the composer in docked voice chat.
        assert!(blurs_composer(&Anchor::Composer, true, docked_voice));
        // Closing a layer restores focus back to the docked composer.
        assert_eq!(
            restore_target(&Anchor::Composer, docked_voice, false),
            Restore::Composer
        );

        let docked_stage = side_composer_drawn(
            false,
            Some(1),
            Some(11),
            false,
            false,
            false,
            false,
            true,
            true,
            false,
        );
        assert!(docked_stage);

        // Undocked, fullscreen/occluded, or onboarding-blocked voice view hides the composer.
        assert!(!side_composer_drawn(
            false,
            Some(1),
            Some(10),
            false,
            false,
            false,
            true,
            false,
            false,
            false,
        ));
        assert!(!side_composer_drawn(
            true,
            Some(1),
            Some(10),
            false,
            false,
            false,
            true,
            false,
            true,
            false,
        ));
        assert!(!side_composer_drawn(
            false,
            Some(1),
            Some(10),
            false,
            false,
            false,
            true,
            false,
            true,
            true,
        ));
    }

    #[test]
    fn channel_browser_preview_keeps_composer_focus_only_when_drawn_and_unblocked() {
        let preview_drawn = side_composer_drawn(
            false,
            Some(1),
            Some(20),
            false,
            true,
            false,
            false,
            false,
            false,
            false,
        );
        assert!(preview_drawn);
        assert!(!blurs_composer(&Anchor::Composer, false, preview_drawn));
        // Modals still blur the preview composer.
        assert!(blurs_composer(&Anchor::Composer, true, preview_drawn));
        assert!(pending_composer_takes_focus(true, 0, false, preview_drawn));
        assert!(!pending_composer_takes_focus(true, 1, false, preview_drawn));
        assert!(!pending_composer_takes_focus(true, 0, true, preview_drawn));
        assert!(!pending_composer_takes_focus(
            false,
            0,
            false,
            preview_drawn
        ));

        // No preview channel selected, screening pending, guild guide on top, or occluded -> not drawn.
        assert!(!side_composer_drawn(
            false,
            Some(1),
            None,
            false,
            true,
            false,
            false,
            false,
            false,
            false,
        ));
        assert!(!side_composer_drawn(
            false,
            Some(1),
            Some(20),
            false,
            true,
            true,
            false,
            false,
            false,
            false,
        ));
        assert!(!side_composer_drawn(
            false,
            Some(1),
            Some(20),
            true,
            true,
            false,
            false,
            false,
            false,
            false,
        ));
        assert!(!side_composer_drawn(
            true,
            Some(1),
            Some(20),
            false,
            true,
            false,
            false,
            false,
            false,
            false,
        ));
    }
}

/// The whole window drawn: a channel or DM opened, a key typed with nothing focused, a paste then Enter.
#[cfg(all(test, feature = "capture"))]
mod root_tests {
    use crate::net::{Request, RequestQueue, request_channel};
    use crate::ui::Root;
    use gpui::{ClipboardItem, Entity, Focusable, VisualTestContext};
    use serde_json::json;

    const ME: u64 = 1;
    const OTHER: u64 = 14;
    const DM: u64 = 501;
    const GUILD: u64 = 100;
    const CHAT: u64 = 32;
    const OTHER_CHAT: u64 = 34;

    fn root(cx: &mut gpui::TestAppContext) -> (Entity<Root>, RequestQueue, &mut VisualTestContext) {
        let (requests, queue) = request_channel();
        let (updates, _) = tokio::sync::mpsc::unbounded_channel();
        let (root, cx) = cx.add_window_view(|_, cx| Root::new(requests, updates, cx));
        root.update(cx, |root, cx| {
            root.stores.dispatch(
                "READY",
                &json!({
                    "user": {"id": ME.to_string(), "username": "me"},
                    "guilds": [{
                        "id": GUILD.to_string(),
                        "properties": {"name": "fixture", "owner_id": ME.to_string()},
                        "roles": [{"id": GUILD.to_string(), "name": "@everyone", "permissions": "3072"}],
                        "channels": [
                            {"id": CHAT.to_string(), "type": 0, "name": "chat", "position": 0},
                            {"id": OTHER_CHAT.to_string(), "type": 0, "name": "other", "position": 1},
                        ],
                    }],
                    "private_channels": [{
                        "id": DM.to_string(),
                        "type": 1,
                        "recipients": [{"id": OTHER.to_string(), "username": "other"}],
                    }],
                }),
            );
            cx.notify();
        });
        cx.run_until_parked();
        (root, queue, cx)
    }

    fn composer_focused(root: &Entity<Root>, cx: &mut VisualTestContext) -> bool {
        cx.update(|window, cx| {
            root.read(cx)
                .composer
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        })
    }

    fn state(root: &Entity<Root>, cx: &mut VisualTestContext) -> String {
        root.update_in(cx, |root, window, cx| {
            format!(
                "{} channel={:?} guild={:?} reachable={} drawn={} disabled={} modals={} layers={} active={} pending={}",
                root.focus_report(window, cx),
                root.channel,
                root.guild,
                root.composer_reachable(),
                root.composer_drawn(),
                root.composer_disabled(),
                root.modal_open(),
                root.layer_count(),
                window.is_window_active(),
                root.keys.pending_composer_focus,
            )
        })
    }

    fn composer_text(root: &Entity<Root>, cx: &mut VisualTestContext) -> String {
        cx.update(|_, cx| root.read(cx).composer.read(cx).text().to_owned())
    }

    /// The window's own handle has focus, as after a click on the message list or on the server list.
    fn focus_window(root: &Entity<Root>, cx: &mut VisualTestContext) {
        root.update_in(cx, |root, window, cx| {
            window.focus(&root.focus, cx);
            cx.notify();
        });
        cx.run_until_parked();
        assert!(!composer_focused(root, cx));
    }

    fn sent(queue: &mut RequestQueue) -> Vec<(u64, String)> {
        std::iter::from_fn(|| queue.try_recv())
            .filter_map(|request| match request {
                Request::SendLocal {
                    channel, content, ..
                } => Some((channel, content)),
                _ => None,
            })
            .collect()
    }

    /// Module 415173 dispatches `TEXTAREA_FOCUS` for every channel the chat opens, and the text area of module 699344
    /// takes it: a channel, another channel of the server, a DM. The Friends page shown first opened its Add Friend
    /// section (an account with no friend yet, or a click on its tab); that section is part of the page, not a dialog,
    /// and keeps nothing from the message box once a chat is open.
    fn opening_a_channel_or_a_dm_focuses_the_message_box_in(cx: &mut gpui::TestAppContext) {
        let (root, _queue, cx) = root(cx);
        assert!(root.read_with(cx, |root, _| root.add_friend.is_some()));
        for open in [Some(CHAT), Some(OTHER_CHAT), None] {
            focus_window(&root, cx);
            root.update(cx, |root, cx| {
                match open {
                    Some(channel) => root.select(GUILD, Some(channel)),
                    None => root.select_home(Some(DM)),
                }
                cx.notify();
            });
            cx.run_until_parked();
            assert!(composer_focused(&root, cx), "{open:?} {}", state(&root, cx));
        }
    }

    /// Module 82038: a printable key with nothing focused goes to the text area, and Enter sends what it holds.
    fn typing_with_nothing_focused_types_in_the_message_box_in(cx: &mut gpui::TestAppContext) {
        let (root, mut queue, cx) = root(cx);
        root.update(cx, |root, cx| {
            root.select(GUILD, Some(CHAT));
            cx.notify();
        });
        cx.run_until_parked();
        focus_window(&root, cx);
        cx.simulate_keystrokes("h i");
        assert!(composer_focused(&root, cx), "{}", state(&root, cx));
        assert_eq!(composer_text(&root, cx), "hi");
        cx.simulate_keystrokes("enter");
        assert_eq!(sent(&mut queue), vec![(CHAT, "hi".to_owned())]);
        assert_eq!(composer_text(&root, cx), "");
    }

    /// Ctrl+V puts the clipboard's text in the focused message box and Enter sends it.
    fn paste_then_enter(
        copied: &str,
        cx: &mut gpui::TestAppContext,
    ) -> (Vec<(u64, String)>, String) {
        let (root, mut queue, cx) = root(cx);
        root.update(cx, |root, cx| {
            root.select_home(Some(DM));
            cx.notify();
        });
        cx.run_until_parked();
        assert!(composer_focused(&root, cx), "{}", state(&root, cx));
        cx.write_to_clipboard(ClipboardItem::new_string(copied.to_owned()));
        cx.simulate_keystrokes("ctrl-v");
        assert!(composer_focused(&root, cx), "{}", state(&root, cx));
        assert_eq!(composer_text(&root, cx), copied);
        cx.simulate_keystrokes("enter");
        (sent(&mut queue), composer_text(&root, cx))
    }

    fn enter_sends_a_pasted_line_in(cx: &mut gpui::TestAppContext) {
        let (sent, left) = paste_then_enter("a pasted line", cx);
        assert_eq!(sent, vec![(DM, "a pasted line".to_owned())]);
        assert_eq!(left, "");
    }

    /// Text copied on Windows ends its lines with CR LF.
    fn enter_sends_pasted_lines_in(cx: &mut gpui::TestAppContext) {
        let (sent, left) = paste_then_enter("first line\r\nsecond line", cx);
        let lines: Vec<(u64, Vec<&str>)> = sent
            .iter()
            .map(|(channel, content)| (*channel, content.lines().collect()))
            .collect();
        assert_eq!(lines, vec![(DM, vec!["first line", "second line"])]);
        assert_eq!(left, "");
    }

    /// Runs `test` with a test app on a thread whose stack holds a drawing of the whole window (a debug build's frames
    /// are deeper than a test thread's default stack).
    fn with_window(test: fn(&mut gpui::TestAppContext)) {
        std::thread::Builder::new()
            .stack_size(256 << 20)
            .spawn(move || {
                let mut cx = gpui::TestAppContext::single();
                test(&mut cx);
                cx.run_until_parked();
                cx.update(|cx| cx.quit());
                cx.run_until_parked();
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn delayed_chat_focus_is_scoped_to_the_mounted_editor() {
        with_window(|cx| {
            let (root, _queue, cx) = root(cx);
            root.update(cx, |root, cx| {
                root.select_home(Some(DM));
                cx.notify();
            });
            cx.run_until_parked();
            root.update_in(cx, |root, window, cx| {
                window.focus(&root.focus, cx);
                root.finish_opening_editor(CHAT, window, cx);
                assert!(root.focus.is_focused(window), "ignore stale requests");
                root.finish_opening_editor(DM, window, cx);
                assert!(root.composer.read(cx).focus_handle(cx).is_focused(window));
                window.focus(&root.focus, cx);
                root.finish_opening_editor(DM, window, cx);
                assert!(root.focus.is_focused(window), "one request only");
                root.keys.opening_editor = Some(DM);
                root.keys.pointer_used();
                root.finish_opening_editor(DM, window, cx);
                assert!(root.focus.is_focused(window), "respect a subsequent click");
            });
        });
    }

    #[test]
    fn opening_a_channel_or_a_dm_focuses_the_message_box() {
        with_window(opening_a_channel_or_a_dm_focuses_the_message_box_in);
    }

    #[test]
    fn typing_with_nothing_focused_types_in_the_message_box() {
        with_window(typing_with_nothing_focused_types_in_the_message_box_in);
    }

    #[test]
    fn enter_sends_a_pasted_line() {
        with_window(enter_sends_a_pasted_line_in);
    }

    #[test]
    fn enter_sends_pasted_lines() {
        with_window(enter_sends_pasted_lines_in);
    }
}
