//! The multi-select combobox: module 890497 (`Z`) over the provider, field and list of module 873200 (`iS`, `a3`,
//! `X2`), the field shell of 601973, the listbox of 941030, the option body of 44482, the inline tags of 431527 and
//! the toggle of 715022 (`qH`), as module 444550 builds it for a `multi` select without loaders (`selectionMode`
//! multiple, `closeOnSelect` false, collapsible).
//!
//! Every value is read from the pinned stylesheet; the class it comes from is named beside it.
//!
//! * Field (`wrapper_UcGqzv`, `selectField_vWC4bk`): `--input-background-default`, 1px `--input-border-default`
//!   (`--input-border-hover` under the pointer), radius 8 (`--radius-sm`), the 2px `--input-border-active` ring
//!   while it has the focus; the chevron (`chevronButton_vWC4bk`) is 36 wide with 4 on its end, a 20px
//!   ChevronLargeDown in `--icon-strong`, upside down while the list is open.
//! * Input (`input_0PLWhS`, `comboBoxInput_vWC4bk`): `calc(--select-option-height - 2px)` high, 12 before and 8
//!   after, `--input-placeholder-text-default` "Select..." while nothing is picked; with tags (`hasTags_vWC4bk`) the
//!   row has 4 around it and the input 8 before.
//! * Tags (`tag_6v0VwV`, size sm, layout inline): 30 high, radius 4, 4 by 8 with 4 after the remove button,
//!   `--control-secondary-*` colours, `body-sm/normal`, a 16px XSmall remove button in `--icon-default`.
//! * List (`selectDropdown_vWC4bk`, `listBox_b5PEJH`): 4 under the field and as wide as it, `--background-surface-higher`,
//!   1px `--border-subtle`, radius 8, `0 2px 8px --opacity-black-16`, 4 of padding, five 40px rows
//!   (`select.OPTION_HEIGHT` of 646514) before it scrolls.
//! * Row (`listBoxItem_b5PEJH`, `option_o2hjBM`): radius 4, `--text-strong`, `--background-mod-normal` under the
//!   pointer and on the active row, 3 above and below, 8 before and 4 after, the leading accessory in a 32px box 8
//!   into the start padding, the label in `body-md/normal`, the 20px checkbox indicator (`checkboxIndicator_vTUVyc`)
//!   in a 24px cell with 4 each side.
//! * Empty list (`emptyState_Wsl0sI`): 40 high at least, 8 of padding, "No items to show" or "No results for
//!   ‘query’" in `body-md/medium`, `--text-muted`, italic.
//!
//! The input exists while the field has the focus: a press on the field makes it and focuses it, and losing the
//! focus (a press outside, or the focus moving away) drops it with the open list and the query.
//!
//! GAP: the list's 100ms fade and scale (641668) and the checkbox's draw animation are not played; the field is not
//! a Tab stop of its own (it takes the focus by a press); the input's `min-width: min(12ch, 80%)` keeps its 12ch and
//! drops the 80% cap.

use crate::editor::{Editor, EditorEvent};
use crate::ui::settings::client_theme;
use crate::ui::{Root, color, editor_style, hsla, icon};
use dc_state::Id;
use gpui::{
    AnyElement, Context, Entity, Focusable as _, FontWeight, KeyDownEvent, ScrollHandle,
    SharedString, Subscription, Window, deferred, div, prelude::*, px,
};
use std::rc::Rc;

/// `select.OPTION_HEIGHT` of module 646514 (`--select-option-height`).
pub(in crate::ui) const OPTION_HEIGHT: f32 = 40.;
/// `maxOptionsVisible` of module 890497.
pub(in crate::ui) const MAX_VISIBLE: usize = 5;
/// The floating list's `offset` (module 561392).
const OFFSET: f32 = 4.;
/// PageUp and PageDown move ten rows (`eI` of module 873200).
const PAGE: usize = 10;

/// "Select..." (`SELECT_PLACEHOLDER`, string `A+pfVR` of module 980075).
const PLACEHOLDER: &str = "Select...";
/// "No items to show" (`LISTBOX_EMPTY_STATE`, string `db85vU`).
const EMPTY: &str = "No items to show";

/// One option: what the list shows and the tag says, and what sits before and after it in the list (the
/// `leading`/`trailing` of 44482). Tags carry no picture: 431527 draws nothing for an element as the icon.
pub(in crate::ui) struct ComboOption {
    pub id: Id,
    pub label: String,
    pub leading: Option<AnyElement>,
    pub trailing: Option<AnyElement>,
}

/// What the owner does with a new selection (`onSelectionChange`): the picked ids in option order.
pub(in crate::ui) type OnChange = Rc<dyn Fn(&mut Root, Vec<Id>, &mut Context<Root>)>;

/// A combobox to draw.
pub(in crate::ui) struct Spec {
    /// Tells this combobox from any other on screen.
    pub key: SharedString,
    pub options: Vec<ComboOption>,
    /// The picked ids, in option order.
    pub selected: Vec<Id>,
    pub required: bool,
    pub on_change: OnChange,
    /// `selectionMode: "single"` with `closeOnSelect` (the OAuth2 server select, `eV` of 610056): the chosen
    /// option's label stands in the field instead of tags, a pick replaces it and closes the list, and the chosen row
    /// carries a check instead of a checkbox.
    pub single: bool,
    /// The field's placeholder (`placeholder`), `"Select..."` otherwise.
    pub placeholder: Option<SharedString>,
}

/// The combobox that has the focus: its input, whether the list is open, the active row and the focused tag.
pub(in crate::ui) struct Focused {
    key: SharedString,
    query: Entity<Editor>,
    nav: Nav,
    tag: Option<usize>,
    /// The list's rows.
    scroll: ScrollHandle,
    /// The tags and the input (`comboBoxInputScroller_vWC4bk`).
    tags_scroll: ScrollHandle,
    /// Something was typed since the field took the focus. A single select opens with its chosen label in the input
    /// and every option listed; typing filters (react-aria's `menuTrigger` showing all items until input).
    typed: bool,
    _edits: Subscription,
    _blur: Subscription,
}

/// The open flag and the active row (`isOpen`, `activeDescendantIndex`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::ui) struct Nav {
    pub open: bool,
    pub active: Option<usize>,
}

/// A key the field answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum Key {
    Down,
    Up,
    PageDown,
    PageUp,
    Enter,
    Backspace,
    Escape,
    Home,
    End,
}

impl Key {
    fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "down" => Self::Down,
            "up" => Self::Up,
            "pagedown" => Self::PageDown,
            "pageup" => Self::PageUp,
            "enter" => Self::Enter,
            "backspace" => Self::Backspace,
            "escape" => Self::Escape,
            "home" => Self::Home,
            "end" => Self::End,
            _ => return None,
        })
    }
}

/// What a key did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum Outcome {
    /// Not the field's key: it goes on to the input or further up.
    Pass,
    /// The open flag or the active row changed.
    Moved,
    /// Enter on the active row (of the filtered options).
    Pick(usize),
    /// Backspace in an empty input moves the focus to the last tag.
    LastTag,
}

/// `eI` of module 873200 for a list of `count` filtered options, with the dismiss of the floating list (module
/// 561392: Escape closes it and does not bubble). The list does not wrap (`shouldFocusWrap` is unset).
pub(in crate::ui) fn navigate(
    nav: &mut Nav,
    key: Key,
    count: usize,
    alt: bool,
    query_empty: bool,
    has_tags: bool,
) -> Outcome {
    match key {
        Key::Down | Key::PageDown => {
            let step = if key == Key::PageDown { PAGE } else { 1 };
            if count == 0 {
                return Outcome::Pass;
            }
            let was_open = nav.open;
            nav.open = true;
            if alt || !was_open {
                return Outcome::Moved;
            }
            nav.active = Some(match nav.active {
                None => 0,
                Some(at) => (at + step).min(count - 1),
            });
            Outcome::Moved
        }
        Key::Up | Key::PageUp => {
            let step = if key == Key::PageUp { PAGE } else { 1 };
            if count == 0 {
                return Outcome::Pass;
            }
            nav.active = Some(match nav.active {
                None => 0,
                Some(at) => at.saturating_sub(step),
            });
            nav.open = true;
            Outcome::Moved
        }
        Key::Enter => {
            if !nav.open {
                if count == 0 {
                    return Outcome::Moved;
                }
                nav.open = true;
                return Outcome::Moved;
            }
            match nav.active {
                Some(at) if at < count => Outcome::Pick(at),
                _ => Outcome::Moved,
            }
        }
        Key::Backspace if query_empty && has_tags => Outcome::LastTag,
        Key::Backspace => Outcome::Pass,
        Key::Escape if nav.open => {
            nav.open = false;
            Outcome::Moved
        }
        Key::Escape => Outcome::Pass,
        Key::Home => {
            if count > 0 {
                nav.active = Some(0);
            }
            Outcome::Moved
        }
        Key::End => {
            if count > 0 {
                nav.active = Some(count - 1);
            }
            Outcome::Moved
        }
    }
}

/// `qH` of module 715022 in multiple mode: an option comes off when it is picked, on otherwise. The result keeps
/// `order` (the options' order), as the value 215764 hands in does.
pub(in crate::ui) fn toggled(order: &[Id], selected: &[Id], option: Id) -> Vec<Id> {
    let on = !selected.contains(&option);
    order
        .iter()
        .copied()
        .filter(|id| {
            if *id == option {
                on
            } else {
                selected.contains(id)
            }
        })
        .collect()
}

/// A press or Enter on an option (`Z` of 941030, Enter of `eI`): a required field keeps its last option; otherwise
/// the option toggles. `None` when nothing changes.
pub(in crate::ui) fn picked(
    order: &[Id],
    selected: &[Id],
    option: Id,
    required: bool,
) -> Option<Vec<Id>> {
    if required && selected == [option] {
        return None;
    }
    Some(toggled(order, selected, option))
}

/// A tag's remove (`eh` of 873200), refused by `handleSelectionChange` when it would leave a required field empty.
pub(in crate::ui) fn removed(selected: &[Id], option: Id, required: bool) -> Option<Vec<Id>> {
    let next: Vec<Id> = selected.iter().copied().filter(|id| *id != option).collect();
    if required && next.is_empty() {
        return None;
    }
    Some(next)
}

/// The `onChange` of the onboarding questions (`el` of 215764, `np` of 624186): the first newly picked option is
/// selected; with none, every answered option missing from `next` is deselected.
pub(in crate::ui) fn changes(answered: &[Id], next: &[Id]) -> Vec<(Id, bool)> {
    if let Some(added) = next.iter().find(|id| !answered.contains(id)) {
        return vec![(*added, true)];
    }
    answered
        .iter()
        .filter(|id| !next.contains(id))
        .map(|id| (*id, false))
        .collect()
}

/// The options a query leaves: all of them, in order, for an empty query, otherwise match-sorter on the label
/// (`l.Ht(e, b, {keys: ["label"]})` of 873200).
pub(in crate::ui) fn filtered(labels: &[&str], query: &str) -> Vec<usize> {
    if query.is_empty() {
        return (0..labels.len()).collect();
    }
    dc_state::autocomplete::match_sort(labels, query)
}

/// Where the focus goes when a focused tag is removed: the tag that takes its place, the one before it when it was
/// the last, or the input (`None`) when no tag is left.
pub(in crate::ui) fn tag_after_removal(at: usize, remaining: usize) -> Option<usize> {
    (remaining > 0).then(|| at.min(remaining - 1))
}

/// "No results for ‘{query}’" (`LISTBOX_EMPTY_STATE_WITH_QUERY`, string `bPKiId`) or "No items to show".
pub(in crate::ui) fn empty_text(query: &str) -> String {
    if query.is_empty() {
        dc_intl::tr(EMPTY).to_owned()
    } else {
        format!("No results for \u{2018}{query}\u{2019}")
    }
}

/// The list's height for `count` rows (the inline `height` of 941030 plus the listbox's padding and the border).
pub(in crate::ui) fn list_height(count: usize) -> f32 {
    let rows = if count == 0 {
        // `emptyState_Wsl0sI`: 40 at least; the text line plus 8 each side is no taller.
        40.
    } else {
        count.min(MAX_VISIBLE) as f32 * OPTION_HEIGHT
    };
    rows + 8. + 2.
}

/// The data a key or a press needs, taken when the field draws.
#[derive(Clone)]
struct Model {
    key: SharedString,
    order: Rc<Vec<Id>>,
    labels: Rc<Vec<String>>,
    selected: Rc<Vec<Id>>,
    required: bool,
    on_change: OnChange,
    single: bool,
}

impl Model {
    /// The options the list shows: a single select lists them all until something is typed over its chosen label.
    fn shown(&self, query: &str, typed: bool) -> Vec<usize> {
        let labels: Vec<&str> = self.labels.iter().map(String::as_str).collect();
        filtered(&labels, if self.single && !typed { "" } else { query })
    }

    /// What a pick of `option` makes the selection.
    fn pick(&self, option: Id) -> Option<Vec<Id>> {
        if self.single {
            picked_single(&self.selected, option, self.required)
        } else {
            picked(&self.order, &self.selected, option, self.required)
        }
    }

    /// The chosen option's label, the text a single select shows and opens with.
    fn chosen_label(&self) -> Option<String> {
        let chosen = self.selected.first()?;
        let at = self.order.iter().position(|id| id == chosen)?;
        self.labels.get(at).cloned()
    }
}

/// A pick in a single select (`qH` of 715022 in single mode): the option replaces the selection; picking the chosen
/// option again leaves a required field as it is and clears an optional one.
pub(in crate::ui) fn picked_single(selected: &[Id], option: Id, required: bool) -> Option<Vec<Id>> {
    if selected == [option] {
        return (!required).then(Vec::new);
    }
    Some(vec![option])
}

impl Root {
    fn combobox_focused(&self, key: &str) -> Option<&Focused> {
        self.combobox.as_ref().filter(|focused| focused.key == key)
    }

    /// The field takes the focus: a fresh input, focused (`eA`/`e_` of 873200), and the list opens.
    pub(in crate::ui) fn combobox_focus(
        &mut self,
        key: &SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.combobox_focused(key).is_none() {
            let editor = cx.new(|cx| {
                let mut style = editor_style();
                style.size = 16.;
                style.line_height = 20.;
                style.text = "--input-text-default".into();
                style.caret = "--input-text-default".into();
                style.placeholder = "--input-placeholder-text-default".into();
                let mut editor = Editor::new(style, cx);
                editor.set_single_line(true);
                editor.set_reports_all_edits(true);
                editor
            });
            // Typing (`ep`): the query changes, the list opens and no row is active.
            let edits = cx.subscribe(&editor, |this, _, event: &EditorEvent, cx| {
                if matches!(event, EditorEvent::Edited)
                    && let Some(focused) = this.combobox.as_mut()
                {
                    focused.nav.open = true;
                    focused.nav.active = None;
                    focused.tag = None;
                    focused.typed = true;
                    focused.scroll.set_offset(gpui::point(px(0.), px(0.)));
                    cx.notify();
                }
            });
            // The input loses the focus (`eE`): the list closes and the query goes.
            let handle = editor.read(cx).focus_handle(cx);
            let blurred = key.clone();
            let blur = cx.on_blur(&handle, window, move |this, _, cx| {
                this.combobox_blur(&blurred, cx);
            });
            self.combobox = Some(Focused {
                key: key.clone(),
                query: editor,
                nav: Nav::default(),
                tag: None,
                scroll: ScrollHandle::new(),
                tags_scroll: ScrollHandle::new(),
                typed: false,
                _edits: edits,
                _blur: blur,
            });
        }
        if let Some(focused) = self.combobox.as_mut() {
            focused.nav.open = true;
            focused.tag = None;
            window.focus(&focused.query.read(cx).focus_handle(cx), cx);
        }
        cx.notify();
    }

    /// A press on the field: it takes the focus and its list opens. A single select starts with its chosen label in
    /// the input, every option still listed.
    fn combobox_open(&mut self, model: &Model, window: &mut Window, cx: &mut Context<Self>) {
        let fresh = self.combobox_focused(&model.key).is_none();
        self.combobox_focus(&model.key, window, cx);
        if fresh
            && model.single
            && let Some(label) = model.chosen_label()
            && let Some(focused) = self.combobox.as_mut()
        {
            focused
                .query
                .update(cx, |editor, _| editor.set_text(&label));
            focused.typed = false;
        }
    }

    /// A press outside the field and its list (`eE` of 873200 and the dismiss of 561392): the list closes and the
    /// query goes (`k("", "")` once a collapsible multi select closes).
    fn combobox_blur(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.combobox_focused(key).is_some() {
            self.combobox = None;
            cx.notify();
        }
    }

    /// A new selection goes to the owner; the query stays (collapsible) and the list stays open (`closeOnSelect`).
    /// The input then scrolls into view beside the tags (the effect on `selectedOptions` in `a3` of 873200).
    fn combobox_apply(&mut self, model: &Model, next: Option<Vec<Id>>, cx: &mut Context<Self>) {
        if model.single {
            // `closeOnSelect`: the list closes and the field shows the chosen label again.
            if let Some(next) = next {
                (model.on_change)(self, next, cx);
            }
            self.combobox_blur(&model.key, cx);
            cx.notify();
            return;
        }
        if let Some(next) = next {
            let input = next.len();
            (model.on_change)(self, next, cx);
            if let Some(focused) = self.combobox.as_ref().filter(|f| f.key == model.key)
                && input > 0
            {
                focused.tags_scroll.scroll_to_item(input);
            }
        }
        cx.notify();
    }

    /// Escape on an open list (the dismiss of module 561392), before anything under it takes the key.
    pub(in crate::ui) fn close_combobox_list(&mut self) -> bool {
        match self.combobox.as_mut() {
            Some(focused) if focused.nav.open => {
                focused.nav.open = false;
                true
            }
            _ => false,
        }
    }

    /// The combobox goes when the screen it was on goes.
    pub(in crate::ui) fn drop_combobox(&mut self) {
        self.combobox = None;
    }

    fn combobox_key(&mut self, model: &Model, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(focused) = self.combobox.as_mut().filter(|f| f.key == model.key) else {
            return;
        };
        let name = event.keystroke.key.as_str();
        // A focused tag (react-aria's tag group): the arrows move along the tags, Backspace and Delete remove it.
        if let Some(at) = focused.tag {
            match name {
                "left" => focused.tag = Some(at.saturating_sub(1)),
                "right" => {
                    focused.tag = Some((at + 1).min(model.selected.len().saturating_sub(1)));
                }
                "backspace" | "delete" => {
                    let Some(&option) = model.selected.get(at) else {
                        return;
                    };
                    let next = removed(&model.selected, option, model.required);
                    if let Some(next) = next.as_ref() {
                        focused.tag = tag_after_removal(at, next.len());
                    }
                    cx.stop_propagation();
                    self.combobox_apply(model, next, cx);
                    return;
                }
                _ => {
                    focused.tag = None;
                    cx.notify();
                    return;
                }
            }
            cx.stop_propagation();
            cx.notify();
            return;
        }
        let Some(key) = Key::parse(name) else {
            return;
        };
        let query = focused.query.read(cx).text().to_owned();
        let shown = model.shown(&query, focused.typed);
        let outcome = navigate(
            &mut focused.nav,
            key,
            shown.len(),
            event.keystroke.modifiers.alt,
            query.is_empty(),
            !model.selected.is_empty(),
        );
        match outcome {
            Outcome::Pass => return,
            Outcome::Moved => {
                if let Some(active) = focused.nav.active {
                    focused.scroll.scroll_to_item(active);
                }
                cx.notify();
            }
            Outcome::LastTag => {
                focused.tag = Some(model.selected.len() - 1);
                cx.notify();
            }
            Outcome::Pick(row) => {
                let option = model.order[shown[row]];
                let next = model.pick(option);
                self.combobox_apply(model, next, cx);
            }
        }
        cx.stop_propagation();
    }

    /// The combobox of `spec`.
    pub(in crate::ui) fn combobox(&self, spec: Spec, cx: &mut Context<Self>) -> AnyElement {
        let Spec {
            key,
            options,
            selected,
            required,
            on_change,
            single,
            placeholder,
        } = spec;
        let model = Model {
            key: key.clone(),
            order: Rc::new(options.iter().map(|option| option.id).collect()),
            labels: Rc::new(options.iter().map(|option| option.label.clone()).collect()),
            selected: Rc::new(selected.clone()),
            required,
            on_change,
            single,
        };
        let placeholder = placeholder.unwrap_or_else(|| dc_intl::tr(PLACEHOLDER).into());
        let chosen_label = single.then(|| model.chosen_label()).flatten();
        let focused = self.combobox_focused(&key);
        let open = focused.is_some_and(|focused| focused.nav.open);
        let query = focused
            .map(|focused| focused.query.read(cx).text().to_owned())
            .unwrap_or_default();
        let has_tags = !single && !selected.is_empty();
        let typed = focused.is_some_and(|focused| focused.typed);
        let field_key = SharedString::from(format!("{key}/field"));
        let list_key = SharedString::from(format!("{key}/list"));

        let tagged: &[Id] = if single { &[] } else { &selected };
        let tags = tagged.iter().enumerate().filter_map(|(at, id)| {
            let option = options.iter().find(|option| option.id == *id)?;
            let ring = focused.is_some_and(|focused| focused.tag == Some(at));
            let id = *id;
            let model = model.clone();
            Some(
                div()
                    .relative()
                    .flex_none()
                    .max_w_full()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .min_h(px(30.))
                    .py(px(4.))
                    .pl(px(8.))
                    .pr(px(4.))
                    .rounded(px(4.))
                    .border_1()
                    .border_color(color("--control-secondary-border-default"))
                    .bg(color("--control-secondary-background-default"))
                    .text_color(color("--control-secondary-text-default"))
                    .text_size(px(14.))
                    .line_height(px(18.))
                    .child(
                        div()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(option.label.clone()),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("{key}/remove/{id}")))
                            .flex_none()
                            .size(px(20.))
                            .rounded(px(4.))
                            .border_1()
                            .border_color(gpui::transparent_black())
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|style| {
                                style
                                    .bg(color("--control-icon-only-background-hover"))
                                    .border_color(color("--control-icon-only-border-hover"))
                            })
                            .child(icon("x_small", 16., "--icon-default"))
                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation()
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                let next = removed(&model.selected, id, model.required);
                                this.combobox_apply(&model, next, cx);
                            })),
                    )
                    // `[data-focus-visible]`: 1px `--border-focus`, 1px out.
                    .when(ring, |tag| {
                        tag.child(
                            div()
                                .absolute()
                                .top(px(-3.))
                                .left(px(-3.))
                                .right(px(-3.))
                                .bottom(px(-3.))
                                .rounded(px(6.))
                                .border_1()
                                .border_color(color("--border-focus")),
                        )
                    })
                    .into_any_element(),
            )
        });

        // The input, or its place while the field does not have the focus.
        let input_height = if has_tags { 30. } else { 38. };
        let input = div()
            .flex_1()
            .min_h(px(input_height))
            .pl(px(if has_tags { 8. } else { 12. }))
            .pr(px(8.))
            .flex()
            .flex_col()
            .justify_center()
            .text_size(px(16.))
            .line_height(px(20.))
            .child(match focused {
                Some(focused) => div()
                    .relative()
                    .child(focused.query.clone())
                    .when(query.is_empty() && !has_tags, |row| {
                        row.child(
                            div()
                                .absolute()
                                .top_0()
                                .left_0()
                                .whitespace_nowrap()
                                .text_color(color("--input-placeholder-text-default"))
                                .child(placeholder.clone()),
                        )
                    })
                    .into_any_element(),
                // A single select shows its chosen label; with nothing chosen, the placeholder.
                None => match chosen_label {
                    Some(label) => div()
                        .h(px(20.))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_color(color("--input-text-default"))
                        .child(label)
                        .into_any_element(),
                    None => div()
                        .h(px(20.))
                        .whitespace_nowrap()
                        .text_color(color("--input-placeholder-text-default"))
                        .when(!has_tags, |row| row.child(placeholder.clone()))
                        .into_any_element(),
                },
            })
            // `min-width: 12ch`: twelve zeros set the narrowest the input gets.
            .child(
                div()
                    .h(px(0.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child("000000000000"),
            );

        let chevron = icon("settings_select_chevron", 20., "--icon-strong").when(open, |this| {
            this.with_transformation(gpui::Transformation::rotate(gpui::percentage(0.5)))
        });
        let toggle_model = model.clone();
        let open_model = model.clone();
        let key_model = model.clone();
        let out_key = key.clone();
        let anchors = self.tip_anchors.clone();
        let (field_out, list_out) = (field_key.clone(), list_key.clone());
        let field = div()
            .id(field_key.clone())
            .relative()
            .w_full()
            .min_h(px(OPTION_HEIGHT))
            .flex()
            .items_stretch()
            .rounded(px(8.))
            .border_1()
            .border_color(color(if focused.is_some() {
                "--input-border-active"
            } else {
                "--input-border-default"
            }))
            .when(focused.is_none(), |field| {
                field.hover(|style| style.border_color(color("--input-border-hover")))
            })
            .bg(color("--input-background-default"))
            .child(self.anchor_probe(field_key.clone()))
            .capture_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                this.combobox_key(&key_model, event, cx);
            }))
            .on_mouse_down_out(cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                let anchors = anchors.borrow();
                let inside = [&field_out, &list_out].into_iter().any(|key| {
                    anchors
                        .get(key)
                        .is_some_and(|bounds| bounds.contains(&event.position))
                });
                drop(anchors);
                if !inside {
                    this.combobox_blur(&out_key, cx);
                }
            }))
            // `comboBoxInputScroller_vWC4bk`: a press anywhere on it opens the list and focuses the input.
            .child(
                div()
                    .id(SharedString::from(format!("{key}/scroller")))
                    .flex_1()
                    .min_w(px(0.))
                    .overflow_x_scroll()
                    .when_some(focused, |scroller, focused| {
                        scroller.track_scroll(&focused.tags_scroll)
                    })
                    .cursor_text()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.combobox_open(&open_model, window, cx);
                    }))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .when(has_tags, |row| row.p(px(4.)))
                    .children(tags)
                    .child(input),
            )
            .child(
                div()
                    .id(SharedString::from(format!("{key}/chevron")))
                    .flex_none()
                    .w(px(36.))
                    .pr(px(4.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .child(chevron)
                    // `ed`: an open list closes; a closed one opens with the input focused.
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let shut = this
                            .combobox
                            .as_mut()
                            .filter(|focused| focused.key == toggle_model.key && focused.nav.open)
                            .map(|focused| focused.nav.open = false)
                            .is_some();
                        if shut {
                            cx.notify();
                        } else {
                            this.combobox_open(&toggle_model, window, cx);
                        }
                    })),
            )
            // `isFocused_vWC4bk`: the 2px ring is the border and 1px inside it.
            .when(focused.is_some(), |field| {
                field.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .rounded(px(7.))
                        .border_1()
                        .border_color(color("--input-border-active")),
                )
            });

        let list = focused.filter(|focused| focused.nav.open).map(|focused| {
            let shown = model.shown(&query, typed);
            let active = focused.nav.active.filter(|at| *at < shown.len());
            let mut options: Vec<Option<ComboOption>> = options.into_iter().map(Some).collect();
            let rows: Vec<AnyElement> = shown
                .iter()
                .enumerate()
                .filter_map(|(row, &index)| {
                    let option = options[index].take()?;
                    let checked = selected.contains(&option.id);
                    let id = option.id;
                    let model = model.clone();
                    Some(
                        div()
                            .id(SharedString::from(format!("{key}/option/{id}")))
                            .flex_none()
                            .flex()
                            .items_stretch()
                            .rounded(px(4.))
                            .cursor_pointer()
                            .text_color(color("--text-strong"))
                            .when(active == Some(row), |row| {
                                row.bg(color("--background-mod-normal"))
                            })
                            .hover(|style| style.bg(color("--background-mod-normal")))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .min_h(px(OPTION_HEIGHT))
                                    .pt(px(3.))
                                    .pb(px(3.))
                                    .pl(px(8.))
                                    .pr(px(4.))
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .children(option.leading.map(|leading| {
                                        div()
                                            .flex_none()
                                            .size(px(32.))
                                            .ml(px(-8.))
                                            .p(px(4.))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(leading)
                                    }))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w(px(0.))
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .text_size(px(16.))
                                            .line_height(px(20.))
                                            .child(option.label),
                                    )
                                    .children(option.trailing.map(|trailing| {
                                        div()
                                            .flex_none()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(trailing)
                                    })),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .min_w(px(24.))
                                    .py(px(4.))
                                    .px(px(4.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    // A single select checks its chosen row (`select_check`, as the design
                                    // system's select draws it); a multiple one shows each row's checkbox.
                                    .map(|cell| {
                                        if !single {
                                            cell.child(checkbox(checked))
                                        } else if checked {
                                            cell.child(icon("select_check", 20., "--text-strong"))
                                        } else {
                                            cell
                                        }
                                    }),
                            )
                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation()
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let next = model.pick(id);
                                this.combobox_apply(&model, next, cx);
                            }))
                            .into_any_element(),
                    )
                })
                .collect();
            // `flip` of the floating list: over the field when it does not fit under it and there is more room above.
            let height = list_height(rows.len());
            let anchor = self.tip_anchors.borrow().get(&field_key).copied();
            let flip_up = anchor.is_some_and(|bounds| {
                let below = self.viewport.1 - f32::from(bounds.bottom()) - OFFSET;
                let above = f32::from(bounds.top()) - OFFSET;
                below < height && above > below
            });
            let body = if rows.is_empty() {
                div()
                    .min_h(px(40.))
                    .p(px(8.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(16.))
                    .line_height(px(20.))
                    .font_weight(FontWeight(500.))
                    .italic()
                    .text_color(color("--text-muted"))
                    .child(empty_text(&query))
                    .into_any_element()
            } else {
                div()
                    .id(SharedString::from(format!("{key}/rows")))
                    .h(px(rows.len().min(MAX_VISIBLE) as f32 * OPTION_HEIGHT))
                    .overflow_y_scroll()
                    .track_scroll(&focused.scroll)
                    .flex()
                    .flex_col()
                    .children(rows)
                    .into_any_element()
            };
            let list = deferred(
                div()
                    .id(list_key.clone())
                    .occlude()
                    .absolute()
                    .left_0()
                    .w_full()
                    .map(|list| {
                        if flip_up {
                            list.bottom(px(0.))
                        } else {
                            list.top(px(0.))
                        }
                    })
                    .child(self.anchor_probe(list_key.clone()))
                    .p(px(4.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .bg(client_theme::solid("--background-surface-higher"))
                    .shadow(vec![gpui::BoxShadow {
                        color: hsla("--opacity-black-16"),
                        offset: gpui::point(px(0.), px(2.)),
                        blur_radius: px(8.),
                        spread_radius: px(0.),
                        inset: false,
                    }])
                    .child(body),
            )
            .with_priority(1);
            // The list hangs off a zero-height box 4 under (or over) the field (`offset` of 561392).
            div()
                .absolute()
                .left_0()
                .right_0()
                .h(px(0.))
                .map(|anchor| {
                    if flip_up {
                        anchor.top(px(-OFFSET))
                    } else {
                        anchor.bottom(px(-OFFSET))
                    }
                })
                .child(list)
        });

        div()
            .relative()
            .w_full()
            .flex()
            .flex_col()
            .child(field)
            .children(list)
            .into_any_element()
    }
}

/// `checkboxIndicator_vTUVyc` shown for display only (658675 `P`, usage variant indicator): 20px, radius 4, the
/// CheckmarkSmallBold filling it in `--checkbox-icon-active` when checked.
fn checkbox(checked: bool) -> gpui::Div {
    div()
        .flex_none()
        .size(px(20.))
        .rounded(px(4.))
        .border_1()
        .border_color(color(if checked {
            "--checkbox-border-selected-default"
        } else {
            "--checkbox-border-default"
        }))
        .bg(color(if checked {
            "--checkbox-background-selected-default"
        } else {
            "--checkbox-background-default"
        }))
        .flex()
        .items_center()
        .justify_center()
        .when(checked, |this| {
            this.child(icon("checkbox_check", 18., "--checkbox-icon-active"))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The single selection of the OAuth2 server select: a pick replaces the choice, the chosen option again keeps a
    /// required choice, and the list shows every option until something is typed over the chosen label.
    #[test]
    fn a_single_select_replaces_its_choice_and_lists_all_until_typed() {
        assert_eq!(picked_single(&[1], 2, true), Some(vec![2]));
        assert_eq!(picked_single(&[], 2, true), Some(vec![2]));
        assert_eq!(picked_single(&[2], 2, true), None);
        assert_eq!(picked_single(&[2], 2, false), Some(Vec::new()));
        let model = Model {
            key: "s".into(),
            order: Rc::new(vec![1, 2, 3]),
            labels: Rc::new(vec!["Alpha".into(), "Beta".into(), "Gamma".into()]),
            selected: Rc::new(vec![2]),
            required: true,
            on_change: Rc::new(|_, _, _| {}),
            single: true,
        };
        assert_eq!(model.chosen_label().as_deref(), Some("Beta"));
        // Opened with "Beta" in the input: all listed; typed, filtered.
        assert_eq!(model.shown("Beta", false), vec![0, 1, 2]);
        assert_eq!(model.shown("Gam", true), vec![2]);
        assert_eq!(model.pick(3), Some(vec![3]));
    }

    #[test]
    fn the_toggle_follows_715022() {
        let order = [1, 2, 3];
        assert_eq!(toggled(&order, &[], 2), vec![2]);
        assert_eq!(toggled(&order, &[3], 1), vec![1, 3]);
        assert_eq!(toggled(&order, &[1, 3], 3), vec![1]);
        // A required field keeps its last option; others may empty.
        assert_eq!(picked(&order, &[2], 2, true), None);
        assert_eq!(picked(&order, &[2], 2, false), Some(vec![]));
        assert_eq!(picked(&order, &[1, 2], 2, true), Some(vec![1]));
        assert_eq!(removed(&[2], 2, true), None);
        assert_eq!(removed(&[1, 2], 1, true), Some(vec![2]));
        assert_eq!(removed(&[2], 2, false), Some(vec![]));
    }

    #[test]
    fn the_answers_follow_215764() {
        // A new option is selected alone, even when another went at the same time.
        assert_eq!(changes(&[1], &[1, 2]), vec![(2, true)]);
        assert_eq!(changes(&[1], &[2]), vec![(2, true)]);
        // Otherwise every missing answer is deselected.
        assert_eq!(changes(&[1, 2, 3], &[2]), vec![(1, false), (3, false)]);
        assert_eq!(changes(&[1], &[1]), vec![]);
    }

    #[test]
    fn the_keys_follow_873200() {
        let mut nav = Nav::default();
        // Down on a closed list only opens it; then it walks down without wrapping.
        assert_eq!(navigate(&mut nav, Key::Down, 3, false, true, false), Outcome::Moved);
        assert_eq!(nav, Nav { open: true, active: None });
        navigate(&mut nav, Key::Down, 3, false, true, false);
        assert_eq!(nav.active, Some(0));
        navigate(&mut nav, Key::PageDown, 3, false, true, false);
        assert_eq!(nav.active, Some(2));
        navigate(&mut nav, Key::Down, 3, false, true, false);
        assert_eq!(nav.active, Some(2));
        navigate(&mut nav, Key::PageUp, 3, false, true, false);
        assert_eq!(nav.active, Some(0));
        navigate(&mut nav, Key::End, 3, false, true, false);
        assert_eq!(nav.active, Some(2));
        navigate(&mut nav, Key::Home, 3, false, true, false);
        assert_eq!(nav.active, Some(0));
        assert_eq!(navigate(&mut nav, Key::Enter, 3, false, true, false), Outcome::Pick(0));
        // Alt+Down opens without moving.
        let mut nav = Nav { open: true, active: Some(1) };
        navigate(&mut nav, Key::Down, 3, true, true, false);
        assert_eq!(nav.active, Some(1));
        // Up opens a closed list and starts at the top.
        let mut nav = Nav::default();
        navigate(&mut nav, Key::Up, 3, false, true, false);
        assert_eq!(nav, Nav { open: true, active: Some(0) });
        // Enter on a closed list opens it; with nothing to show, arrows do nothing.
        let mut nav = Nav::default();
        assert_eq!(navigate(&mut nav, Key::Down, 0, false, true, false), Outcome::Pass);
        assert!(!nav.open);
        navigate(&mut nav, Key::Enter, 2, false, true, false);
        assert!(nav.open);
        assert_eq!(navigate(&mut nav, Key::Enter, 2, false, true, false), Outcome::Moved);
        // Backspace in an empty input goes to the last tag; Escape closes an open list, then passes.
        assert_eq!(navigate(&mut nav, Key::Backspace, 2, false, true, true), Outcome::LastTag);
        assert_eq!(navigate(&mut nav, Key::Backspace, 2, false, false, true), Outcome::Pass);
        assert_eq!(navigate(&mut nav, Key::Escape, 2, false, true, true), Outcome::Moved);
        assert!(!nav.open);
        assert_eq!(navigate(&mut nav, Key::Escape, 2, false, true, true), Outcome::Pass);
    }

    #[test]
    fn the_query_filters_by_label() {
        let labels = ["Gaming", "Art", "Music", "Game dev"];
        assert_eq!(filtered(&labels, ""), vec![0, 1, 2, 3]);
        assert_eq!(filtered(&labels, "gam"), vec![3, 0]);
        assert!(filtered(&labels, "zzz").is_empty());
        assert_eq!(empty_text("zzz"), "No results for \u{2018}zzz\u{2019}");
    }

    #[test]
    fn the_focus_after_a_removed_tag() {
        assert_eq!(tag_after_removal(1, 3), Some(1));
        assert_eq!(tag_after_removal(2, 2), Some(1));
        assert_eq!(tag_after_removal(0, 0), None);
    }

    #[test]
    fn the_list_shows_five_rows() {
        assert_eq!(list_height(2), 2. * 40. + 10.);
        assert_eq!(list_height(9), 5. * 40. + 10.);
        assert_eq!(list_height(0), 50.);
    }
}
