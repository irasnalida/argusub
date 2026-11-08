//! The subtitle editor window. Only playback is implemented for now; the
//! subtitle table and the timeline panel are static placeholders.

use std::{
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

use gpui::{
    AnyElement, Bounds, Context, FocusHandle, Focusable, IntoElement, MouseButton, MouseDownEvent,
    PathPromptOptions, Pixels, Point, Render, SharedString, Size, Window, canvas, deferred, div,
    fill, prelude::*, px, rgb,
};
use gpui_video::{CacheStats, VideoSurface, video};
use parking_lot::Mutex;

use crate::{actions::*, theme::*};

mod titlebar;

/// An empty horizontal toolbar strip: placeholder boxes stand in for buttons.
fn placeholder_toolbar(id: &'static str, widths: &[f32]) -> impl IntoElement {
    div()
        .id(id)
        .h(px(TOOLBAR_H))
        .w_full()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(6.))
        .px_2()
        .bg(rgb(PANEL))
        .border_b_1()
        .border_color(rgb(BORDER))
        .children(widths.iter().map(|&width| {
            div()
                .w(px(width))
                .h(px(18.))
                .flex_none()
                .rounded_sm()
                .bg(rgb(PANEL_HI))
                .border_1()
                .border_color(rgb(BORDER))
        }))
}

/// An empty vertical toolbar strip along the left side of the video.
fn placeholder_toolbar_vertical(id: &'static str, heights: &[f32]) -> impl IntoElement {
    div()
        .id(id)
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
        .children(heights.iter().map(|&height| {
            div()
                .w(px(24.))
                .h(px(height))
                .flex_none()
                .rounded_sm()
                .bg(rgb(PANEL_HI))
                .border_1()
                .border_color(rgb(BORDER))
        }))
}

pub struct Editor {
    pub(super) focus: FocusHandle,
    pub(super) player: Option<VideoSurface>,
    pub(super) status: SharedString,
    open_menu: Option<usize>,
    video_fixed_size: Option<(f32, f32)>,
    play_ticker_gen: u64,
    global_bounds: Arc<Mutex<Bounds<Pixels>>>,
    video_path: Option<PathBuf>,
}

impl Focusable for Editor {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Editor {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            player: None,
            status: "Press Ctrl+O to open a video".into(),
            open_menu: None,
            video_fixed_size: None,
            play_ticker_gen: 0,
            global_bounds: Arc::new(Mutex::new(Bounds::default())),
            video_path: None,
        }
    }

    pub fn open(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(player) = self.player.take() {
            player.close(window).ok();
        }
        self.video_fixed_size = None;
        match VideoSurface::open_paused(window, &path) {
            Ok(player) => {
                self.status = format!("Loaded: {}", path.display()).into();
                self.player = Some(player);
                self.video_path = Some(path);
                self.start_ui_ticker(cx);
            }
            Err(error) => {
                self.status = format!("Error opening video: {error:#}").into();
                self.player = None;
                self.video_path = None;
            }
        }
        cx.notify();
    }

    /// Re-renders a few times a second while a video is loaded, because the
    /// decoding session updates its state without notifying GPUI.
    fn start_ui_ticker(&mut self, cx: &mut Context<Self>) {
        self.play_ticker_gen = self.play_ticker_gen.wrapping_add(1);
        let generation = self.play_ticker_gen;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(33))
                    .await;
                let keep_going = this.update(cx, |this, cx| {
                    if this.play_ticker_gen != generation {
                        return false;
                    }
                    if this.player.is_some() {
                        cx.notify();
                    }
                    true
                });
                if !matches!(keep_going, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    fn window_title(&self) -> String {
        self.video_path
            .as_deref()
            .and_then(std::path::Path::file_name)
            .and_then(|name| name.to_str())
            .map(|name| format!("argusub — {name}"))
            .unwrap_or_else(|| "argusub".to_string())
    }

    fn current_ms(&self) -> u64 {
        self.player
            .as_ref()
            .map_or(0, |player| (player.position_us().max(0) / 1000) as u64)
    }

    fn timecode(&self) -> impl IntoElement {
        let (ms, current_frame, total_frames) = match &self.player {
            Some(player) => (self.current_ms(), player.current_frame(), player.frame_count()),
            None => (0, 0, 0),
        };
        div()
            .ml_3()
            .font_family("Consolas")
            .text_color(rgb(TEXT))
            .child(format!(
                "{}   frame {} / {}",
                format_ts(ms),
                if total_frames > 0 { current_frame } else { 0 },
                total_frames
            ))
    }

    /// Global overview bar (0 to 100% video progress).
    fn global_timeline(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (current_frame, total_frames) = match &self.player {
            Some(player) => (player.current_frame(), player.frame_count()),
            None => (0, 0),
        };
        let click_bounds = self.global_bounds.clone();
        let canvas_bounds = self.global_bounds.clone();

        div()
            .id("global-timeline")
            .h(px(GLOBAL_H))
            .w_full()
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _window, cx| {
                    let bounds = *click_bounds.lock();
                    if bounds.size.width > px(0.) {
                        let offset = f32::from(event.position.x - bounds.origin.x);
                        let ratio = (offset / f32::from(bounds.size.width)).clamp(0.0, 1.0);
                        if let Some(player) = &this.player {
                            let total = player.frame_count();
                            if total > 0 {
                                let target = (ratio * (total - 1) as f32).round() as usize;
                                player.seek_to_frame(target);
                            }
                        }
                        cx.notify();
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
                        let width = f32::from(bounds.size.width);
                        let ratio =
                            (current_frame as f32 / total_frames as f32).clamp(0.0, 1.0);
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

                        let thumb_x = (bounds.origin.x + played_width - px(1.5))
                            .max(bounds.origin.x);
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
                        let _ = width;
                    },
                )
                .size_full(),
            )
    }

    fn transport(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let is_playing = self.player.as_ref().is_some_and(|player| !player.paused());

        div()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .bg(rgb(PANEL))
            .border_t_1()
            .border_color(rgb(BORDER))
            .child(button(
                "open",
                "Open",
                cx.listener(|this, _, window, cx| this.on_open_file(&OpenFile, window, cx)),
            ))
            .child(button(
                "-10",
                "-10",
                cx.listener(|this, _, window, cx| this.on_step_back10(&StepBack10, window, cx)),
            ))
            .child(button(
                "<",
                "<",
                cx.listener(|this, _, window, cx| this.on_step_back(&StepBack, window, cx)),
            ))
            .child(button(
                "play",
                if is_playing { "Pause" } else { "Play" },
                cx.listener(|this, _, window, cx| this.on_toggle_play(&TogglePlay, window, cx)),
            ))
            .child(button(
                ">",
                ">",
                cx.listener(|this, _, window, cx| {
                    this.on_step_forward(&StepForward, window, cx)
                }),
            ))
            .child(button(
                "+10",
                "+10",
                cx.listener(|this, _, window, cx| {
                    this.on_step_forward10(&StepForward10, window, cx)
                }),
            ))
            .child(self.timecode())
    }

    fn status_bar(&self) -> impl IntoElement {
        let (is_playing, is_hw, src_size, scaled_size, stats, fps) = match &self.player {
            Some(player) => (
                !player.paused(),
                player.hardware_decoding(),
                player.video_size(),
                player.scaled_size(),
                player.cache_stats(),
                player.fps(),
            ),
            None => (false, false, (0, 0), (0, 0), CacheStats::default(), 0.0),
        };

        let (mode_label, mode_bg, mode_fg) = if is_playing {
            if is_hw {
                ("HW-D3D11", rgb(0x1e3a8a), rgb(0x93c5fd))
            } else {
                ("SW-PLAY", rgb(0x854d0e), rgb(0xfef08a))
            }
        } else {
            ("SW-CACHE", rgb(0x064e3b), rgb(0x6ee7b7))
        };

        let status = match &self.player {
            Some(player) => player.error().unwrap_or_else(|| self.status.to_string()),
            None => self.status.to_string(),
        };

        div()
            .h(px(STATUS_H))
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .px_3()
            .bg(rgb(0x14161b))
            .border_t_1()
            .border_color(rgb(BORDER))
            .text_xs()
            .font_family("Consolas")
            .child(
                div()
                    .text_color(rgb(TEXT_DIM))
                    .overflow_hidden()
                    .child(status),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .px(px(6.))
                            .py(px(2.))
                            .rounded_md()
                            .bg(mode_bg)
                            .text_color(mode_fg)
                            .child(mode_label),
                    )
                    .child(div().text_color(rgb(TEXT_DIM)).child(format!(
                        "{}x{} → {}x{}",
                        src_size.0, src_size.1, scaled_size.0, scaled_size.1
                    )))
                    .child(
                        div()
                            .text_color(rgb(TEXT_DIM))
                            .child(format!("{fps:.2} fps")),
                    )
                    .child(div().text_color(rgb(TEXT_DIM)).child(format!(
                        "Cache: {} fr ({:.0} MB)",
                        stats.frames,
                        stats.bytes as f64 / (1024.0 * 1024.0)
                    )))
                    .child(
                        div()
                            .text_color(rgb(TEXT_DIM))
                            .child(format!("{} thr", stats.threads)),
                    ),
            )
    }

    fn table_placeholder(&self, height: f32) -> impl IntoElement {
        div()
            .h(px(height))
            .min_h(px(0.))
            .w_full()
            .flex_none()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(rgb(PANEL))
            .border_t_1()
            .border_color(rgb(BORDER))
            .text_sm()
            .child(
                div()
                    .h(px(28.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_4()
                    .px_3()
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .text_color(rgb(TEXT_DIM))
                    .text_xs()
                    .child(cell(110., "Start"))
                    .child(cell(110., "End"))
                    .child(cell(120., "Style"))
                    .child(div().flex_1().child("Text")),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(rgb(TEXT_DIM))
                    .child("Subtitle table (placeholder)"),
            )
    }

    fn timeline_placeholder(&self) -> impl IntoElement {
        div()
            .w_full()
            .h(px(TIMELINE_PANEL_H))
            .flex_none()
            .flex()
            .flex_col()
            .bg(rgb(PANEL))
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(
                div()
                    .h(px(24.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .px_3()
                    .text_xs()
                    .text_color(rgb(TEXT_DIM))
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .child("Timeline"),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .text_color(rgb(TEXT_DIM))
                    .child("Waveform and subtitle blocks (placeholder)"),
            )
    }

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        if let Some(player) = &self.player {
            player.step_frames(delta);
            cx.notify();
        }
    }

    fn toggle_play(&mut self, cx: &mut Context<Self>) {
        if let Some(player) = &self.player {
            player.toggle_pause();
            cx.notify();
        }
    }

    pub(super) fn on_step_forward(
        &mut self,
        _: &StepForward,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.step(1, cx);
    }

    pub(super) fn on_step_back(&mut self, _: &StepBack, _: &mut Window, cx: &mut Context<Self>) {
        self.step(-1, cx);
    }

    pub(super) fn on_step_forward10(
        &mut self,
        _: &StepForward10,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.step(10, cx);
    }

    pub(super) fn on_step_back10(
        &mut self,
        _: &StepBack10,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.step(-10, cx);
    }

    pub(super) fn on_toggle_play(
        &mut self,
        _: &TogglePlay,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_play(cx);
    }

    pub(super) fn on_open_file(
        &mut self,
        _: &OpenFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let handle = window.window_handle();
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(path) = paths.into_iter().next()
            {
                let _ = handle.update(cx, |_, window, cx| {
                    let _ = this.update(cx, |editor, cx| editor.open(path, window, cx));
                });
            }
        })
        .detach();
    }
}

fn format_ts(ms: u64) -> String {
    let total_seconds = ms / 1000;
    let millis = ms % 1000;
    let seconds = total_seconds % 60;
    let minutes = (total_seconds / 60) % 60;
    let hours = total_seconds / 3600;
    format!("{hours:02}:{minutes:02}:{seconds:02}.{millis:03}")
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        // Room the video row can occupy inside the central area, in logical pixels.
        let avail_w = (f32::from(viewport.width) - SIDE_W - TOOLBAR_W).max(320.0);
        let avail_h = (f32::from(viewport.height)
            - TITLEBAR_H
            - TOOLBAR_H
            - TABLE_H
            - TRANSPORT_H
            - STATUS_H
            - GLOBAL_H)
            .max(180.0);

        if self.video_fixed_size.is_none()
            && let Some(player) = &self.player
        {
            let (video_w, video_h) = player.video_size();
            if video_w > 0 && video_h > 0 {
                // Fit once when the video opens; later window resizes never
                // change this size.
                let fit = (avail_w / video_w as f32)
                    .min(avail_h / video_h as f32)
                    .min(1.0);
                self.video_fixed_size =
                    Some((video_w as f32 * fit, video_h as f32 * fit));
            }
        }
        let video_size = self.video_fixed_size.unwrap_or((avail_w, avail_h));

        // The transport bar must stay visible. Prefer shrinking the table (down
        // to nothing) to keep the fixed-size video and the bar in the central
        // area; if even that is not enough, pin the bar to the bottom so it
        // draws over the video instead of disappearing.
        let bar_h = GLOBAL_H + TRANSPORT_H;
        let fixed_h = TITLEBAR_H + TOOLBAR_H + STATUS_H;
        let viewport_h = f32::from(viewport.height);
        let table_h = TABLE_H.min((viewport_h - fixed_h - video_size.1 - bar_h).max(0.0));
        let central_h = (viewport_h - fixed_h - table_h).max(0.0);
        let pin_bar = central_h < video_size.1 + bar_h;

        let video_element = self.player.as_ref().map(video);

        let mut video_box = div()
            .relative()
            .w(px(video_size.0))
            .h(px(video_size.1))
            .flex_none()
            .overflow_hidden()
            .bg(rgb(0x000000));
        if let Some(element) = video_element {
            video_box = video_box.child(element);
        } else {
            video_box = video_box.child(
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(rgb(TEXT_DIM))
                    .child("Open a video with Ctrl+O"),
            );
        }

        // The video keeps the size it had when it was opened, so it may be
        // larger than the pane. When the controls have to be pinned, the video
        // is taken out of the flex flow and clipped by the pane rather than
        // pushing the controls off the bottom.
        let mut video_row = div()
            .w_full()
            .h(px(video_size.1))
            .flex_none()
            .flex()
            .overflow_hidden()
            .child(placeholder_toolbar_vertical(
                "left-toolbar",
                &[24., 24., 24., 24., 24., 24., 24., 24.],
            ))
            .child(video_box);
        if pin_bar {
            video_row = video_row.absolute().top_0().left_0();
        }

        let spacer = if pin_bar {
            div().flex_1().min_h(px(0.))
        } else {
            div().flex_none().h(px(0.))
        };

        let controls = div()
            .w_full()
            .flex_none()
            .child(self.global_timeline(cx))
            .child(self.transport(cx));
        let controls: AnyElement = if pin_bar {
            // Native video surfaces are composited above GPUI's base content,
            // so the pinned controls have to be painted as a deferred overlay.
            deferred(controls).into_any_element()
        } else {
            controls.into_any_element()
        };

        div()
            .key_context("SubtitleEditor")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::on_step_forward))
            .on_action(cx.listener(Self::on_step_back))
            .on_action(cx.listener(Self::on_step_forward10))
            .on_action(cx.listener(Self::on_step_back10))
            .on_action(cx.listener(Self::on_toggle_play))
            .on_action(cx.listener(Self::on_open_file))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .font_family(UI_FONT)
            .child(self.titlebar(window, cx))
            .child(placeholder_toolbar(
                "top-toolbar",
                &[40., 36., 36., 52., 36., 36., 64., 80., 48., 48.],
            ))
            .child(
                div()
                    .w_full()
                    .flex_1()
                    .min_h(px(0.))
                    .flex()
                    .overflow_hidden()
                    .child(
                        div()
                            .w(px(TOOLBAR_W + video_size.0))
                            .h_full()
                            .flex_none()
                            .relative()
                            .flex()
                            .flex_col()
                            .overflow_hidden()
                            .child(video_row)
                            .child(spacer)
                            .child(controls),
                    )
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w(px(0.))
                            .h_full()
                            .flex()
                            .flex_col()
                            .overflow_hidden()
                            .border_l_1()
                            .border_color(rgb(BORDER))
                            .child(self.timeline_placeholder()),
                    ),
            )
            .child(self.table_placeholder(table_h))
            .child(self.status_bar())
    }
}
