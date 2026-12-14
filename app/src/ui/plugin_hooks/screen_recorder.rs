//! ScreenRecorder (Equicord `src/equicordplugins/screenRecorder.equibop`, GPL-3.0-or-later):
//! adds Start/Stop Recording to the composer "+" menu, captures the chosen screen/window and system audio
//! via `dc_media::screen::Worker`, muxes an MP4, and attaches it to the active channel composer.

use super::super::{Root, color, modal};
use crate::plugins::State;
use crate::plugins::screen_recorder::{RecordingCollector, recordings_dir};
use dc_media::screen::{Resolution, Settings as ScreenSettings, Source};
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use std::cell::RefCell;

const ID: &str = "ScreenRecorder";

struct Picker {
    include_audio: bool,
    loading: bool,
    sources: Vec<Source>,
    error: Option<String>,
}

struct ActiveRecording {
    worker: Option<dc_media::screen::Worker>,
    collector: RecordingCollector,
}

#[derive(Default)]
struct RecorderUi {
    picker: Option<Picker>,
    active: Option<ActiveRecording>,
}

thread_local! {
    static RECORDER: RefCell<RecorderUi> = RefCell::new(RecorderUi::default());
}

fn on_in(state: &State) -> bool {
    state.is_on(ID)
}

fn on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(on_in)
}

pub(super) fn plus_label_in(state: &State, recording: bool) -> Option<&'static str> {
    if !on_in(state) {
        return None;
    }
    Some(if recording {
        "Stop Recording"
    } else {
        "Start Recording"
    })
}

impl Root {
    /// Label rendered in the composer "+" attach menu, or `None` while off.
    pub(in crate::ui) fn screen_recorder_plus_label(&self) -> Option<&'static str> {
        if !on() {
            return None;
        }
        let recording = RECORDER.with(|r| r.borrow().active.is_some());
        crate::plugins::with(|state| plus_label_in(state, recording))
    }

    fn screen_recorder_finish(
        &mut self,
        mut rec: ActiveRecording,
        toast: &str,
        cx: &mut Context<Self>,
    ) {
        drop(rec.worker.take());
        let collector = rec.collector;
        let toast = toast.to_owned();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { collector.finish(&recordings_dir()) })
                .await;
            let _ = this.update(cx, |root, cx| match res {
                Ok(path) => {
                    root.attach_files(vec![path], cx);
                    root.put_app_toast(toast, true, cx);
                }
                Err(err) => {
                    root.put_app_toast(err, false, cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn screen_recorder_check_finished(&mut self, cx: &mut Context<Self>) -> bool {
        let finished = RECORDER.with(|r| {
            let mut st = r.borrow_mut();
            let done = st.active.as_ref().is_some_and(|rec| {
                rec.worker
                    .as_ref()
                    .is_some_and(dc_media::screen::Worker::finished)
            });
            if done { st.active.take() } else { None }
        });
        if let Some(rec) = finished {
            let toast = rec
                .worker
                .as_ref()
                .and_then(dc_media::screen::Worker::error)
                .map_or_else(
                    || "Screen recording attached to composer.".to_owned(),
                    |err| format!("{err}; screen recording attached to composer."),
                );
            self.screen_recorder_finish(rec, &toast, cx);
            return false;
        }
        RECORDER.with(|r| r.borrow().active.is_some())
    }

    pub(in crate::ui) fn screen_recorder_plus_clicked(&mut self, cx: &mut Context<Self>) {
        if !on() {
            return;
        }
        crate::plugins::note(ID);
        let active = RECORDER.with(|r| r.borrow_mut().active.take());
        if let Some(rec) = active {
            self.screen_recorder_finish(rec, "Screen recording attached to composer.", cx);
            return;
        }

        RECORDER.with(|r| {
            r.borrow_mut().picker = Some(Picker {
                include_audio: true,
                loading: true,
                sources: Vec::new(),
                error: None,
            });
        });
        cx.spawn(async move |this, cx| {
            let sources = cx
                .background_executor()
                .spawn(async move {
                    if cfg!(feature = "capture") {
                        Vec::new()
                    } else {
                        dc_media::screen::sources().unwrap_or_default()
                    }
                })
                .await;
            let _ = this.update(cx, |_, cx| {
                RECORDER.with(|r| {
                    if let Some(picker) = r.borrow_mut().picker.as_mut() {
                        picker.loading = false;
                        picker.sources = sources;
                    }
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(in crate::ui) fn screen_recorder_escape(&mut self, cx: &mut Context<Self>) -> bool {
        let closed = RECORDER.with(|r| r.borrow_mut().picker.take().is_some());
        if closed {
            cx.notify();
        }
        closed
    }

    fn screen_recorder_start_source(
        &mut self,
        source: Source,
        include_audio: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(settings) =
            ScreenSettings::unlocked(&source, Resolution::Source, 60, true, include_audio)
                .or_else(|| {
                    ScreenSettings::unlocked(&source, Resolution::P1080, 60, true, include_audio)
                })
                .or_else(|| {
                    ScreenSettings::new(&source, Resolution::P720, 30, true, include_audio)
                })
        else {
            RECORDER.with(|r| {
                if let Some(picker) = r.borrow_mut().picker.as_mut() {
                    picker.error = Some("This source cannot be recorded.".to_owned());
                }
            });
            cx.notify();
            return;
        };

        let collector = RecordingCollector::new(include_audio);
        let video_cb = {
            let collector = collector.clone();
            move |frame| collector.push_video(frame)
        };
        let audio_cb = {
            let collector = collector.clone();
            move |chunk: dc_media::screen::AudioChunk| collector.push_audio(&chunk.samples)
        };

        match dc_media::screen::Worker::start(settings, video_cb, audio_cb) {
            Ok(worker) => {
                RECORDER.with(|r| {
                    let mut st = r.borrow_mut();
                    st.picker = None;
                    st.active = Some(ActiveRecording {
                        worker: Some(worker),
                        collector,
                    });
                });
                cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(250))
                            .await;
                        let Ok(keep_going) =
                            this.update(cx, |root, cx| root.screen_recorder_check_finished(cx))
                        else {
                            break;
                        };
                        if !keep_going {
                            break;
                        }
                    }
                })
                .detach();
                self.put_app_toast(
                    "Recording started. Use + -> Stop Recording when finished.".to_owned(),
                    true,
                    cx,
                );
                cx.notify();
            }
            Err(err) => {
                RECORDER.with(|r| {
                    if let Some(picker) = r.borrow_mut().picker.as_mut() {
                        picker.error = Some(format!("Could not start recording: {err}"));
                    }
                });
                cx.notify();
            }
        }
    }

    pub(in crate::ui) fn screen_recorder_dialog(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (include_audio, loading, sources, error) = RECORDER.with(|r| {
            let st = r.borrow();
            let picker = st.picker.as_ref()?;
            Some((
                picker.include_audio,
                picker.loading,
                picker.sources.clone(),
                picker.error.clone(),
            ))
        })?;

        let mut list = div().flex().flex_col().gap(px(6.));
        if loading {
            list = list.child(
                div()
                    .text_size(px(14.))
                    .text_color(color("--text-muted"))
                    .child("Finding screens and windows..."),
            );
        } else if sources.is_empty() {
            list = list.child(
                div()
                    .text_size(px(14.))
                    .text_color(color("--text-muted"))
                    .child("No capture sources available."),
            );
        } else {
            for (idx, source) in sources.into_iter().enumerate() {
                let label = source.name.clone();
                list = list.child(
                    div()
                        .id(SharedString::from(format!("screen-rec-src-{idx}")))
                        .px(px(12.))
                        .py(px(8.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(color("--border-subtle"))
                        .bg(color("--background-surface-high"))
                        .hover(|s| s.bg(color("--background-mod-subtle")))
                        .cursor_pointer()
                        .text_size(px(14.))
                        .text_color(color("--text-strong"))
                        .child(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.screen_recorder_start_source(source.clone(), include_audio, cx);
                        })),
                );
            }
        }

        let content = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .id("screen-rec-audio-toggle")
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .bg(color("--background-surface-high"))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight(500.))
                            .text_color(color("--text-strong"))
                            .child("Include system audio"),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight(600.))
                            .text_color(color(if include_audio {
                                "--status-positive"
                            } else {
                                "--text-muted"
                            }))
                            .child(if include_audio { "On" } else { "Off" }),
                    )
                    .on_click(cx.listener(|_, _, _, cx| {
                        RECORDER.with(|r| {
                            if let Some(p) = r.borrow_mut().picker.as_mut() {
                                p.include_audio = !p.include_audio;
                            }
                        });
                        cx.notify();
                    })),
            )
            .when_some(error, |this, err| {
                this.child(
                    div()
                        .text_size(px(13.))
                        .text_color(color("--text-feedback-critical"))
                        .child(err),
                )
            })
            .child(list);

        Some(modal::render(
            modal::Spec {
                id: "screen-recorder-modal",
                title: "Screen Recording".into(),
                subtitle: Some(
                    div()
                        .child("Choose a screen or window to record to MP4.")
                        .into_any_element(),
                ),
                body: Some(content.into_any_element()),
                buttons: vec![modal::button(
                    "screen-recorder-cancel",
                    "Cancel",
                    modal::Tone::Secondary,
                    |_, _, cx| {
                        RECORDER.with(|r| r.borrow_mut().picker = None);
                        cx.notify();
                    },
                )],
                close: Box::new(|_, _, cx| {
                    RECORDER.with(|r| r.borrow_mut().picker = None);
                    cx.notify();
                }),
            },
            cx,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plus_label_toggles_between_start_and_stop_only_while_on() {
        let off = State::default();
        assert_eq!(plus_label_in(&off, false), None);
        assert_eq!(plus_label_in(&off, true), None);

        let mut on = State::default();
        on.set_enabled(ID, true);
        assert_eq!(plus_label_in(&on, false), Some("Start Recording"));
        assert_eq!(plus_label_in(&on, true), Some("Stop Recording"));
    }
}
