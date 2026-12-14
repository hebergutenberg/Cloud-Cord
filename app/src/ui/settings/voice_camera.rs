//! The Camera section of Voice & Video: the preview with Test Video, and the camera select. Measured in
//! `design/dom/settings/voice-video-noise-darker-cozy.json` (the preview is a 696x220 box inside a 236px row, the
//! button 104x40 at its centre; the select is 40px high under a "Camera" label, the help line under it).
//!
//! The chosen device is stored in `audio.video_device`, as the call's camera button reads it. Test Video opens the
//! camera on a worker (the open can take seconds), shows its pictures, and closes it again on Stop Testing or when the
//! page goes away.
//!
//! Video Background (None, Blur, Custom and the presets) is in [`background`]: its grid, the stored choice, and the
//! hand-over to the camera processing of `dc_media::background`, which both Test Video and the call's camera run.

mod background;

pub(in crate::ui) use background::BackgroundPage;

use super::client_theme::solid;
use super::{ButtonKind, Root, button, color, mask_icon};
use crate::ui::video_tiles::render_image_mirrored;
use dc_media::Picture;
use dc_media::camera::{Camera, CameraDevice};
use gpui::{
    AnyElement, Context, FontWeight, IntoElement, RenderImage, SharedString, Task, deferred, div,
    prelude::*, px,
};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How often the preview task looks whether the camera stopped when no picture wakes it.
const IDLE_CHECK: Duration = Duration::from_millis(250);

/// What the capture thread hands the preview: the newest picture, and the wake of the task that shows it. A wake with
/// nobody waiting is kept for the next wait, so no picture is missed and each one is shown as soon as it arrives.
#[derive(Default)]
struct Latest {
    picture: Mutex<Option<Picture>>,
    wake: tokio::sync::Notify,
}

impl Latest {
    fn store(&self, picture: Picture) {
        *self.picture.lock().unwrap_or_else(|e| e.into_inner()) = Some(picture);
        self.wake.notify_one();
    }

    fn take(&self) -> Option<Picture> {
        self.picture
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }
}

/// A running Test Video.
pub(in crate::ui) struct Test {
    camera: Option<Camera>,
    latest: Arc<Latest>,
    image: Option<Arc<RenderImage>>,
    error: Option<String>,
    _task: Task<()>,
}

#[derive(Default)]
pub(in crate::ui) struct CameraPage {
    pub open: bool,
    pub scroll: gpui::ScrollHandle,
    pub devices: Vec<CameraDevice>,
    pub test: Option<Test>,
    pub background: BackgroundPage,
    /// A stopped test camera closing on a worker (closing joins its capture thread); whoever opens the camera next
    /// waits for it, so the device is free by then.
    pub closing: Option<Task<()>>,
    /// Test Video pressed while the call's camera is on: the box shows the call's own picture, since the call holds
    /// the device.
    pub call_preview: bool,
}

/// The text of the select when there is no camera: the name of the disabled default device, `WKWARY` (module 754712
/// `np`, through 74848's `getNoDevicesMessage`).
pub(in crate::ui) fn no_cameras_label() -> &'static str {
    dc_intl::tr("No Video Devices")
}

/// The stored camera id, if it is still one of `devices`; else the first device.
pub(in crate::ui) fn chosen(devices: &[CameraDevice]) -> Option<String> {
    crate::storage::get("audio.video_device")
        .and_then(|value| value.as_str().map(str::to_owned))
        .filter(|id| devices.iter().any(|device| &device.id == id))
        .or_else(|| devices.first().map(|device| device.id.clone()))
}

impl Root {
    /// The call's own camera picture, as the call view has it; noted as drawn so its pictures keep coming while
    /// Settings covers the call.
    fn call_camera_image(&self) -> Option<Arc<RenderImage>> {
        let me = self.stores.current_user.as_ref()?.id;
        let key = (me, dc_voice::VideoSource::Camera);
        self.video_shown_unmasked(key, crate::ui::video_tiles::Shown::Contain(387., 218.));
        self.video.images.image(&key).cloned()
    }

    /// The newest picture of the running test camera, as an image.
    pub(in crate::ui) fn camera_test_image(&self) -> Option<Arc<RenderImage>> {
        self.voice
            .camera
            .test
            .as_ref()
            .and_then(|test| test.image.clone())
    }
}

impl Root {
    /// Capture only: a Test with the synthetic pattern as its picture, standing for a camera.
    #[cfg(feature = "capture")]
    pub(in crate::ui) fn camera_test_synthetic(&mut self, cx: &mut Context<Self>) {
        self.camera_test_stop(cx);
        let picture = Picture::from_bytes(
            640,
            360,
            dc_media::Layout::I420,
            dc_media::synthetic::pattern_i420(640, 360, 7),
        );
        self.voice.camera.test = Some(Test {
            camera: None,
            latest: Arc::default(),
            image: render_image_mirrored(
                &picture,
                !crate::ui::plugin_hooks::equi_tweaks::no_mirrored_camera(),
            ),
            error: None,
            _task: Task::ready(()),
        });
        cx.notify();
    }

    /// Capture harness: `camera-test synthetic` shows the synthetic picture in the preview; `camera-test state` reports
    /// the listed cameras, the select's text and the preview.
    #[cfg(feature = "capture")]
    pub(crate) fn script_camera_test(&mut self, arg: &str, cx: &mut Context<Self>) -> String {
        match arg {
            "synthetic" => {
                self.camera_test_synthetic(cx);
                "synthetic".to_owned()
            }
            "stop" => {
                self.camera_test_stop(cx);
                "stopped".to_owned()
            }
            "state" => {
                let devices = dc_voice::camera_devices();
                let selected = chosen(&devices);
                let label = devices
                    .iter()
                    .find(|device| Some(&device.id) == selected.as_ref())
                    .map_or(no_cameras_label(), |device| device.name.as_str());
                let names: Vec<&str> = devices.iter().map(|device| device.name.as_str()).collect();
                let test = self.voice.camera.test.as_ref();
                format!(
                    "devices={names:?} select={label:?} running={} image={} error={:?} mirrored={}",
                    test.is_some(),
                    test.is_some_and(|test| test.image.is_some()),
                    test.and_then(|test| test.error.as_deref()),
                    !crate::ui::plugin_hooks::equi_tweaks::no_mirrored_camera(),
                )
            }
            other => format!("unknown camera-test {other:?}"),
        }
    }

    /// Closes the test camera and gives its image back (leaving the page, Stop Testing, a call's camera starting). The
    /// camera closes on a worker, as [`CameraPage::closing`].
    pub(in crate::ui) fn camera_test_stop(&mut self, cx: &mut Context<Self>) {
        self.voice.camera.call_preview = false;
        if let Some(mut test) = self.voice.camera.test.take() {
            if let Some(image) = test.image.take() {
                cx.drop_image(image, None);
            }
            if let Some(camera) = test.camera.take() {
                let previous = self.voice.camera.closing.take();
                self.voice.camera.closing = Some(cx.background_executor().spawn(async move {
                    if let Some(previous) = previous {
                        previous.await;
                    }
                    drop(camera);
                }));
            }
        }
        cx.notify();
    }

    pub(in crate::ui) fn camera_test_start(&mut self, cx: &mut Context<Self>) {
        self.camera_test_stop(cx);
        // The stored Video Background is on the engine before the camera opens.
        self.video_background_restore(cx);
        // The call's camera owns the device while it is on: the box shows the call's picture instead.
        if self.call.as_ref().is_some_and(|call| call.camera) {
            self.voice.camera.call_preview = true;
            cx.notify();
            return;
        }
        let devices = dc_voice::camera_devices();
        let device = chosen(&devices);
        let latest: Arc<Latest> = Arc::default();
        let sink = latest.clone();
        let watched = latest.clone();
        let closing = self.voice.camera.closing.take();
        let mirror = !crate::ui::plugin_hooks::equi_tweaks::no_mirrored_camera();
        let task = cx.spawn(async move |this, cx| {
            if let Some(closing) = closing {
                closing.await;
            }
            let opened = cx
                .background_executor()
                .spawn(async move {
                    if crate::inert::skip("camera") {
                        return Err(dc_media::Error::Unsupported("camera capture"));
                    }
                    Camera::start(device.as_deref(), move |frame| sink.store(frame.preview))
                })
                .await;
            let Ok(still) = this.update(cx, |root, cx| {
                let Some(test) = root.voice.camera.test.as_mut() else {
                    return false;
                };
                match opened {
                    Ok(camera) => test.camera = Some(camera),
                    Err(error) => test.error = Some(error.to_string()),
                }
                cx.notify();
                true
            }) else {
                return;
            };
            if !still {
                return;
            }
            loop {
                // A picture wakes the task at once; without one it looks every IDLE_CHECK whether the camera stopped
                // or the test ended.
                {
                    let woken = std::pin::pin!(watched.wake.notified());
                    let idle = cx.background_executor().timer(IDLE_CHECK);
                    futures_util::future::select(woken, idle).await;
                }
                let picture = this
                    .update(cx, |root, cx| {
                        let test = root.voice.camera.test.as_mut()?;
                        if let Some(camera) = &test.camera
                            && camera.finished()
                        {
                            test.error = camera.error().or(Some("The camera stopped.".to_owned()));
                            test.camera = None;
                            cx.notify();
                        }
                        Some(test.latest.take())
                    })
                    .ok()
                    .flatten();
                let Some(picture) = picture else {
                    // The test is gone.
                    return;
                };
                let Some(picture) = picture else {
                    continue;
                };
                let image = cx
                    .background_executor()
                    .spawn(async move { render_image_mirrored(&picture, mirror) })
                    .await;
                let alive = this
                    .update(cx, |root, cx| {
                        let Some(test) = root.voice.camera.test.as_mut() else {
                            return false;
                        };
                        if let Some(image) = image
                            && let Some(old) = test.image.replace(image)
                        {
                            cx.drop_image(old, None);
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !alive {
                    return;
                }
            }
        });
        self.voice.camera.test = Some(Test {
            camera: None,
            latest,
            image: None,
            error: None,
            _task: task,
        });
        cx.notify();
    }

    /// `camera_video_preview`: the picture, and Test Video over an empty box.
    pub(super) fn camera_preview_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let test = self.voice.camera.test.as_ref();
        let in_call = self.call.as_ref().is_some_and(|call| call.camera);
        let from_call = in_call && self.voice.camera.call_preview;
        let running = test.is_some() || from_call;
        let image = if from_call {
            self.call_camera_image()
        } else {
            test.and_then(|test| test.image.clone())
        };
        let message = test.and_then(|test| test.error.clone());
        div()
            .h(px(236.))
            .py(px(8.))
            .child(
                // `cameraWrapper_3LYQ5J`: `--background-base-lower` with a 1px `--background-base-lowest` border and
                // `--radius-xs` corners.
                div()
                    .relative()
                    .w_full()
                    .h(px(220.))
                    .rounded(px(4.))
                    .overflow_hidden()
                    .border_1()
                    .border_color(color("--background-base-lowest"))
                    .bg(solid("--background-base-lower"))
                    .children(image.map(|image| {
                        gpui::img(image)
                            .size_full()
                            .object_fit(gpui::ObjectFit::Contain)
                    }))
                    .children(message.map(|message| {
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .px(px(16.))
                            .text_size(px(14.))
                            .line_height(px(18.))
                            .text_color(color("--text-muted"))
                            .child(message)
                    }))
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(running, |this| this.items_end().pb(px(16.)))
                            .child(
                                div()
                                    .id("camera-test")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let from_call = this.voice.camera.call_preview
                                            && this.call.as_ref().is_some_and(|call| call.camera);
                                        if this.voice.camera.test.is_some() || from_call {
                                            this.camera_test_stop(cx);
                                        } else {
                                            this.camera_test_start(cx);
                                        }
                                    }))
                                    .child(button(
                                        "camera-test-button",
                                        if running {
                                            dc_intl::tr("Stop Testing")
                                        } else {
                                            dc_intl::tr("Test Video")
                                        },
                                        if running {
                                            ButtonKind::Secondary
                                        } else {
                                            ButtonKind::Primary
                                        },
                                    )),
                            ),
                    ),
            )
            .into_any_element()
    }

    /// `camera_selection_setting`: the label, the select and the help line.
    pub(in crate::ui) fn camera_select_row(
        &self,
        bare: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let devices = dc_voice::camera_devices();
        let selected = chosen(&devices);
        let open = self.voice.camera.open;
        let name = devices
            .iter()
            .find(|device| Some(&device.id) == selected.as_ref())
            .map(|device| device.name.clone())
            .unwrap_or_else(|| no_cameras_label().to_owned());
        let field = div()
            .id("camera-select")
            .h(px(40.))
            .w_full()
            .px(px(12.))
            .rounded(px(8.))
            .border_1()
            .border_color(color("--input-border-default"))
            .bg(color("--input-background-default"))
            .cursor_pointer()
            .flex()
            .items_center()
            .gap(px(8.))
            .on_click(cx.listener(|this, _, _, cx| {
                this.voice.camera.devices = dc_voice::camera_devices_now();
                this.voice.camera.open = !this.voice.camera.open;
                if this.voice.camera.open {
                    this.voice
                        .camera
                        .scroll
                        .set_offset(gpui::point(px(0.), px(0.)));
                }
                this.voice_sync_select_flag();
                cx.notify();
            }))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .text_size(px(16.))
                    .line_height(px(20.))
                    .font_weight(FontWeight(500.))
                    .whitespace_nowrap()
                    .child(mask_icon("voice_member_camera", 20., "--text-default"))
                    .child(
                        div()
                            .ml(px(8.))
                            .text_color(color("--text-default"))
                            .child(name),
                    ),
            )
            .child(
                mask_icon("chevron_down", 18., "--text-default").when(open, |this| {
                    this.with_transformation(gpui::Transformation::rotate(gpui::percentage(0.5)))
                }),
            );
        let rows: Vec<AnyElement> = devices
            .iter()
            .enumerate()
            .map(|(index, device)| {
                let picked = Some(&device.id) == selected.as_ref();
                let id = device.id.clone();
                div()
                    .id(SharedString::from(format!("camera-device-{index}")))
                    .h(px(48.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .cursor_pointer()
                    .when(picked, |this| {
                        this.bg(color("--interactive-background-selected"))
                    })
                    .hover(|style| style.bg(color("--interactive-background-hover")))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.voice.camera.open = false;
                        this.voice_sync_select_flag();
                        this.choose_camera(id.clone(), cx);
                        // A running test follows the choice.
                        if this.voice.camera.test.is_some() {
                            this.camera_test_start(cx);
                        }
                    }))
                    .child(mask_icon(
                        "voice_member_camera",
                        20.,
                        if picked {
                            "--interactive-text-active"
                        } else {
                            "--text-subtle"
                        },
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .text_size(px(16.))
                            .line_height(px(20.))
                            .font_weight(FontWeight(500.))
                            .text_color(color("--text-subtle"))
                            .child(device.name.clone()),
                    )
                    .into_any_element()
            })
            .collect();
        let flip_up = self
            .tip_anchors
            .borrow()
            .get("camera-device-field")
            .copied()
            .is_some_and(|b| {
                let est_h = (rows.len().min(5) as f32 * 48. + 8.).min(260.);
                let below = self.viewport.1 - f32::from(b.bottom()) - 12.;
                below < est_h && f32::from(b.top()) - 12. > below
            });
        div()
            .py(px(8.))
            .flex()
            .flex_col()
            .when(!bare, |this| {
                this.child(
                    div()
                        .mb(px(8.))
                        .text_size(px(16.))
                        .line_height(px(20.))
                        .font_weight(FontWeight(500.))
                        .text_color(color("--text-strong"))
                        .child(dc_intl::tr("Camera")),
                )
            })
            .child(
                div()
                    .relative()
                    .child(self.anchor_probe("camera-device-field"))
                    .child(field)
                    .when(open, |this| {
                        this.child(
                            deferred(
                                super::super::keyboard::outside(
                                    div().id("camera-device-list"),
                                    super::super::keyboard::Layer::SettingsSelect,
                                    cx,
                                )
                                .occlude()
                                .absolute()
                                .when(!flip_up, |d| d.top(px(48.)))
                                .when(flip_up, |d| d.bottom(px(48.)))
                                .left_0()
                                .right_0()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(color("--border-subtle"))
                                .bg(color("--background-surface-higher"))
                                .shadow(vec![super::super::shadow_high()])
                                .overflow_hidden()
                                // `listBox_b5PEJH` (`475825.Ei`, `auto_tqapBM`).
                                .child({
                                    let scrollable = rows.len() * 48 > 260;
                                    let scroll = self.voice.camera.scroll.clone();
                                    div()
                                        .relative()
                                        .w_full()
                                        .child(
                                            div()
                                                .id("camera-device-rows")
                                                .w_full()
                                                .when(scrollable, |list| {
                                                    list.pr(px(crate::ui::scrollbar::AUTO.gutter))
                                                })
                                                .max_h(px(260.))
                                                .overflow_y_scroll()
                                                .track_scroll(&scroll)
                                                .child(div().flex().flex_col().children(rows)),
                                        )
                                        .when(scrollable, |box_| {
                                            box_.child(super::auto_scrollbar(scroll))
                                        })
                                }),
                            )
                            .with_priority(2),
                        )
                    }),
            )
            .when(!bare, |this| {
                this.child(
                    div()
                        .mt(px(8.))
                        .flex()
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .text_color(color("--text-subtle"))
                        .child("Looking for more camera options? ")
                        .child(
                            div()
                                .id("camera-system-settings")
                                .cursor_pointer()
                                .text_color(color("--text-link"))
                                .hover(|style| style.underline())
                                .on_click(|_, _, cx| cx.open_url("ms-settings:camera"))
                                .child("Check out your system camera settings."),
                        ),
                )
            })
            .into_any_element()
    }

    /// The live picture of the preview modal: 430x242 (module 308229), fed by the same worker as Test Video.
    pub(in crate::ui) fn camera_preview_box(&self) -> AnyElement {
        let test = self.voice.camera.test.as_ref();
        let image = test.and_then(|test| test.image.clone());
        let message = test.and_then(|test| test.error.clone());
        div()
            .relative()
            .w(px(430.))
            .h(px(242.))
            .rounded(px(4.))
            .overflow_hidden()
            .bg(solid("--background-base-low"))
            .children(image.map(|image| {
                gpui::img(image)
                    .size_full()
                    .object_fit(gpui::ObjectFit::Contain)
            }))
            .children(message.map(|message| {
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .px(px(16.))
                    .text_size(px(14.))
                    .line_height(px(18.))
                    .text_color(color("--text-muted"))
                    .child(message)
            }))
            .into_any_element()
    }
}
