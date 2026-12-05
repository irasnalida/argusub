use gpui_kit::{
    AnyElement, IntoElement, SharedString, Window, WindowControlArea, div, prelude::*, px, rgb,
};

use crate::theme::{BORDER, PANEL_HI, TEXT, TEXT_DIM, TITLEBAR, TITLEBAR_H};

mod checkerboard;
mod controls;
mod dropdown;
mod float_input;
mod number_input;
mod text_input;

pub use checkerboard::*;
pub use controls::*;
pub use dropdown::*;
pub use float_input::*;
pub use number_input::*;
pub use text_input::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaptionButtons {
    pub minimize: bool,
    pub maximize: bool,
    pub close: bool,
}

impl CaptionButtons {
    pub const fn all() -> Self {
        Self {
            minimize: true,
            maximize: true,
            close: true,
        }
    }

    pub const fn close_only() -> Self {
        Self {
            minimize: false,
            maximize: false,
            close: true,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TitleAlignment {
    #[default]
    Center,
    Start,
}

pub struct WindowTitleBar {
    title: SharedString,
    leading: Option<AnyElement>,
    menus: Option<AnyElement>,
    caption_buttons: CaptionButtons,
    title_alignment: TitleAlignment,
}

impl WindowTitleBar {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            leading: None,
            menus: None,
            caption_buttons: CaptionButtons::all(),
            title_alignment: TitleAlignment::Center,
        }
    }

    pub fn leading(mut self, leading: impl IntoElement) -> Self {
        self.leading = Some(leading.into_any_element());
        self
    }

    pub fn menus(mut self, menus: impl IntoElement) -> Self {
        self.menus = Some(menus.into_any_element());
        self
    }

    pub fn caption_buttons(mut self, caption_buttons: CaptionButtons) -> Self {
        self.caption_buttons = caption_buttons;
        self
    }

    pub fn title_alignment(mut self, title_alignment: TitleAlignment) -> Self {
        self.title_alignment = title_alignment;
        self
    }

    pub fn render(self, window: &Window) -> impl IntoElement {
        let maximized = window.is_maximized();
        let mut drag = div()
            .id("window-titlebar-drag")
            .flex_1()
            .h_full()
            .flex()
            .items_center()
            .text_xs()
            .text_color(rgb(TEXT_DIM))
            .window_control_area(WindowControlArea::Drag)
            .child(self.title);

        if self.title_alignment == TitleAlignment::Center {
            drag = drag.justify_center();
        } else {
            drag = drag.justify_start().pl_3();
        }

        let mut titlebar = div()
            .id("window-titlebar")
            .flex_none()
            .h(px(TITLEBAR_H))
            .w_full()
            .flex()
            .items_center()
            .bg(rgb(TITLEBAR))
            .border_b_1()
            .border_color(rgb(BORDER))
            .text_color(rgb(TEXT));

        if let Some(leading) = self.leading {
            titlebar = titlebar.child(leading);
        }
        if let Some(menus) = self.menus {
            titlebar = titlebar.child(menus);
        }

        titlebar
            .child(drag)
            .child(caption_buttons(self.caption_buttons, maximized))
    }
}

fn caption_buttons(buttons: CaptionButtons, maximized: bool) -> impl IntoElement {
    let mut container = div().h_full().flex();

    if buttons.minimize {
        container = container.child(caption_button(
            "window-titlebar-min",
            "\u{E921}",
            WindowControlArea::Min,
            false,
        ));
    }
    if buttons.maximize {
        container = container.child(caption_button(
            "window-titlebar-max",
            if maximized { "\u{E923}" } else { "\u{E922}" },
            WindowControlArea::Max,
            false,
        ));
    }
    if buttons.close {
        container = container.child(caption_button(
            "window-titlebar-close",
            "\u{E8BB}",
            WindowControlArea::Close,
            true,
        ));
    }

    container
}

fn caption_button(
    id: &'static str,
    glyph: &'static str,
    area: WindowControlArea,
    danger: bool,
) -> impl IntoElement {
    div()
        .id(id)
        .w(px(46.))
        .h_full()
        .flex()
        .items_center()
        .justify_center()
        .font_family("Segoe MDL2 Assets")
        .text_size(px(10.))
        .text_color(rgb(TEXT))
        .hover(move |style| {
            if danger {
                style.bg(rgb(0xe81123)).text_color(rgb(0xffffff))
            } else {
                style.bg(rgb(PANEL_HI))
            }
        })
        .window_control_area(area)
        .child(glyph)
}
