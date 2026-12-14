//! What a bot or an app shows under a message: buttons, selects, sections, text, thumbnails, galleries, files,
//! separators and containers (the component renderers of module 232430, the visual state of 911408).
//!
//! Every value is read from the pinned stylesheet; the class it comes from is named beside it. There is no official
//! golden of a components message, so nothing here has a parity id yet.
//!
//! * Button (`button_9OQtot`, size small): 1px border, radius 8, 14/16 medium, 32 high, 60 wide at least, content
//!   padding `calc(4 - 1)` by `calc(12 - 1)`.
//! * Select (`select_VXPAMp`, `select_uFkqU2`): 400 wide, 40 high at least, radius 8 like the other design-system
//!   select, a list under it that shows five options.
//! * Section (`section_5m-AKz`): text children left, the accessory right at no more than half the width less 12.
//! * Container (`container_rc97-L`): `--background-surface-high`, 1px `--border-subtle`, radius 8, padding 16, gap 8,
//!   a 4px accent bar on the start side.

use super::keyboard::{Layer, focusable, outside};
use super::motion::{self, Transitions as _};
use super::{Root, color, icon};
use crate::editor::Editor;
use dc_state::components::{
    self as model, ButtonStyle, Component, ComponentEmoji, EntityKind, GalleryItem, Media, Select,
};
use dc_state::interactions::{Chosen, Kind as InteractionKind, State as InteractionState};
use dc_state::{Id, Message};
use gpui::{
    Animation, AnimationExt as _, AnyElement, Context, Entity, FontWeight, IntoElement,
    SharedString, Subscription, deferred, div, img, prelude::*, px, relative,
};
use std::time::Duration;

/// The select whose list is open.
pub(super) struct OpenSelect {
    pub message: Id,
    pub component: String,
    /// What is picked while a multi select is open; applied when it closes.
    pub draft: Vec<(String, String)>,
    /// The values the select held when it opened.
    pub initial: Vec<String>,
    /// The search field of an entity select.
    pub search: Option<Entity<Editor>>,
    pub _event: Option<Subscription>,
}

#[derive(Default)]
pub(super) struct State {
    pub open: Option<OpenSelect>,
    /// The spoilers opened by a click, by message and [`spoiler_key`]. The official wrapper (module 302031 `_`) keeps
    /// `visible` per item and a spoiler only ever opens (`removeObscurity`): there is no way back.
    pub revealed: std::collections::HashSet<(Id, String)>,
    /// Set while the children of a hidden spoiler container draw: nothing in it takes a press or the keyboard
    /// (`pointer-events: none` of `isHidden_rc97-L`, `inert` of `spoilerInnerContainer`).
    pub inert: std::cell::Cell<bool>,
}

/// Which spoiler of a message a reveal belongs to: the component's id, and the item's place in a gallery.
pub(super) fn spoiler_key(component: &str, item: Option<usize>) -> String {
    match item {
        Some(index) => format!("{component}#{index}"),
        None => component.to_owned(),
    }
}

/// Whether a component marked `spoiler` draws covered: module 302031 shows the content when the channel's
/// `Bs` context says so (`m || u || !l`; module 891522 provides 863439 `A` of "Show spoiler content": Always, or If
/// moderator for someone with Manage Messages), or once this item was clicked open.
pub(super) fn spoiler_hidden(
    revealed: &std::collections::HashSet<(Id, String)>,
    message: Id,
    key: &str,
    spoilers_shown: bool,
) -> bool {
    !spoilers_shown && !revealed.contains(&(message, key.to_owned()))
}

/// A thing of the entity lists: its value (an id), its label, and what picture goes with it.
#[derive(Clone)]
pub(super) struct Entity_ {
    pub value: String,
    pub label: String,
    pub avatar: Option<(String, String)>,
}

pub(super) fn wanted(message: &Message) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for component in &message.extra.components {
        collect_wanted(message.id, component, &mut out);
    }
    out
}

/// The SKUs of the message's Premium buttons (a forward's included), each read once for its label (module 232430 `D`).
pub(super) fn premium_skus(message: &Message) -> Vec<Id> {
    fn walk(component: &Component, out: &mut Vec<Id>) {
        match component {
            Component::Button {
                style: ButtonStyle::Premium,
                sku_id: Some(sku),
                ..
            } => out.push(*sku),
            Component::ActionRow { components, .. } | Component::Container { components, .. } => {
                components.iter().for_each(|inner| walk(inner, out));
            }
            Component::Section {
                components,
                accessory,
                ..
            } => {
                components.iter().for_each(|inner| walk(inner, out));
                walk(accessory, out);
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for component in &message.extra.components {
        walk(component, &mut out);
    }
    if let Some(copy) = message.forwarded_copy() {
        for component in &copy.extra.components {
            walk(component, &mut out);
        }
    }
    out
}

pub(super) fn media_key(message: Id, component: &str, index: usize) -> String {
    format!("comp:{message}:{component}:{index}")
}

fn media_url(media: &Media, width: f64, height: f64) -> String {
    super::media_image::image_url(
        media.source(),
        false,
        width.round().max(1.) as u32,
        height.round().max(1.) as u32,
    )
}

fn emoji_wanted(emoji: &ComponentEmoji, out: &mut Vec<(String, String)>) {
    if let Some(id) = emoji.id {
        out.push((
            format!("custom:{id}"),
            format!("https://cdn.discordapp.com/emojis/{id}.webp?size=96"),
        ));
    } else if let Some(name) = &emoji.name
        && let Some(file) = dc_tokens::emoji_file(name)
    {
        out.push((
            format!("emoji:{name}"),
            format!("{}/assets/{file}", dc_proto::pin::WEBAPP_ORIGIN),
        ));
    }
}

fn collect_wanted(message: Id, component: &Component, out: &mut Vec<(String, String)>) {
    match component {
        Component::ActionRow { components, .. } | Component::Container { components, .. } => {
            for inner in components {
                collect_wanted(message, inner, out);
            }
        }
        Component::Section {
            components,
            accessory,
            ..
        } => {
            for inner in components {
                collect_wanted(message, inner, out);
            }
            collect_wanted(message, accessory, out);
        }
        Component::Button {
            emoji: Some(emoji), ..
        } => emoji_wanted(emoji, out),
        Component::Select(select) => {
            for option in &select.options {
                if let Some(emoji) = &option.emoji {
                    emoji_wanted(emoji, out);
                }
            }
        }
        Component::File { file, name, .. } => {
            let title = name
                .clone()
                .unwrap_or_else(|| file.url.rsplit('/').next().unwrap_or("file").to_owned());
            let kind = super::uploads::file_kind(&title, None);
            out.push((
                super::uploads::kind_icon_key(kind),
                super::uploads::kind_icon_url(kind),
            ));
        }
        Component::Thumbnail { id, media, .. } => {
            out.push((
                media_key(message, id, 0),
                media_url(media, THUMBNAIL * 2., THUMBNAIL * 2.),
            ));
        }
        Component::MediaGallery { id, items } => {
            for (index, item) in items.iter().enumerate() {
                let (width, height) = tile_size(items.len(), index, &item.media);
                out.push((
                    media_key(message, id, index),
                    media_url(&item.media, width * 2., height * 2.),
                ));
            }
        }
        Component::CheckpointCard { data, .. } => {
            out.extend(Root::checkpoint_card_wanted_images(data));
        }
        _ => {}
    }
}

/// Thumbnail: 85 by 85 (`custom-...` of module 232430's `nj`).
const THUMBNAIL: f64 = 85.;
/// The widest a V2 message gets: `min(600px, 100%)` (`container_uEFz2z` with the V2 modifier).
const V2_WIDTH: f32 = 600.;

/// The size a gallery picture is requested at: the largest tile of the dump (326 of 494), square.
fn tile_size(_count: usize, _index: usize, _media: &Media) -> (f64, f64) {
    (330., 330.)
}

/// The three dots of a pending interaction (`594808`): 7px circles 1.75 apart whose radius runs 0.8 to 1 of 3.5 and
/// whose opacity runs 0.3 to 1 on a triangle wave, 1200ms a cycle, each dot a quarter cycle behind the one before.
pub(super) fn dots(key: &str, tint: &'static str) -> AnyElement {
    let dot = |index: usize| {
        let name = SharedString::from(format!("{key}-dot-{index}"));
        div()
            .size(px(7.))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .rounded_full()
                    .bg(color(tint))
                    .size(px(7.))
                    .with_animation(
                        name,
                        Animation::new(Duration::from_millis(1200)).repeat(),
                        move |element, delta| {
                            let cycle = (delta - 0.25 * index as f32).rem_euclid(1.);
                            let wave = 1. - (2. * cycle - 1.).abs();
                            let size = 7. * (0.8 + 0.2 * wave);
                            element.size(px(size)).opacity(0.3 + 0.7 * wave)
                        },
                    ),
            )
    };
    div()
        .flex()
        .items_center()
        .gap(px(1.75))
        .child(dot(0))
        .child(dot(1))
        .child(dot(2))
        .into_any_element()
}

/// What a button looks like in each state: background, hover, pressed, border, text.
struct Look {
    background: &'static str,
    hover: &'static str,
    active: &'static str,
    border: &'static str,
    text: &'static str,
}

fn look(style: ButtonStyle) -> Look {
    match style {
        // `colorBrand`: primary and premium.
        ButtonStyle::Primary | ButtonStyle::Premium => Look {
            background: "--control-primary-background-default",
            hover: "--control-primary-background-hover",
            active: "--control-primary-background-active",
            border: "--control-primary-border-default",
            text: "--control-primary-text-default",
        },
        // `colorGreen`.
        ButtonStyle::Success => Look {
            background: "--control-connected-background-default",
            hover: "--control-connected-background-hover",
            active: "--control-connected-background-active",
            border: "--control-connected-border-default",
            text: "--white",
        },
        // `colorRed`.
        ButtonStyle::Destructive => Look {
            background: "--control-critical-primary-background-default",
            hover: "--control-critical-primary-background-hover",
            active: "--control-critical-primary-background-active",
            border: "--control-critical-primary-border-default",
            text: "--white",
        },
        // Secondary, and a link button (which is a secondary one with a launch icon).
        ButtonStyle::Secondary | ButtonStyle::Link => Look {
            background: "--control-secondary-background-default",
            hover: "--control-secondary-background-hover",
            active: "--control-secondary-background-active",
            border: "--border-muted",
            text: "--control-secondary-text-default",
        },
    }
}

/// The state a component draws in (module 911408).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Visual {
    Normal,
    Loading,
    Disabled,
}

#[derive(Clone, Copy)]
enum PictureMenu {
    MessageMedia { video: bool },
    StandaloneImage,
}

pub(super) fn is_video_media(media: &dc_state::components::Media) -> bool {
    if media
        .content_type
        .as_deref()
        .is_some_and(|ct| ct.to_ascii_lowercase().starts_with("video/"))
    {
        return true;
    }
    let path = media.url.split(['?', '#']).next().unwrap_or_default();
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".mp4") || lower.ends_with(".webm") || lower.ends_with(".mov")
}

impl Root {
    /// The components of a message, or nothing.
    pub(super) fn message_components(
        &self,
        message: &Message,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let components = &message.extra.components;
        if components.is_empty() {
            return None;
        }
        let v2 = message.flags & model::FLAG_IS_COMPONENTS_V2 != 0;
        let parts: Vec<AnyElement> = components
            .iter()
            .map(|component| {
                let part = self.component(message, component, false, cx);
                // Dump: a loose V2 component is at most 516 wide, a container 528.
                if v2 && !matches!(component, Component::Container { .. }) {
                    div()
                        .flex()
                        .flex_col()
                        .max_w(px(516.))
                        .child(part)
                        .into_any_element()
                } else {
                    part
                }
            })
            .collect();
        Some(
            div()
                .flex()
                .flex_col()
                .w_full()
                .gap(px(if v2 { 8. } else { 6. }))
                .when(v2, |this| this.max_w(px(V2_WIDTH)))
                .children(parts)
                .into_any_element(),
        )
    }

    /// How a component of this message draws: the pressed one loads, every other control waits.
    fn visual(&self, message: &Message, component: &Component) -> Visual {
        let Some(interaction) = self.stores.interactions.for_message(message.id) else {
            return Visual::Normal;
        };
        if interaction.state == InteractionState::Failed {
            return Visual::Normal;
        }
        if let InteractionKind::Component { component_id } = &interaction.kind
            && component_id == component.id()
        {
            return Visual::Loading;
        }
        if component.is_interactive() {
            Visual::Disabled
        } else {
            Visual::Normal
        }
    }

    /// The error text a failed press leaves under the row that holds the pressed component.
    fn failed_under(&self, message: &Message, holds: &[&Component]) -> Option<AnyElement> {
        let interaction = self.stores.interactions.for_message(message.id)?;
        if interaction.state != InteractionState::Failed {
            return None;
        }
        let InteractionKind::Component { component_id } = &interaction.kind else {
            return None;
        };
        holds
            .iter()
            .any(|component| component.contains(component_id))
            .then(|| {
                super::interaction_flow::failure_line(
                    interaction.error_message.as_deref(),
                    interaction.reason_code,
                )
            })
    }

    fn component(
        &self,
        message: &Message,
        component: &Component,
        inside_container: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match component {
            Component::ActionRow { components, .. } => {
                let held: Vec<&Component> = components.iter().collect();
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div().flex().flex_wrap().gap(px(8.)).children(
                            components
                                .iter()
                                .map(|inner| self.component(message, inner, inside_container, cx)),
                        ),
                    )
                    .children(
                        self.failed_under(message, &held)
                            .map(|line| div().my(px(4.)).child(line)),
                    )
                    .into_any_element()
            }
            Component::Button {
                id,
                custom_id,
                style,
                label,
                emoji,
                url,
                disabled,
                ..
            } => self.button(
                message,
                component,
                id,
                custom_id.as_deref(),
                *style,
                label.as_deref(),
                emoji.as_ref(),
                url.as_deref(),
                *disabled,
                cx,
            ),
            Component::Select(select) => self.component_select(message, component, select, cx),
            Component::TextInput(_) | Component::Label { .. } => {
                // These belong to a modal; in a message the official renderer shows its placeholder.
                self.unsupported()
            }
            Component::CheckpointCard { data, .. } => {
                if self.checkpoint_cards_enabled() || data["version"].as_u64() == Some(1) {
                    self.render_checkpoint_card_component(data, cx)
                } else {
                    self.unsupported()
                }
            }
            Component::Section {
                components,
                accessory,
                ..
            } => {
                let held: Vec<&Component> = std::iter::once(accessory.as_ref()).collect();
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex()
                            .gap(px(12.))
                            .justify_between()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.))
                                    // `verticallyCenterAlign_5m-AKz`: beside a button the text centers on it.
                                    .when(
                                        !matches!(accessory.as_ref(), Component::Thumbnail { .. }),
                                        |this| this.justify_center(),
                                    )
                                    .children(components.iter().map(|inner| {
                                        self.component(message, inner, inside_container, cx)
                                    })),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_start()
                                    .min_w(px(0.))
                                    .max_w(relative(0.5))
                                    .child(self.component(
                                        message,
                                        accessory,
                                        inside_container,
                                        cx,
                                    )),
                            ),
                    )
                    .children(self.failed_under(message, &held))
                    .into_any_element()
            }
            Component::TextDisplay { id, content } => {
                self.text_display(message, id, content, inside_container)
            }
            Component::Thumbnail {
                id,
                media,
                description,
                spoiler,
            } => {
                // `nZ` of module 232430: a spoiler thumbnail sits in the attachment ObscureWrapper.
                let hidden = *spoiler && self.component_spoiler_hidden(message.id, id);
                let picture = self.picture_with_kind(
                    message,
                    id,
                    (0, Some(&media.url)),
                    (THUMBNAIL as f32, THUMBNAIL as f32),
                    [8.; 4],
                    description.as_deref(),
                    is_video_media(media),
                    hidden,
                    PictureMenu::StandaloneImage,
                    cx,
                );
                self.spoiler_wrapped(message.id, id, hidden, (true, true), picture, cx)
            }
            Component::MediaGallery { id, items } => {
                self.gallery(message, id, items, inside_container, cx)
            }
            Component::File {
                id,
                file,
                name,
                size,
                spoiler,
            } => {
                // `np` of module 232430: the card is drawn at `opacity: 0` under the cover (`fileHidden_aMNXbv`).
                let hidden = *spoiler && self.component_spoiler_hidden(message.id, id);
                let card = self.file_component(message, file, name.as_deref(), *size, hidden, cx);
                self.spoiler_wrapped(message.id, id, hidden, (false, true), card, cx)
            }
            Component::Separator { divider, large, .. } => div()
                .w_full()
                .when(*large, |this| this.my(px(8.)))
                .when(*divider, |this| {
                    this.border_b_1()
                        .border_color(color("--background-mod-strong"))
                })
                .into_any_element(),
            Component::Container {
                id,
                accent_color,
                components,
                spoiler,
            } => {
                // `lx` of module 232430: an empty container draws nothing; a spoiler one is blurred under the cover
                // (`isHidden_rc97-L`) and nothing in it can be used.
                if components.is_empty() {
                    return div().into_any_element();
                }
                let hidden = *spoiler && self.component_spoiler_hidden(message.id, id);
                let was_inert = self
                    .components
                    .inert
                    .replace(hidden || self.components.inert.get());
                let accent = *accent_color;
                let body = div()
                    .relative()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .p(px(16.))
                    .overflow_hidden()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .bg(color("--background-surface-high"))
                    .when_some(accent, |this, accent| {
                        this.child(
                            div()
                                .absolute()
                                .top_0()
                                .left_0()
                                .h_full()
                                .w(px(4.))
                                .bg(gpui::rgb(accent)),
                        )
                    })
                    .children(
                        components
                            .iter()
                            .map(|inner| self.component(message, inner, true, cx)),
                    )
                    .into_any_element();
                self.components.inert.set(was_inert);
                self.spoiler_wrapped(message.id, id, hidden, (true, false), body, cx)
            }
        }
    }

    /// `true` while a spoiler component of this message is still covered (see [`spoiler_hidden`]); RevealAllSpoilers
    /// (not in the pinned client) opens every one of a message it opened.
    fn component_spoiler_hidden(&self, message: Id, key: &str) -> bool {
        spoiler_hidden(
            &self.components.revealed,
            message,
            key,
            self.spoilers_shown()
                || super::plugin_hooks::all_spoilers_revealed(&self.revealed, message),
        )
    }

    /// The attachment ObscureWrapper around a component (module 302031, reason SPOILER): the content under the
    /// cover, which opens it on a click and is gone afterwards. The content is drawn in the same frame as its cover,
    /// so a spoiler is never seen uncovered.
    fn spoiler_wrapped(
        &self,
        message: Id,
        key: &str,
        hidden: bool,
        (blur, fit): (bool, bool),
        content: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !hidden {
            return content;
        }
        let reveal = (message, key.to_owned());
        div()
            .relative()
            .flex()
            .flex_col()
            .when(fit, |this| this.self_start())
            .rounded(px(8.))
            .overflow_hidden()
            .bg(color("--spoiler-hidden-background"))
            .child(content)
            .child(
                super::media_image::spoiler_cover(&format!("comp-spoiler-{message}-{key}"), blur)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.components.revealed.insert(reveal.clone());
                        cx.stop_propagation();
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    /// `nJ`: what a component the client does not know is drawn as.
    fn unsupported(&self) -> AnyElement {
        div()
            .text_size(px(14.))
            .line_height(px(18.))
            .text_color(color("--text-muted"))
            .child("Please update Discord to view this message")
            .into_any_element()
    }

    fn text_display(
        &self,
        message: &Message,
        id: &str,
        content: &str,
        inside_container: bool,
    ) -> AnyElement {
        let key = (
            message.id,
            40_000 + id.bytes().map(u32::from).sum::<u32>() % 5000 * 16,
        );
        // Inside a container the text is `reduced` (14/19.25), outside it 16/22 (dumps of v2-container-p0 and
        // v2-bare-p0: the text display is 27.5 + 8 + 19.25, respectively 27.5 + 8 + 22, tall). gpui rounds a measured
        // text leaf UP to a whole pixel (taffy.rs), so a 19.25 line became 20 and the message drifted; the line
        // box is therefore given its exact height and the text inside it a whole-pixel line.
        let (size, line, box_height) = if inside_container {
            (14., 19., 19.25)
        } else {
            (16., 22., 22.)
        };
        let paragraph = |text: &str| {
            div()
                .min_h(px(box_height))
                .child(self.embed_text_sized(text, key, size, line))
                .into_any_element()
        };
        let mut parts: Vec<AnyElement> = Vec::new();
        let mut rest = String::new();
        let mut lines = content.lines().peekable();
        while let Some(text_line) = lines.next() {
            // The markup CSS (`.markup h1/h2/h3`): 24/33, 20/27.5, 16/22 bold, 16 above (none on the first
            // block of a text display) and 8 below.
            let heading = [("### ", 16., 22.), ("## ", 20., 27.5), ("# ", 24., 33.)]
                .into_iter()
                .find_map(|(prefix, size, line_height)| {
                    text_line
                        .strip_prefix(prefix)
                        .map(|text| (text, size, line_height))
                });
            if let Some((heading, size, line_height)) = heading {
                let first = parts.is_empty() && rest.is_empty();
                if !rest.is_empty() {
                    parts.push(paragraph(&std::mem::take(&mut rest)));
                }
                parts.push(
                    div()
                        .text_size(px(size))
                        .line_height(px(line_height))
                        .font_weight(FontWeight(700.))
                        .text_color(color("--text-strong"))
                        .when(heading.len() < 36, |this| this.h(px(line_height)))
                        .when(!first, |this| this.mt(px(16.)))
                        .when(lines.peek().is_some(), |this| this.mb(px(8.)))
                        .child(heading.to_owned())
                        .into_any_element(),
                );
            } else {
                if !rest.is_empty() {
                    rest.push('\n');
                }
                rest.push_str(text_line);
            }
        }
        if !rest.is_empty() {
            parts.push(paragraph(&rest));
        }
        div().flex().flex_col().children(parts).into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn picture_with_kind(
        &self,
        message: &Message,
        id: &str,
        (index, url): (usize, Option<&str>),
        (width, height): (f32, f32),
        corners: [f32; 4],
        description: Option<&str>,
        video: bool,
        obscured: bool,
        menu_kind: PictureMenu,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = media_key(message.id, id, index);
        let shown = self.images.get(&key).cloned();
        let [tl, tr, br, bl] = corners.map(px);
        let interactive = !obscured && !self.components.inert.get() && url.is_some();
        let alt = interactive
            .then(|| self.alt_text_overlay_for(format!("comp-alt-{key}"), description, cx))
            .flatten();
        // A right press on a gallery tile opens the message's menu with this media item (module 232430 `nP` calls
        // `getOnMediaItemContextMenu`, built by `VL` of module 21299 for any message but an ephemeral one); module
        // 761304 then adds the image/video and link groups.
        // A Thumbnail (module 232430 `nZ`) falls through to the standalone Image Actions menu (module 177079).
        let menu = match menu_kind {
            PictureMenu::MessageMedia { .. } => url
                .filter(|_| message.flags & (1 << 6) == 0)
                .map(str::to_owned),
            PictureMenu::StandaloneImage => url.filter(|u| !u.is_empty()).map(str::to_owned),
        };
        let weak = self.weak.clone();
        let clicked = message.clone();
        let open_key = key.clone();
        div()
            .id(SharedString::from(format!("comp-media-{key}")))
            .relative()
            .overflow_hidden()
            .when(interactive, |this| {
                let probe = self.anchor_probe(super::lightbox::source_key(&key));
                let (hover_msg, hover_key, press_msg, press_key) = (
                    clicked.clone(),
                    open_key.clone(),
                    clicked.clone(),
                    open_key.clone(),
                );
                this.cursor_pointer()
                    .child(probe)
                    .on_hover(cx.listener(move |this, inside: &bool, _, _| {
                        if *inside {
                            this.preload_lightbox_item(&hover_msg, &hover_key);
                        }
                    }))
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(move |this, _, _, _| {
                            this.preload_lightbox_item(&press_msg, &press_key);
                        }),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_lightbox(&clicked, &open_key, cx);
                        cx.stop_propagation();
                    }))
            })
            .when_some(menu, |this, url| {
                this.on_mouse_up(
                    gpui::MouseButton::Right,
                    move |event: &gpui::MouseUpEvent, _, app: &mut gpui::App| {
                        let (url, key) = (url.clone(), key.clone());
                        let pos = event.position;
                        match menu_kind {
                            PictureMenu::MessageMedia { video } => {
                                let _ = weak.update(app, |this, _| {
                                    this.menu_hit = Some((
                                        pos,
                                        if video {
                                            super::menu::Hit::Video {
                                                src: url.clone(),
                                                url,
                                            }
                                        } else {
                                            super::menu::Hit::Media { url, key }
                                        },
                                    ));
                                });
                            }
                            PictureMenu::StandaloneImage => {
                                let _ = weak.update(app, |this, cx| {
                                    this.open_image_context_menu(url, Some(key), pos, cx);
                                });
                            }
                        }
                    },
                )
            })
            .flex_none()
            .w(px(width))
            .h(px(height))
            .rounded_tl(tl)
            .rounded_tr(tr)
            .rounded_br(br)
            .rounded_bl(bl)
            .bg(color("--background-base-low"))
            .when_some(shown, |this, image| {
                this.child(
                    img(image)
                        .w(px(width))
                        .h(px(height))
                        .rounded_tl(tl)
                        .rounded_tr(tr)
                        .rounded_br(br)
                        .rounded_bl(bl)
                        .object_fit(gpui::ObjectFit::Cover),
                )
            })
            .when(video && !obscured, |this| {
                this.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .size(px(44.))
                                .rounded_full()
                                .bg(gpui::rgba(0x0000_0099))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(icon("clips_play", 20., "--white")),
                        ),
                )
            })
            .children(alt)
            .into_any_element()
    }

    /// The media gallery, laid out as module 394839 does inside a V2 message (max width 600, the column's width when
    /// that is less): 1 = the picture's own shape within the width by 350, never enlarged; 2 = two tiles of (W-4)/2;
    /// 3 = a large 2/3 tile and two stacked; 4 = a 2 x 2 grid of (W-4)/2 by 173; more = a single or a pair for the
    /// remainder of the count by 3, then rows of three (W-8)/3 squares. Gaps are 4, outer corners 8, inner 2 (dump).
    fn gallery(
        &self,
        message: &Message,
        id: &str,
        items: &[GalleryItem],
        inside_container: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let width: f32 = if inside_container { 494. } else { 516. };
        let count = items.len();
        // One grid row: (index, width, height) per tile.
        let mut rows: Vec<Vec<(usize, f32, f32)>> = Vec::new();
        let half = ((width - 4.) / 2.).round();
        let mut next = 0;
        let single = |index: usize| {
            let media = &items[index].media;
            let (w, h) = if media.width > 0 && media.height > 0 {
                (media.width as f32, media.height as f32)
            } else {
                (256., 256.)
            };
            let scale = (width / w).min(350. / h).min(1.);
            (index, w * scale, h * scale)
        };
        match count {
            0 => {}
            1 => rows.push(vec![single(0)]),
            2 => rows.push(vec![(0, half, half), (1, half, half)]),
            3 => {}
            4 => {
                rows.push(vec![(0, half, 173.), (1, half, 173.)]);
                rows.push(vec![(2, half, 173.), (3, half, 173.)]);
            }
            _ => {
                match count % 3 {
                    1 => {
                        rows.push(vec![single(0)]);
                        next = 1;
                    }
                    2 => {
                        rows.push(vec![(0, half, half), (1, half, half)]);
                        next = 2;
                    }
                    _ => {}
                }
                let third = ((width - 8.) / 3.).round();
                for chunk in (next..count).collect::<Vec<_>>().chunks(3) {
                    rows.push(chunk.iter().map(|&index| (index, third, third)).collect());
                }
            }
        }
        let corner = |row: usize, col: usize, cols: usize, total: usize| -> [f32; 4] {
            let (top, bottom) = (row == 0, row + 1 == total);
            let (left, right) = (col == 0, col + 1 == cols);
            let pick = |outer: bool| if outer { 8. } else { 2. };
            [
                pick(top && left),
                pick(top && right),
                pick(bottom && right),
                pick(bottom && left),
            ]
        };
        let body = if count == 3 {
            // Dump (v2-container-p0): 326.67 square beside two 163.33 x 161.33, no rounding.
            let large = 2. * (width - 4.) / 3.;
            let small = (large - 4.) / 2.;
            div()
                .flex()
                .gap(px(4.))
                .child(self.gallery_tile(
                    message,
                    id,
                    items,
                    (0, large, large),
                    [8., 2., 2., 8.],
                    cx,
                ))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(self.gallery_tile(
                            message,
                            id,
                            items,
                            (1, width - 4. - large, small),
                            [2., 8., 2., 2.],
                            cx,
                        ))
                        .child(self.gallery_tile(
                            message,
                            id,
                            items,
                            (2, width - 4. - large, small),
                            [2., 2., 8., 2.],
                            cx,
                        )),
                )
        } else {
            let total = rows.len();
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .children(rows.iter().enumerate().map(|(row, cells)| {
                    div()
                        .flex()
                        .gap(px(4.))
                        .children(cells.iter().enumerate().map(|(col, &(index, w, h))| {
                            let corners = if cells.len() == 1 && total == 1 {
                                [8.; 4]
                            } else {
                                corner(row, col, cells.len(), total)
                            };
                            self.gallery_tile(message, id, items, (index, w, h), corners, cx)
                        }))
                }))
        };
        // Dump: a single picture's wrapper is 259 high around its 256 square (3 below it); the other layouts have none.
        div()
            .w_full()
            .child(body)
            .when(count == 1, |this| this.pb(px(3.)))
            .into_any_element()
    }

    /// One tile of a gallery. A spoiler item is covered as an attachment of the mosaic is (module 96782 wraps it in
    /// the attachment ObscureWrapper whenever `getObscureReason`, 294520 `tt`, names SPOILER), one item at a time.
    fn gallery_tile(
        &self,
        message: &Message,
        id: &str,
        items: &[GalleryItem],
        (index, w, h): (usize, f32, f32),
        corners: [f32; 4],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let item = &items[index];
        let key = spoiler_key(id, Some(index));
        let hidden = item.spoiler && self.component_spoiler_hidden(message.id, &key);
        let video = is_video_media(&item.media);
        let tile = self.picture_with_kind(
            message,
            id,
            (index, Some(&item.media.url)),
            (w, h),
            corners,
            item.description.as_deref(),
            video,
            hidden,
            PictureMenu::MessageMedia { video },
            cx,
        );
        if !hidden {
            return tile;
        }
        let [tl, tr, br, bl] = corners.map(px);
        let reveal = (message.id, key.clone());
        div()
            .relative()
            .flex_none()
            .w(px(w))
            .h(px(h))
            .rounded_tl(tl)
            .rounded_tr(tr)
            .rounded_br(br)
            .rounded_bl(bl)
            .overflow_hidden()
            .bg(color("--spoiler-hidden-background"))
            .child(tile)
            .child(
                super::media_image::spoiler_cover(
                    &format!("comp-spoiler-{}-{key}", message.id),
                    true,
                )
                .rounded_tl(tl)
                .rounded_tr(tr)
                .rounded_br(br)
                .rounded_bl(bl)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.components.revealed.insert(reveal.clone());
                    cx.stop_propagation();
                    cx.notify();
                })),
            )
            .into_any_element()
    }

    /// The File component: the plaintext card's frame (`container_BOOBu-`), a link-colored name and the size under it.
    fn file_component(
        &self,
        message: &Message,
        file: &Media,
        name: Option<&str>,
        size: Option<u64>,
        hidden: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let title = name
            .map(str::to_owned)
            .unwrap_or_else(|| file.url.rsplit('/').next().unwrap_or("file").to_owned());
        let url = file.url.clone();
        let label = title.clone();
        let kind = super::uploads::file_kind(&title, None);
        let icon = self
            .images
            .get(&super::uploads::kind_icon_key(kind))
            .cloned();
        // Dump (file_-9z-XO): 432 x 74, padding 16, border 1 --border-subtle, radius 8, icon 30 x 40 with 8 after it,
        // name 16/20 link colour, size 12/16 muted.
        div()
            .id(SharedString::from(format!(
                "comp-file-{}-{}",
                message.id, title
            )))
            .w(px(432.))
            .max_w_full()
            .p(px(16.))
            .rounded(px(8.))
            .border_1()
            .border_color(color("--border-subtle"))
            .bg(color("--background-surface-high"))
            .cursor_pointer()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .flex_none()
                    .w(px(30.))
                    .h(px(40.))
                    .when_some(icon, |this, image| {
                        this.child(img(image).w(px(30.)).h(px(40.)))
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(px(16.))
                            .line_height(px(20.))
                            .text_color(color("--text-link"))
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .child(title),
                    )
                    .when_some(size, |this, size| {
                        this.child(
                            div()
                                .text_size(px(12.))
                                .line_height(px(16.))
                                .text_color(color("--text-muted"))
                                .child(humanize_filesize(size)),
                        )
                    }),
            )
            .when(hidden, |this| this.invisible())
            .when(!hidden && !self.components.inert.get(), |this| {
                this.on_click(cx.listener(move |this, _, _, cx| this.follow_link(&url, &label, cx)))
            })
            .into_any_element()
    }

    /// An emoji of a button or an option: 20px, from the images the message asked for.
    fn component_emoji(&self, emoji: &ComponentEmoji, size: f32) -> Option<AnyElement> {
        let key = match (&emoji.id, &emoji.name) {
            (Some(id), _) => format!("custom:{id}"),
            (None, Some(name)) => format!("emoji:{name}"),
            _ => return None,
        };
        let shown = self.images.get(&key).cloned();
        Some(
            div()
                .flex_none()
                .size(px(size))
                .when_some(shown, |this, image| this.child(img(image).size(px(size))))
                .into_any_element(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn button(
        &self,
        message: &Message,
        component: &Component,
        id: &str,
        custom_id: Option<&str>,
        style: ButtonStyle,
        label: Option<&str>,
        emoji: Option<&ComponentEmoji>,
        url: Option<&str>,
        disabled: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let visual = self.visual(message, component);
        let colors = look(style);
        let link = style == ButtonStyle::Link;
        // `V` of module 232430: a Premium button with a SKU names the SKU and its price itself, with the shop icon
        // before it; it loads until the SKU is known and opens the store's details modal instead of interacting.
        let premium = match component {
            Component::Button {
                sku_id: Some(sku), ..
            } if style == ButtonStyle::Premium => Some(self.premium_button_state(*sku)),
            _ => None,
        };
        let premium_label = match &premium {
            Some(super::app_storefront::PremiumButton::Buy { label, .. }) => Some(label.clone()),
            Some(super::app_storefront::PremiumButton::Unavailable) => {
                Some(dc_intl::t("CHa0vN").to_owned())
            }
            _ => None,
        };
        let label = if premium.is_some() {
            premium_label.as_deref()
        } else {
            label
        };
        let disabled = disabled
            || matches!(
                premium,
                Some(super::app_storefront::PremiumButton::Unavailable)
            );
        let premium_loading =
            matches!(premium, Some(super::app_storefront::PremiumButton::Loading));
        let inert = disabled
            || visual != Visual::Normal && !link
            || (link && url.is_none())
            || premium_loading
            || self.components.inert.get();
        let key = format!("comp-{}-{id}", message.id);
        let handle = self.stop(&key, cx);
        let (message_id, component_id) = (message.id, id.to_owned());
        let target = url.map(str::to_owned);
        let text = label.unwrap_or_default().to_owned();
        let _ = custom_id;
        let loading = visual == Visual::Loading || premium_loading;
        let content = div()
            .flex()
            .items_center()
            .justify_center()
            .m_auto()
            .min_w(px(32.))
            .when(loading, |this| this.invisible())
            // `shopIcon_ZMR-xe`: ShopIcon `xs` (16) in white, 4 before what follows.
            .when(premium.is_some(), |this| {
                this.child(
                    div()
                        .flex()
                        .items_center()
                        .mr(px(4.))
                        .child(icon("shop", 16., "--white")),
                )
            })
            .when_some(
                emoji.and_then(|emoji| self.component_emoji(emoji, 20.)),
                |this, shown| {
                    this.child(
                        div()
                            .when(label.is_some(), |this| this.mr(px(4.)))
                            .child(shown),
                    )
                },
            )
            .when(label.is_some(), |this| {
                this.child(
                    div()
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .child(text.clone()),
                )
            })
            .when(link, |this| {
                this.child(
                    div()
                        .ml(px(8.))
                        .child(icon("access_launch", 16., colors.text)),
                )
            });
        let element = div()
            .id(SharedString::from(key))
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .h(px(32.))
            .min_w(px(60.))
            .px(px(11.))
            .py(px(3.))
            .rounded(px(8.))
            .border_1()
            .border_color(color(colors.border))
            .bg(color(colors.background))
            .text_color(color(colors.text))
            .text_size(px(14.))
            .line_height(px(18.))
            .font_weight(FontWeight(500.))
            .rule(motion::Rule::Button)
            .child(content)
            .when(loading, |this| {
                this.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(dots(&format!("btn-{}-{id}", message.id), colors.text)),
                )
            });
        let element = if inert {
            element
                .when(disabled || visual == Visual::Disabled, |this| {
                    this.opacity(0.5)
                })
                .cursor_not_allowed()
        } else {
            let hover = colors.hover;
            let active = colors.active;
            element
                .cursor_pointer()
                .hover(move |style| style.bg(color(hover)))
                .active(move |style| style.bg(color(active)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(premium) = &premium {
                        this.open_premium_button(premium.clone(), cx);
                    } else if link {
                        if let Some(url) = &target {
                            this.follow_link(url, "", cx);
                        }
                    } else {
                        this.press_button(message_id, &component_id, cx);
                    }
                }))
        };
        focusable(
            element,
            &handle,
            !inert && self.modal_open() == 0,
            self.keyboard_mode(),
        )
        .into_any_element()
    }

    /// What a select shows as its value: what was chosen, else what the payload preselected.
    pub(super) fn select_values(&self, container: &str, select: &Select) -> Vec<(String, String)> {
        match self.stores.interactions.value(container, &select.id) {
            Some(Chosen::Strings(values)) => values
                .iter()
                .map(|value| (value.clone(), option_label(select, value)))
                .collect(),
            Some(Chosen::Entities(values)) => values.clone(),
            Some(Chosen::Text(_)) => Vec::new(),
            None if select.kind == model::STRING_SELECT => select
                .options
                .iter()
                .filter(|option| option.default)
                .map(|option| (option.value.clone(), option.label.clone()))
                .collect(),
            None => select
                .default_values
                .iter()
                .map(|known| {
                    let value = known.id.to_string();
                    let label = self.entity_label(known.kind, known.id);
                    (value, label)
                })
                .collect(),
        }
    }

    fn component_select(
        &self,
        message: &Message,
        component: &Component,
        select: &Select,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let visual = self.visual(message, component);
        let container = message.id.to_string();
        let shown = self.select_values(&container, select);
        let open = self
            .components
            .open
            .as_ref()
            .filter(|open| open.message == message.id && open.component == select.id);
        let list_open = open.is_some();
        let multi = select.max_values > 1;
        let shown = match open {
            Some(open) if multi => open.draft.clone(),
            _ => shown,
        };
        let inert = select.disabled || visual != Visual::Normal || self.components.inert.get();
        let key = format!("comp-{}-{}", message.id, select.id);
        let handle = self.stop(&key, cx);
        let (message_id, component_id) = (message.id, select.id.clone());
        let placeholder = select
            .placeholder
            .clone()
            .unwrap_or_else(|| "Make a selection".to_owned());
        let value: AnyElement = if shown.is_empty() {
            div()
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .text_color(color("--text-subtle"))
                .child(placeholder)
                .into_any_element()
        } else if multi {
            div()
                .flex()
                .flex_wrap()
                .gap(px(4.))
                .children(shown.iter().map(|(_, label)| {
                    div()
                        .flex()
                        .items_center()
                        .h(px(20.))
                        .px(px(8.))
                        .py(px(6.))
                        .rounded(px(3.))
                        .max_w(px(230.))
                        .bg(color("--background-base-low"))
                        .text_color(color("--interactive-text-active"))
                        .text_size(px(14.))
                        .line_height(px(18.))
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .child(label.clone())
                }))
                .into_any_element()
        } else {
            div()
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .child(shown[0].1.clone())
                .into_any_element()
        };
        let anchor_key = format!("comp-select-anchor-{message_id}-{component_id}");
        let control = div()
            .id(SharedString::from(key))
            .relative()
            .child(self.anchor_probe(&anchor_key))
            .flex()
            .items_center()
            .min_h(px(40.))
            .w_full()
            .py(px(8.))
            .pl(px(12.))
            .pr(px(8.))
            .gap(px(8.))
            .rounded(px(8.))
            .border_1()
            .border_color(if list_open {
                color("--text-brand")
            } else {
                color("--input-border-default")
            })
            .bg(color("--input-background-default"))
            .text_size(px(16.))
            .line_height(px(20.))
            .font_weight(FontWeight(500.))
            .text_color(color("--text-default"))
            .when(select.disabled, |this| this.opacity(0.6))
            .child(div().flex_1().min_w(px(0.)).child(value))
            .child(icon("settings_select_chevron", 20., "--text-default").when(
                list_open,
                |this| {
                    this.with_transformation(gpui::Transformation::rotate(gpui::percentage(0.5)))
                },
            ));
        let control = if inert {
            control.cursor_not_allowed()
        } else {
            control
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.toggle_select(message_id, &component_id, window, cx);
                }))
        };
        let control = focusable(
            control,
            &handle,
            !inert && self.modal_open() == 0,
            self.keyboard_mode(),
        );
        let held = [component];
        div()
            .flex()
            .flex_col()
            .w(px(400.))
            .max_w_full()
            .child(
                div()
                    .relative()
                    .w_full()
                    .child(control)
                    .when_some(open, |this, open| {
                        this.child(self.select_list(message, select, open, cx))
                    }),
            )
            .children(self.failed_under(message, &held))
            .into_any_element()
    }

    /// The list under an open select (`popout_uFkqU2`): five options in view, the rest scrolls.
    fn select_list(
        &self,
        message: &Message,
        select: &Select,
        open: &OpenSelect,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let multi = select.max_values > 1;
        let query = open
            .search
            .as_ref()
            .map(|search| search.read(cx).text().to_lowercase())
            .unwrap_or_default();
        let chosen: Vec<&str> = if multi {
            open.draft.iter().map(|(value, _)| value.as_str()).collect()
        } else {
            self.stores
                .interactions
                .value(&message.id.to_string(), &select.id)
                .map(|held| match held {
                    Chosen::Strings(values) => values.iter().map(String::as_str).collect(),
                    Chosen::Entities(values) => {
                        values.iter().map(|(value, _)| value.as_str()).collect()
                    }
                    Chosen::Text(_) => Vec::new(),
                })
                .unwrap_or_default()
        };
        // (value, label, description, emoji, avatar)
        struct Row {
            value: String,
            label: String,
            description: Option<String>,
            emoji: Option<ComponentEmoji>,
            avatar: Option<String>,
        }
        let rows: Vec<Row> = if select.kind == model::STRING_SELECT {
            select
                .options
                .iter()
                .map(|option| Row {
                    value: option.value.clone(),
                    label: option.label.clone(),
                    description: option.description.clone(),
                    emoji: option.emoji.clone(),
                    avatar: None,
                })
                .collect()
        } else {
            self.entity_options(message.channel_id, select, &query)
                .into_iter()
                .map(|entity| Row {
                    value: entity.value,
                    label: entity.label,
                    description: None,
                    emoji: None,
                    avatar: entity.avatar.map(|(key, _)| key),
                })
                .collect()
        };
        let (message_id, component_id) = (message.id, select.id.clone());
        let items: Vec<AnyElement> = rows
            .iter()
            .enumerate()
            .map(|(index, row)| {
                let picked = chosen.contains(&row.value.as_str());
                let (value, label) = (row.value.clone(), row.label.clone());
                let component = component_id.clone();
                div()
                    .id(SharedString::from(format!(
                        "comp-opt-{message_id}-{component_id}-{index}"
                    )))
                    .flex_none()
                    .flex()
                    .items_center()
                    .p(px(8.))
                    .text_size(px(16.))
                    .cursor_pointer()
                    .rule(motion::Rule::ListBoxItem)
                    .when(picked, |this| {
                        this.bg(color("--interactive-background-selected"))
                    })
                    .hover(|style| {
                        style
                            .bg(color("--interactive-background-hover"))
                            .text_color(color("--interactive-text-hover"))
                    })
                    .when(multi, |this| {
                        this.child(
                            div()
                                .flex_none()
                                .mr(px(8.))
                                .size(px(20.))
                                .rounded(px(6.))
                                .border_1()
                                .border_color(color("--interactive-text-default"))
                                .when(picked, |this| {
                                    this.bg(color("--brand-500")).child(icon(
                                        "checkbox_check",
                                        18.,
                                        "--white",
                                    ))
                                }),
                        )
                    })
                    .when_some(
                        row.emoji
                            .as_ref()
                            .and_then(|emoji| self.component_emoji(emoji, 16.)),
                        |this, shown| this.child(div().mr(px(8.)).child(shown)),
                    )
                    .when_some(
                        row.avatar
                            .as_ref()
                            .and_then(|key| self.images.get(key).cloned()),
                        |this, image| {
                            this.child(
                                div()
                                    .mr(px(8.))
                                    .flex_none()
                                    .size(px(24.))
                                    .rounded_full()
                                    .overflow_hidden()
                                    .child(img(image).size(px(24.))),
                            )
                        },
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .text_size(px(14.))
                            .line_height(px(18.))
                            .child(
                                div()
                                    .mb(px(4.))
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .whitespace_nowrap()
                                    .text_color(color(if picked {
                                        "--interactive-text-active"
                                    } else {
                                        "--text-strong"
                                    }))
                                    .child(row.label.clone()),
                            )
                            .when_some(row.description.clone(), |this, description| {
                                this.child(
                                    div()
                                        .text_color(color("--interactive-text-default"))
                                        .child(description),
                                )
                            }),
                    )
                    .when(picked && !multi, |this| {
                        this.child(icon("select_check", 20., "--brand-500"))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.pick_option(message_id, &component, &value, &label, cx);
                    }))
                    .into_any_element()
            })
            .collect();
        let searchable = open.search.is_some();
        let anchor_key = format!("comp-select-anchor-{message_id}-{component_id}");
        let est_h = (items.len().min(5) as f32 * 38. + if searchable { 56. } else { 8. }).max(96.);
        let flip_up = self
            .tip_anchors
            .borrow()
            .get(anchor_key.as_str())
            .copied()
            .is_some_and(|b| {
                let below = self.viewport.1 - f32::from(b.bottom()) - 12.;
                below < est_h && f32::from(b.top()) - 12. > below
            });
        deferred(
            outside(
                div().id(SharedString::from(format!(
                    "comp-list-{message_id}-{component_id}"
                ))),
                Layer::ComponentSelect,
                cx,
            )
            .occlude()
            .absolute()
            .when(!flip_up, |d| d.top(px(48.)).rounded_b(px(4.)))
            .when(flip_up, |d| d.bottom(px(48.)).rounded_t(px(4.)))
            .left_0()
            .right_0()
            .border_1()
            .border_color(color("--border-subtle"))
            .bg(color("--background-surface-higher"))
            .shadow(vec![super::shadow_high()])
            .when_some(
                open.search.clone().filter(|_| searchable),
                |this, search| {
                    this.child(
                        div()
                            .px(px(12.))
                            .py(px(10.))
                            .border_b_1()
                            .border_color(color("--border-subtle"))
                            .child(search),
                    )
                },
            )
            .child(
                div()
                    .id(SharedString::from(format!(
                        "comp-scroll-{message_id}-{component_id}"
                    )))
                    .max_h(px(5. * 38.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .when(items.is_empty(), |this| {
                        this.child(
                            div()
                                .p(px(12.))
                                .text_size(px(14.))
                                .text_color(color("--text-muted"))
                                .child("No results"),
                        )
                    })
                    .children(items),
            ),
        )
        .with_priority(2)
        .into_any_element()
    }

    /// The name an id of an entity select is drawn with.
    pub(super) fn entity_label(&self, kind: EntityKind, id: Id) -> String {
        match kind {
            EntityKind::User => self
                .stores
                .users
                .get(&id)
                .map(|user| user.display_name().to_owned())
                .unwrap_or_else(|| id.to_string()),
            EntityKind::Role => self
                .guild
                .and_then(|guild| self.stores.guilds.iter().find(|known| known.id == guild))
                .and_then(|guild| guild.roles.get(&id))
                .map(|name| format!("@{name}"))
                .unwrap_or_else(|| id.to_string()),
            EntityKind::Channel => self
                .stores
                .guilds
                .iter()
                .flat_map(|guild| &guild.channels)
                .find(|channel| channel.id == id)
                .map(|channel| format!("# {}", channel.name))
                .unwrap_or_else(|| id.to_string()),
        }
    }

    /// What an entity select lists: at most fifteen, filtered by what was typed.
    pub(super) fn entity_options(&self, channel: Id, select: &Select, query: &str) -> Vec<Entity_> {
        let guild = self.stores.guilds.iter().find(|known| {
            Some(known.id) == self.guild || known.channels.iter().any(|c| c.id == channel)
        });
        let mut out: Vec<Entity_> = Vec::new();
        let wants_users = matches!(select.kind, model::USER_SELECT | model::MENTIONABLE_SELECT);
        let wants_roles = matches!(select.kind, model::ROLE_SELECT | model::MENTIONABLE_SELECT);
        if wants_users {
            if let Some(guild) = guild {
                for member in self.stores.members.of(guild.id) {
                    out.push(self.user_entity(&member.user, member.nick.as_deref()));
                }
            }
            if out.is_empty() {
                let mut seen = std::collections::HashSet::new();
                for known in self.stores.messages.get(&channel).into_iter().flatten() {
                    if seen.insert(known.author.id) {
                        out.push(self.user_entity(&known.author, None));
                    }
                }
            }
        }
        if wants_roles && let Some(guild) = guild {
            let mut roles: Vec<(&Id, &String)> = guild
                .roles
                .iter()
                .filter(|(id, _)| **id != guild.id)
                .collect();
            roles.sort_by(|a, b| a.1.cmp(b.1));
            for (id, name) in roles {
                out.push(Entity_ {
                    value: id.to_string(),
                    label: format!("@{name}"),
                    avatar: None,
                });
            }
        }
        if select.kind == model::CHANNEL_SELECT
            && let Some(guild) = guild
        {
            for channel in &guild.channels {
                let raw = match channel.kind {
                    dc_state::ChannelKind::Text => 0,
                    dc_state::ChannelKind::Voice => 2,
                    dc_state::ChannelKind::Category => 4,
                    dc_state::ChannelKind::Other(other) => other,
                };
                if select.channel_types.is_empty() || select.channel_types.contains(&raw) {
                    out.push(Entity_ {
                        value: channel.id.to_string(),
                        label: format!("# {}", channel.name),
                        avatar: None,
                    });
                }
            }
        }
        let query = query.trim().trim_start_matches(['@', '#']).trim();
        out.retain(|entity| {
            query.is_empty()
                || entity
                    .label
                    .trim_start_matches(['@', '#', ' '])
                    .to_lowercase()
                    .contains(query)
        });
        out.truncate(15);
        out
    }

    fn user_entity(&self, user: &dc_state::User, nick: Option<&str>) -> Entity_ {
        let (key, url) = super::avatar_source(user);
        Entity_ {
            value: user.id.to_string(),
            label: nick.unwrap_or_else(|| user.display_name()).to_owned(),
            avatar: Some((key, url)),
        }
    }
}

/// `humanize.filesize` of module 796873 (the File component, 905394): base 1024, no decimals below 1 KB and two above,
/// "bytes", "KB", "MB", ..., a comma between thousands, "0 bytes" for nothing.
pub(super) fn humanize_filesize(bytes: u64) -> String {
    if bytes == 0 {
        return "0 bytes".to_owned();
    }
    let units = ["bytes", "KB", "MB", "GB", "TB", "PB"];
    let value = bytes as f64;
    let mut index = units.len() - 1;
    for position in 0..units.len() {
        if value < 1024f64.powi(position as i32 + 1) {
            index = position;
            break;
        }
    }
    let scaled = value / 1024f64.powi(index as i32);
    let decimals = if bytes < 1024 { 0 } else { 2 };
    let text = format!("{scaled:.decimals$}");
    let (whole, fraction) = text.split_once('.').unwrap_or((&text, ""));
    let mut grouped = String::new();
    for (place, digit) in whole.chars().enumerate() {
        if place > 0 && (whole.len() - place) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    if fraction.is_empty() {
        format!("{grouped} {}", units[index])
    } else {
        format!("{grouped}.{fraction} {}", units[index])
    }
}

/// The label of a string select's value.
fn option_label(select: &Select, value: &str) -> String {
    select
        .options
        .iter()
        .find(|option| option.value == value)
        .map(|option| option.label.clone())
        .unwrap_or_else(|| value.to_owned())
}

#[cfg(test)]
mod tests {
    use super::{humanize_filesize, spoiler_hidden, spoiler_key};
    use std::collections::HashSet;

    #[test]
    fn a_spoiler_stays_covered_until_its_own_item_is_clicked() {
        let mut revealed = HashSet::new();
        let (thumbnail, second, third) = (
            spoiler_key("0,1", None),
            spoiler_key("2", Some(1)),
            spoiler_key("2", Some(2)),
        );
        assert_eq!(thumbnail, "0,1");
        assert_eq!(second, "2#1");
        assert!(spoiler_hidden(&revealed, 7, &thumbnail, false));
        assert!(spoiler_hidden(&revealed, 7, &second, false));
        // A click opens that item only: the next gallery item and the same id of another message stay covered.
        revealed.insert((7, second.clone()));
        assert!(!spoiler_hidden(&revealed, 7, &second, false));
        assert!(spoiler_hidden(&revealed, 7, &third, false));
        assert!(spoiler_hidden(&revealed, 8, &second, false));
        assert!(spoiler_hidden(&revealed, 7, &thumbnail, false));
        // "Show spoiler content" (863439 `A`) opens every one.
        assert!(!spoiler_hidden(&revealed, 7, &third, true));
    }

    #[test]
    fn filesize_follows_the_humanize_helper() {
        assert_eq!(humanize_filesize(0), "0 bytes");
        assert_eq!(humanize_filesize(35), "35 bytes");
        assert_eq!(humanize_filesize(1023), "1,023 bytes");
        assert_eq!(humanize_filesize(1024), "1.00 KB");
        assert_eq!(humanize_filesize(1_572_864), "1.50 MB");
    }
}
