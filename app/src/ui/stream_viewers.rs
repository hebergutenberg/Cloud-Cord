//! Who watches a stream (module 525788): `getViewerIds(streamKey)` of `ApplicationStreamingStore` (module 616356),
//! which `STREAM_CREATE` and `STREAM_UPDATE` set from their `viewer_ids`, as users the client knows.
//!
//! - Compact (`M`, the video picture-in-picture's `renderViewersIcon` of module 806911): the eye (`EyeIcon`,
//!   `viewersIcon_Xa_Vtp`: 24px in `--primary-300`, white under the pointer, 4px before the number) and the count, 16px
//!   from what is before it (`rightTrayIcon_ScIiLS`). Its tooltip names the viewers while there are fewer than
//!   `maxVisibleUsers` (3, `A+bT9O`), else reads "Spectators - N" (`BR7Tno`).
//! - The pile of the call header (`A`, module 546871 with `maxVisibleUsers: 5`): under the pointer, the popout `P`
//!   over it (`popoutWrapper_Xa_Vtp`, 200px wide, 10px under it and up to 40vh tall; `scroller_Xa_Vtp` on
//!   `--background-surface-high`, 4px corners, 8px by 16px inside): "Spectators - N" (`memberListHeader_Xa_Vtp`: 14px
//!   medium in `--text-default` on `body-xs`'s 1.333 line, 8px over it and 12px under it), then one row per viewer
//!   (module 538451 `userListItem_p5BLox`: 4px by 8px inside, 8px apart, a 24px avatar 8px before the name in
//!   `body-sm`, the name semibold; under the pointer `--background-base-lowest`, as stylesheet 516949 comes after
//!   201074). It closes 150ms after the pointer left both. The header's 14px medium is `memberListHeader_Xa_Vtp` over
//!   `body-xs/semibold` (stylesheet 516949 after 773047).
//!
//! Nothing shows while nobody watches.

use super::hover_popout::Timing;
use super::tooltip::{Body, Side, Tip};
use super::{Root, avatar_source, color, icon};
use dc_state::{Id, User};
use gpui::{AnyElement, Context, FontWeight, IntoElement, SharedString, div, img, prelude::*, px};

/// `maxVisibleUsers` of module 525788 when its caller names none (the picture-in-picture).
const MAX_VISIBLE: usize = 3;

/// The popout of the pile opens at once and closes `150` ms after the pointer left (`new c.J_(150, ...)`).
pub(super) const POPOUT_TIMING: Timing = Timing {
    open: 0,
    close: 150,
};

/// `spacing` of module 265872. The popout turns under the pile where there is no room over it (`autoInvert`).
pub(super) const POPOUT_SPACING: f32 = 8.;

/// `v(STREAM, n)`: "Spectators - N".
pub(super) fn spectators(count: usize) -> String {
    dc_intl::format("BR7Tno", &[("numViewers", count.into())])
}

/// The tooltip of the compact control (`c` of `M`): the names while there are fewer than `MAX_VISIBLE`, else the count.
pub(super) fn compact_label(names: &[String]) -> String {
    let Some(last) = names.last() else {
        return spectators(0);
    };
    if names.len() >= MAX_VISIBLE {
        return spectators(names.len());
    }
    let first = names[0].clone();
    let second = names.get(1).cloned().unwrap_or_default();
    let comma_separated = names[..names.len() - 1].join(", ");
    dc_intl::format(
        "A+bT9O",
        &[
            ("users", names.len().into()),
            ("user1", first.into()),
            ("user2", second.into()),
            ("commaSeparatedUsers", comma_separated.into()),
            ("lastUser", last.clone().into()),
        ],
    )
}

impl Root {
    /// `getViewerIds(stream).map(getUser).filter(Boolean)`: the viewers of `owner`'s stream this client knows.
    pub(super) fn stream_viewer_users(&self, owner: Id) -> Vec<User> {
        let Some(info) = self.video_stream_of(owner) else {
            return Vec::new();
        };
        info.viewer_ids
            .iter()
            .filter_map(|id| self.stream_viewer(*id))
            .collect()
    }

    /// `getUser(id)`: a viewer the client knows, this account included.
    fn stream_viewer(&self, id: Id) -> Option<User> {
        self.stores.users.get(&id).cloned().or_else(|| {
            self.stores
                .current_user
                .clone()
                .filter(|user| user.id == id)
        })
    }

    /// The compact control of `owner`'s stream (`M` of module 525788), or nothing while nobody watches.
    pub(super) fn stream_viewers_compact(
        &self,
        owner: Id,
        channel: Id,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let users = self.stream_viewer_users(owner);
        if users.is_empty() {
            return None;
        }
        let names: Vec<String> = users
            .iter()
            .map(|user| self.reactor_display_name(channel, user))
            .collect();
        let label = compact_label(&names);
        let target = div()
            .id("stream-viewers-compact")
            .relative()
            .ml(px(16.))
            .flex()
            .flex_grow_0()
            .items_center()
            .child(
                icon("clips_eye", 24., "--primary-300")
                    .mr(px(4.))
                    .hover(|style| style.text_color(color("--white"))),
            )
            .child(
                div()
                    .text_size(px(16.))
                    .line_height(px(16.))
                    .text_color(color("--white"))
                    .child(users.len().to_string()),
            );
        Some(
            self.with_tip(
                "stream-viewers-compact-tip",
                Tip::body(Body::Text(label.into()), Side::Top),
                target,
                cx,
            )
            .into_any_element(),
        )
    }

    /// The popout over the pile (`P` of module 525788). `interactive` is false where module 546871 passes
    /// `disableInteraction` (the call popped out, or full screen): the rows then open nothing.
    pub(super) fn stream_viewers_popout(
        &self,
        channel: Id,
        viewers: &[Id],
        interactive: bool,
    ) -> Option<AnyElement> {
        let users: Vec<User> = viewers
            .iter()
            .filter_map(|id| self.stream_viewer(*id))
            .collect();
        if users.is_empty() {
            return None;
        }
        let rows = users.iter().enumerate().map(|(index, user)| {
            let name = self.reactor_display_name(channel, user);
            let picture = self.images.get(&avatar_source(user).0).cloned();
            let root = self.weak.clone();
            let id = user.id;
            div()
                .id(SharedString::from(format!("stream-viewer-{id}")))
                .mx(px(-8.))
                .when(index > 0, |row| row.mt(px(8.)))
                .px(px(8.))
                .py(px(4.))
                .rounded(px(4.))
                .flex()
                .items_center()
                .when(interactive, |row| {
                    row.cursor_pointer()
                        .hover(|style| style.bg(color("--background-base-lowest")))
                        .on_click(move |event, _, cx| {
                            let at = event.position();
                            let anchor = gpui::Bounds::new(at, gpui::size(px(1.), px(1.)));
                            let _ = root.update(cx, |this, cx| {
                                this.open_profile(id, anchor, true, cx);
                                cx.notify();
                            });
                        })
                })
                .child(
                    div()
                        .size(px(24.))
                        .flex_none()
                        .rounded_full()
                        .overflow_hidden()
                        .bg(color("--background-mod-strong"))
                        .children(picture.map(|picture| img(picture).size(px(24.)).rounded_full())),
                )
                .child(
                    div()
                        .ml(px(8.))
                        .min_w(px(0.))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(px(14.))
                        .line_height(px(18.))
                        .font_weight(FontWeight(600.))
                        .text_color(color("--text-default"))
                        .child(name),
                )
                .into_any_element()
        });
        Some(
            // `popoutWrapper_Xa_Vtp`: its `margin-bottom: 10px` is part of the popout, under the list.
            div()
                .w(px(200.))
                .pb(px(10.))
                .flex()
                .child(
                    div()
                        .id("stream-viewers-popout")
                        .w_full()
                        .max_h(px(self.viewport.1 * 0.4))
                        .overflow_y_scroll()
                        .rounded(px(4.))
                        .bg(color("--background-surface-high"))
                        .px(px(16.))
                        .pt(px(8.))
                        .pb(px(8. + 4.))
                        .child(
                            div()
                                .mt(px(8.))
                                .mb(px(12.))
                                .text_size(px(14.))
                                .line_height(px(14. * 4. / 3.))
                                .font_weight(FontWeight(500.))
                                .text_color(color("--text-default"))
                                .child(spectators(users.len())),
                        )
                        .children(rows),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn the_compact_tooltip_names_up_to_two_viewers_then_counts() {
        assert_eq!(compact_label(&names(&["bob"])), "bob");
        assert_eq!(compact_label(&names(&["bob", "carol"])), "bob and carol");
        assert_eq!(
            compact_label(&names(&["bob", "carol", "dave"])),
            "Spectators - 3"
        );
        assert_eq!(spectators(12), "Spectators - 12");
    }
}
