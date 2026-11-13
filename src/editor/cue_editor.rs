//! The cue text editor under the timeline.
//!
//! One editor edits the anchor cue, switching between its source and translation
//! with Ctrl+E. Text typed into an SRT cue rebuilds the generated ASS script
//! (debounced) so the overlay follows along; ASS/SSA files are handed to libass
//! verbatim, so there only the model and the table change.

use std::time::Duration;

use gpui_kit::base::input::{Editor as TextEditor, EditorState, InputEditorStyle, InputEvent};
use gpui_kit::{Context, Entity, IntoElement, Window, div, prelude::*, px, relative, rgb, rgba};

use crate::{actions::ToggleCueField, ass::AssScript, theme::*};

use super::Editor;

/// How long typing pauses before the generated script is rebuilt.
const REBUILD_DELAY: Duration = Duration::from_millis(150);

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
                    .px_3()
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
                    .px_2()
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
        *slot = text;

        self.schedule_ass_rebuild(cx);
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

    /// Rebuilds the generated script once typing pauses, so the overlay keeps up
    /// without re-parsing the whole script on every keystroke.
    fn schedule_ass_rebuild(&mut self, cx: &mut Context<Self>) {
        if !self.ass_generated {
            return;
        }
        self.ass_regen_gen = self.ass_regen_gen.wrapping_add(1);
        let generation = self.ass_regen_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(REBUILD_DELAY).await;
            let _ = this.update(cx, |this, cx| {
                if this.ass_regen_gen == generation {
                    this.rebuild_generated_ass(cx);
                }
            });
        })
        .detach();
    }

    fn rebuild_generated_ass(&mut self, cx: &mut Context<Self>) {
        let (width, height) = if self.ass_play_res.0 > 0 && self.ass_play_res.1 > 0 {
            self.ass_play_res
        } else {
            (1920, 1080)
        };
        self.ass_script =
            std::sync::Arc::new(AssScript::default_for(width, height).render(&self.cues));
        self.ass_script_gen = self.ass_script_gen.wrapping_add(1);
        cx.notify();
    }
}
