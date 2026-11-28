//! File loading, saving and drag-and-drop handling.

use crate::editor::{Editor, dialogs::unsaved};

pub(in crate::editor) mod file_drop;
pub(in crate::editor) mod load;
pub(in crate::editor) mod save;
