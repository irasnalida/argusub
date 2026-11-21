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
    time::{Duration, Instant},
};

use anyhow::Context as _;

use gpui_kit::base::input::EditorState;
use gpui_kit::{
    Bounds, Context, Entity, FocusHandle, Focusable, IntoElement, Pixels, Render, RenderImage,
    SharedString, Subscription, Window, WindowHandle, deferred, div, prelude::*, px, rgb,
};
use gpui_video::VideoSurface;
use parking_lot::Mutex;

use crate::{
    ass::{
        self, AssRenderer, AssStyleSet, Rendered, ResampleSettings, rename_style_in_text, resample,
    },
    subtitles::{Cue, CueField, active_cue, parse_srt},
    theme::*,
    trace::trace,
    ui::{Dropdown, DropdownChanged},
};
use cue_toolbar::CueColorPopup;
use style_editor::StyleEditorWindow;
use style_manager::StyleManagerWindow;

use properties::PropertiesWindow;

mod commands;
mod controls;
mod cue_editor;
mod cue_toolbar;
mod panels;
mod properties;
mod style_editor;
mod style_manager;
mod table;
mod titlebar;
mod video_pane;

/// Which event set libass holds, mirroring Aegisub's single-frame state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum AssLoadState {
    /// The loaded track no longer matches the cue model.
    #[default]
    Stale,
    /// Only the events visible at this timestamp are loaded.
    VisibleAt(u64),
    /// Every event is loaded.
    Full,
}

/// The decoder state that decides whether the editor needs to redraw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PlaybackSnapshot {
    frame: usize,
    position_us: i64,
    paused: bool,
    ended: bool,
    video_size: (u32, u32),
    scaled_size: (u32, u32),
}

impl PlaybackSnapshot {
    fn of(player: &VideoSurface) -> Self {
        Self {
            frame: player.current_frame(),
            position_us: player.position_us(),
            paused: player.paused(),
            ended: player.ended(),
            video_size: player.video_size(),
            scaled_size: player.scaled_size(),
        }
    }
}

pub struct Editor {
    pub(super) focus: FocusHandle,
    pub(super) player: Option<VideoSurface>,
    pub(super) status: SharedString,
    pub(super) cues: Vec<Cue>,
    pub(super) selected_ids: BTreeSet<u64>,
    pub(super) anchor_id: Option<u64>,
    /// The cue text editor under the timeline.
    pub(super) cue_editor: Entity<EditorState>,
    /// Which cue text the editor shows.
    pub(super) cue_editor_field: CueField,
    /// Cue and field currently loaded into the editor.
    cue_editor_loaded: Option<(u64, CueField)>,
    _cue_editor_events: Subscription,
    open_menu: Option<usize>,
    /// The Resample Resolution dialog, while it is open.
    properties_window: Option<WindowHandle<PropertiesWindow>>,
    /// The modeless Style Manager, while it is open.
    style_manager_window: Option<WindowHandle<StyleManagerWindow>>,
    /// The Style Editor opened from the cue toolbar's Edit button.
    style_editor_window: Option<WindowHandle<StyleEditorWindow>>,
    /// The style catalog the manager last selected.
    style_catalog: String,
    /// The cue toolbar's style selector.
    pub(super) cue_style_dropdown: Entity<Dropdown>,
    /// The style names last handed to the selector, so it only rebuilds on changes.
    pub(super) cue_style_names: Vec<String>,
    /// The inline colour picker, while it is open.
    pub(super) cue_color_popup: Option<CueColorPopup>,
    /// A style change rewrote cue text; reload the cue editor on the next render.
    cue_editor_stale: bool,
    video_display_size: Option<(f32, f32)>,
    play_ticker_gen: u64,
    /// End of the line "play current line" is playing, in milliseconds. The UI
    /// ticker pauses once the clock passes it; any manual transport clears it.
    play_until_ms: Option<u64>,
    /// Whether the playhead has reached the requested line since arming the
    /// stop above, so a seek from beyond the line cannot trip it immediately.
    play_line_armed: bool,
    /// Output gain (0–1) and mute. Kept here rather than read from the surface
    /// so they survive opening another video.
    pub(super) volume: f32,
    pub(super) muted: bool,
    global_bounds: Arc<Mutex<Bounds<Pixels>>>,
    video_path: Option<PathBuf>,
    /// libass renderer for the loaded script. `!Send`, so it must stay on the UI thread.
    ass: Option<AssRenderer>,
    /// The bitmap currently drawn over the video, if any.
    overlay: Option<video_pane::AssOverlay>,
    /// The ASS script libass should draw; empty when there are no subtitles.
    ass_script: Arc<String>,
    /// Cached full generated script; dropped whenever the cues or the play
    /// resolution change.
    ass_full_text: Option<Arc<String>>,
    /// The visible-only script last published, for deduplicating reloads.
    ass_last_visible_text: Option<Arc<String>>,
    /// Timestamp of the last publish, for deduplicating reloads.
    ass_rendered_at: Option<u64>,
    /// Which event set `ass_script` currently holds.
    ass_load_state: AssLoadState,
    /// Bumped whenever `ass_script` is replaced.
    ass_script_gen: u64,
    /// Generation already handed to the renderer.
    ass_script_applied: u64,
    /// Whether `ass_script` was generated from `cues` (SRT) rather than loaded verbatim.
    ass_generated: bool,
    /// The header and event format used to regenerate `ass_script` after edits.
    ass_builder: Option<ass::AssScript>,
    /// Video size the generated script was built for; `(0, 0)` until the stream is parsed.
    ass_play_res: (u32, u32),
}

impl Focusable for Editor {
    fn focus_handle(&self, _: &gpui_kit::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Editor {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let cue_editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .line_number(false)
                .folding(false)
                .soft_wrap(true)
                .placeholder("Select a cue to edit")
        });
        cue_editor.update(cx, |state, cx| {
            state.set_editor_style(cue_editor::cue_editor_style());
            state.set_readonly(true, cx);
        });
        let _cue_editor_events = cx.subscribe(&cue_editor, Self::on_cue_editor_event);

        let cue_style_dropdown = cx.new(|cx| Dropdown::new(Arc::new(Vec::new()), None, cx));
        cx.subscribe(
            &cue_style_dropdown,
            |this, _, change: &DropdownChanged, cx| this.on_cue_style_changed(change, cx),
        )
        .detach();

        // Dialog windows clear their handle here when closed, so a later open
        // creates a fresh one instead of trying to activate a dead window.
        let weak = cx.weak_entity();
        cx.on_window_closed(move |cx, window_id| {
            let _ = weak.update(cx, |editor, cx| {
                if editor
                    .properties_window
                    .is_some_and(|handle| handle.window_id() == window_id)
                {
                    editor.properties_window = None;
                    cx.notify();
                }
                if editor
                    .style_manager_window
                    .is_some_and(|handle| handle.window_id() == window_id)
                {
                    editor.style_manager_window = None;
                    cx.notify();
                }
                if editor
                    .style_editor_window
                    .is_some_and(|handle| handle.window_id() == window_id)
                {
                    editor.style_editor_window = None;
                    cx.notify();
                }
            });
        })
        .detach();

        Self {
            focus: cx.focus_handle(),
            player: None,
            status: "Press Ctrl+O to open a video".into(),
            cues: Vec::new(),
            selected_ids: BTreeSet::new(),
            anchor_id: None,
            cue_editor,
            cue_editor_field: CueField::Source,
            cue_editor_loaded: None,
            _cue_editor_events,
            open_menu: None,
            properties_window: None,
            style_manager_window: None,
            style_editor_window: None,
            style_catalog: "Default".to_string(),
            cue_style_dropdown,
            cue_style_names: Vec::new(),
            cue_color_popup: None,
            cue_editor_stale: false,
            video_display_size: None,
            play_ticker_gen: 0,
            play_until_ms: None,
            play_line_armed: false,
            volume: 0.5,
            muted: false,
            global_bounds: Arc::new(Mutex::new(Bounds::default())),
            video_path: None,
            ass: None,
            overlay: None,
            ass_script: Arc::new(String::new()),
            ass_full_text: None,
            ass_last_visible_text: None,
            ass_rendered_at: None,
            ass_load_state: AssLoadState::Stale,
            ass_script_gen: 0,
            ass_script_applied: 0,
            ass_generated: false,
            ass_builder: None,
            ass_play_res: (0, 0),
        }
    }

    /// The cue the editor and the selection operations are anchored on.
    pub(super) fn anchor_cue(&self) -> Option<&Cue> {
        let id = self.anchor_id?;
        self.cues.iter().find(|cue| cue.id == id)
    }

    /// The cue "play current line" acts on: the line under the playhead, else
    /// the selected (anchor) cue.
    pub(super) fn play_line_cue(&self) -> Option<&Cue> {
        active_cue(&self.cues, self.current_ms())
            .and_then(|index| self.cues.get(index))
            .or_else(|| self.anchor_cue())
    }

    pub fn open(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        // Reusing the composition surface avoids `remove_surface`, which fails on
        // systems whose DirectComposition visuals do not implement
        // `IDCompositionVisual3` and leaves the previous video on screen.
        let opened = match &self.player {
            Some(player) => player.reopen(&path, false),
            None => VideoSurface::open_paused(window, &path),
        };
        match opened {
            Ok(player) => {
                // Fresh playback state: restore the level carried across videos.
                player.set_volume(self.volume);
                player.set_muted(self.muted);
                // Replaces (and so stops) the previous player, if any.
                self.player = Some(player);
                self.status = format!("Loaded: {}", path.display()).into();
                trace!("open video: {}", path.display());
                self.video_path = Some(path.clone());
                self.video_display_size = None;
                self.play_until_ms = None;
                // Drop the old subtitle overlay; a sibling file may load a new one below.
                self.ass = None;
                self.ass_script = Arc::new(String::new());
                self.ass_script_gen = self.ass_script_gen.wrapping_add(1);
                self.ass_generated = false;
                self.ass_builder = None;
                self.ass_play_res = (0, 0);
                self.ass_full_text = None;
                self.ass_last_visible_text = None;
                self.ass_rendered_at = None;
                self.ass_load_state = AssLoadState::Stale;
                self.clear_overlay(window);
                self.start_ui_ticker(cx);

                // A new video starts without subtitles; a sibling file is loaded below.
                self.cues.clear();
                self.selected_ids.clear();
                self.anchor_id = None;

                for ext in ["srt", "ass", "ssa"] {
                    let sibling = path.with_extension(ext);
                    if sibling.is_file() {
                        self.open_subtitles(sibling, window, cx);
                        break;
                    }
                }
                self.load_cue_editor(window, cx);
                self.notify_style_manager(cx);
            }
            Err(error) => {
                // Keep any video that is already open.
                trace!("open video failed: {error:#}");
                self.status = format!("Error opening video: {error:#}").into();
            }
        }
        cx.notify();
    }

    /// Loads a subtitle file into the cue table, replacing the current cues only
    /// when the file parses.
    pub(super) fn open_subtitles(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The stream may not be parsed yet when a sibling file is auto-loaded, in
        // which case `sync_ass` regenerates the script once the size is known.
        let video_size = self
            .player
            .as_ref()
            .map(|player| player.video_size())
            .unwrap_or((0, 0));
        match load_subtitles(&path, video_size) {
            Ok(loaded) => {
                trace!(
                    "open subtitles: {} ({} cues, {}, {}x{})",
                    path.display(),
                    loaded.cues.len(),
                    if loaded.generated {
                        "generated"
                    } else {
                        "parsed"
                    },
                    video_size.0,
                    video_size.1
                );
                self.cues = loaded.cues;
                self.selected_ids.clear();
                self.anchor_id = None;
                // A new file may embed different fonts: start the renderer fresh.
                self.ass = None;
                self.ass_script = loaded.script;
                self.ass_generated = loaded.generated;
                self.ass_builder = Some(loaded.builder);
                self.ass_play_res = video_size;
                self.ass_script_gen = self.ass_script_gen.wrapping_add(1);
                // The file is loaded whole; visible-only tracks only start after an edit.
                self.ass_full_text = None;
                self.ass_last_visible_text = None;
                self.ass_rendered_at = None;
                self.ass_load_state = AssLoadState::Full;
                self.status =
                    format!("Subtitles: {} ({} cues)", path.display(), self.cues.len()).into();
            }
            Err(error) => {
                trace!("open subtitles failed: {error:#}");
                self.status = format!("Error opening subtitles: {error:#}").into();
            }
        }
        // The cue the editor pointed at may be gone, or its id may now name a
        // different cue, so always reload.
        self.cue_editor_loaded = None;
        self.load_cue_editor(window, cx);
        self.notify_style_manager(cx);
        cx.notify();
    }

    /// Publishes a script holding only the events visible at `time_ms`.
    ///
    /// This is the cheap path: libass re-parses one or two events instead of the
    /// whole file, which is what makes typing in a long subtitle file responsive.
    fn publish_visible_ass_at(&mut self, time_ms: u64) -> bool {
        let Some(builder) = self.ass_builder.as_ref() else {
            return false;
        };
        let text = builder.render_visible(&self.cues, time_ms, false);
        let unchanged = self.ass_rendered_at == Some(time_ms)
            && self
                .ass_last_visible_text
                .as_deref()
                .is_some_and(|last| last == text.as_str());
        if unchanged {
            trace!("libass: unchanged visible @{time_ms}ms");
            return false;
        }

        trace!(
            "libass: visible @{time_ms}ms ({} events)",
            dialogue_count(&text)
        );
        let text = Arc::new(text);
        self.ass_script = text.clone();
        self.ass_last_visible_text = Some(text);
        self.ass_rendered_at = Some(time_ms);
        self.ass_load_state = AssLoadState::VisibleAt(time_ms);
        self.ass_script_gen = self.ass_script_gen.wrapping_add(1);
        true
    }

    /// Publishes the whole script, caching it for later seeks.
    fn publish_full_ass_at(&mut self, time_ms: u64) -> bool {
        let Some(builder) = self.ass_builder.clone() else {
            return false;
        };
        let full = match self.ass_full_text.clone() {
            Some(text) => text,
            None => {
                let text = Arc::new(builder.render(&self.cues, false));
                self.ass_full_text = Some(text.clone());
                text
            }
        };
        trace!(
            "libass: full @{time_ms}ms ({} events)",
            dialogue_count(&full)
        );

        self.ass_last_visible_text =
            Some(Arc::new(builder.render_visible(&self.cues, time_ms, false)));
        self.ass_rendered_at = Some(time_ms);
        self.ass_script = full;
        self.ass_load_state = AssLoadState::Full;
        self.ass_script_gen = self.ass_script_gen.wrapping_add(1);
        true
    }

    /// Publishes the events visible at the current frame after an edit.
    ///
    /// The track is marked stale even when nothing visible changed, so a later
    /// seek rebuilds from the cue model instead of trusting the old track.
    fn refresh_ass_after_edit(&mut self) {
        // Everything downstream rebuilds from the cue model on the next seek.
        self.ass_full_text = None;
        self.ass_load_state = AssLoadState::Stale;

        if self.cues.is_empty() {
            self.ass_last_visible_text = None;
            self.ass_rendered_at = None;
            if !self.ass_script.is_empty() {
                self.ass_script = Arc::new(String::new());
                self.ass_script_gen = self.ass_script_gen.wrapping_add(1);
            }
            return;
        }

        // Playback is fine with the same visible-only publish: the next frame
        // promotes the track to the whole file through `refresh_ass_for_time`.
        self.publish_visible_ass_at(self.current_ms());
    }

    /// Applies a rewritten `[V4+ Styles]` block, optionally renaming a style in the cues.
    pub(super) fn apply_style_change(
        &mut self,
        styles: &AssStyleSet,
        rename: Option<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        {
            let Some(builder) = self.ass_builder.as_mut() else {
                return;
            };
            if rename.is_none() && builder.styles() == *styles {
                return;
            }
            builder.set_styles(styles);
        }

        if let Some((old, new)) = rename {
            for cue in &mut self.cues {
                if cue.style.eq_ignore_ascii_case(&old) {
                    cue.style = new.clone();
                }
                cue.text = rename_style_in_text(&cue.text, &old, &new);
                cue.translation = rename_style_in_text(&cue.translation, &old, &new);
                if let Some(meta) = &mut cue.ass {
                    meta.prefix = rename_style_in_text(&meta.prefix, &old, &new);
                    meta.body = rename_style_in_text(&meta.body, &old, &new);
                }
            }
        }

        self.cue_editor_stale = true;
        self.refresh_ass_after_edit();
        trace!("style: applied {} style(s)", styles.styles.len());
        cx.notify();
    }

    /// Rescales the script, its styles and the cue overrides in one step.
    pub(super) fn resample_subtitles(
        &mut self,
        settings: ResampleSettings,
        cx: &mut Context<Self>,
    ) -> Result<(u32, u32), String> {
        let Some(mut builder) = self.ass_builder.clone() else {
            return Err("Load subtitles before resampling".into());
        };
        let mut cues = self.cues.clone();
        let report = resample(&mut builder, &mut cues, &settings)?;

        self.ass_builder = Some(builder);
        self.cues = cues;
        self.ass_play_res = report.destination;
        // The resampled header describes itself; `sync_ass` must not rebuild it
        // at the video size, which would throw the new styles away.
        self.ass_generated = false;
        self.cue_editor_stale = true;
        self.refresh_ass_after_edit();
        self.status = format!(
            "Resampled subtitles to {}x{}",
            report.destination.0, report.destination.1
        )
        .into();
        trace!(
            "resample: {}x{} -> {}x{} (matrix converted: {})",
            settings.source_x,
            settings.source_y,
            report.destination.0,
            report.destination.1,
            report.matrix_converted
        );
        self.notify_style_manager(cx);
        cx.notify();
        Ok(report.destination)
    }

    /// Refreshes the Style Manager after a change it did not initiate itself.
    ///
    /// Never call this from inside a manager update: entities cannot be re-entered.
    pub(super) fn notify_style_manager(&mut self, cx: &mut Context<Self>) {
        let Some(handle) = self.style_manager_window else {
            return;
        };
        let Some(builder) = &self.ass_builder else {
            return;
        };
        let styles = builder.styles();
        handle
            .update(cx, |manager, _, cx| manager.set_current_styles(styles, cx))
            .ok();
    }

    /// Advances the load state as playback or seeking moves the clock.
    fn refresh_ass_for_time(&mut self) {
        if self.ass_builder.is_none() {
            return;
        }
        let time = self.current_ms();
        match self.ass_load_state {
            AssLoadState::Stale => {
                // A visible publish after an edit already compared the set at
                // this time, so a matching stamp means there is nothing to do.
                if self.cues.is_empty() || self.ass_rendered_at == Some(time) {
                    return;
                }
                self.publish_visible_ass_at(time);
            }
            // Seeking needs the whole file again; the visible track only covers
            // the frame it was published for.
            AssLoadState::VisibleAt(loaded) if loaded != time => {
                self.publish_full_ass_at(time);
            }
            _ => {}
        }
    }

    /// Hands the current script to libass, creating or reloading the renderer when it changed.
    fn sync_ass(&mut self, window: &mut Window) {
        // A generated script's PlayRes has to match the video, which is unknown
        // until the decoder has parsed the stream.
        if self.ass_generated
            && let Some(player) = &self.player
        {
            let size = player.video_size();
            if size.0 > 0 && size.1 > 0 && size != self.ass_play_res && !self.cues.is_empty() {
                trace!("script: rebuilt for {}x{}", size.0, size.1);
                self.ass_play_res = size;
                self.ass_builder = Some(ass::AssScript::default_for(size.0, size.1));
                self.ass_full_text = None;
                self.ass_last_visible_text = None;
                self.ass_rendered_at = None;
                self.publish_full_ass_at(self.current_ms());
            }
        }

        self.refresh_ass_for_time();

        if self.ass_script.is_empty() {
            self.ass = None;
            self.ass_script_applied = self.ass_script_gen;
            self.clear_overlay(window);
            return;
        }

        // The renderer is kept for the whole file: recreating it re-runs
        // `ass_set_fonts`, whose font enumeration costs far more than parsing
        // one visible-only script. It is dropped when a new file opens.
        if self.ass_script_applied != self.ass_script_gen {
            let started = Instant::now();
            let creating = self.ass.is_none();
            if creating {
                match AssRenderer::new() {
                    Ok(renderer) => self.ass = Some(renderer),
                    Err(error) => {
                        trace!("overlay: render error: {error:#}");
                        self.status = format!("Subtitle render error: {error:#}").into();
                        self.ass_script_applied = self.ass_script_gen;
                        self.clear_overlay(window);
                        return;
                    }
                }
            }
            let created = started.elapsed();

            let load_started = Instant::now();
            let loaded = self
                .ass
                .as_mut()
                .map(|renderer| renderer.load(&self.ass_script))
                .unwrap_or(Ok(()));
            match loaded {
                Ok(()) => trace!(
                    "overlay: {} libass renderer (create {created:?}, load {:?}, {} bytes)",
                    if creating { "created" } else { "reloaded" },
                    load_started.elapsed(),
                    self.ass_script.len()
                ),
                Err(error) => {
                    // Keep the last good track and wait for the next script
                    // change instead of retrying the same broken script.
                    trace!("overlay: render error: {error:#}");
                    self.status = format!("Subtitle render error: {error:#}").into();
                }
            }
            self.ass_script_applied = self.ass_script_gen;
            self.clear_overlay(window);
        }
    }

    /// Re-renders the libass overlay for the current playback time and display size.
    fn update_overlay(&mut self, window: &mut Window, layout: &video_pane::VideoPaneLayout) {
        let position_ms = self.current_ms() as i64;
        let Some(ass) = self.ass.as_mut() else { return };
        let Some((vw, vh)) = self.player.as_ref().map(|player| player.video_size()) else {
            return;
        };
        if vw == 0 || vh == 0 {
            return;
        }
        // The video box is sized to the source aspect, but keep the Contain maths
        // so a mismatched box (or a future zoom) still centres the overlay.
        let (bw, bh) = layout.video;
        if bw < 1.0 || bh < 1.0 {
            return;
        }
        let fit = (bw / vw as f32).min(bh / vh as f32);
        let (fw, fh) = (vw as f32 * fit, vh as f32 * fit);
        let origin = ((bw - fw) / 2.0, (bh - fh) / 2.0);

        let scale = window.scale_factor();
        let frame = (
            (fw * scale).round().max(2.0) as i32,
            (fh * scale).round().max(2.0) as i32,
        );
        ass.set_size(frame, (vw as i32, vh as i32));

        match ass.render(position_ms) {
            Rendered::Unchanged => {}
            Rendered::Blank => {
                if let Some(old) = self.overlay.take() {
                    window.drop_image(old.image).ok();
                }
            }
            Rendered::Bitmap(bitmap) => {
                let Some(buffer) = image::RgbaImage::from_raw(bitmap.w, bitmap.h, bitmap.bgra)
                else {
                    self.status = "Subtitle render error: bad bitmap".into();
                    return;
                };
                // GPUI expects BGRA in the buffer; `bitmap.bgra` already is.
                let image = Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]));
                let next = video_pane::AssOverlay {
                    image,
                    x: origin.0 + bitmap.x as f32 / scale,
                    y: origin.1 + bitmap.y as f32 / scale,
                    w: bitmap.w as f32 / scale,
                    h: bitmap.h as f32 / scale,
                };
                if let Some(old) = self.overlay.replace(next) {
                    window.drop_image(old.image).ok();
                }
            }
        }
    }

    fn clear_overlay(&mut self, window: &mut Window) {
        if let Some(old) = self.overlay.take() {
            window.drop_image(old.image).ok();
        }
    }

    /// Watches the decoder thread, which updates its state without notifying
    /// GPUI, and redraws once per presented frame.
    ///
    /// Polling faster than the old fixed 33 ms keeps the libass overlay within a
    /// few milliseconds of the video instead of letting a line change wait for
    /// the next tick, and the redraw only happens when the presented frame or
    /// playback state actually changed.
    fn start_ui_ticker(&mut self, cx: &mut Context<Self>) {
        self.play_ticker_gen = self.play_ticker_gen.wrapping_add(1);
        let generation = self.play_ticker_gen;
        cx.spawn(async move |this, cx| {
            // Presented frame and playback state of the last redraw.
            let mut last: Option<PlaybackSnapshot> = None;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(4))
                    .await;
                let keep_going = this.update(cx, |this, cx| {
                    if this.play_ticker_gen != generation {
                        return false;
                    }
                    // "Play current line" stops itself at the end of the line.
                    if let Some(until) = this.play_until_ms {
                        let now = this.current_ms();
                        if now <= until {
                            // The seek has (or had) the clock at or before the
                            // line end; from here on passing it means the line
                            // has played out.
                            this.play_line_armed = true;
                        } else if this.play_line_armed {
                            if let Some(player) = &this.player
                                && !player.paused()
                            {
                                player.pause();
                                trace!("play line: paused at {now}ms");
                            }
                            this.play_until_ms = None;
                            this.play_line_armed = false;
                        }
                    }

                    let Some(player) = &this.player else {
                        last = None;
                        return true;
                    };
                    let snapshot = PlaybackSnapshot::of(player);
                    if last != Some(snapshot) {
                        last = Some(snapshot);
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
        // A style rename may have rewritten the cue under the editor, which has
        // no window of its own to reload from in the change handler.
        if self.cue_editor_stale {
            self.cue_editor_stale = false;
            self.cue_editor_loaded = None;
            self.load_cue_editor(window, cx);
        }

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

        // Bring libass up to date and render the frame for the current time before
        // building the tree, so the overlay element carries this frame's bitmap.
        self.sync_ass(window);
        self.update_overlay(window, &layout);
        self.sync_cue_style_dropdown(cx);

        let controls = div()
            .w_full()
            .flex_none()
            .child(self.global_timeline(cx))
            .child(self.transport(cx));
        // Native video surfaces are composited above GPUI's base content, so
        // the pinned controls have to be painted as a deferred overlay. They
        // draw above the subtitle overlay, which is deferred with priority 0.
        let controls = if layout.pin_bar {
            deferred(controls).priority(1).into_any_element()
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
            .on_action(cx.listener(Self::on_play_current_line))
            .on_action(cx.listener(Self::on_open_file))
            .on_action(cx.listener(Self::on_open_subtitles))
            .on_action(cx.listener(Self::on_toggle_cue_field))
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
                            .child(video_pane::video_row(
                                &layout,
                                self.player.as_ref(),
                                self.overlay.as_ref(),
                            ))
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
                            .child(self.timeline_placeholder())
                            // The editor stays docked at the bottom of the pane,
                            // directly above the table.
                            .child(div().flex_1().min_h(px(0.)))
                            .child(self.cue_controls(cx))
                            .child(self.cue_editor_panel()),
                    ),
            )
            .child(self.cue_table(layout.table_h, cx))
            .child(self.status_bar())
    }
}

/// The number of `Dialogue:` lines in a script, used by the trace output.
fn dialogue_count(script: &str) -> usize {
    script
        .lines()
        .filter(|line| line.starts_with("Dialogue:"))
        .count()
}

/// A subtitle file plus the ASS script libass should draw for it.
struct LoadedSubtitles {
    /// The first script handed to libass; ASS/SSA files arrive verbatim so
    /// embedded fonts are extracted.
    script: Arc<String>,
    /// Header and event format used to regenerate the script after edits.
    builder: ass::AssScript,
    cues: Vec<Cue>,
    /// The script was generated from the cues, so its PlayRes must follow the video size.
    generated: bool,
}

/// Builds the ASS script libass draws from a subtitle file: SRT cues are
/// converted to a generated script, while ASS/SSA files keep their own header
/// and event fields so edits can be regenerated losslessly.
fn load_subtitles(path: &Path, video_size: (u32, u32)) -> anyhow::Result<LoadedSubtitles> {
    let (width, height) = if video_size.0 > 0 && video_size.1 > 0 {
        video_size
    } else {
        (1920, 1080)
    };
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match extension.as_str() {
        "srt" => {
            let bytes = std::fs::read(path)
                .with_context(|| format!("reading subtitle file {}", path.display()))?;
            let cues = parse_srt(&String::from_utf8_lossy(&bytes));
            let builder = ass::AssScript::default_for(width, height);
            let script = builder.render(&cues, false);
            Ok(LoadedSubtitles {
                script: Arc::new(script),
                builder,
                cues,
                generated: true,
            })
        }
        "ass" | "ssa" => {
            let text = ass::read_text(path)?;
            let (builder, cues) = ass::AssScript::parse(&text)?;
            Ok(LoadedSubtitles {
                script: Arc::new(text),
                builder,
                cues,
                generated: false,
            })
        }
        other => anyhow::bail!("unsupported subtitle format: {other}"),
    }
}
