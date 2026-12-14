//! RemixRevived UI hooks (`Equicord/src/equicordplugins/remix`):
//! interactive image remix editor (Brush, Eraser, Shape, Crop, color picker, brush size, undo/clear),
//! triggered from image context menus, lightbox toolbar, and upload cards, sending PNG to the composer.

use super::super::native_dialog::{FileFilter, open_paths};
use super::super::{Root, color, editor_style};
use super::{action_chip, plugin_modal};
use crate::editor::{Editor, EditorEvent};
use crate::net::Request;
use crate::plugins::remix_revived::{ID, RemixCanvas, RemixTool, ShapeKind, parse_hex_color};
use base64::Engine as _;
use gpui::{
    AnyElement, AppContext as _, Bounds, Context, Entity, InteractiveElement, IntoElement,
    MouseButton, MouseMoveEvent, MouseUpEvent, ParentElement, PathPromptOptions, Pixels,
    RenderImage, SharedString, StatefulInteractiveElement, Styled, canvas, div, img, prelude::*,
    px, rgba,
};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use tiny_skia::Color;

const FETCH_PREFIX: &str = "remix-revived:img:";

static IMAGE_FILTERS: &[FileFilter] = &[
    FileFilter {
        name: "Images",
        spec: "*.png;*.jpg;*.jpeg;*.webp;*.gif;*.bmp",
    },
    FileFilter {
        name: "All files",
        spec: "*.*",
    },
];

const SWATCHES: &[(&str, &str)] = &[
    ("White", "#ffffff"),
    ("Black", "#000000"),
    ("Red", "#ed4245"),
    ("Orange", "#f26522"),
    ("Yellow", "#fee75c"),
    ("Green", "#57f287"),
    ("Cyan", "#00b0f4"),
    ("Blurple", "#5865f2"),
    ("Pink", "#eb459e"),
];

#[derive(Clone, Copy)]
enum DragMode {
    None,
    Brush,
    Erase,
    Shape { p0: (f32, f32), p1: (f32, f32) },
    CropCorner(CropCorner),
}

#[derive(Clone, Copy)]
enum CropCorner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

struct RemixUiState {
    open: bool,
    loading: bool,
    error: Option<String>,
    tool: RemixTool,
    shape: ShapeKind,
    fill: bool,
    color_hex: String,
    color_val: Color,
    size: f32,
    canvas: Option<RemixCanvas>,
    preview: Option<Arc<RenderImage>>,
    dirty_preview: bool,
    drag: DragMode,
    prev_pt: Option<(f32, f32)>,
    canvas_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    replace_upload_idx: Option<usize>,
    pending_fetch_key: Option<String>,
}

impl Default for RemixUiState {
    fn default() -> Self {
        Self {
            open: false,
            loading: false,
            error: None,
            tool: RemixTool::Brush,
            shape: ShapeKind::Rectangle,
            fill: false,
            color_hex: "#ffffff".to_owned(),
            color_val: Color::WHITE,
            size: 20.0,
            canvas: None,
            preview: None,
            dirty_preview: false,
            drag: DragMode::None,
            prev_pt: None,
            canvas_bounds: Rc::new(Cell::new(None)),
            replace_upload_idx: None,
            pending_fetch_key: None,
        }
    }
}

thread_local! {
    static REMIX: RefCell<RemixUiState> = RefCell::new(RemixUiState::default());
    static COLOR_EDITOR: RefCell<Option<Entity<Editor>>> = const { RefCell::new(None) };
}

pub(in crate::ui) fn on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(|s| s.is_on(ID))
}

#[cfg(feature = "capture")]
pub(in crate::ui) fn editors() -> Vec<Entity<Editor>> {
    COLOR_EDITOR.with(|c| c.borrow().iter().cloned().collect())
}

fn ensure_color_editor(initial: &str, cx: &mut Context<Root>) -> Entity<Editor> {
    COLOR_EDITOR.with(|cell| {
        cell.borrow_mut()
            .get_or_insert_with(|| {
                let init = initial.to_owned();
                let ed = cx.new(|cx| {
                    let mut e = Editor::new(editor_style(), cx);
                    e.set_single_line(true);
                    e.set_placeholder("#ffffff".to_owned());
                    e.set_text(&init);
                    e
                });
                cx.subscribe(&ed, |_, entity, event: &EditorEvent, cx| {
                    if matches!(event, EditorEvent::Edited) {
                        let txt = entity.read(cx).text().to_owned();
                        if let Some(c) = parse_hex_color(&txt) {
                            REMIX.with(|r| {
                                let mut st = r.borrow_mut();
                                st.color_hex = txt;
                                st.color_val = c;
                            });
                            cx.notify();
                        }
                    }
                })
                .detach();
                ed
            })
            .clone()
    })
}

fn build_preview_image(st: &RemixUiState) -> Option<Arc<RenderImage>> {
    let canvas = st.canvas.as_ref()?;
    let shape_preview = match st.drag {
        DragMode::Shape { p0, p1 } => Some((st.shape, st.fill, p0, p1, st.color_val, st.size)),
        _ => None,
    };
    let show_crop = st.tool == RemixTool::Crop;
    let bgra = canvas.render_preview_bgra(shape_preview, show_crop);
    let buf = image::RgbaImage::from_raw(canvas.width, canvas.height, bgra)?;
    let frame = image::Frame::new(buf);
    Some(Arc::new(RenderImage::new(vec![frame])))
}

fn fitted_display(w: u32, h: u32) -> (f32, f32) {
    let max_w = 660.0_f32;
    let max_h = 440.0_f32;
    let wf = w.max(1) as f32;
    let hf = h.max(1) as f32;
    let s = (max_w / wf).min(max_h / hf).min(1.0);
    ((wf * s).max(80.0), (hf * s).max(80.0))
}

fn map_point(st: &RemixUiState, pos: gpui::Point<Pixels>) -> Option<(f32, f32)> {
    let bounds = st.canvas_bounds.get()?;
    let canvas = st.canvas.as_ref()?;
    let bw = f32::from(bounds.size.width).max(1.0);
    let bh = f32::from(bounds.size.height).max(1.0);
    let rx = ((f32::from(pos.x) - f32::from(bounds.origin.x)) / bw).clamp(0.0, 1.0);
    let ry = ((f32::from(pos.y) - f32::from(bounds.origin.y)) / bh).clamp(0.0, 1.0);
    Some((rx * canvas.width as f32, ry * canvas.height as f32))
}

impl Root {
    pub(in crate::ui) fn open_remix_from_url(&mut self, url: String, cx: &mut Context<Self>) {
        if !on() {
            return;
        }
        let key = format!("{FETCH_PREFIX}{url}");
        REMIX.with(|r| {
            let mut st = r.borrow_mut();
            *st = RemixUiState::default();
            st.open = true;
            st.loading = true;
            st.pending_fetch_key = Some(key.clone());
        });
        let _ = self.requests.send(Request::PluginFetchBytes { key, url });
        cx.notify();
    }

    pub(in crate::ui) fn open_remix_from_path(
        &mut self,
        path: PathBuf,
        replace_upload_idx: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        if !on() {
            return;
        }
        let res = std::fs::read(&path)
            .map_err(|e| format!("Could not read file: {e}"))
            .and_then(|bytes| RemixCanvas::from_image_bytes(&bytes));
        REMIX.with(|r| {
            let mut st = r.borrow_mut();
            *st = RemixUiState::default();
            st.open = true;
            st.replace_upload_idx = replace_upload_idx;
            match res {
                Ok(c) => {
                    st.canvas = Some(c);
                    st.dirty_preview = true;
                }
                Err(e) => st.error = Some(e),
            }
        });
        cx.notify();
    }

    pub(in crate::ui) fn remix_fetched(
        &mut self,
        key: &str,
        body: &serde_json::Value,
        cx: &mut Context<Self>,
    ) -> bool {
        if !key.starts_with(FETCH_PREFIX) {
            return false;
        }
        let loaded = if body["ok"].as_bool() == Some(true)
            && let Some(b64) = body["b64"].as_str()
            && let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64)
        {
            RemixCanvas::from_image_bytes(&bytes)
        } else {
            Err("Failed to load image for Remix".to_owned())
        };
        REMIX.with(|r| {
            let mut st = r.borrow_mut();
            if st.pending_fetch_key.as_deref() != Some(key) {
                return;
            }
            st.loading = false;
            st.pending_fetch_key = None;
            match loaded {
                Ok(c) => {
                    st.canvas = Some(c);
                    st.dirty_preview = true;
                }
                Err(e) => st.error = Some(e),
            }
        });
        cx.notify();
        true
    }

    fn remix_handle_mouse_down(&mut self, pos: gpui::Point<Pixels>, cx: &mut Context<Self>) {
        REMIX.with(|r| {
            let mut st = r.borrow_mut();
            let Some((x, y)) = map_point(&st, pos) else {
                return;
            };
            let tool = st.tool;
            let color_val = st.color_val;
            let size = st.size;
            match tool {
                RemixTool::Brush => {
                    if let Some(c) = st.canvas.as_mut() {
                        c.push_undo();
                        c.draw_brush_segment(x, y, x, y, color_val, size);
                    }
                    st.drag = DragMode::Brush;
                    st.prev_pt = Some((x, y));
                    st.dirty_preview = true;
                }
                RemixTool::Erase => {
                    if let Some(c) = st.canvas.as_mut() {
                        c.push_undo();
                        c.draw_erase_segment(x, y, x, y, size);
                    }
                    st.drag = DragMode::Erase;
                    st.prev_pt = Some((x, y));
                    st.dirty_preview = true;
                }
                RemixTool::Shape => {
                    st.drag = DragMode::Shape {
                        p0: (x, y),
                        p1: (x, y),
                    };
                    st.dirty_preview = true;
                }
                RemixTool::Crop => {
                    if let Some(c) = st.canvas.as_ref() {
                        let b = c.crop;
                        let corners = [
                            (CropCorner::TopLeft, b.left as f32, b.top as f32),
                            (CropCorner::TopRight, b.right as f32, b.top as f32),
                            (CropCorner::BottomLeft, b.left as f32, b.bottom as f32),
                            (CropCorner::BottomRight, b.right as f32, b.bottom as f32),
                        ];
                        let hit = corners
                            .into_iter()
                            .min_by(|a, b| {
                                let da = (a.1 - x).hypot(a.2 - y);
                                let db = (b.1 - x).hypot(b.2 - y);
                                da.total_cmp(&db)
                            })
                            .map(|(corner, _, _)| corner)
                            .unwrap_or(CropCorner::BottomRight);
                        st.drag = DragMode::CropCorner(hit);
                    }
                }
            }
        });
        cx.notify();
    }

    fn remix_handle_mouse_move(&mut self, pos: gpui::Point<Pixels>, cx: &mut Context<Self>) {
        let updated = REMIX.with(|r| {
            let mut st = r.borrow_mut();
            if matches!(st.drag, DragMode::None) {
                return false;
            }
            let Some((x, y)) = map_point(&st, pos) else {
                return false;
            };
            let drag = st.drag;
            let color_val = st.color_val;
            let size = st.size;
            match drag {
                DragMode::None => return false,
                DragMode::Brush => {
                    let (px0, py0) = st.prev_pt.unwrap_or((x, y));
                    if let Some(c) = st.canvas.as_mut() {
                        c.draw_brush_segment(px0, py0, x, y, color_val, size);
                    }
                    st.prev_pt = Some((x, y));
                    st.dirty_preview = true;
                }
                DragMode::Erase => {
                    let (px0, py0) = st.prev_pt.unwrap_or((x, y));
                    if let Some(c) = st.canvas.as_mut() {
                        c.draw_erase_segment(px0, py0, x, y, size);
                    }
                    st.prev_pt = Some((x, y));
                    st.dirty_preview = true;
                }
                DragMode::Shape { p0, .. } => {
                    st.drag = DragMode::Shape { p0, p1: (x, y) };
                    st.dirty_preview = true;
                }
                DragMode::CropCorner(corner) => {
                    if let Some(c) = st.canvas.as_mut() {
                        let xi = x.round() as i32;
                        let yi = y.round() as i32;
                        match corner {
                            CropCorner::TopLeft => {
                                c.crop.left = xi;
                                c.crop.top = yi;
                            }
                            CropCorner::TopRight => {
                                c.crop.right = xi;
                                c.crop.top = yi;
                            }
                            CropCorner::BottomLeft => {
                                c.crop.left = xi;
                                c.crop.bottom = yi;
                            }
                            CropCorner::BottomRight => {
                                c.crop.right = xi;
                                c.crop.bottom = yi;
                            }
                        }
                    }
                    st.dirty_preview = true;
                }
            }
            true
        });
        if updated {
            cx.notify();
        }
    }

    fn remix_handle_mouse_up(&mut self, cx: &mut Context<Self>) {
        let updated = REMIX.with(|r| {
            let mut st = r.borrow_mut();
            let drag = st.drag;
            st.drag = DragMode::None;
            st.prev_pt = None;
            match drag {
                DragMode::None => false,
                DragMode::Shape { p0, p1 } => {
                    let shape = st.shape;
                    let fill = st.fill;
                    let col = st.color_val;
                    let size = st.size;
                    if let Some(c) = st.canvas.as_mut() {
                        c.commit_shape(shape, fill, p0, p1, col, size);
                    }
                    st.dirty_preview = true;
                    true
                }
                DragMode::CropCorner(_) => {
                    if let Some(c) = st.canvas.as_mut() {
                        c.crop = c.crop.normalized(c.width, c.height);
                    }
                    st.dirty_preview = true;
                    true
                }
                DragMode::Brush | DragMode::Erase => {
                    st.dirty_preview = true;
                    true
                }
            }
        });
        if updated {
            cx.notify();
        }
    }

    pub(in crate::ui) fn remix_revived_dialog(
        &mut self,
        _window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !on() {
            return None;
        }
        let open = REMIX.with(|r| r.borrow().open);
        if !open {
            return None;
        }

        let (
            loading,
            error,
            tool,
            shape,
            fill,
            color_hex,
            size,
            preview,
            canvas_dims,
            dragging,
            bounds_cell,
            crop_bounds,
        ) = REMIX.with(|r| {
            let mut st = r.borrow_mut();
            if st.dirty_preview || (st.canvas.is_some() && st.preview.is_none()) {
                st.preview = build_preview_image(&st);
                st.dirty_preview = false;
            }
            let dims = st.canvas.as_ref().map(|c| (c.width, c.height));
            let crop_b = st.canvas.as_ref().map(|c| c.crop);
            (
                st.loading,
                st.error.clone(),
                st.tool,
                st.shape,
                st.fill,
                st.color_hex.clone(),
                st.size,
                st.preview.clone(),
                dims,
                !matches!(st.drag, DragMode::None),
                st.canvas_bounds.clone(),
                crop_b,
            )
        });

        let color_ed = ensure_color_editor(&color_hex, cx);
        let swatch_row: Vec<_> = SWATCHES
            .iter()
            .map(|&(name, hex)| {
                let selected = color_hex.eq_ignore_ascii_case(hex);
                let parsed = parse_hex_color(hex).unwrap_or(Color::WHITE);
                let rgba_u32 = ((u32::from((parsed.red() * 255.0) as u8)) << 24)
                    | ((u32::from((parsed.green() * 255.0) as u8)) << 16)
                    | ((u32::from((parsed.blue() * 255.0) as u8)) << 8)
                    | 0xff;
                let hex_s = hex.to_owned();
                let ed_c = color_ed.clone();
                div()
                    .id(SharedString::from(format!("remix-sw-{name}")))
                    .size(px(20.))
                    .rounded(px(10.))
                    .bg(rgba(rgba_u32))
                    .border_2()
                    .border_color(color(if selected {
                        "--brand-500"
                    } else {
                        "--border-subtle"
                    }))
                    .cursor_pointer()
                    .on_click(cx.listener(move |_, _, _, cx| {
                        if let Some(c) = parse_hex_color(&hex_s) {
                            REMIX.with(|r| {
                                let mut st = r.borrow_mut();
                                st.color_hex = hex_s.clone();
                                st.color_val = c;
                            });
                            ed_c.update(cx, |e, _| e.set_text(&hex_s));
                            cx.notify();
                        }
                    }))
            })
            .collect();

        let toolbar =
            div()
                .px(px(16.))
                .py(px(10.))
                .bg(color("--background-base-low"))
                .border_y_1()
                .border_color(color("--border-subtle"))
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .child(
                    action_chip("remix-tool-brush", "Brush", tool == RemixTool::Brush, false)
                        .on_click(cx.listener(|_, _, _, cx| {
                            REMIX.with(|r| {
                                let mut st = r.borrow_mut();
                                st.tool = RemixTool::Brush;
                                st.dirty_preview = true;
                            });
                            cx.notify();
                        })),
                )
                .child(
                    action_chip("remix-tool-erase", "Erase", tool == RemixTool::Erase, false)
                        .on_click(cx.listener(|_, _, _, cx| {
                            REMIX.with(|r| {
                                let mut st = r.borrow_mut();
                                st.tool = RemixTool::Erase;
                                st.dirty_preview = true;
                            });
                            cx.notify();
                        })),
                )
                .child(
                    action_chip("remix-tool-shape", "Shape", tool == RemixTool::Shape, false)
                        .on_click(cx.listener(|_, _, _, cx| {
                            REMIX.with(|r| {
                                let mut st = r.borrow_mut();
                                st.tool = RemixTool::Shape;
                                st.dirty_preview = true;
                            });
                            cx.notify();
                        })),
                )
                .child(
                    action_chip("remix-tool-crop", "Crop", tool == RemixTool::Crop, false)
                        .on_click(cx.listener(|_, _, _, cx| {
                            REMIX.with(|r| {
                                let mut st = r.borrow_mut();
                                st.tool = RemixTool::Crop;
                                st.dirty_preview = true;
                            });
                            cx.notify();
                        })),
                )
                .child(
                    action_chip("remix-undo", "Undo", false, canvas_dims.is_none()).on_click(
                        cx.listener(|_, _, _, cx| {
                            REMIX.with(|r| {
                                let mut st = r.borrow_mut();
                                if let Some(c) = st.canvas.as_mut()
                                    && c.undo()
                                {
                                    st.dirty_preview = true;
                                }
                            });
                            cx.notify();
                        }),
                    ),
                )
                .child(
                    action_chip("remix-clear", "Clear", false, canvas_dims.is_none()).on_click(
                        cx.listener(|_, _, _, cx| {
                            REMIX.with(|r| {
                                let mut st = r.borrow_mut();
                                if let Some(c) = st.canvas.as_mut() {
                                    c.clear_overlay();
                                    st.dirty_preview = true;
                                }
                            });
                            cx.notify();
                        }),
                    ),
                );

        let subbar = div()
            .px(px(16.))
            .py(px(8.))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .when(matches!(tool, RemixTool::Brush | RemixTool::Shape), |d| {
                d.child(div().flex().items_center().gap(px(4.)).children(swatch_row))
                    .child(
                        div()
                            .w(px(76.))
                            .h(px(26.))
                            .px(px(6.))
                            .rounded(px(4.))
                            .bg(color("--input-background-default"))
                            .border_1()
                            .border_color(color("--border-subtle"))
                            .flex()
                            .items_center()
                            .child(color_ed),
                    )
            })
            .when(
                matches!(tool, RemixTool::Brush | RemixTool::Erase | RemixTool::Shape),
                |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(color("--text-muted"))
                                    .child(format!("Size: {:.0}px", size)),
                            )
                            .child(
                                action_chip("remix-sz-dn", "-", false, size <= 1.0).on_click(
                                    cx.listener(|_, _, _, cx| {
                                        REMIX.with(|r| {
                                            let mut st = r.borrow_mut();
                                            st.size = (st.size - 5.0).max(1.0);
                                        });
                                        cx.notify();
                                    }),
                                ),
                            )
                            .child(
                                action_chip("remix-sz-up", "+", false, size >= 500.0).on_click(
                                    cx.listener(|_, _, _, cx| {
                                        REMIX.with(|r| {
                                            let mut st = r.borrow_mut();
                                            st.size = (st.size + 5.0).min(500.0);
                                        });
                                        cx.notify();
                                    }),
                                ),
                            ),
                    )
                },
            )
            .when(tool == RemixTool::Shape, |d| {
                d.child(
                    div().flex().items_center().gap(px(4.)).children(
                        [
                            ShapeKind::Rectangle,
                            ShapeKind::Ellipse,
                            ShapeKind::Line,
                            ShapeKind::Arrow,
                        ]
                        .into_iter()
                        .map(|sk| {
                            action_chip(
                                SharedString::from(format!("remix-sh-{}", sk.label())),
                                sk.label(),
                                shape == sk,
                                false,
                            )
                            .on_click(cx.listener(
                                move |_, _, _, cx| {
                                    REMIX.with(|r| r.borrow_mut().shape = sk);
                                    cx.notify();
                                },
                            ))
                        }),
                    ),
                )
                .child(
                    action_chip(
                        "remix-fill-tog",
                        if fill { "Fill: On" } else { "Fill: Off" },
                        fill,
                        false,
                    )
                    .on_click(cx.listener(|_, _, _, cx| {
                        REMIX.with(|r| {
                            let mut st = r.borrow_mut();
                            st.fill = !st.fill;
                        });
                        cx.notify();
                    })),
                )
            })
            .when(tool == RemixTool::Crop, |d| {
                d.child(
                    action_chip("remix-crop-reset", "Reset Bounds", false, false).on_click(
                        cx.listener(|_, _, _, cx| {
                            REMIX.with(|r| {
                                let mut st = r.borrow_mut();
                                if let Some(c) = st.canvas.as_mut() {
                                    c.reset_crop();
                                    st.dirty_preview = true;
                                }
                            });
                            cx.notify();
                        }),
                    ),
                )
                .when_some(crop_bounds, |d2, cb| {
                    d2.child(
                        div()
                            .text_size(px(12.))
                            .text_color(color("--text-muted"))
                            .child(format!(
                                "{}x{}",
                                (cb.right - cb.left).max(1),
                                (cb.bottom - cb.top).max(1)
                            )),
                    )
                })
            });

        let stage = if loading {
            div()
                .h(px(300.))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(13.))
                .text_color(color("--text-muted"))
                .child("Loading image...")
                .into_any_element()
        } else if let (Some(im), Some((cw, ch))) = (preview, canvas_dims) {
            let (dw, dh) = fitted_display(cw, ch);
            let b_cell = bounds_cell.clone();
            div()
                .p(px(12.))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .id("remix-canvas-surface")
                        .relative()
                        .w(px(dw))
                        .h(px(dh))
                        .rounded(px(6.))
                        .overflow_hidden()
                        .border_1()
                        .border_color(color("--border-subtle"))
                        .cursor_crosshair()
                        .child(img(im).size_full())
                        .child(
                            canvas(move |rect, _, _| b_cell.set(Some(rect)), |_, _, _, _| {})
                                .absolute()
                                .size_full(),
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, ev: &gpui::MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                this.remix_handle_mouse_down(ev.position, cx);
                            }),
                        ),
                )
                .into_any_element()
        } else {
            div()
                .h(px(220.))
                .p(px(20.))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.))
                .when_some(error, |d, msg| {
                    d.child(
                        div()
                            .text_size(px(13.))
                            .text_color(color("--text-feedback-critical"))
                            .child(msg),
                    )
                })
                .child(
                    action_chip("remix-pick-file", "Choose an image", true, false).on_click(
                        cx.listener(|_, _, _, cx| {
                            let rx = open_paths(
                                PathPromptOptions {
                                    files: true,
                                    directories: false,
                                    multiple: false,
                                    prompt: Some("Choose an image to Remix".into()),
                                },
                                IMAGE_FILTERS,
                                cx,
                            );
                            cx.spawn(async move |this, cx| {
                                if let Ok(Ok(Some(paths))) = rx.await
                                    && let Some(path) = paths.into_iter().next()
                                {
                                    let _ = this.update(cx, |root, cx| {
                                        root.open_remix_from_path(path, None, cx);
                                    });
                                }
                            })
                            .detach();
                        }),
                    ),
                )
                .into_any_element()
        };

        let weak = self.weak.clone();
        let drag_listener = dragging.then(|| {
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    let moved = weak.clone();
                    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                        if phase == gpui::DispatchPhase::Bubble {
                            let _ = moved.update(cx, |this, cx| {
                                this.remix_handle_mouse_move(ev.position, cx);
                            });
                        }
                    });
                    let up = weak.clone();
                    window.on_mouse_event(move |ev: &MouseUpEvent, phase, _, cx| {
                        if phase == gpui::DispatchPhase::Bubble && ev.button == MouseButton::Left {
                            let _ = up.update(cx, |this, cx| {
                                this.remix_handle_mouse_up(cx);
                            });
                        }
                    });
                },
            )
            .absolute()
            .size_0()
        });

        let has_canvas = canvas_dims.is_some();
        let card = plugin_modal::shell("remix-revived-modal", 720.)
            .child(plugin_modal::header(
                "Remix",
                None,
                cx.listener(|_, _, _, cx| {
                    REMIX.with(|r| r.borrow_mut().open = false);
                    cx.notify();
                }),
            ))
            .child(toolbar)
            .child(subbar)
            .child(stage)
            .children(drag_listener)
            .child(plugin_modal::footer(vec![
                action_chip("remix-cancel", "Cancel", false, false)
                    .on_click(cx.listener(|_, _, _, cx| {
                        REMIX.with(|r| r.borrow_mut().open = false);
                        cx.notify();
                    }))
                    .into_any_element(),
                action_chip("remix-send", "Send", true, !has_canvas)
                    .on_click(cx.listener(|this, _, _, cx| {
                        let exported = REMIX.with(|r| {
                            let st = r.borrow();
                            let bytes = st.canvas.as_ref()?.export_png().ok()?;
                            Some((bytes, st.replace_upload_idx))
                        });
                        let Some((png_bytes, replace_idx)) = exported else {
                            return;
                        };
                        let dir = crate::storage::data_dir()
                            .unwrap_or_else(std::env::temp_dir)
                            .join("scratch");
                        let _ = std::fs::create_dir_all(&dir);
                        let filename = format!("remix-{}.png", uuid::Uuid::new_v4());
                        let path = dir.join(filename);
                        if std::fs::write(&path, &png_bytes).is_ok() {
                            if let Some(idx) = replace_idx
                                && idx < this.pending_files.len()
                            {
                                this.pending_files.remove(idx);
                                this.on_pending_file_removed(idx);
                            }
                            this.attach_files(vec![path], cx);
                            REMIX.with(|r| r.borrow_mut().open = false);
                        } else {
                            this.put_app_toast("Failed to export Remix PNG".to_owned(), false, cx);
                        }
                        cx.notify();
                    }))
                    .into_any_element(),
            ]));

        Some(plugin_modal::backdrop(
            "remix-revived-backdrop",
            card,
            cx.listener(|_, _, _, cx| {
                REMIX.with(|r| r.borrow_mut().open = false);
                cx.notify();
            }),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_keeps_remix_disabled() {
        let mut s = crate::plugins::State::default();
        assert!(!s.is_on(ID));
        s.set_enabled(ID, true);
        assert!(s.is_on(ID));
        let st = RemixUiState::default();
        assert!(!st.open);
        assert_eq!(st.tool, RemixTool::Brush);
    }
}
