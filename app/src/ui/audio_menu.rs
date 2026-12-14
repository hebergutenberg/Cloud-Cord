//! The user panel's microphone and headphone chevrons (`menu_7ppJp2` "Audio Device Actions"), measured in
//! `design/dom/menus/mic-chevron-darker-cozy.json`, `headphones-chevron-darker-cozy.json`, `mic-devices-` and
//! `mic-profile-`: the device row with its submenu of devices (Windows Default first, then each device split into
//! its name and kind), Input Profile (Voice Isolation, Studio, Custom), the volume slider, and Voice Settings. Device
//! and volume choices go to `dc_voice::prefs()` and are kept in storage.json.

use super::motion::{PopKind, PopSide, Popout as _};
use super::{Root, color, icon};
use crate::parity::Parity;
use crate::storage;
use gpui::{
    AnyElement, Context, FontWeight, IntoElement, Pixels, Point, SharedString, deferred, div,
    prelude::*, px,
};
use serde_json::json;

const INPUT_DEVICE: &str = "audio.input_device";
const OUTPUT_DEVICE: &str = "audio.output_device";
const INPUT_VOLUME: &str = "audio.input_volume";
const OUTPUT_VOLUME: &str = "audio.output_volume";
use super::menu_slider::{
    self, MenuSliderConfig, ThemePalette, amplitude_to_perceptual, perceptual_to_amplitude,
};
use super::settings::Profile;
const INPUT_PROFILE: &str = "audio.input_profile";
const MENU_WIDTH: f32 = 222.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Side {
    Input,
    Output,
}

/// A submenu row: title, the line under it, the device it picks (none for the default or a profile), picked.
type SubRow = (String, Option<String>, Option<String>, bool);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Sub {
    Devices,
    Profile,
    /// The call bar's Output Device row.
    OutputDevices,
}

/// The palette of the menu: the call container is `theme-midnight`, the user panel follows the app.
fn tone(call: bool, name: &str) -> gpui::Rgba {
    if call {
        gpui::rgba(dc_tokens::Theme::Midnight.color(name))
    } else {
        color(name)
    }
}

pub(crate) struct AudioMenu {
    /// Opened from the call view's bar: the midnight palette and the longer list (Output Device, levels, Deafen).
    pub call: bool,
    pub side: Side,
    pub at: Point<Pixels>,
    /// The bottom edge of the control the menu opened from, for a menu that has no room above it.
    pub below: Pixels,
    pub sub: Option<Sub>,
}

/// The top of a popout `height` tall that prefers to sit `gap` px over a control spanning `above..below`, in a
/// window `window` px high: over the control when it fits, under it when only that side has more room, and never out
/// of the window (8px from its edges, the top edge first).
pub(crate) fn popout_top(above: f32, below: f32, height: f32, gap: f32, window: f32) -> f32 {
    const EDGE: f32 = 8.;
    let over = above - gap - height;
    let room_over = above - gap - EDGE;
    let room_under = window - below - gap - EDGE;
    let top = if height > room_over && room_under > room_over {
        below + gap
    } else {
        over
    };
    top.min(window - EDGE - height).max(EDGE)
}

/// "Microphone (H2015 Pro)" reads as "H2015 Pro" over "Microphone", as the official list shows it.
/// The first row of a device list, the system's default device: "Windows Default" on Windows, "Default" elsewhere, as
/// the official clients name it.
pub(crate) fn default_device_label() -> String {
    dc_intl::tr(if cfg!(windows) {
        "Windows Default"
    } else {
        "Default"
    })
    .to_owned()
}

pub(crate) fn split_device(name: &str) -> (String, Option<String>) {
    match (name.find(" ("), name.ends_with(')')) {
        (Some(open), true) => (
            name[open + 2..name.len() - 1].to_owned(),
            Some(name[..open].to_owned()),
        ),
        _ => (name.to_owned(), None),
    }
}

/// Applies the stored choices to the voice engine at start.
pub(super) fn restore_audio_prefs() {
    let prefs = dc_voice::prefs();
    if let Some(device) =
        storage::get(INPUT_DEVICE).and_then(|value| value.as_str().map(str::to_owned))
    {
        prefs.set_input_device(Some(device));
    }
    if let Some(device) =
        storage::get(OUTPUT_DEVICE).and_then(|value| value.as_str().map(str::to_owned))
    {
        prefs.set_output_device(Some(device));
    }
    if let Some(gain) = storage::get(INPUT_VOLUME).and_then(|value| value.as_f64()) {
        prefs.set_input_gain(gain as f32);
    }
    if let Some(gain) = storage::get(OUTPUT_VOLUME).and_then(|value| value.as_f64()) {
        prefs.set_output_gain(gain as f32);
    }
}

/// 792251 `M`: a stored volume (100 = unity) to its slider position.
pub(super) fn volume_to_slider(volume: f32) -> f32 {
    menu_slider::amplitude_to_perceptual_raw(volume / 100.)
}

/// 792251 `w`: a slider position to the stored volume.
pub(super) fn slider_to_volume(position: f32) -> f32 {
    menu_slider::perceptual_to_amplitude_raw(position) * 100.
}

/// The linear gain of a slider position (0 to 100 for the input, 0 to 200 for the output).
#[cfg(test)]
fn slider_gain(position: f32) -> f32 {
    slider_to_volume(position) / 100.
}

/// A volume from Voice & Video's sliders, as a linear gain, to the engine and storage.json.
pub(super) fn store_gain(side: Side, gain: f32) {
    let prefs = dc_voice::prefs();
    match side {
        Side::Input => {
            prefs.set_input_gain(gain);
            storage::set(INPUT_VOLUME, json!(prefs.input_gain()));
        }
        Side::Output => {
            prefs.set_output_gain(gain);
            storage::set(OUTPUT_VOLUME, json!(prefs.output_gain()));
        }
    }
}

impl Root {
    pub(super) fn toggle_audio_menu(&mut self, side: Side, cx: &mut Context<Self>) {
        let anchor = self
            .tip_anchors
            .borrow()
            .get(match side {
                Side::Input => "mic-chevron",
                Side::Output => "headphones-chevron",
            })
            .copied();
        if self
            .audio_menu
            .as_ref()
            .is_some_and(|menu| menu.side == side)
        {
            self.audio_menu = None;
        } else if let Some(bounds) = anchor {
            self.audio_menu = Some(AudioMenu {
                call: false,
                side,
                at: gpui::point(bounds.left() - px(33.), bounds.top()),
                below: bounds.bottom(),
                sub: None,
            });
        }
        cx.notify();
    }

    /// The call bar's microphone chevron: its menu sits 8px over the nub, 121.5px left of its edge.
    pub(super) fn toggle_audio_menu_at(&mut self, key: &str, cx: &mut Context<Self>) {
        let anchor = self.tip_anchors.borrow().get(key).copied();
        if self.audio_menu.as_ref().is_some_and(|menu| menu.call) {
            self.audio_menu = None;
        } else if let Some(bounds) = anchor {
            self.audio_menu = Some(AudioMenu {
                call: true,
                side: Side::Input,
                at: gpui::point(bounds.left() - px(120.5), bounds.top()),
                below: bounds.bottom(),
                sub: None,
            });
        }
        cx.notify();
    }

    pub(super) fn set_device(
        &mut self,
        side: Side,
        device: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let prefs = dc_voice::prefs();
        let key = match side {
            Side::Input => {
                prefs.set_input_device(device.clone());
                INPUT_DEVICE
            }
            Side::Output => {
                prefs.set_output_device(device.clone());
                OUTPUT_DEVICE
            }
        };
        storage::set(
            key,
            device.map_or(serde_json::Value::Null, |device| json!(device)),
        );
        self.voice_device_chosen();
        // `setInputDevice` / `setOutputDevice` end with `mention3` on the voice output (module 827343).
        crate::sounds::play_device_changed();
        cx.notify();
    }

    fn audio_slider_row(
        &self,
        side: Side,
        id: &'static str,
        label: String,
        call: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let prefs = dc_voice::prefs();
        let max = match side {
            Side::Input => 100,
            Side::Output => 200,
        };
        let gain = match side {
            Side::Input => prefs.input_gain(),
            Side::Output => prefs.output_gain(),
        };
        let value = amplitude_to_perceptual(gain, max);
        let slider_id: SharedString = match side {
            Side::Input => "audio-input-volume".into(),
            Side::Output => "audio-output-volume".into(),
        };
        div()
            .id(id)
            .on_hover(cx.listener(|this, inside: &bool, _, cx| {
                if *inside
                    && let Some(menu) = this.audio_menu.as_mut()
                    && menu.sub.is_some()
                {
                    menu.sub = None;
                    cx.notify();
                }
            }))
            .child(self.menu_slider_row(
                MenuSliderConfig {
                    id: slider_id,
                    label,
                    min: 0,
                    max,
                    value,
                    palette: if call {
                        ThemePalette::Midnight
                    } else {
                        ThemePalette::Default
                    },
                    format: menu_slider::percent_format(),
                    on_change: std::rc::Rc::new(move |_, pct, cx| {
                        store_gain(side, perceptual_to_amplitude(pct, max));
                        cx.notify();
                    }),
                },
                cx,
            ))
            .into_any_element()
    }

    fn audio_row(
        &self,
        id: &'static str,
        title: &'static str,
        detail: String,
        sub: Sub,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let call = self.audio_menu.as_ref().is_some_and(|menu| menu.call);
        let open = self
            .audio_menu
            .as_ref()
            .is_some_and(|menu| menu.sub == Some(sub));
        div()
            .id(id)
            .h(px(52.))
            .p(px(8.))
            .rounded(px(2.))
            .flex()
            .items_center()
            .when(open, |this| {
                this.bg(tone(call, "--interactive-background-hover"))
                    .rounded(px(4.))
            })
            .on_hover(cx.listener(move |this, inside: &bool, _, cx| {
                if *inside && let Some(menu) = this.audio_menu.as_mut() {
                    menu.sub = Some(sub);
                    cx.notify();
                }
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .mr(px(8.))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .truncate()
                            .text_size(px(14.))
                            .line_height(px(18.))
                            .font_weight(FontWeight(500.))
                            .text_color(tone(call, "--text-strong"))
                            .child(title),
                    )
                    .child(
                        div()
                            .mt(px(2.))
                            .truncate()
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .text_color(tone(call, "--text-muted"))
                            .child(detail),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .child(icon("menu_caret", 20., "--text-muted")),
            )
            .into_any_element()
    }

    fn audio_submenu(&self, menu: &AudioMenu, cx: &mut Context<Self>) -> Option<AnyElement> {
        let sub = menu.sub?;
        let call = menu.call;
        let side = if sub == Sub::OutputDevices {
            Side::Output
        } else {
            menu.side
        };
        let radio = |picked: bool| super::create_channel::radio(picked);
        let mut rows: Vec<AnyElement> = Vec::new();
        let (top_offset, entries): (f32, Vec<SubRow>) = match sub {
            Sub::Devices | Sub::OutputDevices => {
                let (devices, default, chosen) = match side {
                    Side::Input => (
                        dc_voice::input_devices(),
                        dc_voice::default_input_device(),
                        dc_voice::prefs().input_device(),
                    ),
                    Side::Output => (
                        dc_voice::output_devices(),
                        dc_voice::default_output_device(),
                        dc_voice::prefs().output_device(),
                    ),
                };
                let mut list = vec![(
                    default_device_label(),
                    default.map(|name| split_device(&name).0),
                    None,
                    chosen.is_none(),
                )];
                for device in devices {
                    let (name, kind) = split_device(&device);
                    let picked = chosen.as_deref() == Some(device.as_str());
                    list.push((name, kind, Some(device), picked));
                }
                (if sub == Sub::OutputDevices { 104. } else { 0. }, list)
            }
            Sub::Profile => {
                let current = storage::get(INPUT_PROFILE)
                    .and_then(|value| value.as_str().map(str::to_owned))
                    .unwrap_or_else(|| dc_intl::tr("Custom").to_owned());
                (
                    52.,
                    Profile::ALL
                        .iter()
                        .map(|profile| {
                            (
                                profile.label().to_owned(),
                                None,
                                None,
                                current == profile.label(),
                            )
                        })
                        .collect(),
                )
            }
        };
        for (index, (title, detail, device, picked)) in entries.into_iter().enumerate() {
            let device_row = matches!(sub, Sub::Devices | Sub::OutputDevices);
            let profile = title.clone();
            rows.push(
                div()
                    .id(SharedString::from(format!("audio-sub-{index}")))
                    .h(px(if detail.is_some() { 52. } else { 36. }))
                    .p(px(8.))
                    .rounded(px(2.))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .hover(|style| {
                        style
                            .bg(tone(call, "--interactive-background-hover"))
                            .rounded(px(4.))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if device_row {
                            this.set_device(side, device.clone(), cx);
                        } else {
                            // `setActiveInputProfile`: the same store as Voice & Video's radios.
                            this.set_input_profile(Profile::from_label(&profile));
                        }
                        this.audio_menu = None;
                        cx.notify();
                    }))
                    .when(device_row, |this| {
                        this.child(div().flex_none().mr(px(8.)).child(icon(
                            if side == Side::Input {
                                "mic"
                            } else {
                                "headphones"
                            },
                            16.,
                            "--text-muted",
                        )))
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .mr(px(8.))
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(14.))
                                    .line_height(px(18.))
                                    .font_weight(FontWeight(500.))
                                    .text_color(tone(call, "--text-strong"))
                                    .child(title),
                            )
                            .children(detail.map(|detail| {
                                div()
                                    .mt(px(2.))
                                    .truncate()
                                    .text_size(px(12.))
                                    .line_height(px(16.))
                                    .text_color(tone(call, "--text-muted"))
                                    .child(detail)
                            })),
                    )
                    .child(div().flex_none().child(radio(picked)))
                    .into_any_element(),
            );
        }
        // Official `.menu_X9uJ2e`: `min-width: 188px; max-width: 320px`. Allow submenu to grow up to
        // 300px for long Windows device names and truncate cleanly inside its border without pushing
        // the radio circle out of the box.
        const SUBMENU_MAX_W: f32 = 300.;
        let right_side = f32::from(menu.at.x) + MENU_WIDTH - 4.;
        let left = if right_side + SUBMENU_MAX_W + 8. <= self.viewport.0 {
            right_side.max(8.)
        } else {
            let flipped = f32::from(menu.at.x) - SUBMENU_MAX_W + 4.;
            if flipped >= 8. {
                flipped
            } else {
                (self.viewport.0 - SUBMENU_MAX_W - 8.).max(8.)
            }
        };
        let est_height = 16. + rows.len() as f32 * 52.;
        let top = (self.audio_menu_top(menu) + top_offset)
            .min((self.viewport.1 - 8. - est_height).max(8.))
            .max(8.);
        Some(
            div()
                .absolute()
                .left(px(left))
                .top(px(top))
                .child(
                    div()
                        .id("audio-submenu")
                        .occlude()
                        .min_w(px(192.))
                        .max_w(px(SUBMENU_MAX_W))
                        .overflow_hidden()
                        .p(px(8.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(tone(call, "--border-subtle"))
                        .bg(tone(call, "--background-surface-higher"))
                        .child(self.anchor_probe("audio-submenu"))
                        .children(rows),
                )
                .into_any_element(),
        )
    }

    /// The menu's top: its bottom sits 4px over the chevron.
    fn audio_menu_top(&self, menu: &AudioMenu) -> f32 {
        if menu.call {
            // 470px tall, its bottom 8px over the chevron's nub. A call area at the top of the window (a direct
            // message's) has no 470px above its bar: the popout then opens under the control when there is more room
            // there, and is pushed back into the window either way (the popout's `autoInvert` and
            // `nudgeAlignIntoViewport`).
            return popout_top(
                f32::from(menu.at.y),
                f32::from(menu.below),
                470.,
                8.,
                self.viewport.1,
            );
        }
        let height = match menu.side {
            Side::Input => 250.,
            Side::Output => 198.,
        };
        (f32::from(menu.at.y) - 4. - height)
            .min((self.viewport.1 - 8. - height).max(8.))
            .max(8.)
    }

    pub(super) fn audio_menu_layer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.audio_menu.as_ref()?;
        let call = menu.call;
        let side = menu.side;
        let prefs = dc_voice::prefs();
        let device_name = |chosen: Option<String>| {
            chosen
                .map(|name| split_device(&name).0)
                .unwrap_or_else(default_device_label)
        };
        let mut items: Vec<AnyElement> = Vec::new();
        match side {
            Side::Input => {
                items.push(self.audio_row(
                    "audio-input-device",
                    dc_intl::tr("Input Device"),
                    device_name(prefs.input_device()),
                    Sub::Devices,
                    cx,
                ));
                let profile = storage::get(INPUT_PROFILE)
                    .and_then(|value| value.as_str().map(str::to_owned))
                    .unwrap_or_else(|| dc_intl::tr("Custom").to_owned());
                items.push(self.audio_row(
                    "audio-input-profile",
                    dc_intl::tr("Input Profile"),
                    profile,
                    Sub::Profile,
                    cx,
                ));
                if call {
                    items.push(self.audio_row(
                        "audio-output-device",
                        dc_intl::tr("Output Device"),
                        device_name(prefs.output_device()),
                        Sub::OutputDevices,
                        cx,
                    ));
                }
            }
            Side::Output => {
                items.push(self.audio_row(
                    "audio-output-device",
                    dc_intl::tr("Output Device"),
                    device_name(prefs.output_device()),
                    Sub::Devices,
                    cx,
                ));
            }
        }
        let separator = || div().my(px(8.)).h(px(1.)).bg(tone(call, "--border-subtle"));
        let top = self.audio_menu_top(menu);
        let panel = div()
            .parity_with_border("audio-menu", 1.)
            .id("audio-menu")
            .popout("audio-menu", PopKind::Fade, PopSide::Top)
            .occlude()
            .w(px(MENU_WIDTH))
            .overflow_hidden()
            .p(px(8.))
            .rounded(px(8.))
            .border_1()
            .border_color(tone(call, "--border-subtle"))
            .bg(tone(call, "--background-surface-higher"))
            .shadow(vec![gpui::BoxShadow {
                color: gpui::hsla(0., 0., 0., 0.24),
                offset: gpui::point(px(0.), px(12.)),
                blur_radius: px(24.),
                spread_radius: px(0.),
                inset: false,
            }])
            .children(items)
            .child(separator());
        let volume_row =
            |side: Side, id: &'static str, label: &'static str, cx: &mut Context<Self>| {
                self.audio_slider_row(side, id, label.to_owned(), call, cx)
            };
        let panel = if call {
            let (level, _) = prefs.processing.meter();
            let live = !self.engine_mute();
            let progress = if live {
                (level + 100.).clamp(0., 100.)
            } else {
                0.
            };
            let notches = self.notches_on(
                192,
                20,
                gpui::rgba(dc_tokens::Theme::Midnight.color("--background-surface-higher")),
            );
            let meter = div()
                .relative()
                .ml(px(6.))
                .w(px(192.))
                .h(px(20.))
                .overflow_hidden()
                .bg(tone(call, "--background-mod-strong"))
                .when(progress > 0., |this| {
                    this.child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .h_full()
                            .w(px(192. * progress / 100.))
                            .bg(gpui::linear_gradient(
                                90.,
                                gpui::linear_color_stop(tone(call, "--yellow-260"), 0.),
                                gpui::linear_color_stop(tone(call, "--green-360"), 1.),
                            )),
                    )
                })
                .child(
                    gpui::img(notches)
                        .absolute()
                        .top_0()
                        .left_0()
                        .w(px(192.))
                        .h(px(20.)),
                );
            let deafened = self.self_deaf;
            panel
                .child(volume_row(
                    Side::Input,
                    "audio-input-volume-row",
                    dc_intl::t!("OX2Bnr"),
                    cx,
                ))
                .child(
                    div()
                        .id("audio-input-level-row")
                        .h(px(74.))
                        .child(
                            div()
                                .p(px(8.))
                                .text_size(px(14.))
                                .line_height(px(18.))
                                .font_weight(FontWeight(500.))
                                .text_color(tone(call, "--text-strong"))
                                .child(dc_intl::tr("Input Level")),
                        )
                        .child(div().mt(px(-2.)).child(meter)),
                )
                .child(volume_row(
                    Side::Output,
                    "audio-output-volume-row",
                    dc_intl::t!("eATD2B"),
                    cx,
                ))
                .child(separator())
                .child(
                    div()
                        .id("audio-deafen")
                        .h(px(36.))
                        .p(px(8.))
                        .rounded(px(2.))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .hover(|style| {
                            style
                                .bg(tone(call, "--interactive-background-hover"))
                                .rounded(px(4.))
                        })
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_self_deaf(cx)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .mr(px(8.))
                                .text_size(px(14.))
                                .line_height(px(18.))
                                .font_weight(FontWeight(500.))
                                .text_color(tone(call, "--text-strong"))
                                .child(dc_intl::tr("Deafen")),
                        )
                        .child(
                            div()
                                .flex_none()
                                .size(px(20.))
                                .rounded(px(4.))
                                .border_1()
                                .border_color(if deafened {
                                    color("--checkbox-border-selected-default")
                                } else {
                                    color("--checkbox-border-default")
                                })
                                .bg(if deafened {
                                    color("--checkbox-background-selected-default")
                                } else {
                                    color("--checkbox-background-default")
                                })
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(deafened, |this| {
                                    this.child(icon("checkbox_check", 18., "--white"))
                                }),
                        ),
                )
        } else {
            panel
                .child(volume_row(
                    side,
                    "audio-volume-row",
                    if side == Side::Input {
                        dc_intl::t!("OX2Bnr")
                    } else {
                        dc_intl::t!("eATD2B")
                    },
                    cx,
                ))
                .child(separator())
        };
        let panel = panel.child(
            div()
                .id("audio-voice-settings")
                .h(px(36.))
                .p(px(8.))
                .rounded(px(2.))
                .cursor_pointer()
                .flex()
                .items_center()
                .hover(|style| {
                    style
                        .bg(tone(call, "--interactive-background-hover"))
                        .rounded(px(4.))
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    this.audio_menu = None;
                    this.open_settings_section("Voice & Video", cx);
                }))
                .child(div().flex_none().mr(px(8.)).child(icon(
                    "settings",
                    20.,
                    "--interactive-text-default",
                )))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(14.))
                        .line_height(px(18.))
                        .font_weight(FontWeight(500.))
                        .text_color(tone(call, "--text-strong"))
                        .child(dc_intl::tr("Voice Settings")),
                ),
        );
        let panel =
            panel.on_mouse_down_out(cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                let anchors = this.tip_anchors.borrow();
                let in_sub = this
                    .audio_menu
                    .as_ref()
                    .is_some_and(|menu| menu.sub.is_some())
                    && anchors
                        .get("audio-submenu")
                        .is_some_and(|bounds| bounds.contains(&event.position));
                // Clicking a chevron while the menu is open lets its own click handler toggle or switch sides
                // instead of closing here and immediately reopening on mouse-up.
                let in_chevron = ["mic-chevron", "headphones-chevron", "call-mic-chevron"]
                    .iter()
                    .any(|key| {
                        anchors
                            .get(*key)
                            .is_some_and(|bounds| bounds.contains(&event.position))
                    });
                drop(anchors);
                if !in_sub
                    && !in_chevron
                    && this.press_outside(super::keyboard::Layer::AudioMenu, cx)
                    && event.button != gpui::MouseButton::Right
                {
                    cx.stop_propagation();
                }
            }));
        let left = f32::from(menu.at.x)
            .min((self.viewport.0 - 8. - MENU_WIDTH).max(8.))
            .max(8.);
        Some(
            deferred(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .child(div().absolute().left(px(left)).top(px(top)).child(panel))
                    .children(self.audio_submenu(menu, cx)),
            )
            .with_priority(2)
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod popout_tests {
    use super::popout_top;

    #[test]
    fn a_popout_sits_over_its_control_when_it_fits() {
        assert_eq!(popout_top(600., 640., 470., 8., 720.), 122.);
    }

    #[test]
    fn with_no_room_over_it_opens_under_and_stays_in_the_window() {
        // A direct message's call bar near the top of a tall window: under the control.
        assert_eq!(popout_top(237., 277., 470., 8., 1000.), 285.);
        // The same in a short window: neither side holds it, so it is pushed to the edge.
        assert_eq!(popout_top(237., 277., 470., 8., 720.), 242.);
        assert_eq!(popout_top(100., 140., 470., 8., 400.), 8.);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The user panel's sliders share storage with Voice & Video's, so they share its curve: halfway on the input
    /// slider is a gain of 0.1436 (0.5^2.8), not 0.5, and the far end of the output slider is 2.
    #[test]
    fn the_panel_sliders_use_the_perceptual_curve() {
        assert!((slider_gain(50.) - 0.143_58).abs() < 1e-4);
        assert_eq!(slider_gain(100.), 1.);
        assert!((slider_gain(200.) - 1.995_26).abs() < 1e-4);
        assert_eq!(slider_gain(0.), 0.);
        // Reading back gives the position that was set.
        let position = volume_to_slider(slider_gain(73.) * 100.);
        assert!((position - 73.).abs() < 1e-3);
    }

    use super::split_device;

    #[test]
    fn device_names_split_like_the_list() {
        assert_eq!(
            split_device("Microphone (H2015 Pro)"),
            ("H2015 Pro".to_owned(), Some("Microphone".to_owned()))
        );
        assert_eq!(split_device("Speakers"), ("Speakers".to_owned(), None));
    }
}
