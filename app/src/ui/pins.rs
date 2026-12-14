//! Pinned Messages (`messagesPopoutWrap_6bgemo`): a 420px popout under the header's pin button. Pins come from
//! `GET /channels/{id}/messages/pins?limit=25` (`{items: [{pinned_at, message}], has_more}`); each shows as a card
//! with Jump and Unpin on hover; none shows the empty illustration and the protip. Unpinning asks first ("Unpin
//! Message", module 145530) unless shift is held. Measured in `design/dom/popouts/pins*-darker-cozy.json`.

use super::{Root, color, header_time, icon};
use crate::net::Request;
use crate::parity::Parity;
use dc_state::{Id, Message};
use gpui::{
    AnyElement, Context, FontWeight, IntoElement, SharedString, Window, deferred, div, img,
    prelude::*, px,
};

const EMPTY_IMAGE: &str = "https://discordapp.com/assets/1772d54cb566d95b.svg";

fn pins_key(channel: Id) -> String {
    format!("pins:{channel}")
}

fn merge_pins_page(existing: &mut serde_json::Value, page: serde_json::Value) -> Vec<Message> {
    let mut appended = Vec::new();
    let new_has_more = page["has_more"].as_bool().unwrap_or(false);
    let new_items = page
        .get("items")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let Some(obj) = existing.as_object_mut() else {
        return appended;
    };
    obj.insert("has_more".to_owned(), serde_json::Value::Bool(new_has_more));
    let items = obj
        .entry("items")
        .or_insert_with(|| serde_json::Value::Array(Vec::new()));
    let Some(existing_items) = items.as_array_mut() else {
        return appended;
    };
    let mut seen: std::collections::HashSet<String> = existing_items
        .iter()
        .filter_map(|item| item["message"]["id"].as_str().map(str::to_owned))
        .collect();
    for item in new_items {
        if let Some(id) = item["message"]["id"].as_str().map(str::to_owned)
            && !seen.insert(id)
        {
            continue;
        }
        if let Some(message) = Message::from_value(&item["message"]) {
            appended.push(message);
        }
        existing_items.push(item);
    }
    appended
}

impl Root {
    /// Local response injection: never pins, unpins or acknowledges a message on the server.
    #[cfg(feature = "capture")]
    pub(crate) fn script_pins(&mut self, words: &[&str], cx: &mut Context<Self>) -> String {
        match words {
            ["seed", json @ ..] => {
                let Some(channel) = self.channel else {
                    return "pins: no channel".into();
                };
                let body = match serde_json::from_str(&json.join(" ")) {
                    Ok(body) => body,
                    Err(error) => return format!("pins: invalid response: {error}"),
                };
                self.update(
                    crate::net::Update::Fetched {
                        key: pins_key(channel),
                        body,
                    },
                    cx,
                );
                self.pins_open = Some(if self.current_dm().is_some() {
                    "dm-pins"
                } else {
                    "pins"
                });
                cx.notify();
                "pins: local response loaded".into()
            }
            ["state"] => {
                let messages = self.pinned_messages();
                let assets: Vec<_> = messages
                    .iter()
                    .flat_map(|message| {
                        super::media_image::wanted(
                            message,
                            self.pref_on("animate_gifs", true) && !super::motion::reduced(),
                            self.pref_on("animate_emojis", true),
                        )
                    })
                    .collect();
                let ready = assets
                    .iter()
                    .filter(|(key, _)| {
                        self.images.contains_key(key) || self.texts.contains_key(key)
                    })
                    .count();
                format!(
                    "pins: {} messages, {ready}/{} assets ready",
                    messages.len(),
                    assets.len()
                )
            }
            _ => "pins: seed <response json> | state".into(),
        }
    }

    pub(super) fn prefetch_pin_assets(&mut self, messages: &[Message]) {
        let animate_gifs = self.pref_on("animate_gifs", true) && !super::motion::reduced();
        let animate_emoji = self.pref_on("animate_emojis", true);
        for message in messages {
            let (avatar_key, avatar_url) = self.guild_avatar_source(&message.author);
            self.request_image(avatar_key, avatar_url);
            for (key, url) in super::media_image::wanted(message, animate_gifs, animate_emoji) {
                self.request_image(key, url);
            }
        }
    }

    /// Pins can be outside the loaded history window, so fetch their own avatars and media.
    pub(super) fn pins_fetched(&mut self, key: &str) {
        self.pins_loading_more = false;
        if let Some(rest) = key.strip_prefix("pins-more:") {
            let Some(channel) = rest.split(':').next().and_then(|s| s.parse::<Id>().ok()) else {
                self.fetched.remove(key);
                return;
            };
            let Some(page_body) = self.fetched.remove(key) else {
                return;
            };
            for item in page_body["items"].as_array().into_iter().flatten() {
                self.stores.merge_message_users(&item["message"]);
            }
            let messages = if let Some(existing) = self.fetched.get_mut(&pins_key(channel)) {
                merge_pins_page(existing, page_body)
            } else {
                let list: Vec<Message> = page_body["items"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|item| Message::from_value(&item["message"]))
                    .collect();
                self.fetched.insert(pins_key(channel), page_body);
                list
            };
            self.prefetch_pin_assets(&messages);
            return;
        }
        let raw_items: Vec<serde_json::Value> = self
            .fetched
            .get(key)
            .and_then(|body| body["items"].as_array())
            .cloned()
            .unwrap_or_default();
        for item in &raw_items {
            self.stores.merge_message_users(&item["message"]);
        }
        let messages: Vec<Message> = raw_items
            .iter()
            .filter_map(|item| Message::from_value(&item["message"]))
            .collect();
        self.prefetch_pin_assets(&messages);
    }

    pub(super) fn toggle_pins(&mut self, anchor: &'static str, cx: &mut Context<Self>) {
        self.pins_loading_more = false;
        if self.pins_open.take().is_some() {
            cx.notify();
            return;
        }
        let Some(channel) = self.channel else {
            return;
        };
        self.close_competing_popouts(super::keyboard::Layer::Pins);
        self.pins_open = Some(anchor);
        self.pins_scroll.set_offset(gpui::point(px(0.), px(0.)));
        self.ack_open_pins();
        let _ = self.requests.send(Request::Fetch {
            key: pins_key(channel),
            route: format!("/channels/{channel}/messages/pins?limit=25"),
        });
        self.request_image("pins-empty".to_owned(), EMPTY_IMAGE.to_owned());
        cx.notify();
    }

    fn can_unpin(&self) -> bool {
        if self.current_dm().is_some() {
            return true;
        }
        let Some(guild) = self.current_guild() else {
            return false;
        };
        let Some(channel_id) = self.channel else {
            return false;
        };
        let target = guild
            .channels
            .iter()
            .find(|known| known.id == channel_id)
            .or_else(|| {
                guild
                    .threads
                    .iter()
                    .find(|thread| thread.id == channel_id)
                    .and_then(|thread| guild.channels.iter().find(|c| c.id == thread.parent_id))
            });
        self.my_permission(guild.id, target, super::hover_bar::PIN_MESSAGES)
    }

    fn pins_has_more(&self, channel: Id) -> bool {
        self.fetched
            .get(&pins_key(channel))
            .and_then(|body| body["has_more"].as_bool())
            .unwrap_or(false)
    }

    fn pins_last_cursor(&self, channel: Id) -> Option<String> {
        self.fetched
            .get(&pins_key(channel))
            .and_then(|body| body["items"].as_array())
            .and_then(|items| items.last())
            .and_then(|item| item["pinned_at"].as_str())
            .map(str::to_owned)
    }

    fn load_more_pins(&mut self, cx: &mut Context<Self>) {
        if self.pins_loading_more {
            return;
        }
        let Some(channel) = self.channel else {
            return;
        };
        if !self.pins_has_more(channel) {
            return;
        }
        let Some(before) = self.pins_last_cursor(channel) else {
            return;
        };
        self.pins_loading_more = true;
        let encoded = super::reactions_modal::encode(&before);
        let _ = self.requests.send(Request::Fetch {
            key: format!("pins-more:{channel}:{before}"),
            route: format!("/channels/{channel}/messages/pins?limit=25&before={encoded}"),
        });
        cx.notify();
    }

    /// Module 945830: while the popout is open and the channel has unread pins, they are acknowledged
    /// (`ackPins`: `POST /channels/{id}/pins/ack`; the local time moves at once).
    pub(super) fn ack_open_pins(&mut self) {
        let Some(channel) = self.channel.filter(|_| self.pins_open.is_some()) else {
            return;
        };
        if self.stores.ack_pins(channel) {
            let _ = self.requests.send(Request::Rest {
                key: None,
                method: reqwest::Method::POST,
                route: format!("/channels/{channel}/pins/ack"),
                body: None,
            });
        }
    }

    fn pinned_messages(&self) -> Vec<Message> {
        let Some(channel) = self.channel else {
            return Vec::new();
        };
        self.fetched
            .get(&pins_key(channel))
            .and_then(|body| body["items"].as_array())
            .into_iter()
            .flatten()
            .filter_map(|item| Message::from_value(&item["message"]))
            .collect()
    }

    fn unpin(&mut self, message: &Message, cx: &mut Context<Self>) {
        let _ = self.requests.send(Request::Pin {
            channel: message.channel_id,
            message: message.id,
            pin: false,
        });
        // Drop it from the open list at once; the next fetch agrees.
        if let Some(items) = self
            .fetched
            .get_mut(&pins_key(message.channel_id))
            .and_then(|body| body["items"].as_array_mut())
        {
            let id = message.id.to_string();
            items.retain(|item| item["message"]["id"].as_str() != Some(id.as_str()));
        }
        cx.notify();
    }

    fn pinned_card(
        &self,
        message: &Message,
        card_index: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let avatar = self
            .images
            .get(&self.guild_avatar_source(&message.author).0)
            .cloned();
        let can_unpin = self.can_unpin();
        let group = SharedString::from(format!("pinned-{}", message.id));
        let jump = message.clone();
        let unpin = message.clone();
        let menu_target = message.clone();
        let avatar_trigger = self.message_author_trigger(
            format!("pin-avatar-{}", message.id),
            message,
            div()
                .size(px(40.))
                .rounded_full()
                .overflow_hidden()
                .children(avatar.map(|picture| img(picture).size(px(40.)).rounded_full())),
            cx,
        );
        let author_trigger = self.message_author_trigger(
            format!("pin-author-{}", message.id),
            message,
            div()
                .line_height(px(22.))
                .font_weight(FontWeight(500.))
                .text_color(self.guild_author_color(message.author.id, "--text-strong"))
                .hover(|style| style.underline())
                .child(self.guild_display_name(&message.author)),
            cx,
        );
        let prev_media_width = self.media_width_override.replace(Some(308.));
        let prev_block_offset = self.block_offset_override.replace(
            crate::inline::scoped_block_offset(crate::inline::PINNED_BLOCK_OFFSET, card_index),
        );
        let body = (!message.content.is_empty() && !self.hides_inline_media_content(message))
            .then(|| self.content_in(message, cx));
        let forwarded = self.forwarded_block(message, cx);
        let accessories = self.accessories(message, cx);
        self.block_offset_override.set(prev_block_offset);
        self.media_width_override.set(prev_media_width);
        div()
            .id(SharedString::from(format!("pinned-card-{}", message.id)))
            .group(group.clone())
            .relative()
            .on_mouse_up(
                gpui::MouseButton::Right,
                cx.listener(move |this, event: &gpui::MouseUpEvent, _, cx| {
                    cx.stop_propagation();
                    this.open_foreign_message_menu(event.position, menu_target.clone(), false, cx);
                }),
            )
            .mb(px(8.))
            .mr(px(4.))
            .rounded(px(8.))
            .border_1()
            .border_color(color("--border-subtle"))
            .bg(color("--background-surface-higher"))
            .overflow_hidden()
            .child(
                div()
                    .relative()
                    .ml(px(-4.))
                    .pt(px(16.))
                    .pb(px(16.))
                    .pl(px(72.))
                    .pr(px(16.))
                    .child(
                        div()
                            .absolute()
                            .left(px(16.))
                            .top(px(18.))
                            .size(px(40.))
                            .child(avatar_trigger),
                    )
                    .child(
                        div()
                            .h(px(22.))
                            .flex()
                            .items_center()
                            .child(author_trigger)
                            .child(
                                div()
                                    .ml(px(4.))
                                    .text_size(px(12.))
                                    .font_weight(FontWeight(500.))
                                    .text_color(color("--text-muted"))
                                    .child(header_time(message.local_time(), chrono::Local::now())),
                            ),
                    )
                    .children(body)
                    .children(forwarded)
                    .children(accessories),
            )
            // `actionButtons_6bgemo`: Jump and Unpin, top right, while hovered.
            .child(
                div()
                    .absolute()
                    .top(px(8.))
                    .right(px(8.))
                    .flex()
                    .gap(px(8.))
                    .invisible()
                    .group_hover(group, |style| style.visible())
                    .child(
                        div()
                            .id(SharedString::from(format!("pinned-jump-{}", message.id)))
                            .h(px(32.))
                            .px(px(11.))
                            .rounded(px(8.))
                            .border_1()
                            .border_color(color("--control-secondary-border-default"))
                            .bg(color("--control-secondary-background-default"))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .text_size(px(14.))
                            .line_height(px(18.))
                            .font_weight(FontWeight(500.))
                            .text_color(color("--control-secondary-text-default"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.pins_open = None;
                                this.pins_loading_more = false;
                                this.jump_to_message(&jump, cx);
                            }))
                            .child(dc_intl::tr("Jump")),
                    )
                    .when(can_unpin, |this| {
                        this.child(
                            div()
                                .id(SharedString::from(format!("pinned-unpin-{}", message.id)))
                                .size(px(32.))
                                .rounded(px(8.))
                                .border_1()
                                .border_color(color("--control-secondary-border-default"))
                                .bg(color("--control-secondary-background-default"))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .justify_center()
                                .on_click(cx.listener(
                                    move |this, event: &gpui::ClickEvent, _, cx| {
                                        // Not in the pinned client: BypassPinPrompt unpins without the question.
                                        if event.modifiers().shift
                                            || crate::plugin_on!("BypassPinPrompt")
                                        {
                                            this.unpin(&unpin, cx);
                                        } else {
                                            this.confirm_unpin = Some(unpin.clone());
                                            cx.notify();
                                        }
                                    },
                                ))
                                .child(icon(
                                    "modal_close",
                                    16.,
                                    "--control-secondary-text-default",
                                )),
                        )
                    }),
            )
            .into_any_element()
    }

    /// Opens the message's channel and brings the message into view, loading the page around it when it is not
    /// loaded (`jumpToMessage` with `flash: true`).
    pub(super) fn jump_to_message(&mut self, message: &Message, cx: &mut Context<Self>) {
        self.jump_to_message_id(message.channel_id, message.id, true, None);
        cx.notify();
    }

    pub(super) fn pins_popout(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let anchor_key = self.pins_open?;
        let channel = self.channel?;
        let button = self.tip_anchors.borrow().get(anchor_key).copied()?;
        let pins = self.pinned_messages();
        let dm = self.current_dm().is_some();
        let viewport = window.viewport_size();
        let right = (f32::from(viewport.width) - f32::from(button.right())).max(8.);
        let top = f32::from(button.bottom()) + 8.;
        let body: AnyElement = if !self.fetched.contains_key(&pins_key(channel))
            && super::start_cache::enabled()
        {
            div()
                .h(px(180.))
                .w_full()
                .flex()
                .items_center()
                .justify_center()
                .child(crate::ui::login::wandering_cubes())
                .into_any_element()
        } else if pins.is_empty() {
            let picture = self.images.get("pins-empty").cloned();
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .pt(px(8.))
                        .pl(px(8.))
                        .child(
                            div()
                                .mt(px(8.))
                                .mb(px(32.))
                                .flex()
                                .flex_col()
                                .items_center()
                                .child(
                                    div()
                                        .size(px(120.))
                                        .children(picture.map(|picture| img(picture).size(px(120.)))),
                                )
                                .child(
                                    div()
                                        .mt(px(20.))
                                        .line_height(px(20.))
                                        .font_weight(FontWeight(500.))
                                        .text_color(color("--text-default"))
                                        .text_center()
                                        .child(if dm {
                                            dc_intl::tr("This direct message doesn't have\nany pinned messages... yet.")
                                        } else {
                                            dc_intl::tr("This channel doesn't have any\npinned messages... yet.")
                                        }),
                                ),
                        ),
                )
                .child(
                    div()
                        .p(px(16.))
                        .bg(color("--background-mod-subtle"))
                        .text_center()
                        .child(
                            div()
                                .py(px(10.))
                                .child(
                                    div()
                                        .text_size(px(14.))
                                        .line_height(px(18.))
                                        .font_weight(FontWeight(600.))
                                        .text_color(color("--text-feedback-positive"))
                                        .child(dc_intl::tr("Protip:")),
                                )
                                .child(
                                    div()
                                        .text_size(px(14.))
                                        .line_height(px(16.))
                                        .text_color(color("--text-default"))
                                        .child(if dm {
                                            dc_intl::tr("You can pin a message from its context menu.")
                                        } else {
                                            dc_intl::tr("Users with the 'Pin Messages' permission can pin a message from its context menu.")
                                        }),
                                ),
                        ),
                )
                .into_any_element()
        } else {
            div()
                .relative()
                .w_full()
                .child(
                    div()
                        .id("pins-list")
                        .w_full()
                        .max_h(px(list_max_height(f32::from(viewport.height))))
                        .overflow_y_scroll()
                        .track_scroll(&self.pins_scroll)
                        .pt(px(8.))
                        .pl(px(8.))
                        // `scrollbarGutterStable`: the thin scrollbar's 8px are kept whether or not it shows.
                        .pr(px(8.))
                        .children(
                            pins.iter()
                                .enumerate()
                                .map(|(card_index, message)| {
                                    self.pinned_card(message, card_index, cx)
                                }),
                        )
                        .when(self.pins_has_more(channel), |list| {
                            let loading = self.pins_loading_more;
                            list.child(
                                div()
                                    .id("pins-load-more")
                                    .mt(px(4.))
                                    .mb(px(8.))
                                    .mr(px(4.))
                                    .h(px(36.))
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(color("--control-secondary-border-default"))
                                    .bg(color("--control-secondary-background-default"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight(500.))
                                    .text_color(color("--control-secondary-text-default"))
                                    .when(loading, |this| this.opacity(0.6))
                                    .when(!loading, |this| {
                                        this.cursor_pointer()
                                            .hover(|style| {
                                                style.bg(color(
                                                    "--control-secondary-background-hover",
                                                ))
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.load_more_pins(cx);
                                            }))
                                    })
                                    .child(if loading {
                                        crate::ui::login::wandering_cubes().into_any_element()
                                    } else {
                                        dc_intl::t("XBlaiC").into_any_element()
                                    }),
                            )
                        }),
                )
                // `messagesPopout_6bgemo` (`516521.Ch`, `thin_tqapBM`).
                .child(super::scrollbar::thin_vertical(self.pins_scroll.clone()))
                .into_any_element()
        };
        Some(
            deferred(
                div()
                    .parity("pins-popout")
                    .id("pins-popout")
                    .occlude()
                    .absolute()
                    .top(px(top))
                    .right(px(right))
                    .w(px(420.))
                    .rounded(px(8.))
                    .bg(super::settings::client_theme::solid(
                        "--background-surface-high",
                    ))
                    .shadow(vec![super::shadow_border(), super::shadow_high()])
                    .overflow_hidden()
                    .on_mouse_down_out(cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                        if this.lightbox.is_some() || this.modal_open() > 0 {
                            return;
                        }
                        if this.press_outside(super::keyboard::Layer::Pins, cx)
                            && event.button != gpui::MouseButton::Right
                        {
                            cx.stop_propagation();
                        }
                    }))
                    .child(
                        div()
                            .p(px(16.))
                            .border_b_1()
                            .border_color(color("--border-subtle"))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(icon("pin", 24., "--interactive-text-default"))
                            .child(
                                div()
                                    .text_size(px(20.))
                                    .line_height(px(24.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color("--text-strong"))
                                    .child(dc_intl::tr("Pinned Messages")),
                            ),
                    )
                    .child(body),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }

    /// "Unpin Message" (`CFF2vL`): the message, the shift protip (`oCVB3Y`), Cancel and a critical
    /// "Remove it please!".
    pub(super) fn unpin_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let message = self.confirm_unpin.clone()?;
        let tip_spans = dc_markdown::parse(
            "You can hold down shift when clicking **unpin message** to bypass this confirmation entirely.",
        );
        let tip_pieces = tip_spans
            .iter()
            .flat_map(|block| super::block_spans(block).to_vec())
            .map(|span| self.piece(&span, color("--text-default").into(), 14., 400., 16.))
            .collect();
        let body = div()
            .flex()
            .flex_col()
            .child(self.message_preview(&message))
            .child(
                div()
                    .mt(px(20.))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(px(14.))
                            .line_height(px(18.))
                            .font_weight(FontWeight(600.))
                            .text_color(color("--text-feedback-positive"))
                            .child(dc_intl::tr("Protip:")),
                    )
                    .child(crate::inline::inline(tip_pieces, px(16.))),
            )
            .into_any_element();
        let target = message.clone();
        Some(super::modal::render(
            super::modal::Spec {
                id: "unpin-modal",
                title: dc_intl::tr("Unpin Message").into(),
                subtitle: Some(
                    div()
                        .child(dc_intl::tr(
                            "You sure you want to remove this pinned message?",
                        ))
                        .into_any_element(),
                ),
                body: Some(body),
                buttons: vec![
                    super::modal::button(
                        "unpin-cancel",
                        dc_intl::tr("Cancel"),
                        super::modal::Tone::Secondary,
                        |this, _, _| this.confirm_unpin = None,
                    ),
                    super::modal::button(
                        "unpin-confirm",
                        dc_intl::tr("Remove it please!"),
                        super::modal::Tone::Critical,
                        move |this, _, cx| {
                            this.confirm_unpin = None;
                            this.unpin(&target, cx);
                        },
                    ),
                ],
                close: Box::new(|this, _, _| this.confirm_unpin = None),
            },
            cx,
        ))
    }
}

/// `.messagesPopoutWrap_6bgemo { max-height: 80vh !important }` less its 57px header: the tallest the list of pins grows
/// in a window `height` tall before it scrolls.
fn list_max_height(height: f32) -> f32 {
    (height * 0.8 - 57.).max(100.)
}

#[cfg(test)]
mod height_tests {
    #[test]
    fn the_popout_stops_at_eighty_percent_of_the_window() {
        assert_eq!(super::list_max_height(720.), 519.);
        assert_eq!(super::list_max_height(1080.), 807.);
        assert_eq!(super::list_max_height(100.), 100.);
    }

    #[test]
    fn pagination_merges_unique_pins_and_updates_has_more() {
        let mut existing = serde_json::json!({
            "has_more": true,
            "items": [
                {
                    "pinned_at": "2026-01-03T00:00:00Z",
                    "message": { "id": "10", "channel_id": "1", "content": "newest", "timestamp": "2026-01-03T00:00:00Z", "author": { "id": "5", "username": "u" } }
                },
                {
                    "pinned_at": "2026-01-02T00:00:00Z",
                    "message": { "id": "9", "channel_id": "1", "content": "overlap", "timestamp": "2026-01-02T00:00:00Z", "author": { "id": "5", "username": "u" } }
                }
            ]
        });
        let page = serde_json::json!({
            "has_more": false,
            "items": [
                {
                    "pinned_at": "2026-01-02T00:00:00Z",
                    "message": { "id": "9", "channel_id": "1", "content": "overlap", "timestamp": "2026-01-02T00:00:00Z", "author": { "id": "5", "username": "u" } }
                },
                {
                    "pinned_at": "2026-01-01T00:00:00Z",
                    "message": { "id": "8", "channel_id": "1", "content": "oldest", "timestamp": "2026-01-01T00:00:00Z", "author": { "id": "5", "username": "u" } }
                }
            ]
        });
        let appended = super::merge_pins_page(&mut existing, page);
        assert_eq!(appended.len(), 1);
        assert_eq!(appended[0].id, 8);
        assert_eq!(existing["has_more"], false);
        let items = existing["items"].as_array().expect("items array");
        assert_eq!(items.len(), 3);
        assert_eq!(items.last().unwrap()["pinned_at"], "2026-01-01T00:00:00Z");
    }
}
