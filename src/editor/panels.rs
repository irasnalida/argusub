//! Placeholder toolbars and panels: the strips stand in for widgets that are
//! not implemented yet.

use gpui_kit::{
    AnyElement, Context, IntoElement, MouseButton, MouseDownEvent, Window, div, prelude::*, px, rgb,
};

use crate::theme::*;

use super::{Editor, vector_clip::VectorMode, visual_tool::VisualTool};

/// The views the side panel above the cue controls can show. Both are
/// placeholders until the waveform and dictionary widgets exist.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum SidePanelTab {
    #[default]
    Waveform,
    Dictionary,
}

impl SidePanelTab {
    pub(super) const ALL: [Self; 2] = [Self::Waveform, Self::Dictionary];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Waveform => "Waveform",
            Self::Dictionary => "Dictionary",
        }
    }
}

/// An empty horizontal toolbar strip: placeholder boxes stand in for buttons.
pub(super) fn placeholder_toolbar(id: &'static str, widths: &[f32]) -> impl IntoElement {
    div()
        .id(id)
        .h(px(TOOLBAR_H))
        .w_full()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(6.))
        .px_2()
        .bg(rgb(PANEL))
        .border_b_1()
        .border_color(rgb(BORDER))
        .children(widths.iter().map(|&width| {
            div()
                .w(px(width))
                .h(px(18.))
                .flex_none()
                .rounded_sm()
                .bg(rgb(PANEL_HI))
                .border_1()
                .border_color(rgb(BORDER))
        }))
}

impl Editor {
    /// The top strip: the vector clip edit modes or OCR hint while those tools
    /// are active, otherwise the usual placeholder buttons.
    pub(super) fn top_toolbar(&self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if self.visual_tool == VisualTool::OcrCrop {
            return div()
                .id("top-toolbar")
                .h(px(TOOLBAR_H))
                .w_full()
                .flex_none()
                .flex()
                .items_center()
                .gap_3()
                .px_2()
                .bg(rgb(PANEL))
                .border_b_1()
                .border_color(rgb(BORDER))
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

        if self.visual_tool != VisualTool::ClipVector {
            return placeholder_toolbar(
                "top-toolbar",
                &[40., 36., 36., 52., 36., 36., 64., 80., 48., 48.],
            )
            .into_any_element();
        }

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
            .child(
                div()
                    .mr_2()
                    .flex_none()
                    .text_xs()
                    .text_color(rgb(ACCENT))
                    .child("Vector Clip"),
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
        row.into_any_element()
    }

    pub(super) fn set_vector_mode(&mut self, mode: VectorMode, cx: &mut Context<Self>) {
        if self.vector_mode == mode {
            return;
        }
        self.vector_mode = mode;
        if let Some(state) = &mut self.vector_clip {
            state.interaction = None;
        }
        cx.notify();
    }

    /// The tabbed side panel above the cue controls. It takes all the space
    /// the column has left, so the cue controls and editor stay docked.
    pub(super) fn side_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w_full()
            .flex_1()
            .min_h(px(0.))
            .flex()
            .flex_col()
            .bg(rgb(PANEL))
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(self.side_tabs(cx))
            .child(self.side_panel_content())
    }

    fn side_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut row = div()
            .h(px(24.))
            .w_full()
            .flex_none()
            .flex()
            .items_center()
            .bg(rgb(PANEL))
            .border_b_1()
            .border_color(rgb(BORDER));

        for tab in SidePanelTab::ALL {
            let active = self.side_tab == tab;
            row = row.child(
                div()
                    .id(tab.label())
                    .h_full()
                    .px_3()
                    .flex()
                    .items_center()
                    .border_b_2()
                    .border_color(rgb(if active { ACCENT } else { PANEL }))
                    .bg(rgb(if active { PANEL_HI } else { PANEL }))
                    .text_xs()
                    .text_color(rgb(if active { TEXT } else { TEXT_DIM }))
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(PANEL_HI)).text_color(rgb(TEXT)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                            this.set_side_tab(tab, cx)
                        }),
                    )
                    .child(tab.label()),
            );
        }

        row
    }

    fn side_panel_content(&self) -> impl IntoElement {
        let text = match self.side_tab {
            SidePanelTab::Waveform => "Waveform and subtitle blocks (placeholder)",
            SidePanelTab::Dictionary => "Dictionary (placeholder)",
        };

        div()
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .flex()
            .items_center()
            .justify_center()
            .text_xs()
            .text_color(rgb(TEXT_DIM))
            .child(text)
    }

    pub(in crate::editor) fn set_side_tab(&mut self, tab: SidePanelTab, cx: &mut Context<Self>) {
        if self.side_tab == tab {
            return;
        }
        self.side_tab = tab;
        cx.notify();
    }
}
