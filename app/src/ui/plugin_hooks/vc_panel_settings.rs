//! VCPanelSettings (Equicord `src/equicordplugins/vcPanelSettings`, GPL-3.0-or-later):
//! renders collapsible volume sliders and audio/camera device selectors inside the voice panel.

use super::super::audio_menu::{Side, store_gain};
use super::super::menu_slider::{
    MenuSliderConfig, ThemePalette, amplitude_to_perceptual, percent_format,
    perceptual_to_amplitude,
};
use super::super::settings::voice_camera::chosen as chosen_camera;
use super::super::{Root, color, icon};
use crate::plugins::State;
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use serde_json::Value;
use std::cell::Cell;
use std::rc::Rc;

const ID: &str = "VCPanelSettings";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Picker {
    None,
    Output,
    Input,
    Camera,
}

thread_local! {
    static EXPANDED: Cell<Option<bool>> = const { Cell::new(None) };
    static PICKER: Cell<Picker> = const { Cell::new(Picker::None) };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Settings {
    pub uncollapse_by_default: bool,
    pub output_volume: bool,
    pub input_volume: bool,
    pub output_device: bool,
    pub input_device: bool,
    pub camera: bool,
    pub show_output_volume_header: bool,
    pub show_input_volume_header: bool,
    pub show_output_device_header: bool,
    pub show_input_device_header: bool,
    pub show_video_device_header: bool,
}

pub(super) fn read_in(state: &State) -> Option<Settings> {
    if !state.is_on(ID) {
        return None;
    }
    let flag = |key| state.value(ID, key) == Value::Bool(true);
    Some(Settings {
        uncollapse_by_default: flag("uncollapseSettingsByDefault"),
        output_volume: state.value(ID, "outputVolume") != Value::Bool(false),
        input_volume: state.value(ID, "inputVolume") != Value::Bool(false),
        output_device: state.value(ID, "outputDevice") != Value::Bool(false),
        input_device: state.value(ID, "inputDevice") != Value::Bool(false),
        camera: flag("camera"),
        show_output_volume_header: state.value(ID, "showOutputVolumeHeader") != Value::Bool(false),
        show_input_volume_header: state.value(ID, "showInputVolumeHeader") != Value::Bool(false),
        show_output_device_header: flag("showOutputDeviceHeader"),
        show_input_device_header: flag("showInputDeviceHeader"),
        show_video_device_header: flag("showVideoDeviceHeader"),
    })
}

fn current() -> Option<Settings> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(read_in)
}

fn is_expanded(settings: &Settings) -> bool {
    EXPANDED.with(|cell| {
        if let Some(v) = cell.get() {
            v
        } else {
            cell.set(Some(settings.uncollapse_by_default));
            settings.uncollapse_by_default
        }
    })
}

impl Root {
    fn vc_panel_device_selector(
        &self,
        id: &'static str,
        picker: Picker,
        header: Option<&'static str>,
        current_label: String,
        items: Vec<(String, String)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = PICKER.with(|cell| cell.get() == picker);
        let list = open.then(|| {
            div()
                .mt(px(4.))
                .rounded(px(6.))
                .border_1()
                .border_color(color("--border-subtle"))
                .bg(color("--background-surface-highest"))
                .max_h(px(140.))
                .flex()
                .flex_col()
                .children(
                    items
                        .into_iter()
                        .enumerate()
                        .map(|(idx, (dev_id, dev_name))| {
                            let chosen = dev_name == current_label;
                            let dev_pick = dev_id.clone();
                            div()
                                .id(SharedString::from(format!("{id}-opt-{idx}")))
                                .px(px(8.))
                                .py(px(5.))
                                .cursor_pointer()
                                .text_size(px(12.))
                                .line_height(px(16.))
                                .text_color(color(if chosen {
                                    "--text-strong"
                                } else {
                                    "--text-default"
                                }))
                                .when(chosen, |row| {
                                    row.bg(color("--interactive-background-selected"))
                                })
                                .hover(|style| style.bg(color("--interactive-background-hover")))
                                .child(div().truncate().child(dev_name))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    PICKER.with(|cell| cell.set(Picker::None));
                                    match picker {
                                        Picker::Output => this.set_device(
                                            Side::Output,
                                            Some(dev_pick.clone()),
                                            cx,
                                        ),
                                        Picker::Input => {
                                            this.set_device(Side::Input, Some(dev_pick.clone()), cx)
                                        }
                                        Picker::Camera => this.choose_camera(dev_pick.clone(), cx),
                                        Picker::None => {}
                                    }
                                    cx.notify();
                                }))
                        }),
                )
        });

        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .children(header.map(|title| {
                div()
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .font_weight(FontWeight(600.))
                    .text_color(color("--text-strong"))
                    .child(title)
            }))
            .child(
                div()
                    .id(id)
                    .h(px(30.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .bg(color("--background-base-lower"))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .hover(|style| style.bg(color("--interactive-background-hover")))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        PICKER.with(|cell| {
                            cell.set(if cell.get() == picker {
                                Picker::None
                            } else {
                                picker
                            });
                        });
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .text_size(px(12.))
                            .text_color(color("--text-default"))
                            .child(current_label),
                    )
                    .child(icon(
                        "automod_chevron_down",
                        12.,
                        "--interactive-icon-default",
                    )),
            )
            .children(list)
            .into_any_element()
    }

    /// Collapsible audio & camera controls rendered inside `voice_panel`.
    pub(in crate::ui) fn vc_panel_settings_section(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let settings = current()?;
        if !settings.output_volume
            && !settings.input_volume
            && !settings.output_device
            && !settings.input_device
            && !settings.camera
        {
            return None;
        }
        crate::plugins::note(ID);
        let expanded = is_expanded(&settings);
        let prefs = dc_voice::prefs();

        let body = expanded.then(|| {
            let mut items = Vec::new();
            if settings.output_volume {
                let pct = amplitude_to_perceptual(prefs.output_gain(), 200);
                let label = if settings.show_output_volume_header {
                    "Output Volume".to_owned()
                } else {
                    String::new()
                };
                items.push(self.menu_slider_row(
                    MenuSliderConfig {
                        id: "vc-panel-output-vol".into(),
                        label,
                        min: 0,
                        max: 200,
                        value: pct,
                        palette: ThemePalette::Default,
                        format: percent_format(),
                        on_change: Rc::new(|_, v, cx| {
                            store_gain(Side::Output, perceptual_to_amplitude(v, 200));
                            cx.notify();
                        }),
                    },
                    cx,
                ));
            }
            if settings.input_volume {
                let pct = amplitude_to_perceptual(prefs.input_gain(), 100);
                let label = if settings.show_input_volume_header {
                    "Input Volume".to_owned()
                } else {
                    String::new()
                };
                items.push(self.menu_slider_row(
                    MenuSliderConfig {
                        id: "vc-panel-input-vol".into(),
                        label,
                        min: 0,
                        max: 100,
                        value: pct,
                        palette: ThemePalette::Default,
                        format: percent_format(),
                        on_change: Rc::new(|_, v, cx| {
                            store_gain(Side::Input, perceptual_to_amplitude(v, 100));
                            cx.notify();
                        }),
                    },
                    cx,
                ));
            }
            if settings.output_device {
                let devices = dc_voice::output_devices();
                let current_id = prefs.output_device();
                let current_label = current_id
                    .filter(|id| devices.contains(id))
                    .or_else(|| devices.first().cloned())
                    .unwrap_or_else(|| "Default Output".to_owned());
                let list = devices.into_iter().map(|d| (d.clone(), d)).collect();
                items.push(
                    self.vc_panel_device_selector(
                        "vc-panel-output-dev",
                        Picker::Output,
                        settings
                            .show_output_device_header
                            .then_some("Output Device"),
                        current_label,
                        list,
                        cx,
                    ),
                );
            }
            if settings.input_device {
                let devices = dc_voice::input_devices();
                let current_id = prefs.input_device();
                let current_label = current_id
                    .filter(|id| devices.contains(id))
                    .or_else(|| devices.first().cloned())
                    .unwrap_or_else(|| "Default Input".to_owned());
                let list = devices.into_iter().map(|d| (d.clone(), d)).collect();
                items.push(self.vc_panel_device_selector(
                    "vc-panel-input-dev",
                    Picker::Input,
                    settings.show_input_device_header.then_some("Input Device"),
                    current_label,
                    list,
                    cx,
                ));
            }
            if settings.camera {
                let devices = dc_voice::camera_devices();
                let selected = chosen_camera(&devices);
                let current_label = devices
                    .iter()
                    .find(|d| Some(&d.id) == selected.as_ref())
                    .map(|d| d.name.clone())
                    .unwrap_or_else(|| {
                        crate::ui::settings::voice_camera::no_cameras_label().to_owned()
                    });
                let list = devices.into_iter().map(|d| (d.id, d.name)).collect();
                items.push(self.vc_panel_device_selector(
                    "vc-panel-camera-dev",
                    Picker::Camera,
                    settings.show_video_device_header.then_some("Camera"),
                    current_label,
                    list,
                    cx,
                ));
            }
            div()
                .pt(px(6.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .children(items)
        });

        Some(
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .id("vc-panel-settings-toggle")
                        .h(px(26.))
                        .px(px(6.))
                        .rounded(px(6.))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_between()
                        .hover(|style| style.bg(color("--interactive-background-hover")))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            EXPANDED.with(|cell| cell.set(Some(!expanded)));
                            PICKER.with(|cell| cell.set(Picker::None));
                            cx.notify();
                        }))
                        .child(
                            div()
                                .text_size(px(12.))
                                .font_weight(FontWeight(600.))
                                .text_color(color("--text-subtle"))
                                .child("Voice Settings"),
                        )
                        .child(icon(
                            if expanded {
                                "automod_chevron_up"
                            } else {
                                "automod_chevron_down"
                            },
                            14.,
                            "--interactive-icon-default",
                        )),
                )
                .children(body)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_and_defaults_follow_vc_panel_settings() {
        assert!(read_in(&State::default()).is_none());
        let mut state = State::default();
        state.set_enabled(ID, true);
        let s = read_in(&state).unwrap();
        assert!(!s.uncollapse_by_default);
        assert!(s.output_volume);
        assert!(s.input_volume);
        assert!(s.output_device);
        assert!(s.input_device);
        assert!(!s.camera);
        assert!(s.show_output_volume_header);
        assert!(s.show_input_volume_header);
        assert!(!s.show_output_device_header);
        assert!(!s.show_input_device_header);
        assert!(!s.show_video_device_header);
    }
}
