//! The top toolbar and placeholder panels: tool-specific strips and the
//! timeline stand in for widgets that are not implemented yet.

use gpui_kit::{
    AnyElement, Context, IntoElement, MouseButton, MouseDownEvent, Window, div, prelude::*, px, rgb,
};

use crate::theme::*;

use super::{Editor, vector_clip::VectorMode, vector_draw::ShapePreset, visual_tool::VisualTool};

/// A 1 px separator between the document buttons and the tool controls.
fn toolbar_divider() -> impl IntoElement {
    div()
        .w(px(1.))
        .h(px(16.))
        .mx_1()
        .flex_none()
        .bg(rgb(BORDER))
}

impl Editor {
    /// The top strip: the document buttons first, then the vector clip edit
    /// modes, drawing presets or OCR hint while those tools are active.
    pub(super) fn top_toolbar(&self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let mut row = div()
            .id("top-toolbar")
            .h(px(TOOLBAR_H))
            .w_full()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(4.))
            .px_2()
            .bg(rgb(PANEL))
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(self.file_toolbar(cx))
            .child(toolbar_divider());

        if self.visual_tool == VisualTool::OcrCrop {
            return row
                .child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(rgb(ACCENT))
                        .child("OCR Crop"),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .text_xs()
                        .text_color(rgb(TEXT_DIM))
                        .child("Drag a box around the text · Shift-drag replaces the selected cue"),
                )
                .child(
                    div()
                        .id("ocr-settings")
                        .h(px(20.))
                        .px(px(6.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .rounded_sm()
                        .border_1()
                        .border_color(rgb(BORDER))
                        .bg(rgb(PANEL_HI))
                        .text_xs()
                        .text_color(rgb(TEXT_DIM))
                        .cursor_pointer()
                        .hover(|style| style.border_color(rgb(ACCENT)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _: &MouseDownEvent, window, cx| {
                                this.open_settings(window, cx)
                            }),
                        )
                        .child("Gemini Settings..."),
                )
                .into_any_element();
        }

        if !self.visual_tool.is_shape_editor() {
            return row.into_any_element();
        }

        row = row.child(
            div()
                .mr_2()
                .flex_none()
                .text_xs()
                .text_color(rgb(ACCENT))
                .child(self.visual_tool.label()),
        );

        for mode in VectorMode::ALL {
            if matches!(mode, VectorMode::Convert | VectorMode::Freehand) {
                row = row.child(div().w(px(1.)).h(px(16.)).mx_1().bg(rgb(BORDER)));
            }
            let active = self.vector_mode == mode;
            row = row.child(
                div()
                    .id(("vector-mode", mode as usize))
                    .h(px(20.))
                    .px(px(6.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(if active { ACCENT } else { BORDER }))
                    .bg(rgb(if active { 0x1e3a5f } else { PANEL_HI }))
                    .text_xs()
                    .text_color(rgb(if active { TEXT } else { TEXT_DIM }))
                    .cursor_pointer()
                    .hover(|style| style.border_color(rgb(ACCENT)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                            this.set_vector_mode(mode, cx)
                        }),
                    )
                    .child(mode.label()),
            );
        }

        if self.visual_tool == VisualTool::Draw {
            row = row.child(div().w(px(1.)).h(px(16.)).mx_1().bg(rgb(BORDER)));
            for preset in ShapePreset::ALL {
                let active = self.drawing_preset == Some(preset);
                row = row.child(
                    div()
                        .id(("drawing-preset", preset as usize))
                        .h(px(20.))
                        .px(px(6.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .rounded_sm()
                        .border_1()
                        .border_color(rgb(if active { ACCENT } else { BORDER }))
                        .bg(rgb(if active { 0x1e3a5f } else { PANEL_HI }))
                        .text_xs()
                        .text_color(rgb(if active { TEXT } else { TEXT_DIM }))
                        .cursor_pointer()
                        .hover(|style| style.border_color(rgb(ACCENT)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                                this.set_drawing_preset(preset, cx)
                            }),
                        )
                        .child(preset.label()),
                );
            }
            row = row.child(
                div()
                    .ml_2()
                    .flex_none()
                    .text_xs()
                    .text_color(rgb(TEXT_DIM))
                    .child("or drag a preset"),
            );
        }

        row.into_any_element()
    }

    pub(super) fn set_vector_mode(&mut self, mode: VectorMode, cx: &mut Context<Self>) {
        if self.vector_mode == mode {
            return;
        }
        self.vector_mode = mode;
        self.drawing_preset = None;
        if let Some(state) = &mut self.vector_shape {
            state.interaction = None;
        }
        cx.notify();
    }

    /// Selects a preset for the next drag, or clears it when clicked again.
    pub(super) fn set_drawing_preset(&mut self, preset: ShapePreset, cx: &mut Context<Self>) {
        self.drawing_preset = if self.drawing_preset == Some(preset) {
            None
        } else {
            Some(preset)
        };
        if let Some(state) = &mut self.vector_shape {
            state.interaction = None;
        }
        cx.notify();
    }

    /// The timeline placeholder above the cue controls. The waveform and
    /// subtitle blocks will replace this body later.
    pub(super) fn timeline_placeholder(&self) -> impl IntoElement {
        div()
            .w_full()
            .h(px(TIMELINE_PANEL_H))
            .flex_none()
            .flex()
            .flex_col()
            .bg(rgb(PANEL))
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(
                div()
                    .h(px(24.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .px_3()
                    .text_xs()
                    .text_color(rgb(TEXT_DIM))
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .child("Timeline"),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .text_color(rgb(TEXT_DIM))
                    .child("Waveform and subtitle blocks (placeholder)"),
            )
    }
}
