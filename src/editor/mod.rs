//! The subtitle editor window. Playback and the subtitle table are implemented;
//! the timeline panel is still a static placeholder.
//!
//! `Editor` owns the playback state, the cue model and the root layout. The
//! rest of the window lives in sibling modules:
//!
//! - `commands`: action handlers and playback commands.
//! - `controls`: global timeline, transport bar and status bar.
//! - `panels`: placeholder toolbars and the timeline panel.
//! - `table`: the subtitle table.
//! - `titlebar`: custom title bar and menus.
//! - `video_pane`: fixed video size and the layout around it.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use anyhow::Context as _;

use gpui_kit::{
    Bounds, Context, FocusHandle, Focusable, IntoElement, Pixels, Render, SharedString, Window,
    deferred, div, prelude::*, px, rgb,
};
use gpui_video::VideoSurface;
use parking_lot::Mutex;

use crate::{
    ass,
    subtitles::{Cue, parse_srt},
    theme::*,
};

mod commands;
mod controls;
mod panels;
mod table;
mod titlebar;
mod video_pane;

pub struct Editor {
    pub(super) focus: FocusHandle,
    pub(super) player: Option<VideoSurface>,
    pub(super) status: SharedString,
    pub(super) cues: Vec<Cue>,
    pub(super) selected_ids: BTreeSet<u64>,
    pub(super) anchor_id: Option<u64>,
    open_menu: Option<usize>,
    video_display_size: Option<(f32, f32)>,
    play_ticker_gen: u64,
    global_bounds: Arc<Mutex<Bounds<Pixels>>>,
    video_path: Option<PathBuf>,
}

impl Focusable for Editor {
    fn focus_handle(&self, _: &gpui_kit::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Editor {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            player: None,
            status: "Press Ctrl+O to open a video".into(),
            cues: Vec::new(),
            selected_ids: BTreeSet::new(),
            anchor_id: None,
            open_menu: None,
            video_display_size: None,
            play_ticker_gen: 0,
            global_bounds: Arc::new(Mutex::new(Bounds::default())),
            video_path: None,
        }
    }

    pub fn open(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(player) = self.player.take() {
            player.close(window).ok();
        }
        self.video_display_size = None;
        match VideoSurface::open_paused(window, &path) {
            Ok(player) => {
                self.status = format!("Loaded: {}", path.display()).into();
                self.player = Some(player);
                self.video_path = Some(path.clone());
                self.start_ui_ticker(cx);

                // A new video starts without subtitles; a sibling file is loaded below.
                self.cues.clear();
                self.selected_ids.clear();
                self.anchor_id = None;

                for ext in ["srt", "ass", "ssa"] {
                    let sibling = path.with_extension(ext);
                    if sibling.is_file() {
                        self.open_subtitles(sibling, cx);
                        break;
                    }
                }
            }
            Err(error) => {
                self.status = format!("Error opening video: {error:#}").into();
                self.player = None;
                self.video_path = None;
            }
        }
        cx.notify();
    }

    /// Loads a subtitle file into the cue table, replacing the current cues only
    /// when the file parses.
    pub(super) fn open_subtitles(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        match load_subtitles(&path) {
            Ok(cues) => {
                self.cues = cues;
                self.selected_ids.clear();
                self.anchor_id = None;
                self.status =
                    format!("Subtitles: {} ({} cues)", path.display(), self.cues.len()).into();
            }
            Err(error) => {
                self.status = format!("Error opening subtitles: {error:#}").into();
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
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();

        // Size the video once, the first time it is shown; later window
        // resizes never change this size. This mirrors Aegisub's fixed-size
        // docked canvas: source resolution at the default zoom, reduced once
        // when the video is large relative to the window.
        if self.video_display_size.is_none()
            && let Some(player) = &self.player
        {
            self.video_display_size =
                video_pane::initial_display_size(viewport, player.video_size());
        }
        let layout = video_pane::VideoPaneLayout::new(viewport, self.video_display_size);

        let controls = div()
            .w_full()
            .flex_none()
            .child(self.global_timeline(cx))
            .child(self.transport(cx));
        // Native video surfaces are composited above GPUI's base content, so
        // the pinned controls have to be painted as a deferred overlay.
        let controls = if layout.pin_bar {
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
            .on_action(cx.listener(Self::on_open_subtitles))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .font_family(UI_FONT)
            .child(self.titlebar(window, cx))
            .child(panels::placeholder_toolbar(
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
                            .w(px(TOOLBAR_W + layout.video.0))
                            .h_full()
                            .flex_none()
                            .relative()
                            .flex()
                            .flex_col()
                            .overflow_hidden()
                            .child(video_pane::video_row(&layout, self.player.as_ref()))
                            .child(video_pane::bar_spacer(layout.pin_bar))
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
            .child(self.cue_table(layout.table_h, cx))
            .child(self.status_bar())
    }
}

fn load_subtitles(path: &Path) -> anyhow::Result<Vec<Cue>> {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match extension.as_str() {
        "srt" => {
            let bytes = std::fs::read(path)
                .with_context(|| format!("reading subtitle file {}", path.display()))?;
            Ok(parse_srt(&String::from_utf8_lossy(&bytes)))
        }
        "ass" | "ssa" => ass::from_file(path),
        other => anyhow::bail!("unsupported subtitle format: {other}"),
    }
}
