//! The Load Subtitles dialog: picks a source and/or translation file.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::{
    Bounds, Context, IntoElement, PathPromptOptions, Point, Render, SharedString, Size,
    TitlebarOptions, WeakEntity, Window, WindowBounds, WindowKind, WindowOptions, div, prelude::*,
    px, rgb,
};

use super::Editor;
use crate::editor::io::load::AlignMode;
use crate::theme::{BG, BORDER, PANEL, TEXT, TEXT_DIM, UI_FONT};
use crate::ui::{
    CaptionButtons, Dropdown, DropdownChanged, TitleAlignment, WindowTitleBar, dialog_button,
    form_section,
};

const PANEL_W: f32 = 540.;
const PANEL_H: f32 = 360.;
const DROP_PANEL_W: f32 = 440.;
const DROP_PANEL_H: f32 = 220.;

#[derive(Clone, Copy)]
enum Slot {
    Source,
    Translation,
}

impl Slot {
    fn index(self) -> usize {
        match self {
            Self::Source => 0,
            Self::Translation => 1,
        }
    }
}

pub(in crate::editor) struct LoadSubtitlesWindow {
    editor: WeakEntity<Editor>,
    source: Option<PathBuf>,
    translation: Option<PathBuf>,
    source_count: Option<usize>,
    translation_count: Option<usize>,
    align: AlignMode,
    align_dropdown: gpui_kit::Entity<Dropdown>,
    error: Option<SharedString>,
    confirm_load: bool,
}

impl LoadSubtitlesWindow {
    fn new(editor: WeakEntity<Editor>, cx: &mut Context<Self>) -> Self {
        let options = Arc::new(vec![
            SharedString::from("Cue order"),
            SharedString::from("Start time"),
        ]);
        let align_dropdown = cx.new(|cx| Dropdown::new(options, Some(0), cx));
        cx.subscribe(&align_dropdown, |this, _, change: &DropdownChanged, cx| {
            this.align = match change.selected {
                Some(1) => AlignMode::StartTime,
                _ => AlignMode::CueOrder,
            };
            this.confirm_load = false;
            cx.notify();
        })
        .detach();

        Self {
            editor,
            source: None,
            translation: None,
            source_count: None,
            translation_count: None,
            align: AlignMode::CueOrder,
            align_dropdown,
            error: None,
            confirm_load: false,
        }
    }

    fn path_text(path: &Option<PathBuf>) -> SharedString {
        match path {
            Some(path) => path.display().to_string().into(),
            None => "No file selected".into(),
        }
    }

    fn set_confirm_load(&mut self, confirm: bool, cx: &mut Context<Self>) {
        self.confirm_load = confirm;
        self.align_dropdown
            .update(cx, |dropdown, cx| dropdown.set_enabled(!confirm, cx));
    }

    fn browse(&mut self, slot: Slot, cx: &mut Context<Self>) {
        if self.confirm_load {
            return;
        }
        let this = cx.weak_entity();
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |_this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(path) = paths.into_iter().next()
            {
                let _ = this.update(cx, |this, cx| {
                    let count = crate::editor::io::load::count_subtitles(&path).ok();
                    match slot {
                        Slot::Source => {
                            this.source = Some(path);
                            this.source_count = count;
                        }
                        Slot::Translation => {
                            this.translation = Some(path);
                            this.translation_count = count;
                        }
                    }
                    this.confirm_load = false;
                    this.error = None;
                    this.align_dropdown
                        .update(cx, |dropdown, cx| dropdown.set_enabled(true, cx));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn clear(&mut self, slot: Slot, cx: &mut Context<Self>) {
        if self.confirm_load {
            return;
        }
        match slot {
            Slot::Source => {
                self.source = None;
                self.source_count = None;
            }
            Slot::Translation => {
                self.translation = None;
                self.translation_count = None;
            }
        }
        self.confirm_load = false;
        self.error = None;
        self.align_dropdown
            .update(cx, |dropdown, cx| dropdown.set_enabled(true, cx));
        cx.notify();
    }

    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.confirm_load {
            self.set_confirm_load(false, cx);
            self.error = None;
            cx.notify();
        } else {
            window.remove_window();
        }
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.source.is_none() && self.translation.is_none() {
            self.error = Some("Select at least one subtitle file".into());
            cx.notify();
            return;
        }

        let Some(editor) = self.editor.upgrade() else {
            window.remove_window();
            return;
        };

        let source_selected = self.source.is_some();
        let translation_selected = self.translation.is_some();
        let both = source_selected && translation_selected;
        let (replacing, current_count, has_content) = {
            let editor = editor.read(cx);
            let replacing = if both {
                editor.has_subtitle_content() && !editor.modified
            } else if source_selected {
                editor.has_source_content()
            } else {
                editor.has_translation_content()
            };
            (replacing, editor.cue_count(), editor.has_subtitle_content())
        };

        let mut warnings = Vec::new();
        if replacing {
            let columns = if both {
                "source and translation"
            } else if source_selected {
                "source text"
            } else {
                "translation text"
            };
            let subject = if both { "these files" } else { "this file" };
            warnings.push(format!(
                "Loading {subject} will replace the current {columns}."
            ));
        }

        if self.align == AlignMode::CueOrder {
            let mismatch = if both {
                match (self.source_count, self.translation_count) {
                    (Some(source), Some(translation)) => source != translation,
                    _ => false,
                }
            } else if has_content {
                let selected = if source_selected {
                    self.source_count
                } else {
                    self.translation_count
                };
                selected.is_some_and(|count| count != current_count)
            } else {
                false
            };

            if mismatch {
                if both {
                    warnings.push(format!(
                        "Cue counts differ: source has {}, translation has {}.",
                        self.source_count.unwrap_or(0),
                        self.translation_count.unwrap_or(0)
                    ));
                } else {
                    let count = if source_selected {
                        self.source_count
                    } else {
                        self.translation_count
                    }
                    .unwrap_or(0);
                    warnings.push(format!(
                        "Cue counts differ: the file has {count}, the current document has {current_count}."
                    ));
                }
                warnings.push("Index alignment will leave unmatched cues empty.".into());
            }
        }

        if !warnings.is_empty() && !self.confirm_load {
            self.set_confirm_load(true, cx);
            warnings.push("Click Load anyway to continue.".into());
            self.error = Some(warnings.join(" ").into());
            cx.notify();
            return;
        }

        let source = self.source.clone();
        let translation = self.translation.clone();
        let align = self.align;
        editor.update(cx, |editor, cx| {
            editor.load_subtitles_from_dialog(source, translation, align, cx);
        });
        window.remove_window();
    }

    fn file_row(
        &self,
        slot: Slot,
        path: &Option<PathBuf>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let has_path = path.is_some();
        let text_color = if has_path { TEXT } else { TEXT_DIM };
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .h(px(26.))
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(BORDER))
                    .bg(rgb(BG))
                    .px_2()
                    .text_sm()
                    .text_color(rgb(text_color))
                    .child(Self::path_text(path))
                    .id(("load-subtitles-path", slot.index())),
            )
            .child(dialog_button(
                ("load-subtitles-browse", slot.index()),
                "Browse...".into(),
                false,
                self.confirm_load,
                cx.listener(move |this, _, _, cx| this.browse(slot, cx)),
            ))
            .child(dialog_button(
                ("load-subtitles-clear", slot.index()),
                "Clear".into(),
                false,
                !has_path || self.confirm_load,
                cx.listener(move |this, _, _, cx| this.clear(slot, cx)),
            ))
    }
}

impl Render for LoadSubtitlesWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let can_load = self.source.is_some() || self.translation.is_some();
        let load_label = if self.confirm_load {
            "Load anyway"
        } else {
            "Load"
        };
        let cancel_label = if self.confirm_load { "Back" } else { "Cancel" };

        let source_section = form_section(
            "SOURCE SUBTITLES",
            self.file_row(Slot::Source, &self.source, cx),
        );
        let translation_section = form_section(
            "TRANSLATION SUBTITLES",
            self.file_row(Slot::Translation, &self.translation, cx),
        );

        let alignment = form_section(
            "ALIGNMENT",
            div().w(px(180.)).child(self.align_dropdown.clone()),
        );

        let error = div()
            .min_h(px(16.))
            .w_full()
            .text_xs()
            .text_color(rgb(0xfca5a5))
            .child(self.error.clone().unwrap_or_else(|| "".into()));

        let body = div()
            .flex_1()
            .min_h(px(0.))
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .child(source_section)
            .child(translation_section)
            .child(alignment)
            .child(error);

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
                "load-subtitles-cancel",
                cancel_label.into(),
                false,
                false,
                cx.listener(|this, _, window, cx| this.cancel(window, cx)),
            ))
            .child(dialog_button(
                "load-subtitles-load",
                load_label.into(),
                true,
                !can_load,
                cx.listener(|this, _, window, cx| this.load(window, cx)),
            ));

        div()
            .id("load-subtitles-window")
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .font_family(UI_FONT)
            .child(
                WindowTitleBar::new("Load Subtitles")
                    .caption_buttons(CaptionButtons::close_only())
                    .title_alignment(TitleAlignment::Start)
                    .render(window),
            )
            .child(body)
            .child(footer)
    }
}

#[derive(Clone, Copy)]
enum DroppedRole {
    Source,
    Translation,
}

pub(in crate::editor) struct DroppedSubtitlesWindow {
    editor: WeakEntity<Editor>,
    path: PathBuf,
}

impl DroppedSubtitlesWindow {
    fn new(editor: WeakEntity<Editor>, path: PathBuf) -> Self {
        Self { editor, path }
    }

    fn choose(&mut self, role: DroppedRole, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.upgrade() else {
            window.remove_window();
            return;
        };
        let path = self.path.clone();
        editor.update(cx, |editor, cx| match role {
            DroppedRole::Source => {
                editor.load_subtitles_from_dialog(Some(path), None, AlignMode::CueOrder, cx);
            }
            DroppedRole::Translation => {
                editor.load_subtitles_from_dialog(None, Some(path), AlignMode::CueOrder, cx);
            }
        });
        window.remove_window();
    }
}

impl Render for DroppedSubtitlesWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let file = self.path.display().to_string();
        let body = div()
            .flex_1()
            .min_h(px(0.))
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(TEXT))
                    .child("Where should this subtitle go?"),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(TEXT_DIM))
                    .overflow_hidden()
                    .child(file),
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
                "drop-subtitles-cancel",
                "Cancel".into(),
                false,
                false,
                cx.listener(|_, _, window, _| window.remove_window()),
            ))
            .child(dialog_button(
                "drop-subtitles-source",
                "Source".into(),
                false,
                false,
                cx.listener(|this, _, window, cx| this.choose(DroppedRole::Source, window, cx)),
            ))
            .child(dialog_button(
                "drop-subtitles-translation",
                "Translation".into(),
                true,
                false,
                cx.listener(|this, _, window, cx| {
                    this.choose(DroppedRole::Translation, window, cx)
                }),
            ));

        div()
            .id("drop-subtitles-window")
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .font_family(UI_FONT)
            .child(
                WindowTitleBar::new("Load Dropped Subtitle")
                    .caption_buttons(CaptionButtons::close_only())
                    .title_alignment(TitleAlignment::Start)
                    .render(window),
            )
            .child(body)
            .child(footer)
    }
}

impl Editor {
    /// Opens the Load Subtitles dialog, focusing it if it is already open.
    pub(in crate::editor) fn open_load_subtitles(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(handle) = self.load_subtitles_window {
            if handle
                .update(cx, |_, window, _| window.activate_window())
                .is_ok()
            {
                return;
            }
            self.load_subtitles_window = None;
        }

        let parent = window.bounds();
        let x = f32::from(parent.origin.x) + (f32::from(parent.size.width) - PANEL_W) / 2.0;
        let y = f32::from(parent.origin.y) + (f32::from(parent.size.height) - PANEL_H) / 2.0;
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
                title: Some("Load Subtitles".into()),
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
            cx.new(|cx| LoadSubtitlesWindow::new(editor, cx))
        });
        match result {
            Ok(handle) => self.load_subtitles_window = Some(handle),
            Err(error) => {
                self.status = format!("Error opening the Load Subtitles dialog: {error:#}").into();
            }
        }
        cx.notify();
    }

    /// Asks where a subtitle dropped on the editor should be loaded.
    pub(in crate::editor) fn open_dropped_subtitle(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.activate_window();
        let handle = self.main_window;
        let editor = cx.weak_entity();
        cx.spawn(async move |_this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(150))
                .await;
            let _ = handle.update(cx, |_, window, cx| {
                let _ = editor.update(cx, |editor, cx| {
                    editor.show_dropped_subtitle(path, window, cx);
                });
            });
        })
        .detach();
    }

    fn show_dropped_subtitle(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(handle) = self.drop_subtitles_window {
            let next = path.clone();
            if handle
                .update(cx, |view, window, cx| {
                    view.path = next;
                    window.activate_window();
                    cx.notify();
                })
                .is_ok()
            {
                return;
            }
            self.drop_subtitles_window = None;
        }

        let parent = window.bounds();
        let x = f32::from(parent.origin.x) + (f32::from(parent.size.width) - DROP_PANEL_W) / 2.0;
        let y = f32::from(parent.origin.y) + (f32::from(parent.size.height) - DROP_PANEL_H) / 2.0;
        let bounds = Bounds {
            origin: Point {
                x: px(x.max(0.0)),
                y: px(y.max(0.0)),
            },
            size: Size {
                width: px(DROP_PANEL_W),
                height: px(DROP_PANEL_H),
            },
        };
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("Load Dropped Subtitle".into()),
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
            cx.new(|_| DroppedSubtitlesWindow::new(editor, path))
        });
        match result {
            Ok(handle) => self.drop_subtitles_window = Some(handle),
            Err(error) => {
                self.status =
                    format!("Error opening the dropped subtitle dialog: {error:#}").into();
            }
        }
        cx.notify();
    }
}
