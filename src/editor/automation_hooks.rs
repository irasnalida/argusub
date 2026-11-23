//! App-specific half of the debug automation bridge.
//!
//! The protocol, transport and input dispatch live in `gpui-automation`. This
//! module supplies Argusub's state and action names.

use gpui_kit::{AnyView, AnyWindowHandle, App, Window};
use serde_json::{Value, json};

use super::Editor;

pub(crate) fn start(window: AnyWindowHandle, cx: &mut App) {
    gpui_automation::start(window, Hooks, cx);
}

struct Hooks;

impl gpui_automation::Hooks for Hooks {
    fn state(&self, root: &AnyView, window: &Window, cx: &App) -> Value {
        let Ok(editor) = root.clone().downcast::<Editor>() else {
            return Value::Null;
        };
        editor.read(cx).automation_state(window, cx)
    }

    fn action(&mut self, name: &str, _root: &AnyView, window: &mut Window, cx: &mut App) -> bool {
        dispatch_named_action(name, window, cx)
    }
}

impl Editor {
    fn automation_state(&self, window: &Window, cx: &App) -> Value {
        let viewport = window.viewport_size();
        let bounds = window.bounds();
        let source = self.cue_source_editor.read(cx).value().to_string();
        let translation = self.cue_translation_editor.read(cx).value().to_string();
        let selected: Vec<u64> = self.selected_ids.iter().copied().collect();

        json!({
            "window": {
                "width": f32::from(viewport.width),
                "height": f32::from(viewport.height),
                "scale": window.scale_factor(),
                "active": window.is_window_active(),
                "x": f32::from(bounds.origin.x),
                "y": f32::from(bounds.origin.y),
            },
            "dictionary": if self.dictionary.is_some() {
                "ready"
            } else if self.dictionary_error.is_some() {
                "error"
            } else {
                "loading"
            },
            "cue_count": self.cues.len(),
            "selected": selected,
            "source": source,
            "translation": translation,
        })
    }
}

fn dispatch_named_action(name: &str, window: &mut Window, cx: &mut App) -> bool {
    use crate::actions::*;

    let action: Option<Box<dyn gpui_kit::Action>> =
        match name.to_ascii_lowercase().replace('_', "-").as_str() {
            "step-forward" => Some(Box::new(StepForward)),
            "step-back" => Some(Box::new(StepBack)),
            "step-forward10" | "step-forward-10" => Some(Box::new(StepForward10)),
            "step-back10" | "step-back-10" => Some(Box::new(StepBack10)),
            "toggle-play" => Some(Box::new(TogglePlay)),
            "play-current-line" => Some(Box::new(PlayCurrentLine)),
            "open-file" => Some(Box::new(OpenFile)),
            "open-subtitles" => Some(Box::new(OpenSubtitles)),
            "open-settings" => Some(Box::new(OpenSettings)),
            "save" | "save-subtitles" => Some(Box::new(SaveSubtitles)),
            "save-as" | "save-subtitles-as" => Some(Box::new(SaveSubtitlesAs)),
            "export" | "export-subtitles" => Some(Box::new(ExportSubtitles)),
            "insert-line-before" => Some(Box::new(InsertLineBefore)),
            "insert-line-after" => Some(Box::new(InsertLineAfter)),
            "delete" | "delete-lines" => Some(Box::new(DeleteLines)),
            "move-lines-up" => Some(Box::new(MoveLinesUp)),
            "move-lines-down" => Some(Box::new(MoveLinesDown)),
            "copy" | "copy-lines" => Some(Box::new(CopyLines)),
            "cut" | "cut-lines" => Some(Box::new(CutLines)),
            "paste" | "paste-lines" => Some(Box::new(PasteLines)),
            "select-all" | "select-all-cues" => Some(Box::new(SelectAllCues)),
            "select-previous-row" => Some(Box::new(SelectPreviousRow)),
            "select-next-row" => Some(Box::new(SelectNextRow)),
            "dismiss-row-menu" => Some(Box::new(DismissRowMenu)),
            _ => None,
        };

    if let Some(action) = action {
        window.dispatch_action(action, cx);
        true
    } else {
        false
    }
}
