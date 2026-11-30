//! The transport controls under the video.

use gpui_kit::{
    AnyElement, App, Bounds, ClickEvent, Context, Entity, FontWeight, MouseButton, MouseDownEvent,
    PathBuilder, Pixels, Point, Render, Rgba, ScrollEvent, Size, WeakEntity, Window, canvas, div,
    fill, prelude::*, px, rgb,
};
use parking_lot::Mutex;
use std::sync::Arc;

use crate::{actions::*, theme::*, trace::trace, ui::DropdownChanged};

use super::{Editor, video_pane};
use crate::editor::playhead::{Playhead, PlayheadState};

/// The icon painted inside a transport button.
#[derive(Clone, Copy, Debug)]
enum Glyph {
    Play,
    Pause,
    PlayLine,
    StepBack,
    StepForward,
    StepBack10,
    StepForward10,
    SetStart,
    SetEnd,
    Speaker,
    SpeakerMuted,
}

/// Edge length of a transport button, in logical pixels. The bar's 41 px height
/// leaves room for these plus a little breathing space above and below.
const TRANSPORT_BUTTON: f32 = 22.;

/// Cached values last pushed to (or emitted by) `Editor::video_zoom_dropdown`,
/// kept on `Editor` so `Editor::render` never calls `dropdown.read(cx)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::editor) struct VideoZoomDropdownState {
    pub selected: Option<usize>,
    pub enabled: bool,
    pub menu_above: bool,
}

impl Default for VideoZoomDropdownState {
    fn default() -> Self {
        Self {
            selected: None,
            enabled: true,
            menu_above: false,
        }
    }
}

impl VideoZoomDropdownState {
    fn with_user_selection(self, selected: Option<usize>) -> Self {
        Self { selected, ..self }
    }

    fn sync_target(self, next: Self) -> Option<Self> {
        (self != next).then_some(next)
    }
}

impl Editor {
    pub(in crate::editor) fn current_ms(&self) -> u64 {
        self.player
            .as_ref()
            .map_or(0, |player| (player.position_us().max(0) / 1000) as u64)
    }

    /// Builds a `PlayheadState` combining the current clock fields with the
    /// editor's selection, active cue and audio state.
    pub(in crate::editor) fn build_playhead_state(
        &self,
        mut base: PlayheadState,
        active_index: Option<usize>,
    ) -> PlayheadState {
        base.has_video = self.player.is_some();
        base.anchor_range_ms = self.anchor_cue().map(|cue| (cue.start_ms, cue.end_ms));
        base.active_range_ms = active_index
            .and_then(|index| self.cues.get(index))
            .map(|cue| (cue.start_ms, cue.end_ms));
        base.volume_pct = (self.volume * 100.0).round() as u32;
        base.muted = self.muted;
        base
    }

    /// Synchronizes `self.playhead` after an editor-side change (selection,
    /// cue timings, volume/mute or opening a video).
    pub(in crate::editor) fn sync_playhead(&self, cx: &mut Context<Self>) {
        let base = match &self.player {
            Some(player) => PlayheadState::of_player(player),
            None => PlayheadState::default(),
        };
        let active_index = self.last_active_cue.get();
        let next = self.build_playhead_state(base, active_index);
        if self.last_playhead_state.get() != next {
            self.last_playhead_state.set(next);
            self.playhead.update(cx, |playhead, cx| {
                playhead.set(next, cx);
            });
        }
    }

    /// The video zoom, derived from the pane size and the source's size.
    fn video_zoom(&self) -> Option<f32> {
        let (source_w, _) = self.player.as_ref()?.video_size();
        let (display_w, _) = self.video_display_size?;
        (source_w > 0).then_some(display_w / source_w as f32)
    }

    /// Applies a zoom choice from the transport dropdown.
    pub(in crate::editor) fn on_video_zoom_changed(
        &mut self,
        change: &DropdownChanged,
        cx: &mut Context<Self>,
    ) {
        self.last_video_zoom_state.set(
            self.last_video_zoom_state
                .get()
                .with_user_selection(change.selected),
        );
        let Some(index) = change.selected else {
            return;
        };
        self.set_video_zoom(video_pane::zoom_at(index), cx);
    }

    /// Scrolling over the zoom selector steps it like Aegisub's wheel.
    pub(in crate::editor) fn step_video_zoom(&mut self, steps: f32, cx: &mut Context<Self>) {
        // The open list scrolls itself; its wheel must not also zoom.
        if self.video_zoom_dropdown.read(cx).is_open() {
            return;
        }
        let Some(zoom) = self.video_zoom() else {
            return;
        };
        let index = video_pane::zoom_index(zoom + steps * video_pane::VIDEO_ZOOM_STEP);
        self.set_video_zoom(video_pane::zoom_at(index), cx);
    }

    fn set_video_zoom(&mut self, zoom: f32, cx: &mut Context<Self>) {
        let Some((width, height)) = self.player.as_ref().map(|player| player.video_size()) else {
            return;
        };
        let Some(size) = video_pane::zoomed_size((width, height), zoom) else {
            return;
        };
        self.video_display_size = Some(size);
        self.vector_shape = None;
        // The readout was recorded against the old pane size.
        self.clear_visual_hover();
        trace!("video zoom: {}%", zoom * 100.0);
        cx.notify();
    }

    /// Keeps the zoom selector in step with the current video and pane size.
    pub(in crate::editor) fn sync_video_zoom_dropdown(
        &mut self,
        menu_above: bool,
        cx: &mut Context<Self>,
    ) {
        let selected = self.video_zoom().map(video_pane::zoom_index);
        let enabled = self.player.as_ref().is_some_and(|player| {
            let (width, height) = player.video_size();
            width > 0 && height > 0
        });
        let next = VideoZoomDropdownState {
            selected,
            enabled,
            menu_above,
        };
        if let Some(next) = self.last_video_zoom_state.get().sync_target(next) {
            self.last_video_zoom_state.set(next);
            self.video_zoom_dropdown.update(cx, |dropdown, cx| {
                dropdown.set_selected(next.selected, cx);
                dropdown.set_enabled(next.enabled, cx);
                dropdown.set_menu_above(next.menu_above, cx);
            });
        }
    }
}

/// The transport controls and global timeline. Its render reads only the
/// playback clock, so editor notifications never rebuild this view.
pub(crate) struct PlaybackControlsView {
    editor: WeakEntity<Editor>,
    playhead: Entity<Playhead>,
    zoom: Entity<crate::ui::Dropdown>,
    global_bounds: Arc<Mutex<Bounds<Pixels>>>,
}

impl PlaybackControlsView {
    pub(in crate::editor) fn new(
        editor: WeakEntity<Editor>,
        playhead: Entity<Playhead>,
        zoom: Entity<crate::ui::Dropdown>,
        global_bounds: Arc<Mutex<Bounds<Pixels>>>,
    ) -> Self {
        Self {
            editor,
            playhead,
            zoom,
            global_bounds,
        }
    }

    fn global_timeline(&self, head: PlayheadState, cx: &mut Context<Self>) -> AnyElement {
        let click_bounds = self.global_bounds.clone();
        let canvas_bounds = self.global_bounds.clone();
        let editor = self.editor.clone();
        let (current_frame, total_frames) = (head.frame, head.frame_count);

        div()
            .id("global-timeline")
            .h(px(GLOBAL_H))
            .w_full()
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |_, event: &MouseDownEvent, _window, cx| {
                    let bounds = *click_bounds.lock();
                    if bounds.size.width > px(0.) {
                        let offset = f32::from(event.position.x - bounds.origin.x);
                        let ratio = (offset / f32::from(bounds.size.width)).clamp(0.0, 1.0);
                        let _ = editor.update(cx, |editor, cx| {
                            if let Some(player) = &editor.player {
                                let total = player.frame_count();
                                if total > 0 {
                                    let target = (ratio * (total - 1) as f32).round() as usize;
                                    trace!("seek: timeline frame {target}");
                                    editor.play_until_ms = None;
                                    player.seek_to_frame(target);
                                }
                            }
                            cx.notify();
                        });
                    }
                }),
            )
            .child(
                canvas(
                    move |bounds, _window, _cx| {
                        *canvas_bounds.lock() = bounds;
                        bounds
                    },
                    move |bounds, _prepaint, window, _cx| {
                        window.paint_quad(fill(bounds, rgb(0x14161b)));
                        if total_frames == 0 {
                            return;
                        }
                        let ratio = (current_frame as f32 / total_frames as f32).clamp(0.0, 1.0);
                        let played_width = bounds.size.width * ratio;
                        window.paint_quad(fill(
                            Bounds {
                                origin: bounds.origin,
                                size: Size {
                                    width: played_width,
                                    height: bounds.size.height,
                                },
                            },
                            rgb(0x2563eb),
                        ));

                        let thumb_x =
                            (bounds.origin.x + played_width - px(1.5)).max(bounds.origin.x);
                        window.paint_quad(fill(
                            Bounds {
                                origin: Point {
                                    x: thumb_x,
                                    y: bounds.origin.y,
                                },
                                size: Size {
                                    width: px(3.),
                                    height: bounds.size.height,
                                },
                            },
                            rgb(0xffffff),
                        ));
                    },
                )
                .size_full(),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn transport(
        &self,
        head: PlayheadState,
        has_video: bool,
        can_play_line: bool,
        can_set_time: bool,
        offsets: Option<(i64, i64)>,
        volume: f32,
        muted: bool,
        zoom: Entity<crate::ui::Dropdown>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_playing = has_video && !head.paused;
        let time = format_clock(head.position_ms);
        let frame = head.frame;

        let toggle = self.editor.clone();
        let play_line = self.editor.clone();
        let back10 = self.editor.clone();
        let back = self.editor.clone();
        let forward = self.editor.clone();
        let forward10 = self.editor.clone();
        let set_start = self.editor.clone();
        let set_end = self.editor.clone();
        let mute = self.editor.clone();
        let volume_scroll = self.editor.clone();

        div()
            .h(px(TRANSPORT_H))
            .flex_none()
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .bg(rgb(PANEL))
            .border_t_1()
            .border_color(rgb(BORDER))
            .overflow_hidden()
            .child(icon_button(
                "transport-play",
                if is_playing {
                    Glyph::Pause
                } else {
                    Glyph::Play
                },
                has_video,
                true,
                is_playing,
                cx.listener(move |_, _, window, cx| {
                    let _ = toggle.update(cx, |editor, cx| {
                        editor.on_toggle_play(&TogglePlay, window, cx)
                    });
                }),
            ))
            .child(icon_button(
                "transport-play-line",
                Glyph::PlayLine,
                can_play_line,
                false,
                false,
                cx.listener(move |_, _, window, cx| {
                    let _ = play_line.update(cx, |editor, cx| {
                        editor.on_play_current_line(&PlayCurrentLine, window, cx)
                    });
                }),
            ))
            .child(divider())
            .child(icon_button(
                "transport-back-10",
                Glyph::StepBack10,
                has_video,
                false,
                false,
                cx.listener(move |_, _, window, cx| {
                    let _ = back10.update(cx, |editor, cx| {
                        editor.on_step_back10(&StepBack10, window, cx)
                    });
                }),
            ))
            .child(icon_button(
                "transport-back",
                Glyph::StepBack,
                has_video,
                false,
                false,
                cx.listener(move |_, _, window, cx| {
                    let _ =
                        back.update(cx, |editor, cx| editor.on_step_back(&StepBack, window, cx));
                }),
            ))
            .child(icon_button(
                "transport-forward",
                Glyph::StepForward,
                has_video,
                false,
                false,
                cx.listener(move |_, _, window, cx| {
                    let _ = forward.update(cx, |editor, cx| {
                        editor.on_step_forward(&StepForward, window, cx)
                    });
                }),
            ))
            .child(icon_button(
                "transport-forward-10",
                Glyph::StepForward10,
                has_video,
                false,
                false,
                cx.listener(move |_, _, window, cx| {
                    let _ = forward10.update(cx, |editor, cx| {
                        editor.on_step_forward10(&StepForward10, window, cx)
                    });
                }),
            ))
            .child(divider())
            .child(icon_button(
                "transport-set-start",
                Glyph::SetStart,
                can_set_time,
                false,
                false,
                cx.listener(move |_, _, window, cx| {
                    let _ = set_start.update(cx, |editor, cx| {
                        editor.on_set_start_time(&SetStartTime, window, cx)
                    });
                }),
            ))
            .child(icon_button(
                "transport-set-end",
                Glyph::SetEnd,
                can_set_time,
                false,
                false,
                cx.listener(move |_, _, window, cx| {
                    let _ = set_end.update(cx, |editor, cx| {
                        editor.on_set_end_time(&SetEndTime, window, cx)
                    });
                }),
            ))
            .child(
                div()
                    .ml_3()
                    .flex_none()
                    .flex()
                    .items_baseline()
                    .gap_2()
                    .child(
                        div()
                            .font_family(TAG_FONT)
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(if has_video { TEXT } else { TEXT_DIM }))
                            .child(time),
                    )
                    .child(divider())
                    .child(frame_value(frame, has_video))
                    .child(divider())
                    .child(
                        div()
                            .ml_1()
                            .flex()
                            .items_baseline()
                            .gap_3()
                            .child(offset_value(offsets.map(|(start, _)| start)))
                            .child(offset_value(offsets.map(|(_, end)| end))),
                    ),
            )
            .child(
                div()
                    .ml_auto()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(divider())
                    .child(volume_control(
                        has_video,
                        volume,
                        muted,
                        cx.listener(move |_, _, _, cx| {
                            let _ = mute.update(cx, |editor, cx| editor.toggle_mute(cx));
                        }),
                        cx.listener(move |_, event: &ScrollEvent, _, cx| {
                            let _ = volume_scroll
                                .update(cx, |editor, cx| editor.adjust_volume(event, cx));
                        }),
                    ))
                    .child(divider())
                    .child(div().w(px(80.)).flex_none().child(zoom)),
            )
            .into_any_element()
    }
}

impl Render for PlaybackControlsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _bench = crate::bench::timer(crate::bench::Stat::PlaybackControlsRenderTime);
        crate::bench::count(crate::bench::Stat::PlaybackControlsRender);

        let head = self.playhead.read(cx).state();
        let has_video = head.has_video;
        let can_play_line =
            has_video && (head.active_range_ms.is_some() || head.anchor_range_ms.is_some());
        let can_set_time = has_video && head.anchor_range_ms.is_some();
        let offsets = head
            .anchor_range_ms
            .or(head.active_range_ms)
            .map(|(start, end)| {
                let now = head.position_ms as i64;
                (now - start as i64, end as i64 - now)
            });
        let volume = head.volume_pct as f32 / 100.0;
        let muted = head.muted;
        let zoom = self.zoom.clone();

        div()
            .w_full()
            .flex_none()
            .child(self.global_timeline(head, cx))
            .child(self.transport(
                head,
                has_video,
                can_play_line,
                can_set_time,
                offsets,
                volume,
                muted,
                zoom,
                cx,
            ))
    }
}

fn frame_value(frame: usize, enabled: bool) -> impl IntoElement {
    div()
        .font_family(TAG_FONT)
        .text_size(px(12.))
        .text_color(rgb(if enabled { TEXT } else { TEXT_DIM }))
        .child(frame.to_string())
}

/// A signed millisecond offset from the selected line's start or end.
fn offset_value(value: Option<i64>) -> impl IntoElement {
    let (text, color) = match value {
        Some(ms) => (format!("{ms:+}"), rgb(TEXT)),
        None => ("0".to_string(), rgb(TEXT_DIM)),
    };
    div()
        .flex()
        .items_baseline()
        .gap(px(2.))
        .whitespace_nowrap()
        .child(
            div()
                .font_family(TAG_FONT)
                .text_size(px(12.))
                .text_color(color)
                .child(text),
        )
        .child(
            div()
                .font_family(TAG_FONT)
                .text_size(px(9.))
                .text_color(rgb(TEXT_DIM))
                .child("ms"),
        )
}

/// A speaker cone with either sound waves or, when muted, a cross beside it.
fn speaker(window: &mut Window, cx: f32, cy: f32, muted: bool, color: Rgba) {
    let point = |x: f32, y: f32| Point { x: px(x), y: px(y) };
    let left = cx - 6.5;

    let mut body = PathBuilder::fill();
    body.move_to(point(left, cy - 2.5));
    body.line_to(point(left + 3.0, cy - 2.5));
    body.line_to(point(left + 7.0, cy - 6.0));
    body.line_to(point(left + 7.0, cy + 6.0));
    body.line_to(point(left + 3.0, cy + 2.5));
    body.line_to(point(left, cy + 2.5));
    body.close();
    if let Ok(path) = body.build() {
        window.paint_path(path, color);
    }

    if muted {
        let mut cross = PathBuilder::stroke(px(1.4));
        cross.move_to(point(cx + 1.5, cy - 3.0));
        cross.line_to(point(cx + 6.0, cy + 3.0));
        cross.move_to(point(cx + 6.0, cy - 3.0));
        cross.line_to(point(cx + 1.5, cy + 3.0));
        if let Ok(path) = cross.build() {
            window.paint_path(path, color);
        }
    } else {
        // Two arcs, drawn as short straight segments.
        for radius in [3.0_f32, 5.0] {
            let mut arc = PathBuilder::stroke(px(1.25));
            for step in 0..=8 {
                let angle = -0.9 + 1.8 * step as f32 / 8.0;
                let x = cx + 0.5 + radius * angle.cos();
                let y = cy + radius * angle.sin();
                if step == 0 {
                    arc.move_to(point(x, y));
                } else {
                    arc.line_to(point(x, y));
                }
            }
            if let Ok(path) = arc.build() {
                window.paint_path(path, color);
            }
        }
    }
}

/// The speaker glyph and its percentage. Click mutes; the wheel changes the
/// level in 2% steps. With no video it dims but keeps showing the level.
fn volume_control(
    enabled: bool,
    volume: f32,
    muted: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_scroll: impl Fn(&ScrollEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let glyph = if muted {
        Glyph::SpeakerMuted
    } else {
        Glyph::Speaker
    };
    let icon_color = rgb(if enabled && !muted { TEXT } else { TEXT_DIM });
    let text_color = if enabled && !muted { TEXT } else { TEXT_DIM };
    let percent = format!("{}%", (volume * 100.0).round() as u32);

    let mut control = div()
        .id("transport-volume")
        .h(px(24.))
        .flex_none()
        .flex()
        .items_center()
        .gap(px(4.))
        .px(px(4.))
        .rounded_sm()
        .when(enabled, |this| {
            this.cursor_pointer().hover(|style| style.bg(rgb(PANEL_HI)))
        })
        .when(!enabled, |this| this.opacity(0.35))
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| paint_glyph(glyph, bounds, window, icon_color),
            )
            .size(px(16.)),
        )
        .child(
            div()
                .font_family(TAG_FONT)
                .text_size(px(11.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(text_color))
                .child(percent),
        );

    if enabled {
        control = control.on_click(on_click).on_scroll(on_scroll);
    }
    control.into_any_element()
}

/// A 22 px icon button. The play/pause button is filled: accent while playing,
/// elevated while paused. `enabled == false` dims it and drops the handler.
fn icon_button(
    id: &'static str,
    glyph: Glyph,
    enabled: bool,
    primary: bool,
    playing: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let accent = primary && playing;
    let mut button = div()
        .id(id)
        .size(px(TRANSPORT_BUTTON))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_sm()
        .when(enabled && accent, |this| {
            this.bg(rgb(ACCENT)).hover(|style| style.bg(rgb(0x2563eb)))
        })
        .when(enabled && primary && !accent, |this| {
            this.bg(rgb(PANEL_HI))
                .hover(|style| style.bg(rgb(0x2f333c)))
        })
        .when(enabled && !primary, |this| {
            this.hover(|style| style.bg(rgb(PANEL_HI)))
        })
        .when(!enabled, |this| this.opacity(0.35))
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let color = if accent {
                        rgb(0xffffff)
                    } else if primary {
                        rgb(TEXT)
                    } else {
                        rgb(TEXT_DIM)
                    };
                    paint_glyph(glyph, bounds, window, color);
                },
            )
            .size_full(),
        );

    if enabled {
        button = button.cursor_pointer().on_click(on_click);
    }
    button.into_any_element()
}

fn divider() -> impl IntoElement {
    div()
        .w(px(1.))
        .h(px(16.))
        .flex_none()
        .mx_1()
        .bg(rgb(BORDER))
}

/// Paints transport glyphs with plain geometry, since the app has no icon set.
fn paint_glyph(glyph: Glyph, bounds: Bounds<Pixels>, window: &mut Window, color: Rgba) {
    let x = f32::from(bounds.origin.x);
    let y = f32::from(bounds.origin.y);
    let w = f32::from(bounds.size.width);
    let h = f32::from(bounds.size.height);
    let cx = x + w / 2.0;
    let cy = y + h / 2.0;

    match glyph {
        Glyph::Play => triangle(window, cx - 3.0, cy - 5.0, 9.0, 10.0, true, color),
        Glyph::Pause => {
            bar(window, cx - 4.5, cy - 5.0, 3.0, 10.0, color);
            bar(window, cx + 1.5, cy - 5.0, 3.0, 10.0, color);
        }
        Glyph::PlayLine => {
            triangle(window, cx - 5.5, cy - 5.0, 7.0, 10.0, true, color);
            bar(window, cx + 3.5, cy - 5.0, 2.0, 10.0, color);
        }
        Glyph::StepBack => {
            bar(window, cx - 6.5, cy - 5.0, 2.0, 10.0, color);
            triangle(window, cx - 3.5, cy - 5.0, 7.0, 10.0, false, color);
        }
        Glyph::StepForward => {
            bar(window, cx + 4.5, cy - 5.0, 2.0, 10.0, color);
            triangle(window, cx - 3.5, cy - 5.0, 7.0, 10.0, true, color);
        }
        Glyph::StepBack10 => {
            triangle(window, cx - 6.0, cy - 4.5, 6.0, 9.0, false, color);
            triangle(window, cx, cy - 4.5, 6.0, 9.0, false, color);
        }
        Glyph::StepForward10 => {
            triangle(window, cx - 6.0, cy - 4.5, 6.0, 9.0, true, color);
            triangle(window, cx, cy - 4.5, 6.0, 9.0, true, color);
        }
        Glyph::SetStart => {
            // Left square bracket.
            bar(window, cx - 4.0, cy - 5.0, 1.75, 10.0, color);
            bar(window, cx - 4.0, cy - 5.0, 6.0, 1.75, color);
            bar(window, cx - 4.0, cy + 3.25, 6.0, 1.75, color);
        }
        Glyph::SetEnd => {
            // Right square bracket.
            bar(window, cx + 2.25, cy - 5.0, 1.75, 10.0, color);
            bar(window, cx - 2.0, cy - 5.0, 6.0, 1.75, color);
            bar(window, cx - 2.0, cy + 3.25, 6.0, 1.75, color);
        }
        Glyph::Speaker => speaker(window, cx, cy, false, color),
        Glyph::SpeakerMuted => speaker(window, cx, cy, true, color),
    }
}

fn bar(window: &mut Window, x: f32, y: f32, w: f32, h: f32, color: Rgba) {
    window.paint_quad(fill(
        Bounds {
            origin: Point { x: px(x), y: px(y) },
            size: Size {
                width: px(w),
                height: px(h),
            },
        },
        color,
    ));
}

fn triangle(window: &mut Window, x: f32, y: f32, w: f32, h: f32, right: bool, color: Rgba) {
    let point = |x: f32, y: f32| Point { x: px(x), y: px(y) };
    let mut path = PathBuilder::fill();
    if right {
        path.move_to(point(x, y));
        path.line_to(point(x + w, y + h / 2.0));
        path.line_to(point(x, y + h));
    } else {
        path.move_to(point(x + w, y));
        path.line_to(point(x, y + h / 2.0));
        path.line_to(point(x + w, y + h));
    }
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

/// `H:MM:SS.mmm`, the video-player form (the table keeps the SRT comma style).
fn format_clock(ms: u64) -> String {
    let total_seconds = ms / 1000;
    let millis = ms % 1000;
    let seconds = total_seconds % 60;
    let minutes = (total_seconds / 60) % 60;
    let hours = total_seconds / 3600;
    format!("{hours}:{minutes:02}:{seconds:02}.{millis:03}")
}

#[cfg(test)]
mod tests {
    use super::VideoZoomDropdownState;

    #[test]
    fn video_zoom_dropdown_default_matches_dropdown_new() {
        let state = VideoZoomDropdownState::default();
        assert_eq!(state.selected, None);
        assert!(state.enabled);
        assert!(!state.menu_above);
    }

    #[test]
    fn video_zoom_dropdown_sync_target_skips_unchanged_and_tracks_user_selection() {
        let initial = VideoZoomDropdownState::default();
        let disabled = VideoZoomDropdownState {
            selected: None,
            enabled: false,
            menu_above: false,
        };
        let synced = initial.sync_target(disabled).expect("initial sync needed");
        assert_eq!(synced, disabled);
        assert_eq!(synced.sync_target(disabled), None);

        let active = VideoZoomDropdownState {
            selected: Some(3),
            enabled: true,
            menu_above: true,
        };
        let synced = synced.sync_target(active).expect("video open sync needed");
        assert_eq!(synced, active);

        let picked = synced.with_user_selection(Some(5));
        assert_eq!(
            picked.sync_target(VideoZoomDropdownState {
                selected: Some(5),
                ..active
            }),
            None
        );
        assert_eq!(
            picked.sync_target(VideoZoomDropdownState {
                selected: Some(4),
                ..active
            }),
            Some(VideoZoomDropdownState {
                selected: Some(4),
                ..active
            })
        );
    }
}
