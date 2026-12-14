//! CopyFileContents (`src/plugins/copyFileContents/index.tsx`): adds a button to text file
//! attachments to copy their contents to the clipboard.

use super::super::tooltip::{Side, Tip};
use super::super::{Root, color, icon};
use crate::plugins::{self, State};
use dc_state::Attachment;
use gpui::{AnyElement, ClipboardItem, Context, IntoElement, SharedString, div, prelude::*, px};
use std::time::{Duration, Instant};

const ID: &str = "CopyFileContents";
const COPIED_HOLD: Duration = Duration::from_secs(2);

pub(in crate::ui) fn enabled_in(state: &State) -> bool {
    !plugins::bypassed() && state.is_on(ID)
}

pub(in crate::ui) fn enabled() -> bool {
    plugins::with(enabled_in)
}

pub(in crate::ui) fn button_tooltip(has_text: bool, copied: bool) -> &'static str {
    if copied {
        "Copied!"
    } else if has_text {
        "Copy File Contents"
    } else {
        "Loading file contents..."
    }
}

impl Root {
    fn copy_attachment_recently(&self, attachment_id: dc_state::Id) -> bool {
        self.copied_file_attachment
            .is_some_and(|(id, at)| id == attachment_id && at.elapsed() < COPIED_HOLD)
    }

    pub(in crate::ui) fn copy_file_contents_button(
        &self,
        attachment: &Attachment,
        prefix: &str,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !enabled() {
            return None;
        }
        let text = self
            .texts
            .get(&super::super::files::text_key(attachment))
            .cloned();
        let has_text = text.is_some();
        let copied = self.copy_attachment_recently(attachment.id);
        let tip = button_tooltip(has_text, copied);
        let att_id = attachment.id;
        let glyph_name = if copied {
            "checkmark_large"
        } else {
            "menu_copy_text"
        };
        let btn = div()
            .id(SharedString::from(format!("{prefix}-copy-{att_id}")))
            .flex_none()
            .mr(px(16.))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                let Some(content) = text.clone() else {
                    this.put_app_toast("File contents are still loading.".to_owned(), false, cx);
                    return;
                };
                cx.write_to_clipboard(ClipboardItem::new_string(content));
                this.copied_file_attachment = Some((att_id, Instant::now()));
                this.show_success_toast("Copied to clipboard".to_owned(), cx);
                cx.spawn(async move |root, cx| {
                    cx.background_executor().timer(COPIED_HOLD).await;
                    let _ = root.update(cx, |this, cx| {
                        if this
                            .copied_file_attachment
                            .is_some_and(|(id, at)| id == att_id && at.elapsed() >= COPIED_HOLD)
                        {
                            this.copied_file_attachment = None;
                            cx.notify();
                        }
                    });
                })
                .detach();
                cx.notify();
            }))
            .child(icon(
                glyph_name,
                18.,
                if copied {
                    "--text-link"
                } else {
                    "--text-default"
                },
            ));
        let _ = color("--text-default");
        Some(
            self.with_tip(
                format!("{prefix}-copy-tip-{att_id}"),
                Tip::text(tip, Side::Top),
                btn,
                cx,
            )
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::plugin_hooks::tests::with_on;

    #[test]
    fn off_state_and_tooltips_follow_copy_file_contents() {
        assert!(!enabled_in(&State::default()));
        assert!(enabled_in(&with_on(ID)));
        assert_eq!(button_tooltip(true, false), "Copy File Contents");
        assert_eq!(button_tooltip(true, true), "Copied!");
        assert_eq!(button_tooltip(false, false), "Loading file contents...");
    }
}
