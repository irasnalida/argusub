//! The Settings window: a sidebar with the OCR and Shortcuts pages.
//!
//! The Gemini API key is loaded from and written to Windows Credential Manager
//! by this window only; there is no environment-variable or command-line path.
//! Shortcuts are a read-only reference for now — the bindings live in `main.rs`.

use gpui_kit::{
    Bounds, Context, Div, Entity, FontWeight, IntoElement, MouseButton, MouseDownEvent, Point,
    Render, SharedString, Size, TitlebarOptions, Window, WindowBounds, WindowKind, WindowOptions,
    div, prelude::*, px, rgb,
};

use super::{Editor, shortcuts_catalog};
use crate::{
    secrets,
    theme::{ACCENT, BG, BORDER, PANEL, PANEL_HI, TAG_FONT, TEXT, TEXT_DIM, TITLEBAR, UI_FONT},
    ui::{CaptionButtons, TextInput, TitleAlignment, WindowTitleBar, dialog_button, form_section},
};

const PANEL_W: f32 = 780.;
const PANEL_H: f32 = 560.;
const MIN_W: f32 = 640.;
const MIN_H: f32 = 440.;
const SIDEBAR_W: f32 = 190.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SettingsPage {
    Ocr,
    Shortcuts,
}

impl SettingsPage {
    const ALL: [Self; 2] = [Self::Ocr, Self::Shortcuts];

    fn label(self) -> &'static str {
        match self {
            Self::Ocr => "OCR",
            Self::Shortcuts => "Shortcuts",
        }
    }
}

pub(in crate::editor) struct SettingsWindow {
    page: SettingsPage,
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
            page: SettingsPage::Ocr,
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

    fn ocr_page(&self, cx: &mut Context<Self>) -> Div {
        form_section(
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
        )
    }
}

fn nav_item(
    page: SettingsPage,
    selected: bool,
    cx: &mut Context<SettingsWindow>,
) -> impl IntoElement {
    div()
        .id(page.label())
        .h(px(30.))
        .flex_none()
        .px_2()
        .flex()
        .items_center()
        .gap_2()
        .rounded_sm()
        .cursor_pointer()
        .text_sm()
        .text_color(rgb(if selected { TEXT } else { TEXT_DIM }))
        .when(selected, |this| this.bg(rgb(PANEL_HI)))
        .hover(|style| style.bg(rgb(PANEL_HI)))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                if this.page != page {
                    this.page = page;
                    cx.notify();
                }
            }),
        )
        .child(
            div()
                .w(px(2.))
                .h(px(14.))
                .flex_none()
                .rounded_full()
                .bg(rgb(if selected { ACCENT } else { TITLEBAR })),
        )
        .child(page.label())
}

fn key_chip(key: &'static str) -> impl IntoElement {
    div()
        .h(px(20.))
        .flex_none()
        .px_2()
        .flex()
        .items_center()
        .rounded_sm()
        .border_1()
        .border_color(rgb(BORDER))
        .bg(rgb(PANEL))
        .font_family(TAG_FONT)
        .text_xs()
        .text_color(rgb(TEXT))
        .child(key)
}

fn shortcuts_page() -> Div {
    let mut page = div().flex().flex_col().gap_6().pb_4();

    for group in shortcuts_catalog::GROUPS {
        let mut section = div().flex().flex_col().gap_1().child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(TEXT_DIM))
                .child(group.title),
        );

        if let Some(note) = group.note {
            section = section.child(div().pb_1().text_xs().text_color(rgb(TEXT_DIM)).child(note));
        }

        let mut rows = div().flex().flex_col();
        for item in group.items {
            let mut keys = div().flex().flex_none().items_center().gap_1();
            if item.keys.is_empty() {
                keys = keys.child(div().text_xs().text_color(rgb(TEXT_DIM)).child("—"));
            } else {
                for key in item.keys {
                    keys = keys.child(key_chip(key));
                }
            }

            rows = rows.child(
                div()
                    .h(px(30.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .child(div().text_sm().text_color(rgb(TEXT)).child(item.action))
                    .child(keys),
            );
        }

        page = page.child(section.child(rows));
    }

    page
}

impl Render for SettingsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut sidebar = div()
            .w(px(SIDEBAR_W))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .gap_1()
            .px_2()
            .py_3()
            .bg(rgb(TITLEBAR))
            .border_r_1()
            .border_color(rgb(BORDER))
            .child(
                div()
                    .px_2()
                    .pb_2()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(TEXT_DIM))
                    .child("ARGUSUB"),
            );

        for page in SettingsPage::ALL {
            sidebar = sidebar.child(nav_item(page, self.page == page, cx));
        }

        let content = match self.page {
            SettingsPage::Ocr => self.ocr_page(cx),
            SettingsPage::Shortcuts => shortcuts_page(),
        };

        let (status, status_color) = if self.page == SettingsPage::Ocr {
            (
                self.status.clone(),
                if self.error { 0xf87171 } else { 0x6ee7b7 },
            )
        } else {
            (
                SharedString::from("Shortcuts are read-only in this build."),
                TEXT_DIM,
            )
        };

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
                    .child(status),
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
                div().flex_1().min_h(px(0.)).flex().child(sidebar).child(
                    div()
                        .id("settings-page")
                        .flex_1()
                        .min_w(px(0.))
                        .h_full()
                        .overflow_y_scroll()
                        .p_5()
                        .child(content),
                ),
            )
            .child(footer)
    }
}

impl Editor {
    pub(in crate::editor) fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
            is_resizable: true,
            is_minimizable: false,
            window_min_size: Some(Size {
                width: px(MIN_W),
                height: px(MIN_H),
            }),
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

    pub(in crate::editor) fn on_open_settings(
        &mut self,
        _: &crate::actions::OpenSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_settings(window, cx);
    }
}
