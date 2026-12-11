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
    cell::{Cell, RefCell},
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

use crate::editor::io::load::{self, LoadedSubtitles, load_subtitles};
use crate::{
    ass::{self, SubtitleFormat, TextEncoding},
    dictionary,
    subtitles::{Cue, CueField},
    theme::*,
    trace::trace,
    ui::{Dropdown, DropdownChanged, DropdownScrolled},
};
use cue_toolbar::{ColorEditSession, CueEditorApply, CueStyleDropdownState};
use dialogs::color_picker::ColorPickerWindow;
use dialogs::properties::PropertiesWindow;
use dialogs::style_editor::StyleEditorWindow;
use dialogs::style_manager::StyleManagerWindow;
use dialogs::{export_dialog, load_subtitles, paste_over, settings, shift_times, unsaved};
use model::cue_index::{CueTimeIndexCache, DisplayWindow};
pub(crate) use model::playhead::{WorkspaceLayout, WorkspaceLayoutState};
use panels::cue_editor::{
    self, context_menu as cue_context_menu, highlight as ass_highlight, toolbar as cue_toolbar,
};
pub(in crate::editor) use panels::cue_table::CueTableDirty;
pub(crate) use panels::playback_controls::PlaybackControlsView;
pub(crate) use panels::status_bar::StatusView;
pub(crate) use panels::video_pane::VisualOverlayView;
use panels::{
    cue_table::CueTableView, dictionary as dictionary_panel,
    playback_controls::VideoZoomDropdownState, status_bar::StatusState, video_pane,
};
use playhead::{Playhead, PlayheadState};

#[cfg(all(feature = "automation", debug_assertions))]
pub(crate) use support::automation_hooks;
pub(crate) use support::shortcuts_catalog;
mod commands;
mod dialogs;
mod io;
mod model;
mod panels;
pub(in crate::editor) use model::ass::{AssLoadState, AssTrackState};
pub(in crate::editor) use model::playhead;

mod rows;

mod support;
mod tools;

/// Where the workspace places the playback controls and video overlay over the editor body.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PlaybackSlots {
    pub has_video: bool,
    pub video: (f32, f32),
    pub visible_video_h: f32,
    pub pane_w: f32,
    pub controls_y: f32,
    pub controls_h: f32,
}

pub struct Editor {
    pub(super) focus: FocusHandle,
    /// Focus for the cue table, so row shortcuts only fire while it is active.
    pub(super) table_focus: FocusHandle,
    /// The main window, used to run file dialogs and open paths later.
    pub(super) main_window: AnyWindowHandle,
    pub(super) player: Option<VideoSurface>,
    /// Layout state shared with `WorkspaceView`.
    workspace_layout: Entity<WorkspaceLayout>,
    /// The playback clock, notified once per changed frame.
    playhead: Entity<Playhead>,
    /// The transport/timeline view, which reads the clock.
    playback_controls: Entity<PlaybackControlsView>,
    /// The status bar view, updated when its displayed text or stats change.
    status_view: Entity<StatusView>,
    /// The virtualized cue table view.
    pub(in crate::editor) cue_table_view: Entity<CueTableView>,
    /// Tracks which rows in `CueTableView` need re-formatting on the next sync.
    pub(in crate::editor) cue_table_dirty: CueTableDirty,
    /// The deferred visual typesetting overlay above the video surface.
    pub(in crate::editor) visual_overlay: Entity<video_pane::VisualOverlayView>,
    pub(super) status: SharedString,
    pub(super) cues: Vec<Cue>,
    pub(super) selected_ids: BTreeSet<u64>,
    pub(super) anchor_id: Option<u64>,
    /// Verified index hint for `anchor_id` so `anchor_cue` is O(1).
    pub(in crate::editor) anchor_index: Cell<Option<usize>>,
    /// Incremented whenever cue timestamps or row order change so text edits
    /// keep reusing `cue_time_index` without rebuilding.
    cue_timing_gen: u64,
    /// Side interval index over `self.cues` that never alters file order.
    cue_time_index: RefCell<CueTimeIndexCache>,
    /// Last values pushed to satellite entities, kept on `Editor` so `Editor::render`
    /// never reads those entities (avoiding reactive back-dependencies in GPUI Fast).
    pub(in crate::editor) last_active_cue: Cell<Option<usize>>,
    pub(in crate::editor) last_playhead_state: Cell<PlayheadState>,
    pub(in crate::editor) last_workspace_layout: Cell<WorkspaceLayoutState>,
    pub(in crate::editor) last_status_state: RefCell<StatusState>,
    pub(in crate::editor) last_overlay_window: Cell<Option<(u64, u64, usize, DisplayWindow)>>,
    pub(in crate::editor) last_overlay_stamp: Cell<Option<video_pane::VisualOverlayStamp>>,
    pub(in crate::editor) last_table_height_bits: Cell<u32>,
    pub(in crate::editor) last_table_selected: RefCell<BTreeSet<u64>>,
    pub(in crate::editor) last_video_zoom_state: Cell<VideoZoomDropdownState>,
    pub(in crate::editor) last_cue_style_state: Cell<CueStyleDropdownState>,
    /// The source editor under the timeline.
    pub(super) cue_source_editor: Entity<EditorState>,
    /// The translation editor under the timeline. Formatting tools target this.
    pub(super) cue_translation_editor: Entity<EditorState>,
    /// Read-only editor rendered in the translation slot during a color-picker
    /// session. The real editor stays untouched so its undo history survives.
    pub(in crate::editor) preview_translation_editor: Option<Entity<EditorState>>,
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
    /// The Load Subtitles dialog, while it is open.
    load_subtitles_window: Option<WindowHandle<load_subtitles::LoadSubtitlesWindow>>,
    /// Role chooser for a subtitle dropped onto the editor.
    drop_subtitles_window: Option<WindowHandle<load_subtitles::DroppedSubtitlesWindow>>,
    /// Fields checked in the last Paste Over pass, kept for the session.
    paste_over_fields: paste_over::FieldMask,
    /// Merged subtitle document waiting for the unsaved-changes prompt.
    pending_loaded_subtitles: Option<(LoadedSubtitles, PathBuf)>,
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
    /// The separate color-picker dialog opened from the cue toolbar.
    pub(in crate::editor) color_picker_window: Option<WindowHandle<ColorPickerWindow>>,
    /// Pre-edit snapshot while the color picker is live-editing the anchor cue.
    pub(in crate::editor) color_edit_session: Option<ColorEditSession>,
    /// One deferred cue-editor update, applied in render.
    pub(in crate::editor) pending_editor_apply: Option<CueEditorApply>,
    /// Updated selection range to apply once `cue_editor_stale` reloads the cue editor.
    pub(in crate::editor) pending_cue_selection: Option<(u64, std::ops::Range<usize>, bool)>,
    /// A style change rewrote cue text; reload the cue editor on the next render.
    cue_editor_stale: bool,
    video_display_size: Option<(f32, f32)>,
    /// The window scale the display size is laid out for, so zoom stays relative
    /// to the source's physical pixels like Aegisub.
    video_scale_factor: f32,
    /// The active visual typesetting tool.
    pub(in crate::editor) visual_tool: tools::visual_tool::VisualTool,
    /// Pointer position over the video, in video-local display pixels.
    pub(in crate::editor) visual_hover: Option<tools::visual_tool::Point>,
    /// Shift was held on the last pointer event, for the mirrored readout.
    pub(in crate::editor) visual_shift: bool,
    /// Incremented when `Editor` explicitly clears overlay hover (tool switch,
    /// zoom change, opening a video), so scene syncs do not mistake an un-tracked
    /// `visual_hover == None` for a clear.
    pub(in crate::editor) visual_hover_reset_gen: u64,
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
    /// Generation counter used to retire superseded background video listeners.
    video_listener_gen: u64,
    /// End of the line "play current line" is playing, in milliseconds. The
    /// video listener pauses once the clock passes it; any manual transport clears it.
    play_until_ms: Option<u64>,
    /// Whether the playhead has reached the requested line since arming the
    /// stop above, so a seek from beyond the line cannot trip it immediately.
    play_line_armed: bool,
    /// Output gain (0ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Å“1) and mute. Kept here rather than read from the surface
    /// so they survive opening another video.
    pub(super) volume: f32,
    pub(super) muted: bool,
    video_path: Option<PathBuf>,
    /// Subtitle script state and generation counter handed to the renderer.
    ass_track: AssTrackState,
    /// Bumped whenever cues, styles, `ass_builder`, or `ass_play_res` change so
    /// the visual overlay invalidates independently of subtitle reloads.
    edit_gen: u64,
    /// Whether `ass_track.script` was generated from `cues` (SRT) rather than loaded verbatim.
    ass_generated: bool,
    /// The header and event format used to regenerate `ass_track.script` after edits.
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
        let visual_bounds = Arc::new(Mutex::new(Bounds::default()));
        let table_focus = cx.focus_handle();
        let workspace_layout = cx.new(|_| WorkspaceLayout::default());
        let playhead = cx.new(|_| Playhead::default());
        let playback_controls = cx.new(|_| {
            PlaybackControlsView::new(
                weak_editor.clone(),
                playhead.clone(),
                video_zoom_dropdown.clone(),
                global_bounds.clone(),
            )
        });
        let status_view = cx.new(|_| StatusView::new());
        let cue_table_view =
            cx.new(|_| CueTableView::new(weak_editor.clone(), table_focus.clone()));
        let visual_overlay = cx.new(|_| {
            video_pane::VisualOverlayView::new(weak_editor.clone(), visual_bounds.clone())
        });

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
                    .color_picker_window
                    .is_some_and(|handle| handle.window_id() == window_id)
                {
                    editor.color_picker_window = None;
                    editor.color_picker_window_closed(cx);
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
                    .load_subtitles_window
                    .is_some_and(|handle| handle.window_id() == window_id)
                {
                    editor.load_subtitles_window = None;
                    cx.notify();
                }
                if editor
                    .drop_subtitles_window
                    .is_some_and(|handle| handle.window_id() == window_id)
                {
                    editor.drop_subtitles_window = None;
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
                    } else {
                        // Dismissing the prompt with its close button cancels
                        // whatever document replacement was waiting.
                        editor.pending_drop = None;
                        editor.pending_loaded_subtitles = None;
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
            table_focus,
            main_window: window.window_handle(),
            player: None,
            workspace_layout,
            playhead,
            playback_controls,
            status_view,
            cue_table_view,
            cue_table_dirty: CueTableDirty::All,
            visual_overlay,
            status: "Press Ctrl+Shift+O to open a video".into(),
            cues: vec![first_cue],
            selected_ids: [first_id].into_iter().collect(),
            anchor_id: Some(first_id),
            anchor_index: Cell::new(Some(0)),
            cue_timing_gen: 1,
            cue_time_index: RefCell::new(CueTimeIndexCache::default()),
            last_active_cue: Cell::new(None),
            last_playhead_state: Cell::new(PlayheadState::default()),
            last_workspace_layout: Cell::new(WorkspaceLayoutState::default()),
            last_status_state: RefCell::new(StatusState::default()),
            last_overlay_window: Cell::new(None),
            last_overlay_stamp: Cell::new(None),
            last_table_height_bits: Cell::new(0),
            last_table_selected: RefCell::new(BTreeSet::new()),
            last_video_zoom_state: Cell::new(VideoZoomDropdownState::default()),
            last_cue_style_state: Cell::new(CueStyleDropdownState::default()),
            cue_source_editor,
            cue_translation_editor,
            preview_translation_editor: None,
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
            load_subtitles_window: None,
            drop_subtitles_window: None,
            paste_over_fields: paste_over::default_fields(),
            pending_loaded_subtitles: None,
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
            color_picker_window: None,
            color_edit_session: None,
            pending_editor_apply: None,
            pending_cue_selection: None,
            cue_editor_stale: false,
            video_display_size: None,
            video_scale_factor: 1.0,
            visual_tool: tools::visual_tool::VisualTool::default(),
            visual_hover: None,
            visual_shift: false,
            visual_hover_reset_gen: 0,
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
            visual_bounds,
            cue_editor_bounds: Arc::new(Mutex::new(Bounds::default())),
            video_listener_gen: 0,
            play_until_ms: None,
            play_line_armed: false,
            volume: 0.5,
            muted: false,
            video_path: None,
            ass_track: AssTrackState::new(blank_script),
            edit_gen: 1,
            ass_generated: true,
            ass_builder: Some(blank),
            ass_play_res: (384, 288),
        };
        editor.sync_active_cue(cx);
        editor.load_cue_editor(window, cx);
        editor.sync_status_view(cx);
        editor.sync_playhead(cx);
        editor.ensure_dictionary(cx);
        editor
    }

    /// Index of the cue with `id`, checking the cached anchor hint before
    /// scanning `self.cues`.
    pub(in crate::editor) fn cue_index_by_id(&self, id: u64) -> Option<usize> {
        if self.anchor_id == Some(id)
            && let Some(index) = self.anchor_index.get()
            && self.cues.get(index).is_some_and(|cue| cue.id == id)
        {
            return Some(index);
        }
        let found = self.cues.iter().position(|cue| cue.id == id);
        let scanned = found.map_or(self.cues.len(), |index| index + 1);
        crate::bench::add(crate::bench::Stat::CuesScanned, scanned as u64);
        if self.anchor_id == Some(id) {
            self.anchor_index.set(found);
        }
        found
    }

    /// Index of the anchor cue, using the verified `anchor_index` hint for O(1) lookup.
    pub(in crate::editor) fn anchor_cue_index(&self) -> Option<usize> {
        self.anchor_id.and_then(|id| self.cue_index_by_id(id))
    }

    /// The cue the editor and the selection operations are anchored on.
    pub(super) fn anchor_cue(&self) -> Option<&Cue> {
        let index = self.anchor_cue_index()?;
        self.cues.get(index)
    }

    /// Marks that cue timestamps or row order changed so `cue_time_index`
    /// rebuilds lazily on the next lookup.
    pub(in crate::editor) fn bump_cue_timing_gen(&mut self) {
        self.cue_timing_gen = self.cue_timing_gen.wrapping_add(1);
    }

    /// First cue index in document order containing `ms` (end-exclusive).
    pub(in crate::editor) fn active_cue_at(&self, ms: u64) -> Option<usize> {
        let mut cache = self.cue_time_index.borrow_mut();
        let index = cache.ensure(&self.cues, self.cue_timing_gen);
        let (found, scanned) = index.first_at(ms);
        crate::bench::add(crate::bench::Stat::CuesScanned, scanned);
        found
    }

    /// All cue indices active at `ms`, sorted in document order.
    pub(in crate::editor) fn visible_cue_indices_at(
        &self,
        ms: u64,
        inclusive_end: bool,
    ) -> Vec<usize> {
        let mut cache = self.cue_time_index.borrow_mut();
        let index = cache.ensure(&self.cues, self.cue_timing_gen);
        let mut out = Vec::new();
        let scanned = index.collect_at(ms, inclusive_end, &mut out);
        crate::bench::add(crate::bench::Stat::CuesScanned, scanned);
        out
    }

    /// Maximal `[lo, hi)` playhead window around `ms` across which the set of
    /// cues displayed on the video does not change, tagged with the index
    /// generation and cue count it was computed against.
    pub(in crate::editor) fn overlay_display_window_at(
        &self,
        ms: u64,
    ) -> (u64, u64, usize, DisplayWindow) {
        let mut cache = self.cue_time_index.borrow_mut();
        let index = cache.ensure(&self.cues, self.cue_timing_gen);
        let (window, scanned) = index.display_window_at(ms);
        crate::bench::add(crate::bench::Stat::CuesScanned, scanned);
        (self.edit_gen, self.cue_timing_gen, self.cues.len(), window)
    }

    /// Whether advancing the playhead to `ms` can change the visual overlay.
    /// Returns `false` in `O(1)` when `ms` stays inside the cached display
    /// window for the current `(edit_gen, cue_timing_gen, cues.len())`.
    pub(in crate::editor) fn overlay_needs_frame_refresh(&self, ms: u64) -> bool {
        model::playback::should_refresh_overlay_on_frame(
            self.last_overlay_window.get(),
            self.edit_gen,
            self.cue_timing_gen,
            self.cues.len(),
            ms,
            self.overlay_follows_playhead(),
        )
    }

    /// Recomputes the active cue under `self.current_ms()` and publishes any
    /// playhead change to `self.last_active_cue` and `self.cue_table_view`.
    pub(in crate::editor) fn sync_active_cue(&self, cx: &mut Context<Self>) -> bool {
        let now = self.current_ms();
        let active = self.active_cue_at(now);
        self.last_active_cue.set(active);
        self.cue_table_view
            .update(cx, |table, cx| table.set_playhead_ms(now, cx))
    }

    pub(in crate::editor) fn sync_workspace_layout(&self, cx: &mut Context<Self>) {
        let next = WorkspaceLayoutState {
            has_video: self.player.is_some(),
            video_display_size: self.video_display_size,
            video_source_size: self
                .player
                .as_ref()
                .map(|player| player.video_size())
                .unwrap_or((0, 0)),
        };
        if self.last_workspace_layout.get() != next {
            self.last_workspace_layout.set(next);
            self.workspace_layout.update(cx, |layout, cx| {
                layout.set(next, cx);
            });
        }
    }

    /// The views the workspace places outside the editor body.
    pub(crate) fn playback_views(
        &self,
    ) -> (
        Entity<WorkspaceLayout>,
        Entity<PlaybackControlsView>,
        Entity<StatusView>,
        Entity<VisualOverlayView>,
    ) {
        (
            self.workspace_layout.clone(),
            self.playback_controls.clone(),
            self.status_view.clone(),
            self.visual_overlay.clone(),
        )
    }

    /// Where the playback controls and video overlay sit for the current viewport.
    pub(crate) fn playback_slots_for(
        state: WorkspaceLayoutState,
        viewport: Size<Pixels>,
        scale_factor: f32,
    ) -> PlaybackSlots {
        let display_size = state.video_display_size.or_else(|| {
            video_pane::initial_display_size(viewport, state.video_source_size, scale_factor)
        });
        let layout = video_pane::VideoPaneLayout::new(viewport, display_size);
        let controls_h = GLOBAL_H + TRANSPORT_H;
        let controls_y =
            (TITLEBAR_H + TOOLBAR_H + layout.visible_video_h).max(TITLEBAR_H + TOOLBAR_H);
        PlaybackSlots {
            has_video: state.has_video,
            video: layout.video,
            visible_video_h: layout.visible_video_h,
            pane_w: layout.pane_w,
            controls_y,
            controls_h,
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
        self.active_cue_at(self.current_ms())
            .and_then(|index| self.cues.get(index))
            .or_else(|| self.anchor_cue())
    }

    /// Whether `path` has a subtitle file extension supported by the editor.
    pub fn is_subtitle_path(path: &Path) -> bool {
        io::file_drop::classify(path) == io::file_drop::FileKind::Subtitles
    }

    pub fn open(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if Self::is_subtitle_path(&path) {
            self.open_subtitles(path, window, cx);
            return;
        }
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
                self.clear_visual_hover();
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
                self.ass_track.invalidate_surface();
                self.start_video_listener(cx);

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
                    self.ass_track
                        .reset_full(Arc::new(blank.render(&[], false)));
                    self.ass_builder = Some(blank);
                    self.ass_generated = true;
                    self.ass_play_res = (384, 288);
                    self.edit_gen = self.edit_gen.wrapping_add(1);
                }
                self.sync_active_cue(cx);
                self.sync_playhead(cx);
                self.load_cue_editor(window, cx);
                self.sync_ass();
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

    /// Discards a live color-picker session when the document it edits is about
    /// to be replaced. The dialog is closed without restoring the old cues.
    fn discard_color_edit_session(&mut self, cx: &mut Context<Self>) {
        self.color_edit_session = None;
        self.preview_translation_editor = None;
        self.pending_editor_apply = None;
        if let Some(handle) = self.color_picker_window.take() {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
    }

    /// The current video size, or `(0, 0)` while the stream is still loading.
    fn current_video_size(&self) -> (u32, u32) {
        self.player
            .as_ref()
            .map(|player| player.video_size())
            .unwrap_or((0, 0))
    }

    /// Number of cues in the current document.
    pub(in crate::editor) fn cue_count(&self) -> usize {
        self.cues.len()
    }

    /// Whether replacing the document would discard any visible cue text.
    pub(in crate::editor) fn has_subtitle_content(&self) -> bool {
        self.has_source_content() || self.has_translation_content()
    }

    pub(in crate::editor) fn has_source_content(&self) -> bool {
        self.cues
            .iter()
            .any(|cue| !cue.editor_text(CueField::Source).is_empty())
    }

    pub(in crate::editor) fn has_translation_content(&self) -> bool {
        self.cues.iter().any(|cue| !cue.translation.is_empty())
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
        let video_size = self.current_video_size();
        match load_subtitles(&path, video_size) {
            Ok(loaded) => self.apply_loaded_subtitles(loaded, path, video_size, window, cx),
            Err(error) => {
                trace!("open subtitles failed: {error:#}");
                self.status = format!("Error opening subtitles: {error:#}").into();
            }
        }
        self.finish_document_load(window, cx);
    }

    /// Loads one or two files from the Load Subtitles dialog.
    ///
    /// The dialog only collects paths; loading, merging and the unsaved prompt
    /// happen on the main window so the existing document-replacement flow is
    /// reused unchanged.
    pub(in crate::editor) fn load_subtitles_from_dialog(
        &mut self,
        source: Option<PathBuf>,
        translation: Option<PathBuf>,
        align: load::AlignMode,
        cx: &mut Context<Self>,
    ) {
        let handle = self.main_window;
        let editor = cx.weak_entity();
        cx.spawn(async move |_this, cx| {
            // Let the Load Subtitles dialog finish closing and the main window
            // re-enable before opening another modal prompt over it.
            cx.background_executor()
                .timer(Duration::from_millis(150))
                .await;
            let _ = handle.update(cx, |_, window, cx| {
                let _ = editor.update(cx, |editor, cx| {
                    editor.stage_loaded_subtitles(source, translation, align, window, cx);
                });
            });
        })
        .detach();
    }

    fn stage_loaded_subtitles(
        &mut self,
        source: Option<PathBuf>,
        translation: Option<PathBuf>,
        align: load::AlignMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let video_size = self.current_video_size();

        // Loading one file into a non-empty document replaces only that text
        // column. Loading both, or loading into a blank document, rebuilds the
        // whole document.
        if self.has_subtitle_content() {
            match (&source, &translation) {
                (Some(source_path), None) => {
                    match load_subtitles(source_path, video_size) {
                        Ok(loaded) => {
                            self.import_source_column(loaded.cues, source_path, align, cx);
                        }
                        Err(error) => self.report_load_error(error, cx),
                    }
                    return;
                }
                (None, Some(translation_path)) => {
                    match load_subtitles(translation_path, video_size) {
                        Ok(loaded) => {
                            self.import_translation_column(
                                loaded.cues,
                                translation_path,
                                align,
                                cx,
                            );
                        }
                        Err(error) => self.report_load_error(error, cx),
                    }
                    return;
                }
                _ => {}
            }
        }

        let primary = source
            .clone()
            .or_else(|| translation.clone())
            .unwrap_or_default();
        match load::load_subtitle_pair(source.as_deref(), translation.as_deref(), align, video_size)
        {
            Ok(loaded) => {
                trace!(
                    "load subtitles: source={:?} translation={:?} ({} cues, {}x{})",
                    source,
                    translation,
                    loaded.cues.len(),
                    video_size.0,
                    video_size.1
                );
                if self.modified {
                    self.pending_loaded_subtitles = Some((loaded, primary));
                    self.prompt_unsaved_activated(
                        unsaved::PendingAction::ApplyLoadedSubtitles,
                        window,
                        cx,
                    );
                } else {
                    self.apply_loaded_subtitles(loaded, primary, video_size, window, cx);
                    self.finish_document_load(window, cx);
                }
            }
            Err(error) => self.report_load_error(error, cx),
        }
    }

    fn report_load_error(&mut self, error: anyhow::Error, cx: &mut Context<Self>) {
        trace!("load subtitles failed: {error:#}");
        self.status = format!("Error loading subtitles: {error:#}").into();
        cx.notify();
    }

    fn import_source_column(
        &mut self,
        imported: Vec<Cue>,
        path: &Path,
        align: load::AlignMode,
        cx: &mut Context<Self>,
    ) {
        load::import_source_cues(&mut self.cues, &imported, align);
        self.cue_editor_stale = true;
        self.refresh_ass_after_edit(CueTableDirty::All, cx);
        self.status = format!(
            "Imported source subtitles: {} ({} cues)",
            path.display(),
            imported.len()
        )
        .into();
        cx.notify();
    }

    fn import_translation_column(
        &mut self,
        imported: Vec<Cue>,
        path: &Path,
        align: load::AlignMode,
        cx: &mut Context<Self>,
    ) {
        load::import_translation_cues(&mut self.cues, &imported, align);
        self.cue_editor_stale = true;
        self.refresh_ass_after_edit(CueTableDirty::All, cx);
        self.status = format!(
            "Imported translation subtitles: {} ({} cues)",
            path.display(),
            imported.len()
        )
        .into();
        cx.notify();
    }

    fn apply_pending_loaded_subtitles(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((loaded, path)) = self.pending_loaded_subtitles.take() else {
            return;
        };
        let video_size = self.current_video_size();
        self.apply_loaded_subtitles(loaded, path, video_size, window, cx);
        self.finish_document_load(window, cx);
    }

    fn apply_loaded_subtitles(
        &mut self,
        loaded: LoadedSubtitles,
        path: PathBuf,
        video_size: (u32, u32),
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.discard_color_edit_session(cx);
        self.pending_loaded_subtitles = None;
        self.cues = loaded.cues;
        self.selected_ids.clear();
        self.anchor_id = None;
        self.anchor_index.set(None);
        self.bump_cue_timing_gen();
        self.cue_table_dirty = CueTableDirty::All;
        self.subtitle_path = Some(path.clone());
        self.subtitle_format = SubtitleFormat::from_path(&path).unwrap_or(SubtitleFormat::Ass);
        self.modified = false;
        self.visual_drag = None;
        self.visual_hold = None;
        self.visual_clip = None;
        self.vector_shape = None;
        self.drawing_preset = None;
        self.drawing_guides.clear();
        self.ocr_drag = None;
        // The file is loaded whole; visible-only tracks only start after an edit.
        self.ass_track.reset_full(loaded.script);
        self.ass_generated = loaded.generated;
        self.ass_builder = Some(loaded.builder);
        self.ass_play_res = video_size;
        self.edit_gen = self.edit_gen.wrapping_add(1);
        self.status = format!("Subtitles: {} ({} cues)", path.display(), self.cues.len()).into();
    }

    fn finish_document_load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_active_cue(cx);
        // The cue the editor pointed at may be gone, or its id may now name a
        // different cue, so always reload.
        self.cue_editor_loaded = None;
        self.load_cue_editor(window, cx);
        self.sync_playhead(cx);
        self.sync_ass();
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

        self.discard_color_edit_session(cx);
        self.cues = vec![first_cue];
        self.selected_ids = [first_id].into_iter().collect();
        self.anchor_id = Some(first_id);
        self.anchor_index.set(Some(0));
        self.bump_cue_timing_gen();
        self.cue_table_dirty = CueTableDirty::All;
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
        self.ass_track
            .reset_full(Arc::new(blank.render(&self.cues, false)));
        self.ass_generated = true;
        self.ass_builder = Some(blank);
        self.ass_play_res = (width, height);
        self.edit_gen = self.edit_gen.wrapping_add(1);
        self.status = "New subtitle file".into();
        self.sync_active_cue(cx);
        self.cue_editor_loaded = None;
        self.load_cue_editor(window, cx);
        self.sync_playhead(cx);
        self.sync_ass();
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

    /// Applies a merged document after the unsaved prompt has been resolved.
    pub(super) fn apply_pending_loaded_now(&mut self, cx: &mut Context<Self>) {
        let handle = self.main_window;
        let editor = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, cx| {
                let _ = editor.update(cx, |editor, cx| {
                    editor.apply_pending_loaded_subtitles(window, cx);
                });
            });
        });
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _bench_render = crate::bench::timer(crate::bench::Stat::EditorRenderTime);
        crate::bench::count(crate::bench::Stat::EditorRender);

        // Formatting, tag-menu and color-picker edits apply their final text
        // here, where a window is available and the cue model is already final.
        self.apply_pending_editor(window, cx);

        // A style rename may have rewritten the cue under the editor, which has
        // no window handle of its own in its change handler. Do not reload while
        // the color-picker shadow owns the translation slot: the final apply
        // already carries the model text, and a reload would clear undo history.
        if self.cue_editor_stale && self.preview_translation_editor.is_none() {
            self.cue_editor_stale = false;
            self.cue_editor_loaded = None;
            self.load_cue_editor(window, cx);
            if let Some((cue_id, range, focus)) = self.pending_cue_selection.take()
                && self.anchor_id == Some(cue_id)
            {
                self.cue_translation_editor.update(cx, |state, cx| {
                    state.set_selected_range(range, cx);
                    if focus {
                        state.focus(window, cx);
                    }
                });
            }
        }

        let viewport = window.viewport_size();
        // The zoom is relative to the source's physical pixels; remember the
        // window scale so event handlers that resize the video can match it.
        self.video_scale_factor = window.scale_factor();

        // Size the video once, the first time it is shown; later window
        // resizes never change this size. This mirrors Aegisub's fixed-size
        // docked canvas: source resolution at the default zoom, reduced once
        // when the video is large relative to the window.
        if self.video_display_size.is_none()
            && let Some(player) = &self.player
        {
            self.video_display_size = video_pane::initial_display_size(
                viewport,
                player.video_size(),
                self.video_scale_factor,
            );
        }
        let layout = video_pane::VideoPaneLayout::new(viewport, self.video_display_size);
        self.sync_workspace_layout(cx);
        self.sync_status_view(cx);
        self.sync_playhead(cx);

        // The zoom list needs about 240 px; open it upward when the table
        // under the transport bar is shorter than that.
        {
            let _bench = crate::bench::timer(crate::bench::Stat::SyncVideoZoomTime);
            self.sync_video_zoom_dropdown(layout.table_h < 240.0, cx);
        }

        // The video surface's subtitle script is kept current by video events and edits;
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
            .on_action(cx.listener(Self::on_load_bilingual_subtitles))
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
            );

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

    #[test]
    fn cue_time_index_tracks_timing_and_order_changes_without_sorting() {
        let mut cues = vec![
            Cue::new(1, 0, 2_000, "first"),
            Cue::new(2, 2_000, 4_000, "second"),
            Cue::new(3, 500, 6_000, "song at end"),
        ];
        let mut cache = CueTimeIndexCache::default();
        let mut generation = 1u64;

        assert_eq!(cache.ensure(&cues, generation).first_at(0).0, Some(0));
        let mut visible = Vec::new();
        cache
            .ensure(&cues, generation)
            .collect_at(1_000, false, &mut visible);
        assert_eq!(visible, vec![0, 2]);

        // Shortening row 0 to 0..0 drops it from 0ms, leaving row 2 active.
        cues[0].end_ms = 0;
        generation += 1;
        assert_eq!(cache.ensure(&cues, generation).first_at(0).0, None);
        assert_eq!(cache.ensure(&cues, generation).first_at(500).0, Some(2));

        // Moving row 1 to index 0 updates queried indices without sorting cues.
        cues.swap(0, 1);
        generation += 1;
        assert_eq!(cues[0].id, 2);
        assert_eq!(cache.ensure(&cues, generation).first_at(2_000).0, Some(0));
    }
}
