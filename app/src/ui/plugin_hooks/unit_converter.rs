//! UnitConverter UI hook (`app/src/plugins/unit_converter.rs`):
//! converts units inside a message on demand and renders a dismissible accessory bar under the message.

use super::super::{Root, color, icon};
use crate::plugins::State;
use crate::plugins::unit_converter::{TargetUnits, convert};
use dc_state::{Id, Message};
use gpui::{AnyElement, Context, FontWeight, SharedString, div, prelude::*, px};
use std::cell::RefCell;
use std::collections::HashMap;

const ID: &str = "UnitConverter";

thread_local! {
    static CONVERSIONS: RefCell<HashMap<Id, String>> = RefCell::new(HashMap::new());
}

fn target_units_in(state: &State) -> Option<TargetUnits> {
    if !state.is_on(ID) {
        return None;
    }
    let raw = state.value(ID, "myUnits");
    Some(TargetUnits::from_setting(
        raw.as_str().unwrap_or("imperial"),
    ))
}

pub(in crate::ui) fn is_enabled() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(target_units_in).is_some()
}

pub(in crate::ui) fn convert_message(message: &Message) {
    if crate::plugins::bypassed() || message.content.trim().is_empty() {
        return;
    }
    let Some(target) = crate::plugins::with(target_units_in) else {
        return;
    };
    crate::plugins::note(ID);
    let converted = convert(&message.content, target);
    CONVERSIONS.with(|cell| {
        cell.borrow_mut().insert(message.id, converted);
    });
}

pub(in crate::ui) fn dismiss(message_id: Id) {
    CONVERSIONS.with(|cell| {
        cell.borrow_mut().remove(&message_id);
    });
}

impl Root {
    pub(in crate::ui) fn unit_converter_accessory(
        &self,
        message: &Message,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !is_enabled() {
            CONVERSIONS.with(|cell| cell.borrow_mut().clear());
            return None;
        }
        let converted = CONVERSIONS.with(|cell| cell.borrow().get(&message.id).cloned())?;
        let msg_id = message.id;
        Some(
            div()
                .mt(px(4.))
                .px(px(8.))
                .py(px(4.))
                .rounded(px(6.))
                .border_1()
                .border_color(color("--border-subtle"))
                .bg(color("--background-base-lower"))
                .flex()
                .items_center()
                .gap(px(6.))
                .child(icon("system_refresh", 14., "--text-muted"))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .text_color(color("--text-default"))
                        .child(converted),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("unit-conv-dismiss-{msg_id}")))
                        .cursor_pointer()
                        .text_size(px(12.))
                        .font_weight(FontWeight(600.))
                        .text_color(color("--text-link"))
                        .child("Dismiss")
                        .on_click(cx.listener(move |_, _, _, cx| {
                            dismiss(msg_id);
                            cx.notify();
                        })),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_target_units_only_when_enabled() {
        let mut state = State::default();
        assert!(target_units_in(&state).is_none());

        state.set_enabled(ID, true);
        assert_eq!(target_units_in(&state), Some(TargetUnits::Imperial));

        state.set_value(ID, "myUnits", &json!("metric"));
        assert_eq!(target_units_in(&state), Some(TargetUnits::Metric));
    }
}
