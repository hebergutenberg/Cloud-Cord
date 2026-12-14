//! A code block's copy button: module 862316 `ec` (and `code_block` in 647660) draws a `CopyIcon` in
//! `codeActions_ku1OHH` beside the block, which stylesheet 44141 hides until the pointer is over the block
//! (`.markup .codeContainer:hover .codeActions { display: block }`) and places 4px from the right edge and 8px from the
//! top (`.markup .codeActions { inset-inline-end: 4px; position: absolute; top: 8px }`, `.codeContainer { max-width:
//! 50vw; position: relative }`). A click writes the block's text to the clipboard and the icon becomes the
//! `CheckmarkLargeIcon` for as long as the block is on screen. Inline code has no button.

use super::{Root, color, icon};
use gpui::{
    AnyElement, ClipboardItem, Context, FontWeight, IntoElement, SharedString, div, prelude::*, px,
    relative,
};
use std::collections::HashSet;

/// The block a button belongs to: a message id and the block's index in it.
pub(super) type BlockKey = (u64, u32);

/// What the button shows and writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Glyph {
    Copy,
    Copied,
}

pub(super) fn glyph(copied: &HashSet<BlockKey>, key: BlockKey) -> Glyph {
    if copied.contains(&key) {
        Glyph::Copied
    } else {
        Glyph::Copy
    }
}

/// `.markup_ku1OHH .codeContainer_ku1OHH { max-width: 50vw }` for a window `viewport_width` wide.
fn code_container_cap(viewport_width: f32) -> f32 {
    viewport_width * 0.5
}

/// `.markup_ku1OHH code { border: 1px solid var(--border-normal) }` (stylesheet 44141): the block's frame, the same
/// token as inline code's.
const CODE_BORDER: &str = "--border-normal";

/// `xs` icons are 16px (module 27989's size table).
const ICON: f32 = 16.;

impl Root {
    /// `Block::Code`: the framed block with the hover button at its top right.
    pub(super) fn code_block(
        &self,
        key: BlockKey,
        gap: f32,
        language: Option<&str>,
        text: &str,
    ) -> AnyElement {
        let group = SharedString::from(format!("code-block-{}-{}", key.0, key.1));
        let weak = self.weak.clone();
        let copied = glyph(&self.copied_code, key) == Glyph::Copied;
        let body = text.to_owned();
        let button = div()
            .id(SharedString::from(format!("code-copy-{}-{}", key.0, key.1)))
            .absolute()
            .top(px(8.))
            .right(px(4.))
            .size(px(ICON))
            .cursor_pointer()
            .invisible()
            .group_hover(group.clone(), |style| style.visible())
            .child(if copied {
                icon("checkmark_large", ICON, "--text-code")
            } else {
                icon("menu_copy_text", ICON, "--text-code")
            })
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                let text = body.clone();
                let _ = weak.update(cx, |this, cx| this.copy_code(key, text, cx));
            });
        // `.markup pre`: a block at most 90% of the message's width; `.codeContainer_ku1OHH` inside it at most `50vw`;
        // the `code` box fills both.
        let cap = code_container_cap(self.viewport.0);
        div()
            .mt(px(gap))
            .w_full()
            .max_w(relative(0.9))
            .child({
                let shiki = super::plugin_hooks::shiki_codeblocks::shiki_code_theme(language);
                let code_font: String = super::plugin_hooks::font_loader::active_code_font()
                    .unwrap_or_else(|| super::MONO.to_owned());
                let bg_color: gpui::Hsla = shiki
                    .as_ref()
                    .map(|t| t.background)
                    .unwrap_or_else(|| color("--background-code").into());
                let fg_color: gpui::Hsla = shiki
                    .as_ref()
                    .map(|t| t.foreground)
                    .unwrap_or_else(|| color("--text-code").into());
                let header = shiki.as_ref().and_then(|t| {
                    use super::plugin_hooks::shiki_codeblocks::DeviconMode;
                    let lang_label = language
                        .map(str::trim)
                        .filter(|l| !l.is_empty())
                        .map(|l| t.language_badge.map_or(l, |b| b.display_name))?;
                    let mut row = div()
                        .pb(px(4.))
                        .mb(px(4.))
                        .border_b_1()
                        .border_color(color("--background-mod-subtle"))
                        .flex()
                        .items_center()
                        .gap(px(6.));
                    if t.devicon_mode != DeviconMode::Disabled
                        && let Some(badge) = t.language_badge
                    {
                        let badge_bg = if t.devicon_mode == DeviconMode::Color {
                            gpui::rgb(badge.color)
                        } else {
                            gpui::rgb(0x6b7280)
                        };
                        row = row.child(
                            div()
                                .px(px(4.))
                                .py(px(1.))
                                .rounded(px(3.))
                                .bg(badge_bg)
                                .text_size(px(10.))
                                .font_weight(FontWeight(700.))
                                .text_color(gpui::white())
                                .child(badge.short_code),
                        );
                    }
                    Some(
                        row.child(
                            div()
                                .text_size(px(11.))
                                .font_weight(FontWeight(600.))
                                .text_color(fg_color)
                                .child(lang_label.to_owned()),
                        ),
                    )
                });
                div()
                    .group(group)
                    .relative()
                    .w_full()
                    .max_w(px(cap))
                    .p(px(7.))
                    .rounded(px(4.))
                    .border_1()
                    .border_color(color(CODE_BORDER))
                    .bg(bg_color)
                    .font_family(code_font)
                    .text_size(px(14.))
                    .line_height(px(18.))
                    .font_weight(FontWeight(400.))
                    .text_color(fg_color)
                    .children(header)
                    .child(self.selectable_code(language, text, key))
                    .child(button)
            })
            .into_any_element()
    }

    fn copy_code(&mut self, key: BlockKey, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.copied_code.insert(key);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_block_is_at_most_half_the_window() {
        assert_eq!(code_container_cap(1280.), 640.);
        assert_eq!(code_container_cap(940.), 470.);
        assert_eq!(code_container_cap(1920.), 960.);
    }

    #[test]
    fn the_block_frame_is_border_normal() {
        // `oklab(0.678923 0.00325415 -0.0111644 / 0.2)` in the darker capture (channel/after-upload), not the
        // 0.12 of `--background-mod-subtle`.
        assert_eq!(CODE_BORDER, "--border-normal");
    }

    #[test]
    fn a_block_shows_the_copy_icon_until_it_is_copied() {
        let mut copied = HashSet::new();
        assert_eq!(glyph(&copied, (7, 1)), Glyph::Copy);
        copied.insert((7, 1));
        assert_eq!(glyph(&copied, (7, 1)), Glyph::Copied);
        // Another block of the same message keeps its own state.
        assert_eq!(glyph(&copied, (7, 2)), Glyph::Copy);
    }
}
