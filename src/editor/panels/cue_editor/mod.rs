//! The stacked source and translation editors under the timeline.
//!
//! Both editors edit the anchor cue and commit on every keystroke. The inline
//! formatting tools above them write override tags into the translation.

use gpui_kit::base::input::{Editor as TextEditor, EditorState, InputEditorStyle, InputEvent};
use gpui_kit::{Context, Entity, IntoElement, Window, div, prelude::*, px, relative, rgb, rgba};

use crate::{
    subtitles::CueField,
    theme::*,
    trace::{excerpt, trace},
};

use super::Editor;
use crate::editor::CueTableDirty;

pub(in crate::editor) mod context_menu;
pub(in crate::editor) mod highlight;
pub(in crate::editor) mod toolbar;

/// The editor colours. Base never projects a style on its own, so its fallback
/// would paint the text and selection in the light theme's colours.
pub(in crate::editor) fn cue_editor_style() -> InputEditorStyle {
    InputEditorStyle {
        foreground: rgb(TEXT).into(),
        muted_foreground: rgb(TEXT_DIM).into(),
        background: rgb(BG).into(),
        border: rgb(BORDER).into(),
        selection: rgba(0x3b82f659).into(),
        caret: rgb(TEXT).into(),
        highlight_styles: highlight::resolver(),
        ..Default::default()
    }
}

impl Editor {
    pub(in crate::editor) fn cue_editor_panel(&self) -> impl IntoElement {
        let bounds = self.cue_editor_bounds.clone();
        // A color-picker session renders a disposable shadow editor here so
        // the real translation editor keeps its undo history untouched.
        let translation = self
            .preview_translation_editor
            .as_ref()
            .unwrap_or(&self.cue_translation_editor);
        div()
            .w_full()
            .flex_1()
            .min_h(px(0.))
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(rgb(BG))
            .border_b_1()
            .border_color(rgb(BORDER))
            .on_children_prepainted(move |children, _, _| {
                if let Some(first) = children.first() {
                    *bounds.lock() = *first;
                }
            })
            .child(self.cue_editor_section(&self.cue_source_editor))
            .child(div().h(px(1.)).w_full().flex_none().bg(rgb(BORDER)))
            .child(self.cue_editor_section(translation))
    }

    /// Creates the read-only editor that displays live color-picker edits.
    ///
    /// It is a normal `EditorState`, so highlighting, soft wrap, selection and
    /// scrolling all behave like the real translation editor. Only its display
    /// matters: it is discarded when the picker closes.
    pub(in crate::editor) fn new_color_preview_editor(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<EditorState> {
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .line_number(false)
                .folding(false)
                .soft_wrap(true)
                .placeholder("Translation")
        });
        editor.update(cx, |state, cx| {
            state.set_editor_style(cue_editor_style());
            state.set_readonly(true, cx);
            highlight::install(state, cx);
        });
        editor
    }

    fn cue_editor_section(&self, editor: &Entity<EditorState>) -> impl IntoElement {
        div()
            .flex_1()
            .min_h(px(0.))
            .flex()
            .flex_col()
            .overflow_hidden()
            .py_1()
            .font_family(UI_FONT)
            .text_size(px(14.))
            // The base editor shapes text with the ambient style; line height
            // has to come from this wrapper, not `EditorState`.
            .line_height(relative(1.5))
            .child(TextEditor::new(editor))
    }

    /// The editor for one cue field.
    pub(in crate::editor) fn cue_editor(&self, field: CueField) -> &Entity<EditorState> {
        match field {
            CueField::Source => &self.cue_source_editor,
            CueField::Translation => &self.cue_translation_editor,
        }
    }

    /// Points both editors at the anchor cue without emitting change events.
    pub(in crate::editor) fn load_cue_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_cue_menu(cx);
        let key = self.anchor_id;
        let (source, translation) = match self.anchor_cue() {
            Some(cue) => (
                cue.editor_text(CueField::Source),
                cue.editor_text(CueField::Translation),
            ),
            None => (String::new(), String::new()),
        };
        let readonly = key.is_none();
        let source_unchanged = self.cue_editor_loaded == key
            && self.cue_source_editor.read(cx).value().as_ref() == source;
        let translation_unchanged = self.cue_editor_loaded == key
            && self.cue_translation_editor.read(cx).value().as_ref() == translation;

        self.cue_editor_loaded = key;
        self.cue_source_editor.update(cx, |state, cx| {
            state.set_readonly(readonly, cx);
            if !source_unchanged {
                state.set_value(source, window, cx);
            }
        });
        self.cue_translation_editor.update(cx, |state, cx| {
            state.set_readonly(readonly, cx);
            if !translation_unchanged {
                state.set_value(translation, window, cx);
            }
        });
    }

    pub(in crate::editor) fn on_cue_editor_event(
        &mut self,
        field: CueField,
        event: &InputEvent,
        cx: &mut Context<Self>,
    ) {
        if !matches!(event, InputEvent::Change) {
            return;
        }
        let Some(anchor) = self.anchor_id else {
            return;
        };
        self.dismiss_cue_menu(cx);
        let text = self.cue_editor(field).read(cx).value().to_string();
        if self
            .anchor_cue()
            .is_some_and(|cue| cue.editor_text(field) == text)
        {
            return;
        }
        trace!(
            "edit: cue {} {} \"{}\"",
            anchor,
            field.label(),
            excerpt(&text)
        );
        self.commit_cue_field(field, text, cx);
        cx.notify();
    }

    /// Writes one field back to the anchor cue and refreshes the overlay.
    pub(in crate::editor) fn commit_cue_field(
        &mut self,
        field: CueField,
        text: String,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.anchor_cue_index() else {
            return;
        };
        let cue = &mut self.cues[index];
        if cue.editor_text(field) == text {
            return;
        }
        cue.set_editor_text(field, text);
        self.refresh_ass_after_edit(CueTableDirty::index(index), cx);
    }

    /// Focuses the source editor, used after inserting a new line.
    pub(in crate::editor) fn focus_source_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cue_source_editor
            .update(cx, |state, cx| state.focus(window, cx));
    }
}
