//! A guild can have both usable and locked emoji. Module 484333 keeps the usable
//! items first after sorting and previews three rows of a locked guild.
use super::{CELL, Item, Picker, Root, Row, Section, SectionIcon, Target, rows_of};
use crate::ui::tooltip::{Body, Side, Tip};
use crate::ui::{color, icon};
use gpui::{AnyElement, Context, ListOffset, Pixels, SharedString, div, prelude::*, px};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Availability {
    #[default]
    Available,
    LockedFrom(usize),
    Preview {
        expanded: bool,
    },
}

impl Target {
    pub(super) fn checks_locks(self) -> bool {
        matches!(
            self,
            Self::Composer
                | Self::ForwardNote
                | Self::Field
                | Self::InventoryReply(_)
                | Self::Reaction { .. }
                | Self::StatusEmoji
        )
    }
}

impl Section {
    pub(super) fn partition(&mut self, locked: impl Fn(&Item) -> bool, preview: bool) {
        let mut first_locked = self.items.len();
        let mut mixed = false;
        for item in &self.items {
            if locked(item) {
                first_locked -= 1;
            } else if first_locked != self.items.len() {
                mixed = true;
            }
        }
        if mixed {
            self.items.sort_by_cached_key(locked);
        }
        self.availability = if first_locked == self.items.len() {
            Availability::Available
        } else if preview && first_locked == 0 && matches!(self.icon, SectionIcon::Guild(_)) {
            Availability::Preview { expanded: false }
        } else {
            Availability::LockedFrom(first_locked)
        };
    }

    pub(super) fn locked(&self, index: usize) -> bool {
        match self.availability {
            Availability::Available => false,
            Availability::LockedFrom(start) => index >= start,
            Availability::Preview { .. } => true,
        }
    }

    /// The final cell is reserved for View all / View less only when needed.
    pub(super) fn preview_expanded(&self, columns: usize) -> Option<bool> {
        match self.availability {
            Availability::Preview { expanded } if self.items.len() > columns * 3 => Some(expanded),
            _ => None,
        }
    }

    pub(super) fn visible_items(&self, columns: usize) -> &[Item] {
        if self.preview_expanded(columns) == Some(false) {
            &self.items[..columns * 3 - 1]
        } else {
            &self.items
        }
    }

    pub(super) fn grid_len(&self, columns: usize) -> usize {
        self.visible_items(columns).len() + usize::from(self.preview_expanded(columns).is_some())
    }
}

/// Keep the same category under the pointer when a favorite adds or removes
/// a heading above it. The item offset also survives a change in column count.
pub(super) struct Anchor {
    top: (String, Option<usize>, Pixels),
    hover: Option<(String, usize)>,
}

impl Picker {
    pub(super) fn anchor_in_grid(&self) -> Option<Anchor> {
        let offset = self.list.logical_scroll_top();
        let (section, item) = match *self.rows.get(offset.item_ix)? {
            Row::Heading(section) => (section, None),
            Row::Cells { section, start, .. } => (section, Some(start)),
        };
        let hover = self
            .hovered
            .and_then(|(index, item)| self.sections.get(index).map(|s| (s.key.clone(), item)));
        Some(Anchor {
            top: (
                self.sections[section].key.clone(),
                item,
                offset.offset_in_item,
            ),
            hover,
        })
    }

    pub(super) fn restore_grid(&mut self, anchor: Option<Anchor>) {
        let Some(Anchor {
            top: (key, item, offset_in_item),
            hover,
        }) = anchor
        else {
            return;
        };
        if let Some(section) = self.sections.iter().position(|s| s.key == key) {
            let len = self.sections[section].grid_len(self.columns);
            let item = item.map(|i| i.min(len.saturating_sub(1)));
            if let Some(item_ix) = self.rows.iter().position(|row| match *row {
                Row::Heading(i) => section == i && item.is_none(),
                Row::Cells {
                    section: i, start, ..
                } => {
                    section == i
                        && item.is_some_and(|item| (start..start + self.columns).contains(&item))
                }
            }) {
                self.list.scroll_to(ListOffset {
                    item_ix,
                    offset_in_item,
                });
            }
        }
        if let Some((key, index)) = hover
            && let Some(section) = self.sections.iter().position(|s| s.key == key)
            && !self.collapsed.contains(&key)
            && let Some(last) = self.sections[section].grid_len(self.columns).checked_sub(1)
        {
            self.hovered = Some((section, index.min(last)));
        }
    }

    pub(super) fn toggle_preview(&mut self, section: usize) {
        let Some(entry) = self.sections.get_mut(section) else {
            return;
        };
        let Some(expanded) = entry.preview_expanded(self.columns) else {
            return;
        };
        let first_hidden = self.columns * 3 - 1;
        let top = self.list.logical_scroll_top();
        entry.availability = Availability::Preview {
            expanded: !expanded,
        };
        self.all[section].availability = entry.availability;
        self.rows = rows_of(&self.sections, &self.collapsed, true, self.columns);
        self.list.reset(self.rows.len());
        if expanded {
            self.show_section(section);
        } else {
            self.list.scroll_to(top);
            self.hovered = Some((section, first_hidden));
        }
    }

    pub(super) fn highlighted_preview(&self) -> Option<(usize, bool)> {
        let (index, item) = self.hovered?;
        let section = self.sections.get(index)?;
        let expanded = section.preview_expanded(self.columns)?;
        (item == section.visible_items(self.columns).len()).then_some((index, expanded))
    }
}

pub(super) fn preview_label(expanded: bool) -> &'static str {
    dc_intl::t(if expanded { "/K2RDH" } else { "NZI2Zk" })
}

impl Root {
    pub(super) fn picker_preview_button(
        &self,
        section: usize,
        index: usize,
        expanded: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let position = (section, index);
        let selected = self
            .picker
            .as_ref()
            .is_some_and(|p| p.hovered == Some(position));
        let button = div()
            .id(SharedString::from(format!("picker-preview-{section}")))
            .debug_selector(|| "picker-preview".into())
            .size(px(CELL))
            .rounded(px(4.))
            .cursor_pointer()
            .flex()
            .items_center()
            .justify_center()
            .when(selected, |s| {
                s.bg(color("--interactive-background-selected"))
            })
            .on_hover(cx.listener(move |this, inside: &bool, _, cx| {
                if *inside && let Some(picker) = this.picker.as_mut() {
                    picker.hovered = Some(position);
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(picker) = this.picker.as_mut() {
                    picker.toggle_preview(section);
                    cx.notify();
                }
            }))
            .child(icon(
                if expanded {
                    "clips_chevron_up"
                } else {
                    "clips_chevron_down"
                },
                24.,
                "--interactive-text-default",
            ));
        self.with_tip(
            SharedString::from(format!("picker-preview-tip-{section}")),
            Tip::body(Body::Text(preview_label(expanded).into()), Side::Top),
            button,
            cx,
        )
        .into_any_element()
    }
}
