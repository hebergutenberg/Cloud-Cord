//! The detected-game row above voice and clips (483364 `ng`, 821095/450173/369409 styles).
use super::{Root, color, icon};
use crate::parity::Parity;
use dc_media::screen::SourceId;
use dc_state::running_games::Game;
use gpui::{AnyElement, Context, FontWeight, div, img, prelude::*, px, svg};

impl Root {
    pub(super) fn panel_running_game(&self) -> Option<Game> {
        // A whole-display stream uses the stream-metadata card instead of the game (483364 `eh`).
        if self
            .own_started()
            .is_some_and(|stream| matches!(stream.info.id, SourceId::Display(_)))
        {
            return None;
        }
        #[cfg(all(feature = "capture", windows))]
        if self.clips.engine.test_game {
            return self.clips.engine.game.as_ref().map(|game| Game {
                id: game.application_id.clone(),
                name: Some(game.name.clone()),
                pid: Some(game.pid),
                ..Game::default()
            });
        }
        self.detect.store.visible_game().cloned()
    }

    pub(super) fn running_game_panel(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let game = self.panel_running_game()?;
        let streaming = self.own_stream_active();
        let enabled = streaming || self.game_stream_allowed();
        let label = if streaming {
            dc_intl::t!("S5anIc").to_owned()
        } else if !enabled {
            dc_intl::t!("uQn9B8").to_owned()
        } else {
            dc_intl::format(
                "AB5gTy",
                &[("game", game.name.clone().unwrap_or_default().into())],
            )
        };
        let button = div()
            .id("running-game-stream")
            .parity("running-game-stream")
            .size(px(32.))
            .rounded(px(8.))
            .text_color(color("--icon-subtle"))
            .flex()
            .items_center()
            .justify_center()
            .when(!enabled, |element| element.opacity(0.4))
            .when(enabled, |element| {
                element
                    .cursor_pointer()
                    .hover(|style| {
                        style
                            .bg(color("--control-secondary-background-hover"))
                            .text_color(color("--interactive-text-hover"))
                    })
                    .on_click(cx.listener(|root, _, window, cx| {
                        if root.own_stream_active() {
                            root.stream_stop(cx);
                        } else {
                            root.open_game_share(window, cx);
                        }
                    }))
            })
            .child(
                svg()
                    .path(if streaming {
                        "icons/voice_panel_stop_stream.svg"
                    } else {
                        "icons/overlay_screen_arrow.svg"
                    })
                    .size(px(20.)),
            );
        let handle = self.stop("tool-running-game-stream", cx);
        let button = super::keyboard::focusable(
            button,
            &handle,
            enabled && self.modal_open() == 0,
            self.keyboard_mode(),
        );
        let button = self.with_tip(
            "running-game-stream",
            super::tooltip::Tip::body(
                super::tooltip::Body::Text(label.into()),
                super::tooltip::Side::Top,
            ),
            button,
            cx,
        );
        let picture = self.overlay_game_icon(game.id.as_deref());
        if let Some(id) = game.id {
            let root = cx.entity().downgrade();
            cx.defer(move |cx| {
                let _ = root.update(cx, |root, _| root.overlay_request_game_icon(&id));
            });
        }
        let picture = match picture {
            Some(picture) => img(picture)
                .size(px(32.))
                .rounded(px(8.))
                .into_any_element(),
            None => {
                icon("inventory_unknown_game", 32., "--interactive-text-default").into_any_element()
            }
        };
        let keys = self.clips.panel_keys();
        let show_clips = self.clips_enabled()
            && self.pref_on("activity_privacy_setting", true)
            && self.stores.status != "invisible";
        let clip_button = show_clips.then(|| {
            let clip_tip = if keys.is_empty() {
                dc_intl::t!("s52pju").to_owned()
            } else {
                format!("{} ({})", dc_intl::t!("s52pju"), keys.join("+"))
            };
            let btn = div()
                .id("running-game-clip")
                .parity("running-game-clip")
                .size(px(32.))
                .rounded(px(8.))
                .text_color(color("--icon-subtle"))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|style| {
                    style
                        .bg(color("--control-secondary-background-hover"))
                        .text_color(color("--interactive-text-hover"))
                })
                .on_click(cx.listener(|root, _, _, cx| {
                    root.clips_save(cx);
                    cx.notify();
                }))
                .child(svg().path("icons/clips_auto.svg").size(px(20.)));
            let clip_handle = self.stop("tool-running-game-clip", cx);
            let btn = super::keyboard::focusable(
                btn,
                &clip_handle,
                self.modal_open() == 0,
                self.keyboard_mode(),
            );
            self.with_tip(
                "running-game-clip",
                super::tooltip::Tip::body(
                    super::tooltip::Body::Text(clip_tip.into()),
                    super::tooltip::Side::Top,
                ),
                btn,
                cx,
            )
        });
        let hint = (show_clips && !keys.is_empty()).then(|| {
            let runs = dc_intl::format_runs("ESZwQX", &[("keybind", keys.join("+").into())]);
            let parts = runs.into_iter().map(|(text, tag)| {
                if tag.as_deref() == Some("keybindHook") {
                    div()
                        .flex()
                        .gap(px(3.))
                        .children(keys.iter().cloned().map(keycap))
                        .into_any_element()
                } else {
                    div().child(text.trim().to_owned()).into_any_element()
                }
            });
            div()
                .parity("running-game-clip-hint")
                // `clipKeybindHint_OAv3mC`: no height of its own and no `nowrap`, so a longer locale wraps
                // the words and the row grows instead of drawing over the next one.
                .mt(px(2.))
                .min_h(px(16.))
                .flex()
                .items_center()
                .gap(px(4.))
                .text_size(px(12.))
                .line_height(px(16.))
                .font_weight(FontWeight(500.))
                .text_color(color("--text-subtle"))
                .children(parts)
        });
        Some(
            div()
                .id("running-game-panel")
                .parity("running-game-panel")
                .w_full()
                .flex_none()
                .p(px(12.))
                .rounded_t(px(8.))
                .bg(color("--background-surface-high"))
                .border_b_1()
                .border_color(color("--border-muted"))
                .flex()
                .items_center()
                .child(div().size(px(32.)).flex_none().child(picture))
                .child(
                    div()
                        .ml(px(8.))
                        .min_w(px(0.))
                        .flex_1()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .truncate()
                                .text_size(px(16.))
                                .line_height(px(16.))
                                .font_weight(FontWeight(500.))
                                .text_color(color("--text-default"))
                                .child(game.name.unwrap_or_else(|| dc_intl::tr("Unknown").into())),
                        )
                        .children(hint),
                )
                .child(
                    div()
                        .ml(px(4.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .children(clip_button)
                        .child(button),
                )
                .into_any_element(),
        )
    }
}

fn keycap(key: String) -> AnyElement {
    let glyph = match key.as_str() {
        "UP" => Some(std::f32::consts::PI),
        "DOWN" => Some(0.),
        "LEFT" => Some(std::f32::consts::FRAC_PI_2),
        "RIGHT" => Some(-std::f32::consts::FRAC_PI_2),
        _ => None,
    };
    let content = glyph.map_or_else(
        || key.into_any_element(),
        |angle| {
            svg()
                .path("icons/key_arrow.svg")
                .size(px(8.))
                .text_color(color("--interactive-text-active"))
                .with_transformation(gpui::Transformation::rotate(gpui::radians(angle)))
                .into_any_element()
        },
    );
    div()
        .flex_none()
        .h(px(16.))
        .min_w(px(16.))
        .px(px(4.))
        .pt(px(1.))
        .pb(px(2.))
        .rounded(px(3.))
        .border_1()
        .border_color(color("--border-subtle"))
        .bg(color("--background-mod-muted"))
        .text_color(color("--interactive-text-active"))
        .text_size(px(10.))
        .line_height(px(10.))
        .font_weight(FontWeight(600.))
        .flex()
        .items_center()
        .justify_center()
        .child(content)
        .into_any_element()
}
