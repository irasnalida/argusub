//! The Export dialog: format, text choice, encoding and export filters.

use std::sync::Arc;

use gpui_kit::{
    Bounds, Context, Entity, IntoElement, Point, Render, SharedString, Size, TitlebarOptions,
    WeakEntity, Window, WindowBounds, WindowKind, WindowOptions, div, prelude::*, px, rgb,
};

use super::Editor;
use crate::{
    ass::{SubtitleFormat, TextEncoding, WriteOptions},
    subtitles::TextChoice,
    theme::{BG, BORDER, PANEL, TEXT, TEXT_DIM, UI_FONT},
    ui::{
        CaptionButtons, Dropdown, TitleAlignment, WindowTitleBar, checkbox, dialog_button,
        form_section,
    },
};

const PANEL_W: f32 = 500.;
const PANEL_H: f32 = 390.;

pub(in crate::editor) struct ExportWindow {
    editor: WeakEntity<Editor>,
    format: Entity<Dropdown>,
    text: Entity<Dropdown>,
    encoding: Entity<Dropdown>,
    fix_styles: bool,
}

fn labels<T: Copy>(
    items: impl IntoIterator<Item = T>,
    label: impl Fn(T) -> &'static str,
) -> Arc<Vec<SharedString>> {
    Arc::new(
        items
            .into_iter()
            .map(|item| SharedString::from(label(item)))
            .collect(),
    )
}

fn index_of<T: PartialEq>(items: &[T], value: T) -> Option<usize> {
    items.iter().position(|item| *item == value)
}

impl ExportWindow {
    fn new(
        editor: WeakEntity<Editor>,
        format: SubtitleFormat,
        encoding: TextEncoding,
        cx: &mut Context<Self>,
    ) -> Self {
        let format_options = labels(SubtitleFormat::ALL, SubtitleFormat::label);
        let text_options = Arc::new(vec![
            SharedString::from(TextChoice::Source.label()),
            SharedString::from(TextChoice::Translation.label()),
            SharedString::from(TextChoice::Both.label()),
        ]);
        let encoding_options = labels(TextEncoding::ALL, TextEncoding::label);

        let format_index = index_of(&SubtitleFormat::ALL, format).unwrap_or(0);
        let encoding_index = index_of(&TextEncoding::ALL, encoding).unwrap_or(0);

        Self {
            editor,
            format: cx.new(|cx| Dropdown::new(format_options, Some(format_index), cx)),
            text: cx.new(|cx| Dropdown::new(text_options, Some(1), cx)),
            encoding: cx.new(|cx| Dropdown::new(encoding_options, Some(encoding_index), cx)),
            fix_styles: false,
        }
    }

    fn selected_format(&self, cx: &Context<Self>) -> SubtitleFormat {
        self.format
            .read(cx)
            .selected()
            .and_then(|index| SubtitleFormat::ALL.get(index).copied())
            .unwrap_or(SubtitleFormat::Ass)
    }

    fn selected_text(&self, cx: &Context<Self>) -> TextChoice {
        match self.text.read(cx).selected() {
            Some(0) => TextChoice::Source,
            Some(2) => TextChoice::Both,
            _ => TextChoice::Translation,
        }
    }

    fn selected_encoding(&self, cx: &Context<Self>) -> TextEncoding {
        self.encoding
            .read(cx)
            .selected()
            .and_then(|index| TextEncoding::ALL.get(index).copied())
            .unwrap_or(TextEncoding::Utf8)
    }

    fn export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let options = WriteOptions {
            format: self.selected_format(cx),
            encoding: self.selected_encoding(cx),
            text: self.selected_text(cx),
            fix_styles: self.fix_styles,
            export: true,
        };
        let Some(editor) = self.editor.upgrade() else {
            window.remove_window();
            return;
        };
        // Stay open until the write succeeds, so cancelling the save dialog
        // keeps the chosen options available.
        editor.update(cx, |editor, cx| editor.export_to_file(options, cx));
    }
}

impl Render for ExportWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let format = form_section(
            "Format",
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(self.format.clone())
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(TEXT_DIM))
                        .child("The extension of the file you choose follows this format."),
                ),
        );

        let text = form_section(
            "Text to export",
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(self.text.clone())
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(TEXT_DIM))
                        .child("Both writes the source and translation joined by <tr>."),
                ),
        );

        let encoding = form_section(
            "Text encoding",
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(self.encoding.clone())
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(TEXT_DIM))
                        .child("UTF-8 writes a BOM, like Aegisub's default save encoding."),
                ),
        );

        let filters = form_section(
            "Filters",
            div().flex().flex_col().gap_1().child(checkbox(
                "export-fix-styles",
                "Fix styles",
                self.fix_styles,
                false,
                cx.listener(|this, _, _, cx| {
                    this.fix_styles = !this.fix_styles;
                    cx.notify();
                }),
            )),
        );

        let footer = div()
            .h(px(44.))
            .flex_none()
            .flex()
            .items_center()
            .justify_end()
            .gap_2()
            .px_4()
            .border_t_1()
            .border_color(rgb(BORDER))
            .bg(rgb(PANEL))
            .child(dialog_button(
                "export-cancel",
                "Cancel".into(),
                false,
                false,
                cx.listener(|_, _, window, _| window.remove_window()),
            ))
            .child(dialog_button(
                "export-ok",
                "Export…".into(),
                true,
                false,
                cx.listener(|this, _, window, cx| this.export(window, cx)),
            ));

        div()
            .id("export-window")
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .font_family(UI_FONT)
            .child(
                WindowTitleBar::new("Export Subtitles")
                    .caption_buttons(CaptionButtons::close_only())
                    .title_alignment(TitleAlignment::Start)
                    .render(window),
            )
            .child(
                div()
                    .id("export-body")
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .p_4()
                    .child(format)
                    .child(text)
                    .child(encoding)
                    .child(filters),
            )
            .child(footer)
    }
}

impl Editor {
    pub(in crate::editor) fn open_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(handle) = self.export_window {
            if handle
                .update(cx, |_, window, _| window.activate_window())
                .is_ok()
            {
                self.open_menu = None;
                return;
            }
            self.export_window = None;
        }

        let format = if SubtitleFormat::ALL.contains(&self.subtitle_format) {
            self.subtitle_format
        } else {
            SubtitleFormat::Ass
        };
        let encoding = self.export_encoding;

        let parent_bounds = window.bounds();
        let x = f32::from(parent_bounds.origin.x)
            + (f32::from(parent_bounds.size.width) - PANEL_W) / 2.0;
        let y = f32::from(parent_bounds.origin.y)
            + (f32::from(parent_bounds.size.height) - PANEL_H) / 2.0;
        let bounds = Bounds {
            origin: Point {
                x: px(x.max(0.0)),
                y: px(y.max(0.0)),
            },
            size: Size {
                width: px(PANEL_W),
                height: px(PANEL_H),
            },
        };
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("Export Subtitles".into()),
                appears_transparent: true,
                ..Default::default()
            }),
            focus: true,
            show: true,
            kind: WindowKind::Dialog,
            is_resizable: false,
            is_minimizable: false,
            ..Default::default()
        };

        let editor = cx.weak_entity();
        let result = cx.open_window(options, move |_window, cx| {
            cx.new(|cx| ExportWindow::new(editor, format, encoding, cx))
        });

        self.open_menu = None;
        match result {
            Ok(handle) => self.export_window = Some(handle),
            Err(error) => {
                self.status = format!("Error opening the export dialog: {error:#}").into();
            }
        }
        cx.notify();
    }
}
