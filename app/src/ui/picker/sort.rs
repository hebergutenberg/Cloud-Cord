//! The picker's local sort preference (modules 728655, 580055, 773506).
//! Only the cells inside each eligible section move. Search and Top Emoji have their own ranking.
use super::{Item, Root, Section, Target};
use crate::ui::context_menu::{Act, Entry, Row, Target as Menu};
use crate::ui::tooltip::{Body, Side, Tip};
use crate::ui::{color, icon};
use dc_state::frecency::Frecency;
use gpui::{AnyElement, Context, Window, div, point, prelude::*, px};
use std::cmp::Reverse;
use std::collections::HashMap;

const KEY: &str = "emojiPickerSortOrder";

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(in crate::ui) enum PickerSort {
    #[default]
    Default,
    Newest,
    Frequent,
    Recent,
    Alphabetical,
}

impl PickerSort {
    pub(super) fn stored() -> Self {
        crate::storage::get(KEY)
            .and_then(|value| serde_json::from_value(value).ok())
            .unwrap_or_default()
    }

    fn menu(self) -> Vec<Entry> {
        [
            (Self::Default, "bBvAEH"),
            (Self::Newest, "CbaapP"),
            (Self::Frequent, "5TvaSm"),
            (Self::Recent, "SCsC5m"),
            (Self::Alphabetical, "m8xsti"),
        ]
        .into_iter()
        .map(|(sort, label)| {
            Entry::Row(Row::new(Act::SortEmoji(sort), dc_intl::t(label)).radio(self == sort))
        })
        .collect()
    }

    pub(super) fn apply(self, sections: &mut [Section], history: impl FnOnce() -> Frecency) {
        if self == Self::Default {
            return;
        }
        let mut scores = HashMap::new();
        if matches!(self, Self::Frequent | Self::Recent) {
            for (key, usage) in history().usage() {
                let score = if self == Self::Frequent {
                    u64::from(usage.total_uses)
                } else {
                    usage.recent_uses.iter().copied().max().unwrap_or_default()
                };
                scores.insert(key.clone(), score);
            }
        }
        for section in sections {
            if matches!(section.key.as_str(), "top_guild_emoji" | "search") {
                continue;
            }
            match self {
                Self::Default => {}
                Self::Newest => section.items.sort_by_key(|item| {
                    Reverse(match item {
                        Item::Custom { id, .. } => *id,
                        Item::Unicode(_) => 0,
                    })
                }),
                Self::Frequent | Self::Recent => section.items.sort_by_cached_key(|item| {
                    Reverse(
                        scores
                            .get(&super::item_favorite_key(item))
                            .copied()
                            .unwrap_or_default(),
                    )
                }),
                Self::Alphabetical => section
                    .items
                    .sort_by_cached_key(|item| item.name().to_lowercase()),
            }
        }
    }
}

impl Root {
    pub(in crate::ui) fn picker_sort_menu(&self) -> Vec<Entry> {
        self.picker
            .as_ref()
            .map_or_else(Vec::new, |picker| picker.sort.menu())
    }

    pub(in crate::ui) fn set_picker_sort(
        &mut self,
        sort: PickerSort,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(picker) = self.picker.as_mut() else {
            return;
        };
        let top = picker.list.logical_scroll_top();
        let searching = picker.searching();
        picker.sort = sort;
        if !crate::storage::is_capture_run() && !cfg!(test) {
            crate::storage::set(KEY, serde_json::json!(sort));
        }
        let search = picker.search_handle(cx);
        self.refresh_open_picker(cx);
        if let Some(picker) = self.picker.as_mut()
            && !searching
        {
            picker.list.scroll_to(top);
            picker.hovered = super::first_cell(picker.rows.get(top.item_ix..).unwrap_or_default());
        }
        window.focus(&search, cx);
        cx.notify();
    }

    pub(super) fn picker_sort_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let button = div()
            .id("picker-sort")
            .debug_selector(|| "picker-sort".into())
            .size(px(30.))
            .rounded(px(8.))
            .cursor_pointer()
            .flex()
            .items_center()
            .justify_center()
            .hover(|style| style.bg(color("--background-mod-subtle")))
            .child(icon("search_filters", 20., "--interactive-text-default"))
            .on_click(cx.listener(|this, _, _, cx| {
                let bounds = this.tip_anchors.borrow().get("picker-sort-tip").copied();
                if let Some(bounds) = bounds {
                    this.open_context_menu(
                        Menu::PickerSort,
                        point(bounds.left(), bounds.bottom() + px(6.)),
                        cx,
                    );
                }
            }));
        self.with_tip(
            "picker-sort-tip",
            Tip::body(Body::Text(dc_intl::t("LxVjvJ").into()), Side::Top),
            button,
            cx,
        )
        .into_any_element()
    }

    pub(super) fn sort_picker_sections(
        &self,
        sections: &mut [Section],
        target: Target,
        order: PickerSort,
    ) {
        order.apply(sections, || {
            if matches!(target, Target::Reaction { .. }) {
                self.reaction_frecency()
            } else {
                self.emoji_frecency()
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::picker::SectionIcon;
    use dc_state::frecency::Kind;

    #[test]
    fn section_sort_preserves_ties_and_the_curated_and_search_order() {
        let custom = |id, name: &str| Item::Custom {
            id,
            name: name.to_owned(),
            animated: false,
        };
        let section = Section {
            availability: Default::default(),
            key: "guild:4".into(),
            label: "Studio".into(),
            icon: SectionIcon::Guild(4),
            items: vec![custom(17, "Zulu"), custom(29, "alpha"), custom(23, "Beta")],
        };
        for (sort, expected) in [
            (PickerSort::Default, [17, 29, 23]),
            (PickerSort::Newest, [29, 23, 17]),
            (PickerSort::Frequent, [23, 17, 29]),
            (PickerSort::Recent, [17, 23, 29]),
            (PickerSort::Alphabetical, [29, 23, 17]),
        ] {
            let mut sections = [section.clone(), section.clone(), section.clone()];
            sections[0].key = "top_guild_emoji".into();
            sections[2].key = "search".into();
            sort.apply(&mut sections, || {
                let mut history = Frecency::new(Kind::Emoji);
                history.track("17", 400);
                history.track("23", 300);
                history.track("23", 100);
                history
            });
            assert_eq!(sections[0].items, section.items);
            assert_eq!(sections[2].items, section.items);
            let ids: Vec<_> = sections[1]
                .items
                .iter()
                .map(|item| match item {
                    Item::Custom { id, .. } => *id,
                    _ => unreachable!(),
                })
                .collect();
            assert_eq!(ids, expected, "{sort:?}");
        }
    }
}
