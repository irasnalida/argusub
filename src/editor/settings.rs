//! The Settings window. Today it holds the Google Gemini API key used by OCR.
//!
//! The key is loaded from and written to Windows Credential Manager by this
//! window only; there is no environment-variable or command-line path.

use gpui_kit::{
    Bounds, Context, Entity, IntoElement, Point, Render, SharedString, Size, TitlebarOptions,
    Window, WindowBounds, WindowKind, WindowOptions, div, prelude::*, px, rgb,
};

use super::Editor;
use crate::{
    secrets,
    theme::{BG, BORDER, PANEL, TEXT, TEXT_DIM, UI_FONT},
    ui::{CaptionButtons, TextInput, TitleAlignment, WindowTitleBar, dialog_button, form_section},
};

const PANEL_W: f32 = 560.;
const PANEL_H: f32 = 360.;

pub(super) struct SettingsWindow {
    key: Entity<TextInput>,
    status: SharedString,
    error: bool,
}

impl SettingsWindow {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let configured = secrets::gemini_key_configured();
        let input = cx.new(|cx| {
            TextInput::new_masked_with_placeholder("", "Enter a new Gemini API key", window, cx)
        });
        Self {
            key: input,
            status: if configured {
                "A Gemini API key is set.".into()
            } else {
                "No Gemini API key is set.".into()
            },
            error: false,
        }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let key = self.key.read(cx).value().to_string();
        let key = key.trim();
        if key.is_empty() {
            self.status = "Enter a new API key before saving.".into();
            self.error = true;
            cx.notify();
            return;
        }
        match secrets::save_gemini_key(key) {
            Ok(()) => {
                self.key.update(cx, |input, cx| input.set_value("", cx));
                self.status = "Gemini API key saved.".into();
                self.error = false;
            }
            Err(error) => {
                self.status = format!("Could not store the key: {error:#}").into();
                self.error = true;
            }
        }
        cx.notify();
    }

    fn remove(&mut self, cx: &mut Context<Self>) {
        match secrets::delete_gemini_key() {
            Ok(()) => {
                self.key.update(cx, |input, cx| input.set_value("", cx));
                self.status = "Gemini API key removed.".into();
                self.error = false;
            }
            Err(error) => {
                self.status = format!("Could not remove the key: {error:#}").into();
                self.error = true;
            }
        }
        cx.notify();
    }
}

impl Render for SettingsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let gemini = form_section(
            "OCR — GOOGLE GEMINI",
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(TEXT_DIM))
                        .child("API key used by the crop OCR tool."),
                )
                .child(self.key.clone())
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(TEXT_DIM))
                        .child(
                            "The stored key is never displayed. Enter a new key to replace it. \
                             It is stored securely in Windows Credential Manager, not in a config file.",
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(dialog_button(
                            "settings-save",
                            "Save".into(),
                            true,
                            false,
                            cx.listener(|this, _, _, cx| this.save(cx)),
                        ))
                        .child(dialog_button(
                            "settings-remove",
                            "Remove".into(),
                            false,
                            false,
                            cx.listener(|this, _, _, cx| this.remove(cx)),
                        )),
                ),
        );

        let status_color = if self.error { 0xf87171 } else { 0x6ee7b7 };
        let footer = div()
            .h(px(44.))
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .px_4()
            .border_t_1()
            .border_color(rgb(BORDER))
            .bg(rgb(PANEL))
            .child(
                div()
                    .min_w(px(0.))
                    .overflow_hidden()
                    .text_xs()
                    .text_color(rgb(status_color))
                    .child(self.status.clone()),
            )
            .child(dialog_button(
                "settings-close",
                "Close".into(),
                false,
                false,
                cx.listener(|_, _, window, _| window.remove_window()),
            ));

        div()
            .id("settings-window")
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .font_family(UI_FONT)
            .child(
                WindowTitleBar::new("Settings")
                    .caption_buttons(CaptionButtons::close_only())
                    .title_alignment(TitleAlignment::Start)
                    .render(window),
            )
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .flex()
                    .flex_col()
                    .gap_4()
                    .p_4()
                    .child(gemini),
            )
            .child(footer)
    }
}

impl Editor {
    pub(super) fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(handle) = self.settings_window {
            if handle
                .update(cx, |_, window, _| window.activate_window())
                .is_ok()
            {
                self.open_menu = None;
                return;
            }
            self.settings_window = None;
        }

        let parent_bounds = window.bounds();
        let x = f32::from(parent_bounds.origin.x)
            + (f32::from(parent_bounds.size.width) - PANEL_W) / 2.0;
        let y = f32::from(parent_bounds.origin.y)
            + (f32::from(parent_bounds.size.height) - PANEL_H) / 2.0;
        let panel_bounds = Bounds {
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
            window_bounds: Some(WindowBounds::Windowed(panel_bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("Settings".into()),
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

        let result = cx.open_window(options, |window, cx| {
            cx.new(|cx| SettingsWindow::new(window, cx))
        });

        self.open_menu = None;
        match result {
            Ok(handle) => self.settings_window = Some(handle),
            Err(error) => {
                self.status = format!("Error opening settings: {error:#}").into();
            }
        }
        cx.notify();
    }

    pub(super) fn on_open_settings(
        &mut self,
        _: &crate::actions::OpenSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_settings(window, cx);
    }
}
