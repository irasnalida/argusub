//! The video pane: the fixed display size, the clipping row it lives in, the
//! layout numbers that keep the transport bar visible, and the visual
//! typesetting tools layered over the video.

use gpui_kit::{
    Bounds, Context, CursorStyle, DispatchPhase, Div, FillOptions, FillRule, IntoElement,
    Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathBuilder, PathStyle,
    Pixels, Point, Render, Rgba, Size, WeakEntity, Window, canvas, deferred, div, fill, prelude::*,
    px, rgb, rgba,
};
use parking_lot::Mutex;

use std::{collections::BTreeSet, sync::Arc};

use crate::{ocr::OcrArea, subtitles::Cue, theme::*, trace::trace};

use super::Editor;
pub(in crate::editor) use super::video_layout::{
    VIDEO_ZOOM_STEP, VideoPaneLayout, initial_display_size, zoom_at, zoom_index, zoom_labels,
    zoomed_size,
};
use crate::editor::CueTableDirty;
/// Aegisub's default `Colour/Visual Tools/*` colours.
const VISUAL_LINE_SECONDARY: u32 = 0x6a2013;
const VISUAL_LINE_PRIMARY: u32 = 0xbb0000;
const VISUAL_HIGHLIGHT: u32 = 0xffa928;

const TOOL_BUTTON: f32 = 24.;

use crate::editor::tools::{
    ocr_tool::OcrDragState,
    vector_clip::{self, VectorInteraction, VectorMode},
    vector_draw,
    visual_tool::{
        self, ClipDrag, ClipDragKind, DragState, FeatureKind, LineClip, LineGeometry,
        LineTransform, Projection, Rect, RotationGeometry, VisualHold, VisualLine, VisualTool,
    },
};

/// A rotate tool's active-line geometry in video-local display pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
struct RotateView {
    cue_id: u64,
    position: visual_tool::Point,
    origin: visual_tool::Point,
    transform: LineTransform,
}

/// A scale tool's active-line geometry in video-local display pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
struct ScaleView {
    position: visual_tool::Point,
    rotation: (f32, f32, f32),
    scale: visual_tool::Point,
}

/// A clip tool's active rectangle in video-local display pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
struct ClipView {
    rect: Rect,
    inverse: bool,
}

/// A vector clip's spline and features prepared for painting.
#[derive(Clone, Debug, PartialEq)]
struct VectorView {
    paths: Vec<Vec<visual_tool::Point>>,
    features: Vec<vector_clip::VectorFeature>,
    bicubic_handles: Vec<(
        visual_tool::Point,
        visual_tool::Point,
        visual_tool::Point,
        visual_tool::Point,
    )>,
    selected: BTreeSet<usize>,
    inverse: bool,
    is_clip: bool,
    mode: VectorMode,
    box_start: Option<visual_tool::Point>,
    spline_start: Option<visual_tool::Point>,
    spline_end: Option<visual_tool::Point>,
    insert_point: Option<visual_tool::Point>,
    highlight_path: Option<Vec<visual_tool::Point>>,
    /// The original placement box, mapped to display pixels.
    guide: Option<[visual_tool::Point; 4]>,
}

/// Inputs that determine the non-hover geometry of the video overlay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::editor) struct VisualOverlayStamp {
    script_gen: u64,
    active_cue: Option<usize>,
    anchor_id: Option<u64>,
    selected_count: usize,
    display_bits: (u32, u32),
    play_res: (u32, u32),
    tool: VisualTool,
    vector_mode: VectorMode,
    follow_ms: Option<u64>,
    hover_reset_gen: u64,
}

/// Cached geometry painted by [`VisualOverlayView`].
#[derive(Clone, Debug, PartialEq)]
struct VisualOverlayScene {
    display: (f32, f32),
    play_res: (u32, u32),
    precise: bool,
    tool: VisualTool,
    vector_mode: VectorMode,
    lines: Arc<Vec<VisualLine>>,
    rotate: Option<RotateView>,
    scale: Option<ScaleView>,
    clip: Option<ClipView>,
    vector: Option<VectorView>,
    crop: Option<(visual_tool::Point, visual_tool::Point)>,
    guide: Option<[visual_tool::Point; 4]>,
    interaction_active: bool,
}

impl Default for VisualOverlayScene {
    fn default() -> Self {
        Self {
            display: (1.0, 1.0),
            play_res: (1920, 1080),
            precise: false,
            tool: VisualTool::default(),
            vector_mode: VectorMode::default(),
            lines: Arc::new(Vec::new()),
            rotate: None,
            scale: None,
            clip: None,
            vector: None,
            crop: None,
            guide: None,
            interaction_active: false,
        }
    }
}

/// Live pointer hover state held on [`VisualOverlayView`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct OverlayHover {
    point: Option<visual_tool::Point>,
    shift: bool,
    reset_gen: u64,
}

/// Complete retained scene and hover state rendered by [`VisualOverlayView`].
#[derive(Clone, Debug, Default, PartialEq)]
struct VisualOverlayState {
    hover: OverlayHover,
    stamp: Option<VisualOverlayStamp>,
    scene: VisualOverlayScene,
}

impl VisualOverlayState {
    /// Applies a scene update from `Editor`, preserving the overlay's own live
    /// hover state unless `Editor` explicitly reset it or is streaming hover
    /// during an interaction / hover-dependent vector mode.
    fn apply_sync(
        &mut self,
        stamp: VisualOverlayStamp,
        next_scene: VisualOverlayScene,
        next_hover: OverlayHover,
        interaction_active: bool,
        hover_dependent_vector: bool,
    ) -> bool {
        let hover_reset = self.hover.reset_gen != next_hover.reset_gen;
        self.stamp = Some(stamp);
        self.hover.reset_gen = next_hover.reset_gen;

        let sync_hover = hover_reset
            || interaction_active
            || (hover_dependent_vector && next_hover.point.is_some());
        let hover_changed = sync_hover
            && (self.hover.point != next_hover.point || self.hover.shift != next_hover.shift);

        if self.scene != next_scene || hover_changed || hover_dependent_vector {
            self.scene = next_scene;
            if sync_hover {
                self.hover.point = next_hover.point;
                self.hover.shift = next_hover.shift;
            }
            true
        } else {
            false
        }
    }
}

/// The deferred crosshair, coordinate readout and visual typesetting handles
/// layered above the native video surface.
///
/// Keeping this in its own entity view lets pointer moves over the video
/// rebuild only this overlay while `WorkspaceView`, `Editor` and the cue table
/// are reused from the previous frame.
pub(crate) struct VisualOverlayView {
    editor: WeakEntity<Editor>,
    visual_bounds: Arc<Mutex<Bounds<Pixels>>>,
    state: VisualOverlayState,
}

impl VisualOverlayView {
    pub fn new(editor: WeakEntity<Editor>, visual_bounds: Arc<Mutex<Bounds<Pixels>>>) -> Self {
        Self {
            editor,
            visual_bounds,
            state: VisualOverlayState::default(),
        }
    }

    fn local_point(&self, position: Point<Pixels>) -> Option<visual_tool::Point> {
        let bounds = *self.visual_bounds.lock();
        if bounds.size.width <= px(0.) || bounds.size.height <= px(0.) {
            return None;
        }
        Some(visual_tool::Point::new(
            f32::from(position.x - bounds.origin.x),
            f32::from(position.y - bounds.origin.y),
        ))
    }

    fn hover_needs_editor(&self) -> bool {
        self.state.scene.interaction_active
            || (self.state.scene.tool.is_shape_editor()
                && matches!(
                    self.state.scene.vector_mode,
                    VectorMode::Convert | VectorMode::Insert
                ))
    }
}

impl Render for VisualOverlayView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scene = &self.state.scene;
        let display = scene.display;
        let play_res = scene.play_res;
        let precise = scene.precise;
        let tool = scene.tool;
        let hover = self.state.hover.point.filter(|point| {
            point.x >= 0.0 && point.y >= 0.0 && point.x <= display.0 && point.y <= display.1
        });
        let shift = self.state.hover.shift;
        let lines = scene.lines.clone();
        let rotate = scene.rotate;
        let scale = scene.scale;
        let clip = scene.clip;
        let vector = scene.vector.clone();
        let crop = scene.crop;
        let guide = scene.guide;
        let interaction_active = scene.interaction_active;

        let active = match tool {
            VisualTool::Cross | VisualTool::Drag => {
                hover.and_then(|pointer| visual_tool::hit_test(&lines, pointer))
            }
            VisualTool::RotateZ | VisualTool::RotateXY => rotate.and_then(|view| {
                hover
                    .filter(|pointer| visual_tool::hit_origin(*pointer, view.origin))
                    .map(|_| (view.cue_id, FeatureKind::Origin))
            }),
            VisualTool::Scale
            | VisualTool::Clip
            | VisualTool::ClipVector
            | VisualTool::Draw
            | VisualTool::OcrCrop => None,
        };

        let readout = if matches!(tool, VisualTool::Cross | VisualTool::Drag) {
            hover.map(|pointer| {
                let shown = if shift {
                    visual_tool::Point::new(display.0 - pointer.x, display.1 - pointer.y)
                } else {
                    pointer
                };
                let script_point = visual_tool::to_script(shown, play_res, display);
                let text = visual_tool::format_readout(script_point, precise);
                let width = text.chars().count() as f32 * 7.0 + 8.0;
                let x = if pointer.x > display.0 / 2.0 {
                    pointer.x - width - 4.0
                } else {
                    pointer.x + 4.0
                }
                .max(0.0);
                let y = if pointer.y < display.1 / 2.0 {
                    pointer.y + 3.0
                } else {
                    pointer.y - 21.0
                }
                .max(0.0);
                (text, x, y)
            })
        } else {
            None
        };

        let canvas_bounds = self.visual_bounds.clone();
        let weak = self.editor.clone();
        let cursor = if tool == VisualTool::Cross {
            CursorStyle::Crosshair
        } else {
            CursorStyle::Arrow
        };

        let mut overlay = div()
            .id("video-visual-overlay")
            .relative()
            .size_full()
            .overflow_hidden()
            .cursor(cursor)
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                let Some(local) = this.local_point(event.position) else {
                    return;
                };
                let shift = event.modifiers.shift;
                let changed =
                    this.state.hover.point != Some(local) || this.state.hover.shift != shift;
                this.state.hover.point = Some(local);
                this.state.hover.shift = shift;
                if this.hover_needs_editor() {
                    let event = event.clone();
                    let _ = this
                        .editor
                        .update(cx, |editor, cx| editor.on_visual_move(&event, cx));
                } else if changed {
                    crate::bench::count(crate::bench::Stat::HoverNotify);
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    let local = this.local_point(event.position);
                    this.state.hover.shift = event.modifiers.shift;
                    this.state.hover.point = local;
                    let event = event.clone();
                    let _ = this.editor.update(cx, |editor, cx| {
                        editor.visual_hover = local;
                        editor.visual_shift = event.modifiers.shift;
                        editor.on_visual_down(&event, window, cx);
                    });
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    let _ = this.editor.update(cx, |editor, cx| editor.on_visual_up(cx));
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    let _ = this.editor.update(cx, |editor, cx| editor.on_visual_up(cx));
                }),
            )
            .on_mouse_exit(cx.listener(|this, _, _, cx| {
                if !this.state.scene.interaction_active && this.state.hover.point.take().is_some() {
                    this.state.hover.shift = false;
                    let notify_editor = this.hover_needs_editor();
                    let _ = this.editor.update(cx, |editor, cx| {
                        editor.visual_hover = None;
                        editor.visual_shift = false;
                        if notify_editor {
                            cx.notify();
                        }
                    });
                    cx.notify();
                }
            }))
            .on_drop(cx.listener(|this, paths, window, cx| {
                let _ = this
                    .editor
                    .update(cx, |editor, cx| editor.on_file_drop(paths, window, cx));
            }))
            .child(
                canvas(
                    move |bounds, _, _| {
                        *canvas_bounds.lock() = bounds;
                    },
                    move |bounds, _, window, _| {
                        paint_visual(
                            bounds,
                            &VisualPaint {
                                tool,
                                lines: &lines,
                                rotate,
                                scale,
                                clip,
                                vector,
                                crop,
                                guide,
                                hover,
                                active,
                            },
                            window,
                        );
                        if interaction_active {
                            register_drag_listeners(window, &weak, bounds);
                        }
                    },
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            );

        if let Some((text, x, y)) = readout {
            overlay = overlay.child(
                div()
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .px(px(3.))
                    .py(px(1.))
                    .rounded_sm()
                    .bg(rgba(0x000000b0))
                    .font_family(TAG_FONT)
                    .text_size(px(12.))
                    .text_color(rgb(0xffffff))
                    .whitespace_nowrap()
                    .child(text),
            );
        }

        div().size_full().child(deferred(overlay))
    }
}

impl Editor {
    /// The tool strip and the video itself.
    pub(in crate::editor) fn video_row(
        &mut self,
        layout: &VideoPaneLayout,
        cx: &mut Context<Self>,
    ) -> Div {
        let player = self.player.clone();
        let mut video_box = div()
            .relative()
            .w(px(layout.video.0))
            .h(px(layout.video.1))
            .flex_none()
            .overflow_hidden()
            .bg(rgb(0x000000));
        if let Some(surface) = &player {
            self.sync_visual_overlay(layout.video, cx);
            video_box = video_box.child(gpui_video::video(surface));
        } else {
            video_box = video_box.child(
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(rgb(TEXT_DIM))
                    .child("Open a video with Ctrl+Shift+O"),
            );
        }

        div()
            .w_full()
            .h(px(layout.visible_video_h))
            .flex_none()
            .flex()
            .overflow_hidden()
            .child(self.video_toolbar(cx))
            .child(video_box)
    }

    /// The left strip of visual typesetting tools: Standard, Drag, Rotate Z,
    /// Rotate XY, Scale and Clip are implemented; the remaining slots stand in
    /// for Aegisub's vector clip and help.
    fn video_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let tools = [
            VisualTool::Cross,
            VisualTool::Drag,
            VisualTool::RotateZ,
            VisualTool::RotateXY,
            VisualTool::Scale,
            VisualTool::Clip,
            VisualTool::ClipVector,
            VisualTool::Draw,
            VisualTool::OcrCrop,
        ];
        let enabled = self.player.is_some();
        let mut strip = div()
            .w(px(TOOLBAR_W))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(6.))
            .py_2()
            .bg(rgb(PANEL))
            .border_r_1()
            .border_color(rgb(BORDER))
            .child(div().h(px(6.)));

        for tool in tools {
            let active = self.visual_tool == tool;
            strip = strip.child(
                div()
                    .id(("visual-tool", tool as usize))
                    .size(px(TOOL_BUTTON))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(if active { ACCENT } else { BORDER }))
                    .bg(rgb(if active { 0x1e3a5f } else { PANEL_HI }))
                    .when(enabled, |this| {
                        this.cursor_pointer()
                            .hover(|style| style.border_color(rgb(ACCENT)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, window, cx| {
                                    this.select_visual_tool(tool, window, cx)
                                }),
                            )
                    })
                    .when(!enabled, |this| this.opacity(0.35))
                    .child(
                        canvas(
                            |_, _, _| {},
                            move |bounds, _, window, _| {
                                paint_tool_icon(
                                    tool,
                                    bounds,
                                    window,
                                    rgb(if active { TEXT } else { TEXT_DIM }),
                                );
                            },
                        )
                        .size_full(),
                    ),
            );
        }

        // All left-toolbar slots are implemented.
        strip
    }

    pub(in crate::editor) fn select_visual_tool(
        &mut self,
        tool: VisualTool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.visual_tool == tool {
            return;
        }
        self.visual_tool = tool;
        self.visual_drag = None;
        self.visual_hold = None;
        self.visual_clip = None;
        self.ocr_drag = None;
        self.clear_visual_hover();
        self.vector_shape = None;
        self.drawing_preset = None;
        if tool == VisualTool::Draw {
            // A drawing gets its own blank line: duplicate the active line
            // after it, then clear both text fields on the copy.
            if self.drawing_needs_line() {
                self.duplicate_line_for_drawing(window, cx);
            }
            self.refresh_vector_shape();
            if self
                .vector_shape
                .as_ref()
                .is_none_or(|state| state.is_empty())
            {
                self.vector_mode = vector_clip::VectorMode::Line;
            } else {
                self.vector_mode = vector_clip::VectorMode::Drag;
            }
        } else if tool == VisualTool::ClipVector {
            self.refresh_vector_shape();
            if self
                .vector_shape
                .as_ref()
                .is_none_or(|state| state.is_empty())
            {
                self.vector_mode = vector_clip::VectorMode::Line;
            } else {
                self.vector_mode = vector_clip::VectorMode::Drag;
            }
        }
        trace!("visual tool: {}", tool.label());
        cx.notify();
    }

    /// Whether the drawing tool must duplicate the active line before drawing.
    /// Blank lines and lines that already hold a drawing are reused.
    fn drawing_needs_line(&self) -> bool {
        self.active_row_cue().is_none_or(|cue| {
            let has_drawing = vector_draw::find_drawing(&cue.translation).is_some();
            let blank = cue.source_text().trim().is_empty()
                && cue.prefix.trim().is_empty()
                && crate::subtitles::strip_ass_text(&cue.translation).is_empty();
            !(blank || has_drawing)
        })
    }

    /// Records a drawing's pre-edit box for the dashed guide. Existing boxes
    /// are kept unless `replace` is set (presets deliberately replace them).
    fn remember_drawing_guide(
        &mut self,
        cue_id: u64,
        rect: Option<visual_tool::Rect>,
        replace: bool,
    ) {
        let Some(rect) = rect else {
            return;
        };
        if replace {
            self.drawing_guides.insert(cue_id, rect);
        } else {
            self.drawing_guides.entry(cue_id).or_insert(rect);
        }
    }

    /// The original box of the active cue's drawing, mapped to display pixels
    /// for the Drag tool's overlay.
    fn drawing_guide_view(&mut self, display: (f32, f32)) -> Option<[visual_tool::Point; 4]> {
        let script = self.ass_builder.as_ref()?;
        let styles = script.styles_ref();
        let cue = self.visual_active_cue()?;
        let cue_id = cue.id;
        let rect = *self.drawing_guides.get(&cue_id)?;
        let state = vector_draw::read(cue, script, styles, display, self.current_ms()).ok()?;
        if state.local_bounds().is_none() {
            self.drawing_guides.remove(&cue_id);
            return None;
        }
        Some(
            [
                rect.min,
                visual_tool::Point::new(rect.max.x, rect.min.y),
                rect.max,
                visual_tool::Point::new(rect.min.x, rect.max.y),
            ]
            .map(|point| state.to_display(point)),
        )
    }

    /// The visible lines' handles, in video-local display pixels.
    fn visual_lines(&self, display: (f32, f32)) -> Vec<VisualLine> {
        let _bench = crate::bench::timer(crate::bench::Stat::VisualLinesTime);
        let Some(script) = &self.ass_builder else {
            return Vec::new();
        };
        let styles = script.styles_ref();
        let play_res = script.play_res();
        let now = self.current_ms();
        let candidates = if self.cues_are_bi_sorted() {
            let mut scanned = 0u64;
            let upper = self.cues.partition_point(|cue| {
                scanned += 1;
                cue.start_ms <= now
            });
            let lower = self.cues[..upper].partition_point(|cue| {
                scanned += 1;
                cue.end_ms < now
            });
            let slice = &self.cues[lower..upper];
            crate::bench::add(
                crate::bench::Stat::CuesScanned,
                scanned + slice.len() as u64,
            );
            slice
        } else {
            crate::bench::add(crate::bench::Stat::CuesScanned, self.cues.len() as u64);
            &self.cues[..]
        };
        candidates
            .iter()
            .filter(|cue| is_displayed(cue, now) && !cue.translation.is_empty())
            .map(|cue| {
                let geometry = LineGeometry::read(cue, script, styles);
                VisualLine {
                    cue_id: cue.id,
                    start: visual_tool::to_display(geometry.start, play_res, display),
                    end: geometry
                        .end
                        .map(|point| visual_tool::to_display(point, play_res, display)),
                    origin: geometry
                        .origin
                        .map(|point| visual_tool::to_display(point, play_res, display)),
                }
            })
            .collect()
    }

    /// Clears `Editor`-side hover and marks the overlay to drop its live hover
    /// on the next sync (tool change, zoom change, or opening a video).
    pub(in crate::editor) fn clear_visual_hover(&mut self) {
        self.visual_hover = None;
        self.visual_shift = false;
        self.visual_hover_reset_gen = self.visual_hover_reset_gen.wrapping_add(1);
    }

    /// Synchronizes [`VisualOverlayView`] with the current cue, tool and
    /// playhead state, skipping `visual_lines` when nothing that affects the
    /// overlay has changed.
    pub(in crate::editor) fn sync_visual_overlay(
        &mut self,
        display: (f32, f32),
        cx: &mut Context<Self>,
    ) {
        let tool = self.visual_tool;
        let play_res = self
            .ass_builder
            .as_ref()
            .map(|script| script.play_res())
            .or_else(|| {
                self.player
                    .as_ref()
                    .map(|player| player.video_size())
                    .filter(|size| size.0 > 0 && size.1 > 0)
            })
            .unwrap_or((display.0.max(1.0) as u32, display.1.max(1.0) as u32));
        let interaction_active = self.visual_drag.is_some()
            || self.visual_hold.is_some()
            || self.visual_clip.is_some()
            || self.ocr_drag.is_some()
            || self.vector_interaction_active();
        let hover_dependent_vector = tool.is_shape_editor()
            && matches!(self.vector_mode, VectorMode::Convert | VectorMode::Insert);
        let follow_ms =
            (self.overlay_follows_playhead() || interaction_active).then(|| self.current_ms());
        let reset_gen = self.visual_hover_reset_gen;
        let stamp = VisualOverlayStamp {
            script_gen: self.ass_script_gen,
            active_cue: self.last_active_cue.get(),
            anchor_id: self.anchor_id,
            selected_count: self.selected_ids.len(),
            display_bits: (display.0.to_bits(), display.1.to_bits()),
            play_res,
            tool,
            vector_mode: self.vector_mode,
            follow_ms,
            hover_reset_gen: reset_gen,
        };

        if !interaction_active
            && !hover_dependent_vector
            && self.last_overlay_stamp.get() == Some(stamp)
        {
            return;
        }
        self.last_overlay_stamp.set(Some(stamp));

        let hover_source = if hover_dependent_vector && self.visual_hover.is_none() {
            self.visual_overlay.update(cx, |overlay, _| {
                (overlay.state.hover.reset_gen == reset_gen)
                    .then_some(overlay.state.hover.point)
                    .flatten()
            })
        } else {
            self.visual_hover
        };
        let hover = hover_source.filter(|point| {
            point.x >= 0.0 && point.y >= 0.0 && point.x <= display.0 && point.y <= display.1
        });
        let precise = display.0 > play_res.0 as f32;
        let lines = Arc::new(self.visual_lines(display));
        let rotate = tool
            .is_rotate()
            .then(|| self.visual_rotate_view(display))
            .flatten();
        let scale = (tool == VisualTool::Scale)
            .then(|| self.visual_scale_view(display))
            .flatten();
        let clip = (tool == VisualTool::Clip)
            .then(|| self.visual_clip_view(display))
            .flatten();
        let vector = tool
            .is_shape_editor()
            .then(|| self.vector_view(hover))
            .flatten();
        let crop = self.ocr_drag.map(|drag| (drag.start, drag.current));
        let guide = (tool == VisualTool::Drag)
            .then(|| self.drawing_guide_view(display))
            .flatten();

        let next_scene = VisualOverlayScene {
            display,
            play_res,
            precise,
            tool,
            vector_mode: self.vector_mode,
            lines,
            rotate,
            scale,
            clip,
            vector,
            crop,
            guide,
            interaction_active,
        };
        let next_hover = OverlayHover {
            point: self.visual_hover,
            shift: self.visual_shift,
            reset_gen,
        };

        self.visual_overlay.update(cx, |overlay, cx| {
            if overlay.state.apply_sync(
                stamp,
                next_scene,
                next_hover,
                interaction_active,
                hover_dependent_vector,
            ) {
                cx.notify();
            }
        });
    }

    /// Refreshes the overlay from the currently rendered video display size.
    pub(in crate::editor) fn sync_visual_overlay_now(&mut self, cx: &mut Context<Self>) {
        if self.player.is_none() {
            return;
        }
        let bounds = *self.visual_bounds.lock();
        let display = if bounds.size.width > px(0.) && bounds.size.height > px(0.) {
            Some((f32::from(bounds.size.width), f32::from(bounds.size.height)))
        } else {
            self.video_display_size
        };
        if let Some(display) = display {
            self.sync_visual_overlay(display, cx);
        }
    }

    /// Converts a window position to video-local display pixels.
    fn visual_local(&self, position: Point<Pixels>) -> Option<visual_tool::Point> {
        let bounds = *self.visual_bounds.lock();
        if bounds.size.width <= px(0.) || bounds.size.height <= px(0.) {
            return None;
        }
        Some(visual_tool::Point::new(
            f32::from(position.x - bounds.origin.x),
            f32::from(position.y - bounds.origin.y),
        ))
    }

    fn on_visual_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(local) = self.visual_local(event.position) else {
            return;
        };
        self.visual_shift = event.modifiers.shift;
        let changed = self.visual_hover != Some(local);
        self.visual_hover = Some(local);
        if self.ocr_drag.is_some() {
            self.update_ocr_drag(local, cx);
        } else if self.vector_interaction_active() {
            self.update_vector(local, cx);
        } else if self.visual_clip.is_some() {
            self.update_clip(local, cx);
        } else if self.visual_hold.is_some() {
            self.update_visual_hold(local, event.modifiers, cx);
        } else if self.visual_drag.is_some() {
            self.update_visual_drag(local, event.modifiers, cx);
        } else if changed {
            crate::bench::count(crate::bench::Stat::HoverNotify);
            cx.notify();
        }
    }

    fn on_visual_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(local) = self.visual_local(event.position) else {
            return;
        };
        self.visual_shift = event.modifiers.shift;
        self.visual_hover = Some(local);
        let Some(display) = self.video_display_size else {
            return;
        };

        if event.click_count >= 2
            && matches!(self.visual_tool, VisualTool::Cross | VisualTool::Drag)
        {
            self.visual_double_click(local, display, cx);
            return;
        }

        match self.visual_tool {
            VisualTool::Cross => cx.notify(),
            VisualTool::Drag => self.start_drag(local, event, window, cx),
            VisualTool::RotateZ | VisualTool::RotateXY => self.start_rotate(local, cx),
            VisualTool::Scale => self.start_scale(local, cx),
            VisualTool::Clip => self.start_clip(local, cx),
            VisualTool::ClipVector => self.start_vector(local, event, cx),
            VisualTool::Draw => {
                // Selecting another line while Draw is active still gives the
                // shape its own blank line on the first press.
                if self.drawing_needs_line() {
                    self.duplicate_line_for_drawing(window, cx);
                    self.refresh_vector_shape();
                }
                if self.drawing_preset.is_none()
                    && self.vector_mode == VectorMode::Drag
                    && self
                        .vector_shape
                        .as_ref()
                        .is_none_or(|state| state.is_empty())
                {
                    self.vector_mode = VectorMode::Line;
                }
                self.start_vector(local, event, cx);
            }
            VisualTool::OcrCrop => self.start_ocr_drag(local, event, cx),
        }
    }

    /// Starts a crop box for OCR. Shift marks it as an overwrite of the anchor
    /// cue.
    fn start_ocr_drag(
        &mut self,
        local: visual_tool::Point,
        event: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) {
        let Some(display) = self.video_display_size else {
            return;
        };
        let point =
            visual_tool::Point::new(local.x.clamp(0.0, display.0), local.y.clamp(0.0, display.1));
        self.ocr_drag = Some(OcrDragState {
            start: point,
            current: point,
            overwrite: event.modifiers.shift,
        });
        cx.notify();
    }

    fn update_ocr_drag(&mut self, local: visual_tool::Point, cx: &mut Context<Self>) {
        let Some(display) = self.video_display_size else {
            return;
        };
        if let Some(drag) = &mut self.ocr_drag {
            drag.current = visual_tool::Point::new(
                local.x.clamp(0.0, display.0),
                local.y.clamp(0.0, display.1),
            );
        }
        cx.notify();
    }

    /// Ends a crop drag and sends the selected region to Gemini.
    fn finish_ocr_drag(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.ocr_drag.take() else {
            return;
        };
        let Some(display) = self.video_display_size else {
            return;
        };
        let x0 = drag.start.x.min(drag.current.x);
        let y0 = drag.start.y.min(drag.current.y);
        let x1 = drag.start.x.max(drag.current.x);
        let y1 = drag.start.y.max(drag.current.y);
        if x1 - x0 < 10.0 || y1 - y0 < 10.0 || display.0 <= 0.0 || display.1 <= 0.0 {
            self.status = "Draw a larger OCR crop".into();
            cx.notify();
            return;
        }
        let area = OcrArea {
            x: (x0 / display.0).clamp(0.0, 1.0),
            y: (y0 / display.1).clamp(0.0, 1.0),
            w: ((x1 - x0) / display.0).clamp(0.0, 1.0),
            h: ((y1 - y0) / display.1).clamp(0.0, 1.0),
        };
        self.start_ocr(area, drag.overwrite, cx);
        cx.notify();
    }

    /// Starts dragging a position handle in the Drag tool.
    fn start_drag(
        &mut self,
        local: visual_tool::Point,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(display) = self.video_display_size else {
            return;
        };
        let lines = self.visual_lines(display);
        let Some((cue_id, kind)) = visual_tool::hit_test(&lines, local) else {
            cx.notify();
            return;
        };
        if let Some(index) = self.cues.iter().position(|cue| cue.id == cue_id) {
            self.select_row(index, event.modifiers, window, cx);
        }

        let Some(script) = self.ass_builder.as_ref() else {
            return;
        };
        let styles = script.styles_ref();
        let Some(cue) = self.cues.iter().find(|cue| cue.id == cue_id) else {
            return;
        };
        let line = LineGeometry::read(cue, script, styles);
        let start_position = match kind {
            FeatureKind::Start => line.start,
            FeatureKind::End => line.end.unwrap_or(line.start),
            FeatureKind::Origin => line.origin.unwrap_or(line.start),
        };
        self.visual_drag = Some(DragState {
            cue_id,
            kind,
            pointer_start: local,
            line,
            start_position,
            all_selected_origins: false,
            moved: false,
        });
        trace!(
            "visual tool: dragging {:?} of cue {}",
            kind,
            self.cues
                .iter()
                .position(|cue| cue.id == cue_id)
                .map_or(0, |index| index + 1)
        );
        cx.notify();
    }

    /// A press on the origin handle drags it; a press elsewhere starts a hold
    /// that rotates around it.
    fn start_rotate(&mut self, local: visual_tool::Point, cx: &mut Context<Self>) {
        let Some(display) = self.video_display_size else {
            return;
        };
        let Some(view) = self.visual_rotate_view(display) else {
            return;
        };

        if visual_tool::hit_origin(local, view.origin) {
            let Some(script) = self.ass_builder.as_ref() else {
                return;
            };
            let styles = script.styles_ref();
            let Some(cue) = self.cues.iter().find(|cue| cue.id == view.cue_id) else {
                return;
            };
            let line = LineGeometry::read(cue, script, styles);
            let start_position = line.origin.unwrap_or(line.start);
            self.visual_drag = Some(DragState {
                cue_id: view.cue_id,
                kind: FeatureKind::Origin,
                pointer_start: local,
                line,
                start_position,
                all_selected_origins: true,
                moved: false,
            });
            trace!("visual tool: dragging origin of the selected lines");
        } else {
            self.visual_hold = Some(match self.visual_tool {
                VisualTool::RotateZ => VisualHold::RotateZ {
                    origin: view.origin,
                    start_pointer: local,
                    start_angle: view.transform.rotation.2,
                },
                VisualTool::RotateXY => VisualHold::RotateXY {
                    start_pointer: local,
                    orig_x: view.transform.rotation.0,
                    orig_y: view.transform.rotation.1,
                },
                _ => return,
            });
            trace!("visual tool: {} hold started", self.visual_tool.label());
        }
        cx.notify();
    }

    /// Starts a scale hold. The Scale tool has no handles, so any press starts
    /// a scale gesture in Aegisub.
    fn start_scale(&mut self, local: visual_tool::Point, cx: &mut Context<Self>) {
        let Some(display) = self.video_display_size else {
            return;
        };
        let Some(view) = self.visual_scale_view(display) else {
            return;
        };
        self.visual_hold = Some(VisualHold::Scale {
            start_pointer: local,
            initial_scale: view.scale,
        });
        trace!("visual tool: Scale hold started");
        cx.notify();
    }

    /// Starts a clip rectangle drag: a corner keeps the opposite edges fixed,
    /// empty space starts a new rectangle.
    fn start_clip(&mut self, local: visual_tool::Point, cx: &mut Context<Self>) {
        let Some(display) = self.video_display_size else {
            return;
        };
        let Some(view) = self.visual_clip_view(display) else {
            return;
        };
        let clamp =
            visual_tool::Point::new(local.x.clamp(0.0, display.0), local.y.clamp(0.0, display.1));
        let kind = match visual_tool::hit_clip_corner(local, view.rect) {
            Some(corner) => ClipDragKind::Corner {
                corner,
                start: view.rect,
            },
            None => ClipDragKind::New { start: clamp },
        };
        self.visual_clip = Some(ClipDrag {
            kind,
            draft: view.rect,
        });
        trace!("visual tool: clip drag started");
        cx.notify();
    }

    /// Press handling for the two vector tools' eight modes and presets.
    fn start_vector(
        &mut self,
        local: visual_tool::Point,
        event: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) {
        let ctrl = event.modifiers.control || event.modifiers.platform;
        let mode = self.vector_mode;
        let is_draw = self.visual_tool == VisualTool::Draw;
        let preset = if is_draw { self.drawing_preset } else { None };
        let Some(mut state) = self.vector_shape.take() else {
            return;
        };

        // A fresh drawing is anchored at the first click so its first point
        // lands under the pointer instead of at the style's default position.
        let needs_origin = is_draw
            && state.spline.curves.is_empty()
            && (preset.is_some()
                || matches!(
                    mode,
                    VectorMode::Line
                        | VectorMode::Bicubic
                        | VectorMode::Freehand
                        | VectorMode::FreehandSmooth
                ));
        let mut origin_changed = None;
        if needs_origin {
            let cue_id = state.cue_id;
            let display = self.video_display_size;
            if let Some(index) = self.cue_index_by_id(cue_id)
                && let (Some(display), Some(script)) = (display, self.ass_builder.as_ref())
            {
                let styles = script.styles_ref();
                let now = self.current_ms();
                let cue = &mut self.cues[index];
                let frame = vector_draw::set_origin(cue, script, styles, display, local, now);
                state.target = vector_clip::ShapeTarget::Drawing { frame };
                state.read_ms = now;
                state.text = cue.translation.clone();
                origin_changed = Some(index);
            }
        }
        let pointer = local;
        let local = if needs_origin {
            visual_tool::Point::default()
        } else {
            state.to_local(local)
        };

        let mut commit = false;
        if let Some(preset) = preset {
            self.drawing_guides.remove(&state.cue_id);
            state.selected.clear();
            state.interaction = Some(VectorInteraction::Preset {
                preset,
                start: local,
                origin: pointer,
            });
        } else {
            match mode {
                VectorMode::Drag => {
                    let features = state.display_spline().features();
                    if let Some(index) = vector_hit_feature(&features, pointer) {
                        self.remember_drawing_guide(state.cue_id, state.local_bounds(), false);
                        if ctrl {
                            if !state.selected.remove(&index) {
                                state.selected.insert(index);
                            }
                        } else if !state.selected.contains(&index) {
                            state.selected.clear();
                            state.selected.insert(index);
                        }
                        let local_features = state.spline.features();
                        let points = local_features
                            .iter()
                            .enumerate()
                            .filter(|(index, _)| state.selected.contains(index))
                            .map(|(_, feature)| (feature.curve, feature.point, feature.pos))
                            .collect();
                        state.interaction = Some(VectorInteraction::Points {
                            start: pointer,
                            spline: state.spline.clone(),
                            points,
                        });
                    } else {
                        if !ctrl {
                            state.selected.clear();
                        }
                        state.interaction = Some(VectorInteraction::Box {
                            start: pointer,
                            initial: state.selected.clone(),
                        });
                    }
                }
                VectorMode::Line | VectorMode::Bicubic => {
                    if state.spline.curves.is_empty() {
                        state
                            .spline
                            .curves
                            .push(vector_clip::SplineCurve::point(local));
                    } else if let Some(end) = state.spline.end() {
                        self.remember_drawing_guide(state.cue_id, state.local_bounds(), false);
                        let curve = if mode == VectorMode::Line {
                            vector_clip::SplineCurve::line(end, local)
                        } else {
                            vector_clip::SplineCurve::bicubic(
                                end,
                                lerp_point(end, local, 0.25),
                                lerp_point(end, local, 0.75),
                                local,
                            )
                        };
                        state.spline.curves.push(curve);
                    }
                    state.selected.clear();
                    state.interaction = Some(VectorInteraction::NewCurve {
                        mode,
                        origin: pointer,
                    });
                    commit = true;
                }
                VectorMode::Convert => {
                    let before = state.local_bounds();
                    if state.spline.convert_at(local) {
                        self.remember_drawing_guide(state.cue_id, before, false);
                        state.selected.clear();
                        commit = true;
                    }
                }
                VectorMode::Insert => {
                    let before = state.local_bounds();
                    if state.spline.insert_at(local) {
                        self.remember_drawing_guide(state.cue_id, before, false);
                        state.selected.clear();
                        commit = true;
                    }
                }
                VectorMode::Remove => {
                    let features = state.spline.features();
                    if let Some(index) = vector_hit_feature(&features, local) {
                        let before = state.local_bounds();
                        if state.spline.remove_feature(features[index]) {
                            self.remember_drawing_guide(state.cue_id, before, false);
                            state.selected.clear();
                            commit = true;
                        }
                    }
                }
                VectorMode::Freehand | VectorMode::FreehandSmooth => {
                    if !state.spline.curves.is_empty() {
                        self.drawing_guides.remove(&state.cue_id);
                    }
                    state.spline.curves.clear();
                    state
                        .spline
                        .curves
                        .push(vector_clip::SplineCurve::point(local));
                    state.selected.clear();
                    state.interaction = Some(VectorInteraction::Freehand {
                        smooth: mode == VectorMode::FreehandSmooth,
                        start: local,
                        origin: pointer,
                    });
                    commit = true;
                }
            }
        }
        trace!("visual tool: vector {:?} clicked", mode);
        self.vector_shape = Some(state);
        if commit {
            self.commit_vector_shape(cx);
        }
        if let Some(index) = origin_changed {
            self.refresh_ass_after_visual_edit(CueTableDirty::index(index), cx);
        }
        cx.notify();
    }

    /// Continues a vector shape box, point drag, new curve, freehand stroke or
    /// preset drag.
    fn update_vector(&mut self, pointer: visual_tool::Point, cx: &mut Context<Self>) {
        let Some(mut state) = self.vector_shape.take() else {
            return;
        };
        let Some(interaction) = state.interaction.clone() else {
            self.vector_shape = Some(state);
            return;
        };
        let mut commit = false;

        match interaction {
            VectorInteraction::Box { start, initial } => {
                let rect = Rect::new(start, pointer);
                let features = state.display_spline().features();
                let mut selected = initial;
                for (index, feature) in features.iter().enumerate() {
                    if in_rect(feature.pos, rect) {
                        selected.insert(index);
                    }
                }
                state.selected = selected;
            }
            VectorInteraction::Points {
                start,
                spline,
                points,
            } => {
                let delta = state.local_delta(pointer - start);
                let mut moved = spline;
                for (curve, point, position) in points {
                    moved.move_point(curve, point, position + delta);
                }
                state.spline = moved;
                commit = true;
            }
            VectorInteraction::NewCurve { mode, origin } => {
                let len = state.spline.curves.len();
                if len > 0 {
                    let last = len - 1;
                    let p1 = state.spline.curves[last].p1;
                    let pointer = p1 + state.local_delta(pointer - origin);
                    match mode {
                        VectorMode::Line => state.spline.curves[last].p2 = pointer,
                        VectorMode::Bicubic => {
                            let length = distance(p1, pointer);
                            let direction = if len >= 2 {
                                let previous = state.spline.curves[len - 2];
                                match previous.kind {
                                    vector_clip::CurveType::Line => previous.p2 - previous.p1,
                                    vector_clip::CurveType::Bicubic => previous.p4 - previous.p3,
                                    vector_clip::CurveType::Point => pointer - p1,
                                }
                            } else {
                                pointer - p1
                            };
                            let direction = normalize_or(direction, pointer - p1);
                            let curve = &mut state.spline.curves[last];
                            curve.p2 = p1 + direction * (0.25 * length);
                            curve.p3 = p1 * 0.75 + pointer * 0.25;
                            curve.p4 = pointer;
                        }
                        _ => {}
                    }
                    commit = true;
                }
            }
            VectorInteraction::Freehand {
                smooth,
                start,
                origin,
            } => {
                let scale = state.display_scale();
                let threshold = if smooth { 3600.0 } else { 900.0 } / (scale * scale);
                let pointer = start + state.local_delta(pointer - origin);
                let last = state.spline.end();
                if last.is_none_or(|last| squared_distance(last, pointer) >= threshold) {
                    if let Some(last) = last {
                        state
                            .spline
                            .curves
                            .push(vector_clip::SplineCurve::line(last, pointer));
                    }
                    commit = true;
                }
            }
            VectorInteraction::Preset {
                preset,
                start,
                origin,
            } => {
                let end = start + state.local_delta(pointer - origin);
                if distance(start, end) > 0.5 {
                    state.spline = vector_draw::preset_spline(preset, start, end);
                    commit = true;
                }
            }
        }

        self.vector_shape = Some(state);
        if commit {
            self.commit_vector_shape(cx);
        }
        cx.notify();
    }

    /// Ends a vector interaction, smoothing freehand strokes and returning to
    /// Drag mode as Aegisub does.
    fn finish_vector(&mut self, cx: &mut Context<Self>) {
        let Some(mut state) = self.vector_shape.take() else {
            return;
        };
        let Some(interaction) = state.interaction.take() else {
            self.vector_shape = Some(state);
            return;
        };

        let mut commit = false;
        match interaction {
            VectorInteraction::Freehand { smooth, .. } => {
                if smooth {
                    state.spline.smooth();
                }
                self.vector_mode = VectorMode::Drag;
                state.selected.clear();
                commit = true;
            }
            VectorInteraction::Preset { .. } => {
                self.vector_mode = VectorMode::Drag;
                self.drawing_preset = None;
                if !state.spline.curves.is_empty() {
                    self.remember_drawing_guide(state.cue_id, state.local_bounds(), true);
                    state.selected.clear();
                    commit = true;
                }
            }
            VectorInteraction::Box { .. } => {}
            _ => commit = true,
        }
        self.vector_shape = Some(state);
        if commit {
            self.commit_vector_shape(cx);
        }
        cx.notify();
    }

    fn on_visual_up(&mut self, cx: &mut Context<Self>) {
        if self.ocr_drag.is_some() {
            self.finish_ocr_drag(cx);
        }
        if self.vector_interaction_active() {
            self.finish_vector(cx);
        }
        let dragged = self.visual_drag.take();
        let held = self.visual_hold.take();
        let clipped = self.visual_clip.take();
        if dragged.is_some() || held.is_some() || clipped.is_some() {
            if let Some(drag) = dragged {
                trace!("visual tool: drag ended (moved: {})", drag.moved);
            }
            if held.is_some() {
                trace!("visual tool: hold ended");
            }
            if clipped.is_some() {
                trace!("visual tool: clip drag ended");
            }
            cx.notify();
        }
    }

    fn vector_interaction_active(&self) -> bool {
        self.vector_shape
            .as_ref()
            .is_some_and(|state| state.interaction.is_some())
    }

    /// Applies the drag from a pointer position, in video-local display pixels.
    fn update_visual_drag(
        &mut self,
        pointer: visual_tool::Point,
        modifiers: Modifiers,
        cx: &mut Context<Self>,
    ) {
        let Some(mut drag) = self.visual_drag else {
            return;
        };
        let Some(display) = self.video_display_size else {
            return;
        };
        let Some(script) = self.ass_builder.as_ref() else {
            return;
        };
        let play_res = script.play_res();
        let mut delta = visual_tool::Point::new(
            pointer.x - drag.pointer_start.x,
            pointer.y - drag.pointer_start.y,
        );
        delta = visual_tool::to_script(delta, play_res, display);
        if modifiers.shift {
            delta = single_axis(delta);
        }
        let position = drag.start_position.offset(delta);

        let dirty = if drag.all_selected_origins {
            // Rotate tools move the origin of every selected line by the same
            // delta, each from its own origin or default position.
            let styles = script.styles_ref();
            let ids = self.visual_target_ids(drag.cue_id);
            let mut dirty = BTreeSet::new();
            for (index, cue) in self.cues.iter_mut().enumerate() {
                if ids.contains(&cue.id) {
                    let geometry = LineGeometry::read(cue, script, styles);
                    let origin = geometry.origin.unwrap_or(geometry.start).offset(delta);
                    visual_tool::set_override(
                        cue,
                        "\\org",
                        &format!("({})", visual_tool::format_point(origin, true)),
                    );
                    dirty.insert(index);
                }
            }
            CueTableDirty::from_indices(dirty)
        } else {
            let Some(index) = self.cue_index_by_id(drag.cue_id) else {
                return;
            };
            let cue = &mut self.cues[index];
            visual_tool::set_feature_position(cue, drag.kind, drag.line, position, true);
            CueTableDirty::index(index)
        };

        drag.moved = true;
        self.visual_drag = Some(drag);
        self.refresh_ass_after_visual_edit(dirty, cx);
        cx.notify();
    }

    /// Applies a rotate-tool hold, following Aegisub's UpdateHold.
    fn update_visual_hold(
        &mut self,
        pointer: visual_tool::Point,
        modifiers: Modifiers,
        cx: &mut Context<Self>,
    ) {
        let Some(hold) = self.visual_hold else {
            return;
        };
        let Some(active) = self.visual_active_cue() else {
            return;
        };
        let targets = self.visual_target_ids(active.id);

        let mut dirty = BTreeSet::new();
        match hold {
            VisualHold::RotateZ {
                origin,
                start_pointer,
                start_angle,
            } => {
                let mut angle =
                    visual_tool::rotation_z(start_angle, origin, start_pointer, pointer);
                if modifiers.control {
                    angle = visual_tool::snap_angle(angle);
                }
                let value = visual_tool::format_angle(visual_tool::normalize_angle(angle));
                for (index, cue) in self.cues.iter_mut().enumerate() {
                    if targets.contains(&cue.id) {
                        visual_tool::set_override(cue, "\\frz", &value);
                        dirty.insert(index);
                    }
                }
            }
            VisualHold::RotateXY {
                start_pointer,
                orig_x,
                orig_y,
            } => {
                let mut delta = visual_tool::Point::new(
                    (pointer.x - start_pointer.x) * 2.0,
                    (pointer.y - start_pointer.y) * 2.0,
                );
                if modifiers.shift {
                    delta = single_axis(delta);
                }
                let mut x = orig_x - delta.y;
                let mut y = orig_y + delta.x;
                if modifiers.control {
                    x = visual_tool::snap_angle(x);
                    y = visual_tool::snap_angle(y);
                }
                let x = visual_tool::format_angle(visual_tool::normalize_angle(x));
                let y = visual_tool::format_angle(visual_tool::normalize_angle(y));
                for (index, cue) in self.cues.iter_mut().enumerate() {
                    if targets.contains(&cue.id) {
                        visual_tool::set_override(cue, "\\frx", &x);
                        visual_tool::set_override(cue, "\\fry", &y);
                        dirty.insert(index);
                    }
                }
            }
            VisualHold::Scale {
                start_pointer,
                initial_scale,
            } => {
                let scale = visual_tool::scaled(
                    initial_scale,
                    start_pointer,
                    pointer,
                    modifiers.shift,
                    modifiers.alt,
                    modifiers.control,
                );
                let x = (scale.x as i32).to_string();
                let y = (scale.y as i32).to_string();
                for (index, cue) in self.cues.iter_mut().enumerate() {
                    if targets.contains(&cue.id) {
                        visual_tool::set_override(cue, "\\fscx", &x);
                        visual_tool::set_override(cue, "\\fscy", &y);
                        dirty.insert(index);
                    }
                }
            }
        }

        self.refresh_ass_after_visual_edit(CueTableDirty::from_indices(dirty), cx);
        cx.notify();
    }

    /// Updates the clip draft and writes the rectangle to the selected cues.
    fn update_clip(&mut self, pointer: visual_tool::Point, cx: &mut Context<Self>) {
        let Some(drag) = self.visual_clip else {
            return;
        };
        let Some(display) = self.video_display_size else {
            return;
        };
        let updated = drag.update(pointer, display);
        self.visual_clip = Some(updated);

        let Some(script) = self.ass_builder.as_ref() else {
            return;
        };
        let play_res = script.play_res();
        let script_rect = Rect::new(
            visual_tool::to_script(updated.draft.min, play_res, display),
            visual_tool::to_script(updated.draft.max, play_res, display),
        );
        let Some(active) = self.visual_active_cue() else {
            return;
        };
        let targets = self.visual_target_ids(active.id);
        let mut dirty = BTreeSet::new();
        for (index, cue) in self.cues.iter_mut().enumerate() {
            if targets.contains(&cue.id) {
                visual_tool::set_clip(cue, script_rect);
                dirty.insert(index);
            }
        }
        self.refresh_ass_after_visual_edit(CueTableDirty::from_indices(dirty), cx);
        cx.notify();
    }

    /// Aegisub's standard-mode double click: shift every selected line by the
    /// vector from the active line's anchor to the clicked point.
    fn visual_double_click(
        &mut self,
        pointer: visual_tool::Point,
        display: (f32, f32),
        cx: &mut Context<Self>,
    ) {
        let Some(script) = self.ass_builder.as_ref() else {
            return;
        };
        let styles = script.styles_ref();
        let play_res = script.play_res();
        let Some(active) = self.visual_active_cue() else {
            return;
        };
        let active_id = active.id;
        let anchor = LineGeometry::read(active, script, styles).start;
        let click = visual_tool::to_script(pointer, play_res, display);
        let delta = visual_tool::Point::new(click.x - anchor.x, click.y - anchor.y);
        let precise = display.0 > play_res.0 as f32;
        let ids = self.visual_target_ids(active_id);

        let mut dirty = BTreeSet::new();
        for (index, cue) in self.cues.iter_mut().enumerate() {
            if ids.contains(&cue.id) {
                visual_tool::shift_line(cue, script, styles, delta, precise);
                dirty.insert(index);
            }
        }
        if !dirty.is_empty() {
            trace!(
                "visual tool: positioned {} cue(s) by ({:.1}, {:.1})",
                ids.len(),
                delta.x,
                delta.y
            );
            self.refresh_ass_after_visual_edit(CueTableDirty::from_indices(dirty), cx);
            cx.notify();
        }
    }

    /// The active line's position, origin and transform, in display pixels.
    fn visual_rotate_view(&self, display: (f32, f32)) -> Option<RotateView> {
        let script = self.ass_builder.as_ref()?;
        let styles = script.styles_ref();
        let play_res = script.play_res();
        let active = self.visual_active_cue()?;
        let geometry = RotationGeometry::read(active, script, styles);
        Some(RotateView {
            cue_id: active.id,
            position: visual_tool::to_display(geometry.position, play_res, display),
            origin: visual_tool::to_display(geometry.origin, play_res, display),
            transform: geometry.transform,
        })
    }

    /// The active line's scale guide geometry, in display pixels.
    fn visual_scale_view(&self, display: (f32, f32)) -> Option<ScaleView> {
        let script = self.ass_builder.as_ref()?;
        let styles = script.styles_ref();
        let play_res = script.play_res();
        let active = self.visual_active_cue()?;
        let geometry = LineGeometry::read(active, script, styles);
        let transform = LineTransform::read(active, styles);
        Some(ScaleView {
            position: visual_tool::to_display(geometry.start, play_res, display),
            rotation: transform.rotation,
            scale: transform.scale,
        })
    }

    /// The active line's clip rectangle, in display pixels. While a clip drag
    /// is in progress its draft replaces the committed rectangle.
    fn visual_clip_view(&self, display: (f32, f32)) -> Option<ClipView> {
        let script = self.ass_builder.as_ref()?;
        let play_res = script.play_res();
        let active = self.visual_active_cue()?;
        let clip = LineClip::read(active, play_res);
        let rect = Rect {
            min: visual_tool::to_display(clip.rect.min, play_res, display),
            max: visual_tool::to_display(clip.rect.max, play_res, display),
        };
        Some(ClipView {
            rect: self.visual_clip.map_or(rect, |drag| drag.draft),
            inverse: clip.inverse,
        })
    }

    /// Re-reads the active cue's vector clip or drawing into the editing state.
    fn refresh_vector_shape(&mut self) {
        let Some(display) = self.video_display_size else {
            self.vector_shape = None;
            return;
        };
        let Some(script) = self.ass_builder.as_ref() else {
            self.vector_shape = None;
            return;
        };
        let Some(cue) = self.visual_active_cue() else {
            self.vector_shape = None;
            return;
        };
        if self.visual_tool == VisualTool::Draw {
            let styles = script.styles_ref();
            match vector_draw::read(cue, script, styles, display, self.current_ms()) {
                Ok(state) => {
                    if state.is_empty() {
                        self.drawing_guides.remove(&state.cue_id);
                    }
                    self.vector_shape = Some(state);
                }
                Err(message) => {
                    self.vector_shape = None;
                    self.status = message.into();
                }
            }
        } else {
            self.vector_shape = Some(vector_clip::read(cue, script, display));
        }
    }

    /// Keeps the vector shape state in step with the active cue, editor edits
    /// and, for a `\move` drawing, the playhead.
    pub(in crate::editor) fn sync_vector_shape(&mut self) {
        let tool = self.visual_tool;
        if !tool.is_shape_editor() {
            return;
        }
        let now = self.current_ms();
        let active = self.visual_active_cue();
        let active_id = active.map(|cue| cue.id);
        let text_changed = active.is_some_and(|cue| {
            self.vector_shape.as_ref().is_some_and(|state| {
                state.cue_id == cue.id
                    && state.interaction.is_none()
                    && state.text != cue.translation
            })
        });
        let moved = tool == VisualTool::Draw
            && active_id.is_some_and(|id| {
                self.vector_shape
                    .as_ref()
                    .is_some_and(|state| state.cue_id == id && state.interaction.is_none())
            })
            && self
                .vector_shape
                .as_ref()
                .is_some_and(|state| state.read_ms != now)
            && self.ass_builder.as_ref().is_some_and(|script| {
                self.visual_active_cue()
                    .is_some_and(|cue| vector_draw::uses_move(cue, script, script.styles_ref()))
            });
        let refresh = moved || text_changed;
        match (active_id, self.vector_shape.as_ref()) {
            (None, _) => self.vector_shape = None,
            (Some(id), Some(state)) if state.cue_id == id && !refresh => {}
            (Some(_), _) => self.refresh_vector_shape(),
        }
    }

    /// Whether the overlay's drawing follows `\move` as the playhead advances.
    /// The ticker keeps notifying the editor while this is true; the other
    /// visual tools only need pointer and cue-boundary updates.
    pub(in crate::editor) fn overlay_follows_playhead(&self) -> bool {
        self.visual_tool == VisualTool::Draw
            && self.visual_active_cue().is_some_and(|cue| {
                self.ass_builder
                    .as_ref()
                    .is_some_and(|script| vector_draw::uses_move(cue, script, script.styles_ref()))
            })
    }

    /// The vector shape state prepared for the overlay painter.
    fn vector_view(&self, hover: Option<visual_tool::Point>) -> Option<VectorView> {
        let state = self.vector_shape.as_ref()?;
        let display = state.display_spline();
        let paths = display.paths();
        let features = display.features();
        let bicubic_handles = display
            .curves
            .iter()
            .filter(|curve| curve.kind == vector_clip::CurveType::Bicubic)
            .map(|curve| (curve.p1, curve.p2, curve.p3, curve.p4))
            .collect();
        let box_start = match &state.interaction {
            Some(VectorInteraction::Box { start, .. }) => Some(*start),
            _ => None,
        };
        let mut insert_point = None;
        let mut highlight_path = None;
        if let Some(pointer) = hover
            && let Some((curve, _, point)) = state.spline.closest(state.to_local(pointer))
        {
            let point = state.to_display(point);
            if self.vector_mode == VectorMode::Insert {
                insert_point = Some(point);
            }
            if matches!(self.vector_mode, VectorMode::Convert | VectorMode::Insert)
                && let Some(index) = curve
            {
                highlight_path = display.curves.get(index).map(|curve| curve.samples());
            }
        }
        let guide = if state.is_clip() {
            None
        } else {
            self.drawing_guides.get(&state.cue_id).map(|rect| {
                [
                    rect.min,
                    visual_tool::Point::new(rect.max.x, rect.min.y),
                    rect.max,
                    visual_tool::Point::new(rect.min.x, rect.max.y),
                ]
                .map(|point| state.to_display(point))
            })
        };
        Some(VectorView {
            paths,
            features,
            bicubic_handles,
            selected: state.selected.clone(),
            inverse: state.is_inverse(),
            is_clip: state.is_clip(),
            mode: self.vector_mode,
            box_start,
            spline_start: display.start(),
            spline_end: display.end(),
            insert_point,
            highlight_path,
            guide,
        })
    }

    /// Writes the current spline to every selected cue, or removes the clip
    /// when the last point was deleted. Drawings belong to a single line.
    fn commit_vector_shape(&mut self, cx: &mut Context<Self>) {
        let Some(script) = self.ass_builder.as_ref() else {
            return;
        };
        let Some(display) = self.video_display_size else {
            return;
        };
        let Some(state) = self.vector_shape.as_ref() else {
            return;
        };
        let cue_id = state.cue_id;
        let empty = state.spline.curves.is_empty();
        let dirty = if state.is_clip() {
            let Some(active) = self.visual_active_cue() else {
                return;
            };
            let targets = self.visual_target_ids(active.id);
            let mut dirty = BTreeSet::new();
            for (index, cue) in self.cues.iter_mut().enumerate() {
                if !targets.contains(&cue.id) {
                    continue;
                }
                if empty {
                    vector_clip::clear(cue);
                } else {
                    vector_clip::save(cue, state, script, display);
                }
                dirty.insert(index);
            }
            CueTableDirty::from_indices(dirty)
        } else {
            if empty {
                self.drawing_guides.remove(&cue_id);
            }
            if let Some(index) = self.cue_index_by_id(cue_id) {
                let cue = &mut self.cues[index];
                if empty {
                    vector_draw::clear(cue);
                } else {
                    vector_draw::save(cue, state);
                }
                CueTableDirty::index(index)
            } else {
                CueTableDirty::Clean
            }
        };
        if let Some(text) = self
            .cue_index_by_id(cue_id)
            .map(|index| self.cues[index].translation.clone())
            && let Some(state) = self.vector_shape.as_mut()
        {
            state.text = text;
        }
        self.refresh_ass_after_visual_edit(dirty, cx);
        cx.notify();
    }

    /// The cues a visual edit applies to: the selection, or the active cue.
    fn visual_target_ids(&self, active_id: u64) -> BTreeSet<u64> {
        if self.selected_ids.is_empty() {
            std::iter::once(active_id).collect()
        } else {
            self.selected_ids.clone()
        }
    }

    /// The line visual tools act on: the selected anchor while it is on screen,
    /// else the line under the playhead. The drawing tool follows the anchor
    /// even before its translation has any text.
    fn visual_active_cue(&self) -> Option<&Cue> {
        let now = self.current_ms();
        if self.visual_tool == VisualTool::Draw
            && let Some(cue) = self.anchor_cue()
        {
            return Some(cue);
        }
        self.anchor_cue()
            .filter(|cue| is_displayed(cue, now) && !cue.translation.is_empty())
            .or_else(|| {
                self.active_cue_at(now)
                    .and_then(|index| self.cues.get(index))
                    .filter(|cue| !cue.translation.is_empty())
            })
    }
}

/// A line is visible while the playhead is anywhere inside it, end inclusive
/// like Aegisub's frame-based `IsDisplayed`.
fn is_displayed(cue: &Cue, now: u64) -> bool {
    cue.start_ms <= now && now <= cue.end_ms
}

/// Aegisub's shift constraint: keep only the dominant axis of a drag.
fn single_axis(delta: visual_tool::Point) -> visual_tool::Point {
    if delta.x.abs() < delta.y.abs() {
        visual_tool::Point::new(0.0, delta.y)
    } else {
        visual_tool::Point::new(delta.x, 0.0)
    }
}

/// Continues a drag when the pointer leaves the video box by listening on the
/// window itself; both listeners are cleared by the next frame.
fn register_drag_listeners(
    window: &mut Window,
    weak: &gpui_kit::WeakEntity<Editor>,
    bounds: Bounds<Pixels>,
) {
    let weak_move = weak.clone();
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
        if phase != DispatchPhase::Capture {
            return;
        }
        let local = visual_tool::Point::new(
            f32::from(event.position.x - bounds.origin.x),
            f32::from(event.position.y - bounds.origin.y),
        );
        let _ = weak_move.update(cx, |editor, cx| {
            editor.visual_hover = Some(local);
            editor.visual_shift = event.modifiers.shift;
            if editor.ocr_drag.is_some() {
                editor.update_ocr_drag(local, cx);
            } else if editor.vector_interaction_active() {
                editor.update_vector(local, cx);
            } else if editor.visual_clip.is_some() {
                editor.update_clip(local, cx);
            } else if editor.visual_hold.is_some() {
                editor.update_visual_hold(local, event.modifiers, cx);
            } else {
                editor.update_visual_drag(local, event.modifiers, cx);
            }
        });
        let _ = window;
    });

    let weak_up = weak.clone();
    window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
        if phase != DispatchPhase::Capture || event.button != MouseButton::Left {
            return;
        }
        let _ = weak_up.update(cx, |editor, cx| editor.on_visual_up(cx));
    });
}

/// Everything the overlay painter needs for one frame.
struct VisualPaint<'a> {
    tool: VisualTool,
    lines: &'a [VisualLine],
    rotate: Option<RotateView>,
    scale: Option<ScaleView>,
    clip: Option<ClipView>,
    vector: Option<VectorView>,
    crop: Option<(visual_tool::Point, visual_tool::Point)>,
    guide: Option<[visual_tool::Point; 4]>,
    hover: Option<visual_tool::Point>,
    active: Option<(u64, FeatureKind)>,
}

/// Paints the crosshair, drag handles or rotation/scale/clip guides over the
/// video.
fn paint_visual(bounds: Bounds<Pixels>, paint: &VisualPaint, window: &mut Window) {
    let tool = paint.tool;
    let lines = paint.lines;
    let rotate = paint.rotate;
    let scale = paint.scale;
    let clip = paint.clip;
    let vector = paint.vector.as_ref();
    let crop = paint.crop;
    let guide = paint.guide;
    let hover = paint.hover;
    let active = paint.active;
    match tool {
        VisualTool::Cross => {
            let Some(pointer) = hover else {
                return;
            };
            let x = bounds.origin.x + px(pointer.x);
            let y = bounds.origin.y + px(pointer.y);
            window.paint_quad(fill(
                Bounds {
                    origin: Point {
                        x: bounds.origin.x,
                        y,
                    },
                    size: Size {
                        width: bounds.size.width,
                        height: px(1.),
                    },
                },
                rgba(0xffffffb0),
            ));
            window.paint_quad(fill(
                Bounds {
                    origin: Point {
                        x,
                        y: bounds.origin.y,
                    },
                    size: Size {
                        width: px(1.),
                        height: bounds.size.height,
                    },
                },
                rgba(0xffffffb0),
            ));
        }
        VisualTool::Drag => {
            if let Some(guide) = guide {
                paint_dashed_polyline(bounds, &guide, rgba(0x64b4ff70), window);
            }
            for line in lines {
                if let Some(end) = line.end {
                    paint_move_connector(bounds, line.start, end, window);
                }
                if let Some(origin) = line.origin {
                    paint_origin_connector(bounds, line.start, origin, window);
                }
            }
            for line in lines {
                for (kind, position) in line.features() {
                    let is_active = active == Some((line.cue_id, kind));
                    paint_feature(bounds, position, kind, is_active, window);
                }
            }
        }
        VisualTool::RotateZ => {
            if let Some(view) = rotate {
                paint_rotate_z(bounds, &view, hover, active, window);
            }
        }
        VisualTool::RotateXY => {
            if let Some(view) = rotate {
                paint_rotate_xy(bounds, &view, active, window);
            }
        }
        VisualTool::Scale => {
            if let Some(view) = scale {
                paint_scale(bounds, &view, window);
            }
        }
        VisualTool::Clip => {
            if let Some(view) = clip {
                paint_clip(bounds, &view, hover, window);
            }
        }
        VisualTool::ClipVector => {
            if let Some(view) = vector {
                paint_vector(bounds, view, hover, window);
            }
        }
        VisualTool::Draw => {
            if let Some(view) = vector {
                paint_vector(bounds, view, hover, window);
            }
        }
        VisualTool::OcrCrop => {
            if let Some((start, end)) = crop {
                paint_ocr_crop(bounds, start, end, window);
            }
        }
    }
}

fn distance(a: visual_tool::Point, b: visual_tool::Point) -> f32 {
    ((a.x - b.x).powi(2) + (a.y - b.y).powi(2)).sqrt()
}

fn squared_distance(a: visual_tool::Point, b: visual_tool::Point) -> f32 {
    (a.x - b.x).powi(2) + (a.y - b.y).powi(2)
}

fn lerp_point(a: visual_tool::Point, b: visual_tool::Point, t: f32) -> visual_tool::Point {
    a + (b - a) * t
}

fn normalize_or(vector: visual_tool::Point, fallback: visual_tool::Point) -> visual_tool::Point {
    let length = (vector.x * vector.x + vector.y * vector.y).sqrt();
    if length > 0.0 {
        return vector * (1.0 / length);
    }
    let length = (fallback.x * fallback.x + fallback.y * fallback.y).sqrt();
    if length > 0.0 {
        fallback * (1.0 / length)
    } else {
        visual_tool::Point::default()
    }
}

fn in_rect(point: visual_tool::Point, rect: Rect) -> bool {
    point.x >= rect.min.x && point.x <= rect.max.x && point.y >= rect.min.y && point.y <= rect.max.y
}

fn vector_hit_feature(
    features: &[vector_clip::VectorFeature],
    pointer: visual_tool::Point,
) -> Option<usize> {
    let mut best: Option<(f32, usize)> = None;
    for (index, feature) in features.iter().enumerate() {
        let distance = squared_distance(feature.pos, pointer);
        if distance <= 144.0 && best.is_none_or(|(best, _)| distance < best) {
            best = Some((distance, index));
        }
    }
    best.map(|(_, index)| index)
}

/// An `0xRRGGBBAA` colour from a theme RGB value and an alpha byte.
fn alpha_color(rgb_value: u32, alpha: u8) -> Rgba {
    rgba((rgb_value << 8) | u32::from(alpha))
}

/// A point on a circle in the projection's local space.
fn projected_ring(
    projection: Projection,
    radius: f32,
    segments: usize,
    start_deg: f32,
    end_deg: f32,
) -> Vec<visual_tool::Point> {
    (0..=segments)
        .map(|index| {
            let angle = start_deg + (end_deg - start_deg) * index as f32 / segments as f32;
            projection.project(
                radius * angle.to_radians().cos(),
                radius * angle.to_radians().sin(),
                0.0,
            )
        })
        .collect()
}

fn paint_polyline(
    bounds: Bounds<Pixels>,
    points: &[visual_tool::Point],
    close: bool,
    color: Rgba,
    width: f32,
    window: &mut Window,
) {
    if points.len() < 2 {
        return;
    }
    let points: Vec<Point<Pixels>> = points
        .iter()
        .map(|point| window_point(bounds, *point))
        .collect();
    let mut path = PathBuilder::stroke(px(width));
    path.add_polygon(&points, close);
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

fn paint_polygon(
    bounds: Bounds<Pixels>,
    points: &[visual_tool::Point],
    color: Rgba,
    window: &mut Window,
) {
    if points.len() < 3 {
        return;
    }
    let points: Vec<Point<Pixels>> = points
        .iter()
        .map(|point| window_point(bounds, *point))
        .collect();
    let mut path = PathBuilder::fill();
    path.add_polygon(&points, true);
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

/// A circle drawn at a video-local point, ignoring any 3D projection.
fn paint_display_circle(
    bounds: Bounds<Pixels>,
    center: visual_tool::Point,
    radius: f32,
    fill_color: Rgba,
    stroke_color: Rgba,
    window: &mut Window,
) {
    let center = window_point(bounds, center);
    let mut circle = PathBuilder::fill();
    circle.move_to(Point {
        x: center.x - px(radius),
        y: center.y,
    });
    circle.arc_to(
        Point {
            x: px(radius),
            y: px(radius),
        },
        px(0.),
        false,
        true,
        Point {
            x: center.x + px(radius),
            y: center.y,
        },
    );
    circle.arc_to(
        Point {
            x: px(radius),
            y: px(radius),
        },
        px(0.),
        false,
        true,
        Point {
            x: center.x - px(radius),
            y: center.y,
        },
    );
    circle.close();
    if let Ok(path) = circle.build() {
        window.paint_path(path, fill_color);
    }

    let mut outline = PathBuilder::stroke(px(1.2));
    outline.move_to(Point {
        x: center.x - px(radius),
        y: center.y,
    });
    outline.arc_to(
        Point {
            x: px(radius),
            y: px(radius),
        },
        px(0.),
        false,
        true,
        Point {
            x: center.x + px(radius),
            y: center.y,
        },
    );
    outline.arc_to(
        Point {
            x: px(radius),
            y: px(radius),
        },
        px(0.),
        false,
        true,
        Point {
            x: center.x - px(radius),
            y: center.y,
        },
    );
    outline.close();
    if let Ok(path) = outline.build() {
        window.paint_path(path, stroke_color);
    }
}

/// Aegisub's Rotate Z guide: a scaled ring around the origin, markers, the
/// current-angle baseline and the text position after rotation.
fn paint_rotate_z(
    bounds: Bounds<Pixels>,
    view: &RotateView,
    hover: Option<visual_tool::Point>,
    active: Option<(u64, FeatureKind)>,
    window: &mut Window,
) {
    let origin_active = active == Some((view.cue_id, FeatureKind::Origin));
    paint_feature(
        bounds,
        view.origin,
        FeatureKind::Origin,
        origin_active,
        window,
    );

    let angle = view.transform.rotation.2;
    let projection = Projection {
        origin: view.origin,
        scale: view.transform.scale,
        rotation: (view.transform.rotation.0, view.transform.rotation.1, 0.0),
        shear: visual_tool::Point::default(),
    };

    let unclamped = distance(view.position, view.origin);
    let radius = unclamped.max(50.0);
    let angle_vec = visual_tool::Point::new(angle.to_radians().cos(), -angle.to_radians().sin());

    let outer = projected_ring(projection, radius + 4.0, 72, 0.0, 360.0);
    let inner = projected_ring(projection, radius - 4.0, 72, 0.0, 360.0);
    let mut annulus = Vec::with_capacity(outer.len() * 2);
    annulus.extend_from_slice(&outer);
    annulus.extend(inner.iter().rev().copied());
    paint_polygon(
        bounds,
        &annulus,
        alpha_color(VISUAL_HIGHLIGHT, 0x4d),
        window,
    );
    paint_polyline(
        bounds,
        &outer,
        true,
        rgb(VISUAL_LINE_SECONDARY),
        1.2,
        window,
    );
    paint_polyline(
        bounds,
        &inner,
        true,
        rgb(VISUAL_LINE_SECONDARY),
        1.2,
        window,
    );

    // Six marker sectors just outside the ring.
    for marker in 0..6 {
        let center = marker as f32 * 60.0;
        let outer = projected_ring(projection, radius + 30.0, 10, center - 15.0, center + 15.0);
        let inner = projected_ring(projection, radius + 12.0, 10, center - 15.0, center + 15.0);
        let mut sector = Vec::with_capacity(outer.len() * 2);
        sector.extend_from_slice(&outer);
        sector.extend(inner.iter().rev().copied());
        paint_polygon(bounds, &sector, alpha_color(VISUAL_HIGHLIGHT, 0x4d), window);
        paint_polyline(
            bounds,
            &sector,
            true,
            rgb(VISUAL_LINE_SECONDARY),
            1.0,
            window,
        );
    }

    // Baseline through the origin showing the current rotation.
    let baseline = [
        projection.project(-angle_vec.x * radius, -angle_vec.y * radius, 0.0),
        projection.project(angle_vec.x * radius, angle_vec.y * radius, 0.0),
    ];
    paint_polyline(
        bounds,
        &baseline,
        false,
        rgb(VISUAL_LINE_PRIMARY),
        2.0,
        window,
    );

    // The text position after rotation, and the short line under it.
    if unclamped > 0.0 {
        let (dx, dy) = (
            view.position.x - view.origin.x,
            view.position.y - view.origin.y,
        );
        let theta = angle.to_radians() - dy.atan2(dx);
        let rotated = visual_tool::Point::new(theta.cos() * unclamped, -theta.sin() * unclamped);
        let arm = [
            projection.project(0.0, 0.0, 0.0),
            projection.project(rotated.x, rotated.y, 0.0),
        ];
        paint_polyline(bounds, &arm, false, rgb(VISUAL_LINE_PRIMARY), 2.0, window);
        let under = [
            projection.project(
                rotated.x - angle_vec.x * 20.0,
                rotated.y - angle_vec.y * 20.0,
                0.0,
            ),
            projection.project(
                rotated.x + angle_vec.x * 20.0,
                rotated.y + angle_vec.y * 20.0,
                0.0,
            ),
        ];
        paint_polyline(bounds, &under, false, rgb(VISUAL_LINE_PRIMARY), 2.0, window);
    }

    // Fake feature dots on the ring.
    let fill = alpha_color(VISUAL_HIGHLIGHT, 0x4d);
    let stroke = rgb(VISUAL_LINE_SECONDARY);
    for sign in [-1.0_f32, 1.0] {
        let point = projection.project(
            sign * angle_vec.x * radius,
            sign * angle_vec.y * radius,
            0.0,
        );
        paint_display_circle(bounds, point, 4.0, fill, stroke, window);
    }

    // Aegisub draws a line to the mouse when it is away from the origin.
    if let Some(pointer) = hover
        && distance(pointer, view.origin) > 10.0
    {
        paint_polyline(
            bounds,
            &[view.origin, pointer],
            false,
            rgb(VISUAL_LINE_SECONDARY),
            1.2,
            window,
        );
    }
}

/// Aegisub's Rotate XY guide: a transformed grid and the three rotation axes.
fn paint_rotate_xy(
    bounds: Bounds<Pixels>,
    view: &RotateView,
    active: Option<(u64, FeatureKind)>,
    window: &mut Window,
) {
    let origin_active = active == Some((view.cue_id, FeatureKind::Origin));
    paint_feature(
        bounds,
        view.origin,
        FeatureKind::Origin,
        origin_active,
        window,
    );

    let projection = Projection {
        origin: view.origin,
        scale: visual_tool::Point::new(100.0, 100.0),
        rotation: view.transform.rotation,
        shear: view.transform.shear,
    };

    // The 31x31 grid from Aegisub, with the same spacing and extent.
    let spacing = 20.0;
    let radius = 15.0_f32;
    let half = spacing * (radius + 1.0);
    for index in 0..(radius as usize * 2 + 1) {
        let line = spacing * (index as f32 - radius);
        let fade = 1.0 - ((index as f32 - radius).abs() / radius) * 0.9;
        let color = alpha_color(VISUAL_LINE_SECONDARY, (fade * 128.0) as u8);
        let segments = [
            (
                projection.project(line, half, 0.0),
                projection.project(line, 0.0, 0.0),
            ),
            (
                projection.project(line, 0.0, 0.0),
                projection.project(line, -half, 0.0),
            ),
            (
                projection.project(half, line, 0.0),
                projection.project(0.0, line, 0.0),
            ),
            (
                projection.project(0.0, line, 0.0),
                projection.project(-half, line, 0.0),
            ),
        ];
        for (start, end) in segments {
            paint_polyline(bounds, &[start, end], false, color, 1.5, window);
        }
    }

    // Rotation axes with arrowheads.
    let primary = rgb(VISUAL_LINE_PRIMARY);
    for (start, end) in [
        ((0.0, 0.0, 0.0), (50.0, 0.0, 0.0)),
        ((0.0, 0.0, 0.0), (0.0, 50.0, 0.0)),
        ((0.0, 0.0, 0.0), (0.0, 0.0, 50.0)),
    ] {
        paint_polyline(
            bounds,
            &[
                projection.project(start.0, start.1, start.2),
                projection.project(end.0, end.1, end.2),
            ],
            false,
            primary,
            2.0,
            window,
        );
    }

    let arrows: [[(f32, f32, f32); 6]; 3] = [
        [
            (60.0, 0.0, 0.0),
            (50.0, -3.0, -3.0),
            (50.0, 3.0, -3.0),
            (50.0, 3.0, 3.0),
            (50.0, -3.0, 3.0),
            (50.0, -3.0, -3.0),
        ],
        [
            (0.0, 60.0, 0.0),
            (-3.0, 50.0, -3.0),
            (3.0, 50.0, -3.0),
            (3.0, 50.0, 3.0),
            (-3.0, 50.0, 3.0),
            (-3.0, 50.0, -3.0),
        ],
        [
            (0.0, 0.0, 60.0),
            (-3.0, -3.0, 50.0),
            (3.0, -3.0, 50.0),
            (3.0, 3.0, 50.0),
            (-3.0, 3.0, 50.0),
            (-3.0, -3.0, 50.0),
        ],
    ];
    for arrow in arrows {
        let points: Vec<visual_tool::Point> = arrow
            .iter()
            .map(|(x, y, z)| projection.project(*x, *y, *z))
            .collect();
        paint_polyline(bounds, &points, true, primary, 2.0, window);
    }
}

/// Aegisub's Scale guide: a fixed 160 px frame rotated with the line, with
/// live X and Y scale bars and end dots.
fn paint_scale(bounds: Bounds<Pixels>, view: &ScaleView, window: &mut Window) {
    let display = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let base = visual_tool::scale_guide_base(view.position, display);
    let projection = Projection {
        origin: base,
        scale: visual_tool::Point::new(100.0, 100.0),
        rotation: view.rotation,
        shear: visual_tool::Point::default(),
    };

    const HALF: f32 = 80.0;
    const GUIDE: f32 = 10.0;
    let minor = HALF + GUIDE * 1.5;
    let scale_half = visual_tool::Point::new(view.scale.x * 0.8, view.scale.y * 0.8);

    let primary = rgb(VISUAL_LINE_PRIMARY);
    let secondary = rgb(VISUAL_LINE_SECONDARY);
    let fill = alpha_color(VISUAL_HIGHLIGHT, 0x4d);

    let x_line = [
        projection.project(minor, -scale_half.y, 0.0),
        projection.project(minor, scale_half.y, 0.0),
    ];
    let y_line = [
        projection.project(-scale_half.x, minor, 0.0),
        projection.project(scale_half.x, minor, 0.0),
    ];
    paint_polyline(bounds, &x_line, false, primary, 2.0, window);
    paint_polyline(bounds, &y_line, false, primary, 2.0, window);

    for point in [x_line[0], x_line[1], y_line[0], y_line[1]] {
        paint_display_circle(bounds, point, 4.0, fill, secondary, window);
    }

    // The two guide strips.
    paint_projected_rect(
        bounds,
        projection,
        Rect::new(
            visual_tool::Point::new(HALF, -HALF),
            visual_tool::Point::new(HALF + GUIDE, HALF),
        ),
        secondary,
        1.0,
        window,
    );
    paint_projected_rect(
        bounds,
        projection,
        Rect::new(
            visual_tool::Point::new(-HALF, HALF),
            visual_tool::Point::new(HALF, HALF + GUIDE),
        ),
        secondary,
        1.0,
        window,
    );

    // The feet at the end of each strip.
    for (start, end) in [
        ((HALF + GUIDE, -HALF), (HALF + GUIDE * 1.5, -HALF)),
        ((HALF + GUIDE, HALF), (HALF + GUIDE * 1.5, HALF)),
        ((-HALF, HALF + GUIDE), (-HALF, HALF + GUIDE * 1.5)),
        ((HALF, HALF + GUIDE), (HALF, HALF + GUIDE * 1.5)),
    ] {
        paint_polyline(
            bounds,
            &[
                projection.project(start.0, start.1, 0.0),
                projection.project(end.0, end.1, 0.0),
            ],
            false,
            secondary,
            2.0,
            window,
        );
    }
}

fn paint_projected_rect(
    bounds: Bounds<Pixels>,
    projection: Projection,
    rect: Rect,
    color: Rgba,
    width: f32,
    window: &mut Window,
) {
    let corners = rect.corners();
    let outline = [
        projection.project(corners[0].x, corners[0].y, 0.0),
        projection.project(corners[1].x, corners[1].y, 0.0),
        projection.project(corners[3].x, corners[3].y, 0.0),
        projection.project(corners[2].x, corners[2].y, 0.0),
    ];
    paint_polyline(bounds, &outline, true, color, width, window);
}

/// Aegisub's Clip tool: the rectangle outline, its four corner handles and the
/// shaded area outside (or inside, for `\iclip`).
fn paint_clip(
    bounds: Bounds<Pixels>,
    view: &ClipView,
    hover: Option<visual_tool::Point>,
    window: &mut Window,
) {
    let display = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let rect = view.rect;
    let shade = rgba(0x00000080);

    if view.inverse {
        paint_screen_rect(bounds, rect.min, rect.max, shade, window);
    } else {
        paint_screen_rect(
            bounds,
            visual_tool::Point::default(),
            visual_tool::Point::new(display.0, rect.min.y),
            shade,
            window,
        );
        paint_screen_rect(
            bounds,
            visual_tool::Point::new(0.0, rect.max.y),
            visual_tool::Point::new(display.0, display.1),
            shade,
            window,
        );
        paint_screen_rect(
            bounds,
            visual_tool::Point::new(0.0, rect.min.y),
            visual_tool::Point::new(rect.min.x, rect.max.y),
            shade,
            window,
        );
        paint_screen_rect(
            bounds,
            visual_tool::Point::new(rect.max.x, rect.min.y),
            visual_tool::Point::new(display.0, rect.max.y),
            shade,
            window,
        );
    }

    let corners = rect.corners();
    let outline = [corners[0], corners[1], corners[3], corners[2]];
    paint_polyline(
        bounds,
        &outline,
        true,
        rgb(VISUAL_LINE_PRIMARY),
        2.0,
        window,
    );

    let hovered = hover.and_then(|pointer| visual_tool::hit_clip_corner(pointer, rect));
    for (index, corner) in corners.into_iter().enumerate() {
        let fill = if hovered == Some(index) {
            alpha_color(VISUAL_HIGHLIGHT, 0x80)
        } else {
            alpha_color(VISUAL_HIGHLIGHT, 0x4d)
        };
        paint_display_circle(
            bounds,
            corner,
            4.0,
            fill,
            rgb(VISUAL_LINE_SECONDARY),
            window,
        );
    }
}

/// Aegisub's vector clip guide: the shaded mask, the spline outline, its
/// control points and the mode-specific previews.
fn paint_vector(
    bounds: Bounds<Pixels>,
    view: &VectorView,
    hover: Option<visual_tool::Point>,
    window: &mut Window,
) {
    let shade = rgba(0x00000080);
    let has_path = view.paths.iter().any(|path| path.len() >= 3);
    if let Some(guide) = &view.guide {
        paint_dashed_polyline(bounds, guide, rgba(0x64b4ff70), window);
    }
    if view.is_clip && has_path {
        let mut mask = PathBuilder::fill().with_style(PathStyle::Fill(
            FillOptions::default().with_fill_rule(FillRule::NonZero),
        ));
        if view.inverse {
            for path in &view.paths {
                if path.len() < 3 {
                    continue;
                }
                let points: Vec<Point<Pixels>> = path
                    .iter()
                    .map(|point| window_point(bounds, *point))
                    .collect();
                mask.add_polygon(&points, true);
            }
        } else {
            let width = f32::from(bounds.size.width);
            let height = f32::from(bounds.size.height);
            let outer = [
                visual_tool::Point::new(0.0, 0.0),
                visual_tool::Point::new(width, 0.0),
                visual_tool::Point::new(width, height),
                visual_tool::Point::new(0.0, height),
            ];
            let outer: Vec<Point<Pixels>> = outer
                .iter()
                .map(|point| window_point(bounds, *point))
                .collect();
            mask.add_polygon(&outer, true);
            for path in &view.paths {
                if path.len() < 3 {
                    continue;
                }
                let mut path = path.clone();
                if signed_area(&path) > 0.0 {
                    path.reverse();
                }
                let points: Vec<Point<Pixels>> = path
                    .iter()
                    .map(|point| window_point(bounds, *point))
                    .collect();
                mask.add_polygon(&points, true);
            }
        }
        if let Ok(path) = mask.build() {
            window.paint_path(path, shade);
        }
    }

    for path in &view.paths {
        if !view.is_clip {
            paint_polygon(bounds, path, rgba(0xbb000022), window);
        }
        paint_polyline(bounds, path, true, rgba(0xbb000080), 2.0, window);
    }

    for (p1, p2, p3, p4) in &view.bicubic_handles {
        paint_dashed_line(bounds, *p1, *p2, window);
        paint_dashed_line(bounds, *p3, *p4, window);
    }

    if let Some(path) = &view.highlight_path {
        paint_polyline(bounds, path, false, rgb(0xfffdb9), 2.0, window);
    }

    let hovered = hover.and_then(|pointer| vector_hit_feature(&view.features, pointer));
    for (index, feature) in view.features.iter().enumerate() {
        let [r, g, b] = if hovered == Some(index) {
            [255, 169, 40]
        } else if view.selected.contains(&index) {
            [255, 253, 185]
        } else {
            [187, 0, 0]
        };
        let fill = rgba(((r << 24) | (g << 16) | (b << 8) | 0x99) as u32);
        if feature.square {
            paint_screen_rect(
                bounds,
                visual_tool::Point::new(feature.pos.x - 4.5, feature.pos.y - 4.5),
                visual_tool::Point::new(feature.pos.x + 4.5, feature.pos.y + 4.5),
                fill,
                window,
            );
            let corners = [
                visual_tool::Point::new(feature.pos.x - 4.5, feature.pos.y - 4.5),
                visual_tool::Point::new(feature.pos.x + 4.5, feature.pos.y - 4.5),
                visual_tool::Point::new(feature.pos.x + 4.5, feature.pos.y + 4.5),
                visual_tool::Point::new(feature.pos.x - 4.5, feature.pos.y + 4.5),
            ];
            paint_polyline(bounds, &corners, true, rgba(0x6a201380), 1.0, window);
        } else {
            paint_display_circle(bounds, feature.pos, 4.0, fill, rgba(0x6a201380), window);
        }
    }

    if let (Some(start), Some(pointer)) = (view.box_start, hover) {
        let rect = Rect::new(start, pointer);
        let corners = [
            rect.min,
            visual_tool::Point::new(rect.max.x, rect.min.y),
            rect.max,
            visual_tool::Point::new(rect.min.x, rect.max.y),
        ];
        paint_dashed_polyline(bounds, &corners, rgb(0xffffff), window);
    }

    if view.mode == VectorMode::Insert
        && let Some(point) = view.insert_point
    {
        paint_display_circle(
            bounds,
            point,
            4.0,
            rgba(0xbb000080),
            rgb(VISUAL_LINE_PRIMARY),
            window,
        );
    }

    if matches!(view.mode, VectorMode::Line | VectorMode::Bicubic)
        && let Some(pointer) = hover
    {
        if let Some(start) = view.spline_start {
            paint_dashed_line(bounds, pointer, start, window);
        }
        if let Some(end) = view.spline_end {
            paint_dashed_line(bounds, pointer, end, window);
        }
    }
}

fn paint_ocr_crop(
    bounds: Bounds<Pixels>,
    start: visual_tool::Point,
    end: visual_tool::Point,
    window: &mut Window,
) {
    let rect = Rect::new(start, end);
    paint_screen_rect(bounds, rect.min, rect.max, rgba(0xfbbf2422), window);
    let outline = [
        rect.min,
        visual_tool::Point::new(rect.max.x, rect.min.y),
        rect.max,
        visual_tool::Point::new(rect.min.x, rect.max.y),
    ];
    paint_dashed_polyline(bounds, &outline, rgb(0xfbbf24), window);
}

fn signed_area(points: &[visual_tool::Point]) -> f32 {
    let mut area = 0.0;
    for index in 0..points.len() {
        let a = points[index];
        let b = points[(index + 1) % points.len()];
        area += a.x * b.y - b.x * a.y;
    }
    area / 2.0
}

fn paint_dashed_line(
    bounds: Bounds<Pixels>,
    start: visual_tool::Point,
    end: visual_tool::Point,
    window: &mut Window,
) {
    let mut path = PathBuilder::stroke(px(1.5)).dash_array(&[px(6.), px(3.)]);
    path.move_to(window_point(bounds, start));
    path.line_to(window_point(bounds, end));
    if let Ok(path) = path.build() {
        window.paint_path(path, rgba(0xbb000080));
    }
}

fn paint_dashed_polyline(
    bounds: Bounds<Pixels>,
    points: &[visual_tool::Point],
    color: Rgba,
    window: &mut Window,
) {
    if points.len() < 2 {
        return;
    }
    let mut path = PathBuilder::stroke(px(1.5)).dash_array(&[px(6.), px(3.)]);
    let mut closed = points.to_vec();
    closed.push(points[0]);
    for (index, point) in closed.iter().enumerate() {
        if index == 0 {
            path.move_to(window_point(bounds, *point));
        } else {
            path.line_to(window_point(bounds, *point));
        }
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

fn paint_screen_rect(
    bounds: Bounds<Pixels>,
    min: visual_tool::Point,
    max: visual_tool::Point,
    color: Rgba,
    window: &mut Window,
) {
    let top_left = window_point(bounds, min);
    let bottom_right = window_point(bounds, max);
    if bottom_right.x <= top_left.x || bottom_right.y <= top_left.y {
        return;
    }
    window.paint_quad(fill(
        Bounds {
            origin: top_left,
            size: Size {
                width: bottom_right.x - top_left.x,
                height: bottom_right.y - top_left.y,
            },
        },
        color,
    ));
}

fn window_point(bounds: Bounds<Pixels>, point: visual_tool::Point) -> Point<Pixels> {
    Point {
        x: bounds.origin.x + px(point.x),
        y: bounds.origin.y + px(point.y),
    }
}

/// The dashed line and arrow between a `\move` line's two anchors.
fn paint_move_connector(
    bounds: Bounds<Pixels>,
    start: visual_tool::Point,
    end: visual_tool::Point,
    window: &mut Window,
) {
    let (dx, dy) = (end.x - start.x, end.y - start.y);
    let length = (dx * dx + dy * dy).sqrt();
    let arrow = 10.0;
    if length < 20.0 + arrow {
        return;
    }
    let (ux, uy) = (dx / length, dy / length);
    let line_start = visual_tool::Point::new(start.x + ux * 10.0, start.y + uy * 10.0);
    let line_end =
        visual_tool::Point::new(end.x - ux * (10.0 + arrow), end.y - uy * (10.0 + arrow));

    let mut path = PathBuilder::stroke(px(1.5));
    path.move_to(window_point(bounds, line_start));
    path.line_to(window_point(bounds, line_end));
    if let Ok(path) = path.build() {
        window.paint_path(path, rgba(0xbb0000cc));
    }

    let tip = visual_tool::Point::new(end.x - ux * 10.0, end.y - uy * 10.0);
    let base = visual_tool::Point::new(end.x - ux * (10.0 + arrow), end.y - uy * (10.0 + arrow));
    let normal = visual_tool::Point::new(-uy * 4.0, ux * 4.0);
    let mut head = PathBuilder::fill();
    head.move_to(window_point(bounds, tip));
    head.line_to(window_point(
        bounds,
        visual_tool::Point::new(base.x + normal.x, base.y + normal.y),
    ));
    head.line_to(window_point(
        bounds,
        visual_tool::Point::new(base.x - normal.x, base.y - normal.y),
    ));
    head.close();
    if let Ok(path) = head.build() {
        window.paint_path(path, rgba(0xbb0000cc));
    }
}

/// The dashed line from a line's anchor to its `\org`.
fn paint_origin_connector(
    bounds: Bounds<Pixels>,
    start: visual_tool::Point,
    origin: visual_tool::Point,
    window: &mut Window,
) {
    let (dx, dy) = (origin.x - start.x, origin.y - start.y);
    let length = (dx * dx + dy * dy).sqrt();
    if length < 20.0 {
        return;
    }
    let (ux, uy) = (dx / length, dy / length);
    let from = visual_tool::Point::new(start.x + ux * 10.0, start.y + uy * 10.0);
    let to = visual_tool::Point::new(origin.x - ux * 10.0, origin.y - uy * 10.0);
    let mut path = PathBuilder::stroke(px(1.5)).dash_array(&[px(4.), px(3.)]);
    path.move_to(window_point(bounds, from));
    path.line_to(window_point(bounds, to));
    if let Ok(path) = path.build() {
        window.paint_path(path, rgba(0xbb000080));
    }
}

fn paint_feature(
    bounds: Bounds<Pixels>,
    position: visual_tool::Point,
    kind: FeatureKind,
    active: bool,
    window: &mut Window,
) {
    let fill_color = if active {
        rgba(0xfffdb980)
    } else {
        rgba(0xbb000080)
    };
    let stroke = rgb(VISUAL_LINE_SECONDARY);
    let center = window_point(bounds, position);

    match kind {
        FeatureKind::Start => {
            let top_left = Point {
                x: center.x - px(6.),
                y: center.y - px(6.),
            };
            window.paint_quad(fill(
                Bounds {
                    origin: top_left,
                    size: Size {
                        width: px(12.),
                        height: px(12.),
                    },
                },
                fill_color,
            ));
            let mut outline = PathBuilder::stroke(px(1.2));
            outline.move_to(top_left);
            outline.line_to(Point {
                x: top_left.x + px(12.),
                y: top_left.y,
            });
            outline.line_to(Point {
                x: top_left.x + px(12.),
                y: top_left.y + px(12.),
            });
            outline.line_to(Point {
                x: top_left.x,
                y: top_left.y + px(12.),
            });
            outline.close();
            if let Ok(path) = outline.build() {
                window.paint_path(path, stroke);
            }
            paint_cross(bounds, position, 12.0, stroke, window);
        }
        FeatureKind::End => {
            let mut circle = PathBuilder::fill();
            circle.move_to(Point {
                x: center.x - px(6.),
                y: center.y,
            });
            circle.arc_to(
                Point {
                    x: px(6.),
                    y: px(6.),
                },
                px(0.),
                false,
                true,
                Point {
                    x: center.x + px(6.),
                    y: center.y,
                },
            );
            circle.arc_to(
                Point {
                    x: px(6.),
                    y: px(6.),
                },
                px(0.),
                false,
                true,
                Point {
                    x: center.x - px(6.),
                    y: center.y,
                },
            );
            circle.close();
            if let Ok(path) = circle.build() {
                window.paint_path(path, fill_color);
            }
            let mut outline = PathBuilder::stroke(px(1.2));
            outline.move_to(Point {
                x: center.x - px(6.),
                y: center.y,
            });
            outline.arc_to(
                Point {
                    x: px(6.),
                    y: px(6.),
                },
                px(0.),
                false,
                true,
                Point {
                    x: center.x + px(6.),
                    y: center.y,
                },
            );
            outline.arc_to(
                Point {
                    x: px(6.),
                    y: px(6.),
                },
                px(0.),
                false,
                true,
                Point {
                    x: center.x - px(6.),
                    y: center.y,
                },
            );
            outline.close();
            if let Ok(path) = outline.build() {
                window.paint_path(path, stroke);
            }
            paint_cross(bounds, position, 12.0, stroke, window);
        }
        FeatureKind::Origin => {
            let point = |x: f32, y: f32| Point {
                x: center.x + px(x),
                y: center.y + px(y),
            };
            let mut triangle = PathBuilder::fill();
            triangle.move_to(point(-9., -6.));
            triangle.line_to(point(9., -6.));
            triangle.line_to(point(0., 10.));
            triangle.close();
            if let Ok(path) = triangle.build() {
                window.paint_path(path, fill_color);
            }
            let mut lines = PathBuilder::stroke(px(1.4));
            lines.move_to(center);
            lines.line_to(point(0., -16.));
            lines.move_to(center);
            lines.line_to(point(-14., 8.));
            lines.move_to(center);
            lines.line_to(point(14., 8.));
            if let Ok(path) = lines.build() {
                window.paint_path(path, stroke);
            }
        }
    }
}

/// The short crosshair arms that extend past a square/circle handle.
fn paint_cross(
    bounds: Bounds<Pixels>,
    position: visual_tool::Point,
    radius: f32,
    color: Rgba,
    window: &mut Window,
) {
    let center = window_point(bounds, position);
    let mut path = PathBuilder::stroke(px(1.2));
    path.move_to(Point {
        x: center.x - px(radius),
        y: center.y,
    });
    path.line_to(Point {
        x: center.x + px(radius),
        y: center.y,
    });
    path.move_to(Point {
        x: center.x,
        y: center.y - px(radius),
    });
    path.line_to(Point {
        x: center.x,
        y: center.y + px(radius),
    });
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

/// Aegisub's tool icons, drawn with the app's own geometry (there is no icon
/// set).
fn paint_tool_icon(tool: VisualTool, bounds: Bounds<Pixels>, window: &mut Window, color: Rgba) {
    let x = f32::from(bounds.origin.x);
    let y = f32::from(bounds.origin.y);
    let w = f32::from(bounds.size.width);
    let h = f32::from(bounds.size.height);
    let cx = x + w / 2.0;
    let cy = y + h / 2.0;
    let point = |x: f32, y: f32| Point { x: px(x), y: px(y) };

    let mut path = PathBuilder::stroke(px(1.3));
    match tool {
        VisualTool::Cross => {
            // A coordinate crosshair with ruler ticks.
            path.move_to(point(cx - 8.0, cy));
            path.line_to(point(cx + 8.0, cy));
            path.move_to(point(cx, cy - 8.0));
            path.line_to(point(cx, cy + 8.0));
            for tick in [-4.0_f32, 0.0, 4.0] {
                path.move_to(point(cx + tick, cy - 8.0));
                path.line_to(point(cx + tick, cy - 6.0));
                path.move_to(point(cx - 8.0, cy + tick));
                path.line_to(point(cx - 6.0, cy + tick));
            }
        }
        VisualTool::Drag => {
            // Four-way move arrows.
            path.move_to(point(cx - 8.0, cy));
            path.line_to(point(cx + 8.0, cy));
            path.move_to(point(cx, cy - 8.0));
            path.line_to(point(cx, cy + 8.0));
            for (dx, dy) in [(1.0_f32, 0.0_f32), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
                let (nx, ny) = (-dy, dx);
                path.move_to(point(cx + dx * 8.0, cy + dy * 8.0));
                path.line_to(point(cx + dx * 4.0 + nx * 3.0, cy + dy * 4.0 + ny * 3.0));
                path.move_to(point(cx + dx * 8.0, cy + dy * 8.0));
                path.line_to(point(cx + dx * 4.0 - nx * 3.0, cy + dy * 4.0 - ny * 3.0));
            }
        }
        VisualTool::RotateZ => {
            // A circular arrow around a centre dot.
            let radius = 7.0;
            path.move_to(point(cx + radius, cy));
            path.arc_to(
                point(radius, radius),
                px(0.),
                false,
                true,
                point(cx - radius, cy),
            );
            path.arc_to(
                point(radius, radius),
                px(0.),
                false,
                true,
                point(cx + radius, cy),
            );
            path.move_to(point(cx + radius - 3.0, cy - 3.0));
            path.line_to(point(cx + radius, cy));
            path.line_to(point(cx + radius - 3.0, cy + 3.0));
        }
        VisualTool::RotateXY => {
            // A tilted ring with a vertical rotation axis.
            let rx = 8.0;
            let ry = 4.0;
            path.move_to(point(cx + rx, cy));
            path.arc_to(point(rx, ry), px(0.), false, true, point(cx - rx, cy));
            path.arc_to(point(rx, ry), px(0.), false, true, point(cx + rx, cy));
            path.move_to(point(cx, cy - 8.0));
            path.line_to(point(cx, cy + 8.0));
            path.move_to(point(cx - 3.0, cy - 5.0));
            path.line_to(point(cx, cy - 8.0));
            path.line_to(point(cx + 3.0, cy - 5.0));
            path.move_to(point(cx - 3.0, cy + 5.0));
            path.line_to(point(cx, cy + 8.0));
            path.line_to(point(cx + 3.0, cy + 5.0));
        }
        VisualTool::Scale => {
            // A frame with a diagonal scale arrow.
            path.move_to(point(cx - 7.0, cy - 7.0));
            path.line_to(point(cx + 6.0, cy - 7.0));
            path.line_to(point(cx + 6.0, cy + 6.0));
            path.line_to(point(cx - 7.0, cy + 6.0));
            path.close();
            path.move_to(point(cx - 4.0, cy + 4.0));
            path.line_to(point(cx + 4.0, cy - 4.0));
            path.move_to(point(cx + 4.0, cy - 4.0));
            path.line_to(point(cx + 1.0, cy - 4.0));
            path.move_to(point(cx + 4.0, cy - 4.0));
            path.line_to(point(cx + 4.0, cy - 1.0));
            path.move_to(point(cx - 4.0, cy + 4.0));
            path.line_to(point(cx - 1.0, cy + 4.0));
            path.move_to(point(cx - 4.0, cy + 4.0));
            path.line_to(point(cx - 4.0, cy + 1.0));
        }
        VisualTool::Clip => {
            // A clip rectangle with corner handles.
            path.move_to(point(cx - 7.0, cy - 6.0));
            path.line_to(point(cx + 7.0, cy - 6.0));
            path.line_to(point(cx + 7.0, cy + 6.0));
            path.line_to(point(cx - 7.0, cy + 6.0));
            path.close();
        }
        VisualTool::ClipVector => {
            // A polygon with its control nodes.
            path.move_to(point(cx - 7.0, cy - 2.0));
            path.line_to(point(cx - 1.0, cy - 7.0));
            path.line_to(point(cx + 7.0, cy - 3.0));
            path.line_to(point(cx + 4.0, cy + 7.0));
            path.line_to(point(cx - 5.0, cy + 5.0));
            path.close();
        }
        VisualTool::Draw => {
            // A pen nib drawing a curve.
            path.move_to(point(cx - 8.0, cy + 5.0));
            path.line_to(point(cx - 3.0, cy - 6.0));
            path.line_to(point(cx + 6.0, cy - 5.0));
            path.line_to(point(cx + 8.0, cy + 3.0));
            path.close();
            path.move_to(point(cx - 3.0, cy - 6.0));
            path.line_to(point(cx + 2.0, cy + 1.0));
            path.move_to(point(cx - 7.0, cy + 8.0));
            path.line_to(point(cx - 1.0, cy + 2.0));
        }
        VisualTool::OcrCrop => {
            // A dashed crop frame with text lines inside.
            path.move_to(point(cx - 8.0, cy - 6.0));
            path.line_to(point(cx + 8.0, cy - 6.0));
            path.line_to(point(cx + 8.0, cy + 6.0));
            path.line_to(point(cx - 8.0, cy + 6.0));
            path.close();
            path.move_to(point(cx - 5.0, cy - 2.0));
            path.line_to(point(cx + 5.0, cy - 2.0));
            path.move_to(point(cx - 5.0, cy + 1.5));
            path.line_to(point(cx + 3.0, cy + 1.5));
        }
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
    if matches!(tool, VisualTool::Clip | VisualTool::ClipVector) {
        let nodes: &[(f32, f32)] = if tool == VisualTool::Clip {
            &[(-7.0, -6.0), (7.0, -6.0), (-7.0, 6.0), (7.0, 6.0)]
        } else {
            &[
                (-7.0, -2.0),
                (-1.0, -7.0),
                (7.0, -3.0),
                (4.0, 7.0),
                (-5.0, 5.0),
            ]
        };
        for (dx, dy) in nodes {
            window.paint_quad(fill(
                Bounds {
                    origin: point(cx + dx - 1.5, cy + dy - 1.5),
                    size: Size {
                        width: px(3.),
                        height: px(3.),
                    },
                },
                color,
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::video_layout::{MIN_VIDEO_PANE_W, VIDEO_ZOOM_LEVELS};
    use super::*;

    fn view(width: f32, height: f32) -> Size<Pixels> {
        Size {
            width: px(width),
            height: px(height),
        }
    }

    #[test]
    fn hd_video_in_small_window_quarters_the_zoom() {
        assert_eq!(
            initial_display_size(view(1280., 820.), (1920, 1080)),
            Some((480., 270.))
        );
    }

    #[test]
    fn hd_video_in_hd_window_halves_the_zoom() {
        assert_eq!(
            initial_display_size(view(1920., 1080.), (1920, 1080)),
            Some((960., 540.))
        );
    }

    #[test]
    fn small_video_keeps_its_native_size() {
        assert_eq!(
            initial_display_size(view(1280., 820.), (640, 480)),
            Some((640., 480.))
        );
    }

    #[test]
    fn missing_source_size_has_no_display_size() {
        assert_eq!(initial_display_size(view(1280., 820.), (0, 0)), None);
    }

    #[test]
    fn zoom_levels_match_aegisub() {
        assert_eq!(zoom_at(0), 0.125);
        assert_eq!(zoom_at(7), 1.0);
        assert_eq!(zoom_at(23), 3.0);
        assert_eq!(zoom_at(99), 3.0);

        assert_eq!(zoom_index(0.25), 1);
        assert_eq!(zoom_index(1.0), 7);
        assert_eq!(zoom_index(3.0), 23);
        assert_eq!(zoom_index(4.0), 23);

        assert_eq!(zoomed_size((1920, 816), 0.5), Some((960., 408.)));
        assert_eq!(zoomed_size((0, 0), 0.5), None);

        assert_eq!(zoom_labels().len(), VIDEO_ZOOM_LEVELS);
        assert_eq!(zoom_labels()[0], "12.5%");
        assert_eq!(zoom_labels()[23], "300%");
    }

    #[test]
    fn the_pane_stays_wide_enough_for_the_transport_controls() {
        // A quarter-sized video still leaves room for the zoom selector.
        let layout = VideoPaneLayout::new(view(1280., 820.), Some((480., 204.)));
        assert_eq!(layout.pane_w, MIN_VIDEO_PANE_W);

        // The pane follows the video once it is wider than that minimum.
        let layout = VideoPaneLayout::new(view(1280., 820.), Some((960., 408.)));
        assert_eq!(layout.pane_w, 1000.);

        // Oversized videos keep their fixed size while the pane column caps so the
        // cue editor keeps its minimum width (MIN_CUE_EDITOR_W).
        let layout = VideoPaneLayout::new(view(900., 560.), Some((1920., 816.)));
        assert_eq!(layout.video, (1920., 816.));
        assert_eq!(layout.pane_w, 900.);
    }

    #[test]
    fn table_takes_the_space_below_the_video_and_controls() {
        let layout = VideoPaneLayout::new(view(1280., 820.), Some((960., 410.)));
        // 820 - (32 + 30 + 25) - 410 - (10 + 32) = 281
        assert_eq!(layout.table_h, 281.);
        assert_eq!(layout.visible_video_h, 410.);

        // Tall fixed videos shrink the table down to 0 first, then clip vertically
        // while keeping the fixed video dimensions untouched.
        let clipped = VideoPaneLayout::new(view(1280., 820.), Some((1920., 1080.)));
        assert_eq!(clipped.video, (1920., 1080.));
        assert_eq!(clipped.table_h, 0.);
        // 820 - (32 + 30 + 25) - (10 + 32) = 691
        assert_eq!(clipped.visible_video_h, 691.);
    }

    #[test]
    fn vector_mask_path_has_a_hole() {
        let outer = [
            Point {
                x: px(0.),
                y: px(0.),
            },
            Point {
                x: px(100.),
                y: px(0.),
            },
            Point {
                x: px(100.),
                y: px(100.),
            },
            Point {
                x: px(0.),
                y: px(100.),
            },
        ];
        let inner = [
            Point {
                x: px(25.),
                y: px(25.),
            },
            Point {
                x: px(75.),
                y: px(25.),
            },
            Point {
                x: px(50.),
                y: px(75.),
            },
        ];
        let mut path = gpui_kit::PathBuilder::fill();
        path.add_polygon(&outer, true);
        path.add_polygon(&inner, true);
        let path = path.build().unwrap();
        let mut area = 0.0;
        for triangle in path.vertices.chunks(3) {
            if let [a, b, c] = triangle {
                let (a, b, c) = (
                    (f32::from(a.xy_position.x), f32::from(a.xy_position.y)),
                    (f32::from(b.xy_position.x), f32::from(b.xy_position.y)),
                    (f32::from(c.xy_position.x), f32::from(c.xy_position.y)),
                );
                area += ((b.0 - a.0) * (c.1 - a.1) - (c.0 - a.0) * (b.1 - a.1)).abs() / 2.0;
            }
        }
        assert!(
            area < 10_000.0 - 500.0,
            "the inner polygon was filled instead of cut out (area {area})"
        );
    }

    #[test]
    fn display_relative_lines_are_visible_through_their_end() {
        let cue = Cue {
            id: 1,
            start_ms: 1_000,
            end_ms: 2_000,
            text: String::new(),
            translation: String::new(),
            style: String::new(),
            prefix: String::new(),
            ass: None,
        };
        assert!(!is_displayed(&cue, 999));
        assert!(is_displayed(&cue, 1_000));
        assert!(is_displayed(&cue, 2_000));
        assert!(!is_displayed(&cue, 2_001));
    }

    fn test_stamp(active_cue: Option<usize>, hover_reset_gen: u64) -> VisualOverlayStamp {
        VisualOverlayStamp {
            script_gen: 1,
            active_cue,
            anchor_id: None,
            selected_count: 0,
            display_bits: (960.0_f32.to_bits(), 540.0_f32.to_bits()),
            play_res: (1920, 1080),
            tool: VisualTool::Cross,
            vector_mode: VectorMode::default(),
            follow_ms: None,
            hover_reset_gen,
        }
    }

    fn test_scene(lines_count: usize, interaction_active: bool) -> VisualOverlayScene {
        let lines = (0..lines_count)
            .map(|i| VisualLine {
                cue_id: i as u64 + 1,
                start: visual_tool::Point::new(10.0, 20.0),
                end: None,
                origin: None,
            })
            .collect();
        VisualOverlayScene {
            display: (960.0, 540.0),
            lines: Arc::new(lines),
            interaction_active,
            ..VisualOverlayScene::default()
        }
    }

    #[test]
    fn scene_sync_preserves_live_hover_across_cue_boundary() {
        let live = visual_tool::Point::new(120.0, 80.0);
        let mut state = VisualOverlayState {
            hover: OverlayHover {
                point: Some(live),
                shift: true,
                reset_gen: 0,
            },
            stamp: Some(test_stamp(Some(0), 0)),
            scene: test_scene(1, false),
        };

        // Crossing a cue boundary updates the scene while `Editor::visual_hover` is `None`.
        let next_scene = test_scene(0, false);
        let changed = state.apply_sync(
            test_stamp(Some(1), 0),
            next_scene.clone(),
            OverlayHover {
                point: None,
                shift: false,
                reset_gen: 0,
            },
            false,
            false,
        );

        assert!(changed);
        assert_eq!(state.scene, next_scene);
        assert_eq!(state.hover.point, Some(live));
        assert!(state.hover.shift);
    }

    #[test]
    fn scene_sync_clears_hover_when_reset_gen_advances() {
        let live = visual_tool::Point::new(120.0, 80.0);
        let scene = test_scene(1, false);
        let mut state = VisualOverlayState {
            hover: OverlayHover {
                point: Some(live),
                shift: true,
                reset_gen: 0,
            },
            stamp: Some(test_stamp(Some(0), 0)),
            scene: scene.clone(),
        };

        let changed = state.apply_sync(
            test_stamp(Some(0), 1),
            scene,
            OverlayHover {
                point: None,
                shift: false,
                reset_gen: 1,
            },
            false,
            false,
        );

        assert!(changed);
        assert_eq!(state.hover.point, None);
        assert!(!state.hover.shift);
        assert_eq!(state.hover.reset_gen, 1);
    }

    #[test]
    fn scene_sync_streams_hover_during_interaction_and_keeps_vector_hover() {
        let live = visual_tool::Point::new(120.0, 80.0);
        let dragged = visual_tool::Point::new(240.0, 160.0);
        let mut state = VisualOverlayState {
            hover: OverlayHover {
                point: Some(live),
                shift: false,
                reset_gen: 0,
            },
            stamp: Some(test_stamp(Some(0), 0)),
            scene: test_scene(1, true),
        };

        let changed = state.apply_sync(
            test_stamp(Some(0), 0),
            test_scene(1, true),
            OverlayHover {
                point: Some(dragged),
                shift: true,
                reset_gen: 0,
            },
            true,
            false,
        );
        assert!(changed);
        assert_eq!(state.hover.point, Some(dragged));
        assert!(state.hover.shift);

        // Hover-dependent vector mode without an `Editor`-side hover must not wipe `overlay.hover`.
        let changed = state.apply_sync(
            test_stamp(Some(1), 0),
            test_scene(0, false),
            OverlayHover {
                point: None,
                shift: false,
                reset_gen: 0,
            },
            false,
            true,
        );
        assert!(changed);
        assert_eq!(state.hover.point, Some(dragged));
        assert!(state.hover.shift);
    }
}
