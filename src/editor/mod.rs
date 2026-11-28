//! The subtitle editor window. Playback and the subtitle table are implemented;
//! the timeline panel is still a placeholder and the dictionary sits beside the
//! cue table.
//!
//! `Editor` owns the playback state, the cue model and the root layout. The
//! rest of the window lives in sibling modules:
//!
//! - `commands`: action handlers and playback commands.
//! - `controls`: global timeline, transport bar and status bar.
//! - `panels`: placeholder toolbars and the timeline panel.
//! - `table`: the subtitle table.
//! - `titlebar`: custom title bar and menus.
//! - `video_pane`: fixed video size, the layout around it, and the visual
//!   typesetting tools layered over the video.
//! - `vector_clip`: the vector shape spline model and clip editing.
//! - `vector_draw`: `\p` drawing text, presets and the drawing-to-screen frame.
//! - `visual_tool`: the Aegisub standard/drag/rotate/scale/clip geometry.

use std::{
    collections::{BTreeSet, HashMap},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use gpui_kit::base::input::{EditorState, InputEvent};
use gpui_kit::{
    AnyWindowHandle, Bounds, Context, Entity, FocusHandle, Focusable, IntoElement, Pixels, Point,
    Render, SharedString, Size, Subscription, Window, WindowHandle, deferred, div, prelude::*, px,
    rgb,
};
use gpui_video::VideoSurface;
use parking_lot::Mutex;

use crate::editor::io::load::load_subtitles;
use crate::{
    ass::{self, SubtitleFormat, TextEncoding},
    dictionary,
    subtitles::{Cue, CueField, active_cue},
    theme::*,
    trace::trace,
    ui::{Dropdown, DropdownChanged, DropdownScrolled},
};
use cue_toolbar::CueColorPopup;
use dialogs::properties::PropertiesWindow;
use dialogs::style_editor::StyleEditorWindow;
use dialogs::style_manager::StyleManagerWindow;
use dialogs::{export_dialog, paste_over, settings, shift_times, unsaved};
use panels::cue_editor::{
    self, context_menu as cue_context_menu, highlight as ass_highlight, toolbar as cue_toolbar,
};
pub(crate) use panels::playback_controls::PlaybackControlsView;
pub(crate) use panels::status_bar::StatusView;
use panels::{dictionary as dictionary_panel, video_pane};
use playhead::{ActiveCue, Playhead, PlayheadState};

#[cfg(all(feature = "automation", debug_assertions))]
pub(crate) use support::automation_hooks;
pub(crate) use support::shortcuts_catalog;
mod commands;
mod dialogs;
mod io;
mod model;
mod panels;
pub(in crate::editor) use model::playhead;

mod rows;

mod support;
mod tools;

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

/// Where the workspace places the playback controls over the editor body.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PlaybackSlots {
    pub pane_w: f32,
    pub controls_y: f32,
    pub controls_h: f32,
    pub pin_bar: bool,
}

pub struct Editor {
    pub(super) focus: FocusHandle,
    /// Focus for the cue table, so row shortcuts only fire while it is active.
    pub(super) table_focus: FocusHandle,
    /// The main window, used to run file dialogs and open paths later.
    pub(super) main_window: AnyWindowHandle,
    pub(super) player: Option<VideoSurface>,
    /// The playback clock, notified once per changed frame.
    playhead: Entity<Playhead>,
    /// The transport/timeline view, which reads the clock.
    playback_controls: Entity<PlaybackControlsView>,
    /// The status bar view, which reads the clock and decoder stats.
    status_view: Entity<StatusView>,
    /// The cue under the playhead; notifies `Editor` only at cue boundaries.
    active_cue: Entity<ActiveCue>,
    _active_cue_events: Subscription,
    pub(super) status: SharedString,
    pub(super) cues: Vec<Cue>,
    pub(super) selected_ids: BTreeSet<u64>,
    pub(super) anchor_id: Option<u64>,
    /// The source editor under the timeline.
    pub(super) cue_source_editor: Entity<EditorState>,
    /// The translation editor under the timeline. Formatting tools target this.
    pub(super) cue_translation_editor: Entity<EditorState>,
    /// The cue currently loaded into both editors.
    cue_editor_loaded: Option<u64>,
    _cue_source_editor_events: Subscription,
    _cue_translation_editor_events: Subscription,
    open_menu: Option<usize>,
    /// The Resample Resolution dialog, while it is open.
    properties_window: Option<WindowHandle<PropertiesWindow>>,
    /// The modeless Style Manager, while it is open.
    style_manager_window: Option<WindowHandle<StyleManagerWindow>>,
    /// The Style Editor opened from the cue toolbar's Edit button.
    style_editor_window: Option<WindowHandle<StyleEditorWindow>>,
    /// The Settings window, while it is open.
    pub(in crate::editor) settings_window: Option<WindowHandle<settings::SettingsWindow>>,
    /// The Export dialog, while it is open.
    export_window: Option<WindowHandle<export_dialog::ExportWindow>>,
    /// The Shift Times dialog, while it is open.
    shift_times_window: Option<WindowHandle<shift_times::ShiftTimesWindow>>,
    /// The Paste Over dialog, while it is open.
    paste_over_window: Option<WindowHandle<paste_over::PasteOverWindow>>,
    /// Fields checked in the last Paste Over pass, kept for the session.
    paste_over_fields: paste_over::FieldMask,
    /// The unsaved-changes confirmation, while it is open.
    unsaved_window: Option<WindowHandle<unsaved::UnsavedWindow>>,
    /// Position of the open cue-row context menu, in window coordinates.
    pub(super) row_menu: Option<Point<Pixels>>,
    /// The open cue-editor tag menu, if any.
    cue_menu: Option<cue_context_menu::CueEditorMenu>,
    /// Focus for the cue-editor tag menu while it is open.
    cue_menu_focus: FocusHandle,
    /// Choice made in the unsaved-changes dialog, run once that window is gone.
    pending_unsaved: Option<(unsaved::UnsavedChoice, unsaved::PendingAction)>,
    /// File from the latest window drop, waiting for the unsaved prompt.
    pending_drop: Option<PathBuf>,
    /// Path of the loaded subtitle file, if any.
    pub(super) subtitle_path: Option<PathBuf>,
    /// Writer format matching `subtitle_path`.
    pub(super) subtitle_format: SubtitleFormat,
    /// Whether the cue model differs from what is on disk.
    pub(super) modified: bool,
    /// Set once the user allowed the main window to close.
    pub(super) allow_close: bool,
    /// Last encoding chosen in the Export dialog, kept for the session.
    pub(super) export_encoding: TextEncoding,
    /// The style catalog the manager last selected.
    style_catalog: String,
    /// The cue toolbar's style selector.
    pub(super) cue_style_dropdown: Entity<Dropdown>,
    /// The style names last handed to the selector, so it only rebuilds on changes.
    pub(super) cue_style_names: Vec<String>,
    /// The transport bar's video zoom selector.
    pub(super) video_zoom_dropdown: Entity<Dropdown>,
    /// The inline colour picker, while it is open.
    pub(super) cue_color_popup: Option<CueColorPopup>,
    /// A style change rewrote cue text; reload the cue editor on the next render.
    cue_editor_stale: bool,
    video_display_size: Option<(f32, f32)>,
    /// The active visual typesetting tool.
    pub(in crate::editor) visual_tool: tools::visual_tool::VisualTool,
    /// Pointer position over the video, in video-local display pixels.
    pub(in crate::editor) visual_hover: Option<tools::visual_tool::Point>,
    /// Shift was held on the last pointer event, for the mirrored readout.
    pub(in crate::editor) visual_shift: bool,
    /// The handle a drag is currently moving.
    pub(in crate::editor) visual_drag: Option<tools::visual_tool::DragState>,
    /// A rotate or scale hold in progress.
    pub(in crate::editor) visual_hold: Option<tools::visual_tool::VisualHold>,
    /// A clip rectangle drag in progress.
    pub(in crate::editor) visual_clip: Option<tools::visual_tool::ClipDrag>,
    /// The vector shape editor's mode and current spline, for Vector Clip and
    /// Draw.
    pub(in crate::editor) vector_mode: tools::vector_clip::VectorMode,
    pub(in crate::editor) vector_shape: Option<tools::vector_clip::VectorShapeState>,
    /// The preset the drawing tool will stamp on the next drag.
    pub(in crate::editor) drawing_preset: Option<tools::vector_draw::ShapePreset>,
    /// The box a drawing was first placed or edited in, in drawing-local
    /// coordinates. Painted as a guide by the drawing tool.
    pub(in crate::editor) drawing_guides: HashMap<u64, tools::visual_tool::Rect>,
    /// The CC-CEDICT dictionary, loaded in the background at startup.
    pub(in crate::editor) dictionary: Option<Arc<dictionary::Dictionary>>,
    /// Why the dictionary could not be loaded, if it failed.
    pub(in crate::editor) dictionary_error: Option<String>,
    /// A dictionary load is already running.
    dictionary_loading: bool,
    /// Tokens for the selected cue, so the panel only tokenizes when the
    /// selection or its text changes.
    dictionary_cache: Option<dictionary_panel::DictionaryCache>,
    /// The OCR crop box currently being dragged.
    pub(in crate::editor) ocr_drag: Option<tools::ocr_tool::OcrDragState>,
    /// Where the video sits in window coordinates, recorded by its overlay.
    pub(super) visual_bounds: Arc<Mutex<Bounds<Pixels>>>,
    /// Where the cue editor panel sits, recorded at prepaint so the tag menu can
    /// open just to its left.
    cue_editor_bounds: Arc<Mutex<Bounds<Pixels>>>,
    play_ticker_gen: u64,
    /// End of the line "play current line" is playing, in milliseconds. The UI
    /// ticker pauses once the clock passes it; any manual transport clears it.
    play_until_ms: Option<u64>,
    /// Whether the playhead has reached the requested line since arming the
    /// stop above, so a seek from beyond the line cannot trip it immediately.
    play_line_armed: bool,
    /// Output gain (0ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Å“1) and mute. Kept here rather than read from the surface
    /// so they survive opening another video.
    pub(super) volume: f32,
    pub(super) muted: bool,
    video_path: Option<PathBuf>,
    /// The ASS script the video surface should draw; empty when there are no subtitles.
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
        let weak_editor = cx.weak_entity();
        let cue_source_editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .line_number(false)
                .folding(false)
                .soft_wrap(true)
                .placeholder("Source text")
        });
        cue_source_editor.update(cx, |state, cx| {
            state.set_editor_style(cue_editor::cue_editor_style());
            state.set_readonly(true, cx);
            ass_highlight::install(state, cx);
            cue_context_menu::install(state, weak_editor.clone(), CueField::Source);
        });
        let _cue_source_editor_events = cx
            .subscribe(&cue_source_editor, |this, _, event: &InputEvent, cx| {
                this.on_cue_editor_event(CueField::Source, event, cx)
            });

        let cue_translation_editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .line_number(false)
                .folding(false)
                .soft_wrap(true)
                .placeholder("Translation")
        });
        cue_translation_editor.update(cx, |state, cx| {
            state.set_editor_style(cue_editor::cue_editor_style());
            state.set_readonly(true, cx);
            ass_highlight::install(state, cx);
            cue_context_menu::install(state, weak_editor.clone(), CueField::Translation);
        });
        let _cue_translation_editor_events = cx.subscribe(
            &cue_translation_editor,
            |this, _, event: &InputEvent, cx| {
                this.on_cue_editor_event(CueField::Translation, event, cx)
            },
        );

        let cue_style_dropdown = cx.new(|cx| Dropdown::new(Arc::new(Vec::new()), None, cx));
        cx.subscribe(
            &cue_style_dropdown,
            |this, _, change: &DropdownChanged, cx| this.on_cue_style_changed(change, cx),
        )
        .detach();

        let zoom_options = Arc::new(
            video_pane::zoom_labels()
                .into_iter()
                .map(SharedString::from)
                .collect::<Vec<_>>(),
        );
        let video_zoom_dropdown = cx.new(|cx| Dropdown::new(zoom_options, None, cx));
        cx.subscribe(
            &video_zoom_dropdown,
            |this, _, change: &DropdownChanged, cx| this.on_video_zoom_changed(change, cx),
        )
        .detach();
        cx.subscribe(
            &video_zoom_dropdown,
            |this, _, event: &DropdownScrolled, cx| this.step_video_zoom(event.steps, cx),
        )
        .detach();

        let global_bounds = Arc::new(Mutex::new(Bounds::default()));
        let playhead = cx.new(|_| Playhead::default());
        let active_cue = cx.new(|_| ActiveCue::default());
        let _active_cue_events = cx.observe(&active_cue, |_, _, cx| cx.notify());
        let playback_controls = cx.new(|_| {
            PlaybackControlsView::new(weak_editor.clone(), playhead.clone(), global_bounds.clone())
        });
        let status_view = cx.new(|_| StatusView::new(weak_editor.clone(), playhead.clone()));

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
                if editor
                    .settings_window
                    .is_some_and(|handle| handle.window_id() == window_id)
                {
                    editor.settings_window = None;
                    cx.notify();
                }
                if editor
                    .export_window
                    .is_some_and(|handle| handle.window_id() == window_id)
                {
                    editor.export_window = None;
                    cx.notify();
                }
                if editor
                    .shift_times_window
                    .is_some_and(|handle| handle.window_id() == window_id)
                {
                    editor.shift_times_window = None;
                    cx.notify();
                }
                if editor
                    .paste_over_window
                    .is_some_and(|handle| handle.window_id() == window_id)
                {
                    editor.paste_over_window = None;
                    cx.notify();
                }
                if editor
                    .unsaved_window
                    .is_some_and(|handle| handle.window_id() == window_id)
                {
                    editor.unsaved_window = None;
                    // Close the prompt, bring the main window forward and give
                    // the platform a beat to settle before opening a native
                    // file picker. Otherwise the picker can attach to the
                    // prompt window that is still being torn down.
                    if let Some((choice, action)) = editor.pending_unsaved.take() {
                        editor.activate_main_window(cx);
                        cx.spawn(async move |this, cx| {
                            cx.background_executor()
                                .timer(Duration::from_millis(150))
                                .await;
                            let _ = this.update(cx, |editor, cx| {
                                editor.on_unsaved_choice(choice, action, cx)
                            });
                        })
                        .detach();
                    }
                    cx.notify();
                }
            });
        })
        .detach();

        // The caption X and Alt+F4 go through this hook. A modified document
        // opens the confirmation dialog and the close is retried once the user
        // has saved or discarded it.
        let weak = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            let (allow, modified) =
                match weak.read_with(cx, |editor, _| (editor.allow_close, editor.modified)) {
                    Ok(state) => state,
                    Err(_) => return true,
                };
            if allow || !modified {
                return true;
            }
            let _ = weak.update(cx, |editor, cx| {
                editor.prompt_unsaved(unsaved::PendingAction::Exit, window, cx);
            });
            false
        });

        // Aegisub always has a subtitle file open. Start with a blank one and
        // one empty line, so visual tools and OCR have a script header and
        // Default style, and the cue editors are ready to type into.
        let blank = ass::AssScript::new_file(384, 288);
        let first_cue = rows::new_document_cue();
        let first_id = first_cue.id;
        let blank_script = Arc::new(blank.render(std::slice::from_ref(&first_cue), false));

        let mut editor = Self {
            focus: cx.focus_handle(),
            table_focus: cx.focus_handle(),
            main_window: window.window_handle(),
            player: None,
            playhead,
            playback_controls,
            status_view,
            active_cue,
            _active_cue_events,
            status: "Press Ctrl+Shift+O to open a video".into(),
            cues: vec![first_cue],
            selected_ids: [first_id].into_iter().collect(),
            anchor_id: Some(first_id),
            cue_source_editor,
            cue_translation_editor,
            cue_editor_loaded: None,
            _cue_source_editor_events,
            _cue_translation_editor_events,
            open_menu: None,
            properties_window: None,
            style_manager_window: None,
            style_editor_window: None,
            settings_window: None,
            export_window: None,
            shift_times_window: None,
            paste_over_window: None,
            paste_over_fields: paste_over::default_fields(),
            unsaved_window: None,
            row_menu: None,
            cue_menu: None,
            cue_menu_focus: cx.focus_handle(),
            pending_unsaved: None,
            pending_drop: None,
            subtitle_path: None,
            subtitle_format: SubtitleFormat::Ass,
            modified: false,
            allow_close: false,
            export_encoding: TextEncoding::Utf8,
            style_catalog: "Default".to_string(),
            cue_style_dropdown,
            cue_style_names: Vec::new(),
            video_zoom_dropdown,
            cue_color_popup: None,
            cue_editor_stale: false,
            video_display_size: None,
            visual_tool: tools::visual_tool::VisualTool::default(),
            visual_hover: None,
            visual_shift: false,
            visual_drag: None,
            visual_hold: None,
            visual_clip: None,
            vector_mode: tools::vector_clip::VectorMode::default(),
            vector_shape: None,
            drawing_preset: None,
            drawing_guides: HashMap::new(),
            dictionary: None,
            dictionary_error: None,
            dictionary_loading: false,
            dictionary_cache: None,
            ocr_drag: None,
            visual_bounds: Arc::new(Mutex::new(Bounds::default())),
            cue_editor_bounds: Arc::new(Mutex::new(Bounds::default())),
            play_ticker_gen: 0,
            play_until_ms: None,
            play_line_armed: false,
            volume: 0.5,
            muted: false,
            video_path: None,
            ass_script: blank_script,
            ass_full_text: None,
            ass_last_visible_text: None,
            ass_rendered_at: None,
            ass_load_state: AssLoadState::Full,
            ass_script_gen: 1,
            ass_script_applied: 0,
            ass_generated: true,
            ass_builder: Some(blank),
            ass_play_res: (384, 288),
        };
        editor.load_cue_editor(window, cx);
        editor.ensure_dictionary(cx);
        editor
    }

    /// The cue the editor and the selection operations are anchored on.
    pub(super) fn anchor_cue(&self) -> Option<&Cue> {
        let id = self.anchor_id?;
        self.cues.iter().find(|cue| cue.id == id)
    }

    /// The clock views the workspace places outside the editor body.
    pub(crate) fn playback_views(&self) -> (Entity<PlaybackControlsView>, Entity<StatusView>) {
        (self.playback_controls.clone(), self.status_view.clone())
    }

    /// Where the playback controls sit for the current viewport.
    pub(crate) fn playback_slots(&self, viewport: Size<Pixels>) -> PlaybackSlots {
        let display_size = self.video_display_size.or_else(|| {
            self.player
                .as_ref()
                .and_then(|player| video_pane::initial_display_size(viewport, player.video_size()))
        });
        let layout = video_pane::VideoPaneLayout::new(viewport, display_size);
        let controls_h = GLOBAL_H + TRANSPORT_H;
        let viewport_h = f32::from(viewport.height);
        let central_h = (viewport_h - TITLEBAR_H - TOOLBAR_H - layout.table_h - STATUS_H).max(0.0);
        let controls_y = if layout.pin_bar {
            TITLEBAR_H + TOOLBAR_H + central_h - controls_h
        } else {
            TITLEBAR_H + TOOLBAR_H + layout.video.1
        };
        PlaybackSlots {
            pane_w: layout.pane_w,
            controls_y: controls_y.max(TITLEBAR_H + TOOLBAR_H),
            controls_h,
            pin_bar: layout.pin_bar,
        }
    }

    /// The document name shown in the title bar and save prompts.
    pub(super) fn display_name(&self) -> SharedString {
        self.subtitle_path
            .as_deref()
            .or(self.video_path.as_deref())
            .and_then(Path::file_name)
            .and_then(|name| name.to_str())
            .map(SharedString::from)
            .unwrap_or_else(|| SharedString::from("Untitled"))
    }

    /// The subtitle file name, or `Untitled` when it has not been saved yet.
    pub(super) fn subtitle_name(&self) -> SharedString {
        self.subtitle_path
            .as_deref()
            .and_then(Path::file_name)
            .and_then(|name| name.to_str())
            .map(SharedString::from)
            .unwrap_or_else(|| SharedString::from("Untitled"))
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
        // `IDCompositionVisual3` and leaves the previous video on screen. The
        // surface keeps its swap chain too; only the decoder session changes.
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
                self.visual_hover = None;
                self.visual_drag = None;
                self.visual_hold = None;
                self.visual_clip = None;
                self.vector_shape = None;
                self.drawing_preset = None;
                self.drawing_guides.clear();
                self.ocr_drag = None;
                self.play_until_ms = None;
                // Keep the loaded subtitle, but the new surface has to be given
                // its script on the next render.
                self.ass_script_gen = self.ass_script_gen.wrapping_add(1);
                self.start_ui_ticker(cx);

                // A sibling subtitle is a convenience only when no document is
                // open; opening a video never replaces the current subtitles.
                // The fresh document's blank line does not count as a document.
                if self.subtitle_path.is_none() && !self.modified {
                    for ext in ["srt", "ass", "ssa"] {
                        let sibling = path.with_extension(ext);
                        if sibling.is_file() {
                            self.open_subtitles(sibling, window, cx);
                            break;
                        }
                    }
                }
                // Opening a video without subtitles still leaves the blank file
                // Aegisub-style, so OCR and visual tools have a script and a
                // Default style.
                if self.ass_builder.is_none() {
                    let blank = ass::AssScript::new_file(384, 288);
                    self.ass_script = Arc::new(blank.render(&[], false));
                    self.ass_script_gen = self.ass_script_gen.wrapping_add(1);
                    self.ass_builder = Some(blank);
                    self.ass_generated = true;
                    self.ass_play_res = (384, 288);
                    self.ass_load_state = AssLoadState::Full;
                    self.ass_full_text = None;
                    self.ass_last_visible_text = None;
                    self.ass_rendered_at = None;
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
                self.subtitle_path = Some(path.clone());
                self.subtitle_format =
                    SubtitleFormat::from_path(&path).unwrap_or(SubtitleFormat::Ass);
                self.modified = false;
                self.visual_drag = None;
                self.visual_hold = None;
                self.visual_clip = None;
                self.vector_shape = None;
                self.drawing_preset = None;
                self.drawing_guides.clear();
                self.ocr_drag = None;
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

    /// Replaces the document with a blank subtitle file holding one empty line,
    /// sized for the current video, keeping the video itself open.
    pub(super) fn new_subtitles(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (width, height) = self
            .player
            .as_ref()
            .map(|player| player.video_size())
            .filter(|&(width, height)| width > 0 && height > 0)
            .unwrap_or((384, 288));
        let blank = ass::AssScript::new_file(width, height);
        let first_cue = rows::new_document_cue();
        let first_id = first_cue.id;
        trace!("new subtitles ({width}x{height})");

        self.cues = vec![first_cue];
        self.selected_ids = [first_id].into_iter().collect();
        self.anchor_id = Some(first_id);
        self.subtitle_path = None;
        self.subtitle_format = SubtitleFormat::Ass;
        self.modified = false;
        self.visual_drag = None;
        self.visual_hold = None;
        self.visual_clip = None;
        self.vector_shape = None;
        self.drawing_preset = None;
        self.drawing_guides.clear();
        self.ocr_drag = None;
        self.ass_script = Arc::new(blank.render(&self.cues, false));
        self.ass_generated = true;
        self.ass_builder = Some(blank);
        self.ass_play_res = (width, height);
        self.ass_script_gen = self.ass_script_gen.wrapping_add(1);
        self.ass_full_text = None;
        self.ass_last_visible_text = None;
        self.ass_rendered_at = None;
        self.ass_load_state = AssLoadState::Full;
        self.status = "New subtitle file".into();
        self.cue_editor_loaded = None;
        self.load_cue_editor(window, cx);
        self.notify_style_manager(cx);
        cx.notify();
    }

    /// Runs the new-document reset after the current update unwinds, so the
    /// unsaved prompt and a pending save can finish first.
    pub(super) fn new_subtitles_now(&mut self, cx: &mut Context<Self>) {
        let handle = self.main_window;
        let editor = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, cx| {
                let _ = editor.update(cx, |editor, cx| editor.new_subtitles(window, cx));
            });
        });
    }

    /// Publishes a script holding only the events visible at `time_ms`.
    ///
    /// This is the cheap path: libass re-parses one or two events instead of the
    /// whole file, which is what makes typing in a long subtitle file responsive.
    fn start_ui_ticker(&mut self, cx: &mut Context<Self>) {
        self.play_ticker_gen = self.play_ticker_gen.wrapping_add(1);
        let generation = self.play_ticker_gen;
        cx.spawn(async move |this, cx| {
            // Presented frame and playback state of the last redraw.
            let mut last: Option<PlayheadState> = None;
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
                    let state = PlayheadState::of(player);
                    if last != Some(state) {
                        last = Some(state);
                        crate::bench::count(crate::bench::Stat::PlaybackNotify);
                        this.playhead
                            .update(cx, |playhead, cx| playhead.set(state, cx));
                        let active = active_cue(&this.cues, state.position_ms);
                        this.active_cue
                            .update(cx, |active_cue, cx| active_cue.set(active, cx));

                        // The window layout needs the parsed stream size once.
                        // After that, playhead changes stay inside the clock's
                        // views and do not rebuild the editor.
                        if this.video_display_size.is_none()
                            && state.video_size.0 > 0
                            && state.video_size.1 > 0
                        {
                            cx.notify();
                        }
                        // Drawings with \move animate with the playhead. The
                        // overlay still lives in the editor, so only that tool
                        // asks for a full editor frame here.
                        if !state.paused && this.overlay_follows_playhead() {
                            cx.notify();
                        }
                    }

                    {
                        let _bench = crate::bench::timer(crate::bench::Stat::SyncAssTime);
                        this.sync_ass();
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
        let _bench_render = crate::bench::timer(crate::bench::Stat::EditorRenderTime);
        crate::bench::count(crate::bench::Stat::EditorRender);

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
        // The zoom list needs about 240 px; open it upward when the table
        // under the transport bar is shorter than that.
        {
            let _bench = crate::bench::timer(crate::bench::Stat::SyncVideoZoomTime);
            self.sync_video_zoom_dropdown(layout.table_h < 240.0, cx);
        }

        // The video surface's subtitle script is kept current by the ticker;
        // these syncs only run when the editor itself renders.
        {
            let _bench = crate::bench::timer(crate::bench::Stat::SyncVectorShapeTime);
            self.sync_vector_shape();
        }
        {
            let _bench = crate::bench::timer(crate::bench::Stat::SyncCueStyleTime);
            self.sync_cue_style_dropdown(cx);
        }

        // The workspace places the live controls over this reserved slot.
        let controls_slot = div().w_full().h(px(GLOBAL_H + TRANSPORT_H)).flex_none();

        let root = div()
            .key_context("SubtitleEditor")
            .track_focus(&self.focus)
            .on_drop(cx.listener(Self::on_file_drop))
            .on_action(cx.listener(Self::on_step_forward))
            .on_action(cx.listener(Self::on_step_back))
            .on_action(cx.listener(Self::on_step_forward10))
            .on_action(cx.listener(Self::on_step_back10))
            .on_action(cx.listener(Self::on_set_start_time))
            .on_action(cx.listener(Self::on_set_end_time))
            .on_action(cx.listener(Self::on_toggle_play))
            .on_action(cx.listener(Self::on_play_current_line))
            .on_action(cx.listener(Self::on_open_file))
            .on_action(cx.listener(Self::on_open_subtitles))
            .on_action(cx.listener(Self::on_new_subtitles))
            .on_action(cx.listener(Self::on_open_settings))
            .on_action(cx.listener(Self::on_save_subtitles))
            .on_action(cx.listener(Self::on_save_subtitles_as))
            .on_action(cx.listener(Self::on_export_subtitles))
            .on_action(cx.listener(Self::on_shift_times))
            .on_action(cx.listener(Self::on_insert_line_before))
            .on_action(cx.listener(Self::on_insert_line_after))
            .on_action(cx.listener(Self::on_delete_lines))
            .on_action(cx.listener(Self::on_move_lines_up))
            .on_action(cx.listener(Self::on_move_lines_down))
            .on_action(cx.listener(Self::on_copy_lines))
            .on_action(cx.listener(Self::on_cut_lines))
            .on_action(cx.listener(Self::on_paste_lines))
            .on_action(cx.listener(Self::on_paste_over))
            .on_action(cx.listener(Self::on_select_all_cues))
            .on_action(cx.listener(Self::on_select_previous_row))
            .on_action(cx.listener(Self::on_select_next_row))
            .on_action(cx.listener(Self::on_dismiss_row_menu))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .font_family(UI_FONT)
            .child(self.titlebar(window, cx))
            .child(self.top_toolbar(window, cx))
            .child(
                div()
                    .w_full()
                    .flex_1()
                    .min_h(px(0.))
                    .flex()
                    .overflow_hidden()
                    .child(
                        div()
                            .w(px(layout.pane_w))
                            .h_full()
                            .flex_none()
                            .relative()
                            .flex()
                            .flex_col()
                            .overflow_hidden()
                            .child(self.video_row(&layout, cx))
                            .child(video_pane::bar_spacer(layout.pin_bar))
                            .child(controls_slot),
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
                            .child(self.cue_controls(cx))
                            .child(self.cue_editor_panel()),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .h(px(layout.table_h))
                    .flex_none()
                    .flex()
                    .overflow_hidden()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .h_full()
                            .child(self.cue_table(layout.table_h, cx)),
                    )
                    .child(
                        div()
                            .w(px(DICTIONARY_W))
                            .h_full()
                            .flex_none()
                            .flex()
                            .flex_col()
                            .overflow_hidden()
                            .bg(rgb(PANEL))
                            .border_t_1()
                            .border_l_1()
                            .border_color(rgb(BORDER))
                            .child(self.dictionary_panel()),
                    ),
            )
            .child(div().w_full().h(px(STATUS_H)).flex_none());

        let root = if self.row_menu.is_some() {
            root.child(deferred(self.row_context_menu(cx)).priority(3))
        } else {
            root
        };

        if self.cue_menu.is_some() {
            root.child(deferred(self.cue_context_menu(cx)).priority(3))
        } else {
            root
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BILINGUAL_ASS: &str = "\
[Script Info]
Title: Bilingual test
ScriptType: v4.00+

[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding
Style: Default,Arial,20,&H00FFFFFF,&H000000FF,&H00000000,&H00000000,0,0,0,0,100,100,0,0,1,2,0,2,10,10,10,1

[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
Dialogue: 0,0:00:00.00,0:00:02.00,Default,,0,0,0,,Hello<tr>Hola

[Fonts]
fontname: test.ttf
";

    #[test]
    fn initial_ass_script_uses_the_translation_and_keeps_fonts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bilingual.ass");
        std::fs::write(&path, BILINGUAL_ASS).unwrap();

        let loaded = load_subtitles(&path, (0, 0)).unwrap();

        assert!(loaded.script.contains("Hola"));
        assert!(!loaded.script.contains("Hello"));
        assert!(!loaded.script.contains("<tr>"));
        // The first script still carries the tail so libass can extract fonts.
        assert!(loaded.script.contains("[Fonts]"));
    }
}
