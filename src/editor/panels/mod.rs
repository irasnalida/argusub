//! Editor panels and the widgets they compose.

use crate::editor::{Editor, dialogs::unsaved, rows, shortcuts_catalog};

pub(in crate::editor) mod cue_editor;
pub(in crate::editor) mod cue_table;
pub(in crate::editor) mod dictionary;
pub(in crate::editor) mod file_toolbar;
pub(in crate::editor) mod playback_controls;
pub(in crate::editor) mod status_bar;
pub(in crate::editor) mod titlebar;
pub(in crate::editor) mod top_toolbar;
pub(in crate::editor) mod video_layout;
pub(in crate::editor) mod video_pane;
