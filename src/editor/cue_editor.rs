//! The cue text editor under the timeline.
//!
//! One editor edits the anchor cue, switching between its source and translation
//! with Ctrl+E. Every keystroke republishes the events visible at the current
//! frame, so the overlay follows along without re-parsing the whole track.

use gpui_kit::base::input::{Editor as TextEditor, EditorState, InputEditorStyle, InputEvent};
use gpui_kit::{Context, Entity, IntoElement, Window, div, prelude::*, px, relative, rgb, rgba};

use crate::{
    actions::ToggleCueField,
    subtitles::CueField,
    theme::*,
    trace::{excerpt, trace},
};

use super::Editor;

/// The editor colours. Base never projects a style on its own, so its fallback
/// would paint the text and selection in the light theme's colours.
pub(super) fn cue_editor_style() -> InputEditorStyle {
    InputEditorStyle {
        foreground: rgb(TEXT).into(),
        muted_foreground: rgb(TEXT_DIM).into(),
        background: rgb(PANEL).into(),
        border: rgb(BORDER).into(),
        selection: rgba(0x3b82f659).into(),
        caret: rgb(TEXT).into(),
        ..Default::default()
    }
}

impl Editor {
    pub(super) fn cue_editor_panel(&self) -> impl IntoElement {
        let enabled = self.anchor_id.is_some();
        let field = self.cue_editor_field;

        div()
            .w_full()
            .h(px(CUE_EDITOR_H))
            .flex_none()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(rgb(PANEL))
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(
                div()
                    .h(px(CUE_EDITOR_HEADER_H))
                    .w_full()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(6.))
                    .text_xs()
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .child(
                        div()
                            .text_color(rgb(if enabled { ACCENT } else { TEXT_DIM }))
                            .child(field.label()),
                    )
                    .child(div().text_color(rgb(TEXT_DIM)).child("Ctrl+E")),
            )
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .py_1()
                    .font_family(UI_FONT)
                    .text_size(px(14.))
                    // The base editor shapes text with the ambient style; line
                    // height has to come from this wrapper, not `EditorState`.
                    .line_height(relative(1.5))
                    .child(TextEditor::new(&self.cue_editor)),
            )
    }

    /// Points the editor at the anchor cue without emitting a change event.
    pub(super) fn load_cue_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = self.anchor_id.map(|id| (id, self.cue_editor_field));
        let text = self
            .anchor_cue()
            .map(|cue| cue.text_for(self.cue_editor_field).to_string())
            .unwrap_or_default();
        let readonly = key.is_none();
        let unchanged =
            self.cue_editor_loaded == key && self.cue_editor.read(cx).value().as_ref() == text;

        self.cue_editor_loaded = key;
        self.cue_editor.update(cx, |state, cx| {
            state.set_readonly(readonly, cx);
            if !unchanged {
                state.set_value(text, window, cx);
            }
        });
    }

    pub(super) fn on_cue_editor_event(
        &mut self,
        _: Entity<EditorState>,
        event: &InputEvent,
        cx: &mut Context<Self>,
    ) {
        if !matches!(event, InputEvent::Change) {
            return;
        }
        let Some(anchor) = self.anchor_id else {
            return;
        };
        let field = self.cue_editor_field;
        let text = self.cue_editor.read(cx).value().to_string();
        let Some(cue) = self.cues.iter_mut().find(|cue| cue.id == anchor) else {
            return;
        };
        let slot = cue.text_for_mut(field);
        if *slot == text {
            return;
        }
        let summary = excerpt(&text);
        *slot = text;
        // An edited ASS source replaces the file's text body; its leading
        // override blocks and non-text fields are still preserved.
        if field == CueField::Source
            && let Some(meta) = &mut cue.ass
        {
            meta.source_dirty = true;
        }

        trace!("edit: cue {} {} \"{}\"", anchor, field.label(), summary);
        self.refresh_ass_after_edit();
        cx.notify();
    }

    pub(super) fn on_toggle_cue_field(
        &mut self,
        _: &ToggleCueField,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cue_editor_field = self.cue_editor_field.toggled();
        self.load_cue_editor(window, cx);
        cx.notify();
    }
}
