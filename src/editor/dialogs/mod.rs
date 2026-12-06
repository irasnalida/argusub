//! Separate dialog windows opened from the editor.

use crate::editor::{Editor, shortcuts_catalog};

pub(in crate::editor) mod color_picker;
pub(in crate::editor) mod export_dialog;
pub(in crate::editor) mod load_subtitles;
pub(in crate::editor) mod paste_over;
pub(in crate::editor) mod properties;
pub(in crate::editor) mod settings;
pub(in crate::editor) mod shift_times;
pub(in crate::editor) mod style_editor;
pub(in crate::editor) mod style_manager;
pub(in crate::editor) mod unsaved;
