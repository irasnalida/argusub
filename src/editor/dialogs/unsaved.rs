//! The unsaved-changes confirmation and the document actions it guards.

use std::time::Duration;

use gpui_kit::{
    Bounds, Context, IntoElement, Point, Render, SharedString, Size, TitlebarOptions, WeakEntity,
    Window, WindowBounds, WindowKind, WindowOptions, div, prelude::*, px, rgb,
};

use super::Editor;
use crate::{
    theme::{BG, BORDER, PANEL, TEXT, TEXT_DIM, UI_FONT},
    ui::{CaptionButtons, TitleAlignment, WindowTitleBar, dialog_button},
};

const PANEL_W: f32 = 440.;
const PANEL_H: f32 = 180.;

/// What to do once the user has resolved unsaved changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::editor) enum PendingAction {
    NewSubtitles,
    LoadBilingualSubtitles,
    ApplyLoadedSubtitles,
    Exit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::editor) enum UnsavedChoice {
    Save,
    Discard,
    Cancel,
}

pub(in crate::editor) struct UnsavedWindow {
    editor: WeakEntity<Editor>,
    pending: PendingAction,
    document: SharedString,
}

impl UnsavedWindow {
    fn new(editor: WeakEntity<Editor>, pending: PendingAction, document: SharedString) -> Self {
        Self {
            editor,
            pending,
            document,
        }
    }

    fn choose(&mut self, choice: UnsavedChoice, window: &mut Window, cx: &mut Context<Self>) {
        let pending = self.pending;
        let editor = self.editor.clone();
        // Store the choice, then close. The editor runs it from the
        // window-closed observer so the disabled parent window is re-enabled
        // before a file picker or save dialog is opened.
        let _ = editor.update(cx, |editor, _| {
            editor.pending_unsaved = Some((choice, pending));
        });
        window.remove_window();
    }
}

impl Render for UnsavedWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = div()
            .flex_1()
            .min_h(px(0.))
            .flex()
            .flex_col()
            .gap_2()
            .px_4()
            .py_3()
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(TEXT))
                    .child(format!("Do you want to save changes to {}?", self.document)),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(TEXT_DIM))
                    .child("Your changes will be lost if you don't save them."),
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
                "unsaved-cancel",
                "Cancel".into(),
                false,
                false,
                cx.listener(|this, _, window, cx| this.choose(UnsavedChoice::Cancel, window, cx)),
            ))
            .child(dialog_button(
                "unsaved-discard",
                "Don't Save".into(),
                false,
                false,
                cx.listener(|this, _, window, cx| this.choose(UnsavedChoice::Discard, window, cx)),
            ))
            .child(dialog_button(
                "unsaved-save",
                "Save".into(),
                true,
                false,
                cx.listener(|this, _, window, cx| this.choose(UnsavedChoice::Save, window, cx)),
            ));

        div()
            .id("unsaved-window")
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .font_family(UI_FONT)
            .child(
                WindowTitleBar::new("Unsaved changes")
                    .caption_buttons(CaptionButtons::close_only())
                    .title_alignment(TitleAlignment::Start)
                    .render(window),
            )
            .child(body)
            .child(footer)
    }
}

impl Editor {
    /// Runs `action` now when the document is clean, else asks what to do with
    /// the unsaved changes first.
    pub(in crate::editor) fn request_action(
        &mut self,
        action: PendingAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.modified {
            self.prompt_unsaved_activated(action, window, cx);
        } else {
            self.run_action(action, cx);
        }
    }

    /// Activates the main window, then opens the unsaved prompt after the OS
    /// has had a chance to make it the active window. `WindowKind::Dialog`
    /// derives its modal parent from `GetActiveWindow`, so opening the prompt
    /// during a drop or immediately after another dialog closes can otherwise
    /// leave the main window interactive.
    pub(in crate::editor) fn prompt_unsaved_activated(
        &mut self,
        action: PendingAction,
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
                    editor.prompt_unsaved(action, window, cx);
                });
            });
        })
        .detach();
    }

    pub(in crate::editor) fn prompt_unsaved(
        &mut self,
        action: PendingAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(handle) = self.unsaved_window {
            if handle
                .update(cx, |view, window, cx| {
                    view.pending = action;
                    window.activate_window();
                    cx.notify();
                })
                .is_ok()
            {
                return;
            }
            self.unsaved_window = None;
        }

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
                title: Some("Unsaved changes".into()),
                appears_transparent: true,
                ..Default::default()
            }),
            focus: true,
            show: true,
            // The file picker is opened only after this dialog has been torn
            // down and the main window reactivated (see on_window_closed), so
            // the usual modal dialog is safe and keeps the native animation.
            kind: WindowKind::Dialog,
            is_resizable: false,
            is_minimizable: false,
            ..Default::default()
        };

        let editor = cx.weak_entity();
        let document = self.subtitle_name();
        let result = cx.open_window(options, move |_window, cx| {
            cx.new(|_| UnsavedWindow::new(editor, action, document))
        });
        match result {
            Ok(handle) => self.unsaved_window = Some(handle),
            Err(error) => {
                self.status = format!("Error opening the save prompt: {error:#}").into();
            }
        }
        cx.notify();
    }

    pub(in crate::editor) fn on_unsaved_choice(
        &mut self,
        choice: UnsavedChoice,
        action: PendingAction,
        cx: &mut Context<Self>,
    ) {
        match choice {
            UnsavedChoice::Save => self.save_current_then(Some(action), cx),
            UnsavedChoice::Discard => self.run_action(action, cx),
            UnsavedChoice::Cancel => {
                self.pending_drop = None;
                self.pending_loaded_subtitles = None;
            }
        }
        cx.notify();
    }

    /// Runs a file-document action once the editor is allowed to replace its
    /// content.
    pub(in crate::editor) fn run_action(&mut self, action: PendingAction, cx: &mut Context<Self>) {
        match action {
            PendingAction::NewSubtitles => {
                self.pending_drop = None;
                self.new_subtitles_now(cx);
            }
            PendingAction::LoadBilingualSubtitles => {
                self.pending_drop = None;
                self.pick_bilingual_subtitles(cx);
            }
            PendingAction::ApplyLoadedSubtitles => {
                self.pending_drop = None;
                self.apply_pending_loaded_now(cx);
            }
            PendingAction::Exit => {
                self.pending_drop = None;
                self.allow_close = true;
                cx.quit();
            }
        }
    }
}
