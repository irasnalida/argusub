use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

use gpui_kit::{
    Context, EventEmitter, IntoElement, MouseButton, MouseDownEvent, Render, SharedString, Window,
    deferred, div, prelude::*, px, rgb,
};

use crate::theme::{ACCENT, BG, BORDER, PANEL, PANEL_HI, TEXT, TEXT_DIM};

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug)]
pub struct DropdownChanged {
    pub selected: Option<usize>,
}

pub struct Dropdown {
    id: u64,
    options: Arc<Vec<SharedString>>,
    selected: Option<usize>,
    open: bool,
    enabled: bool,
}

impl EventEmitter<DropdownChanged> for Dropdown {}

impl Dropdown {
    pub fn new(
        options: Arc<Vec<SharedString>>,
        selected: Option<usize>,
        cx: &mut Context<Self>,
    ) -> Self {
        let selected = selected.filter(|index| *index < options.len());
        let _ = cx;
        Self {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            options,
            selected,
            open: false,
            enabled: true,
        }
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    pub fn option(&self, index: usize) -> Option<SharedString> {
        self.options.get(index).cloned()
    }

    pub fn set_selected(&mut self, selected: Option<usize>, cx: &mut Context<Self>) {
        let selected = selected.filter(|index| *index < self.options.len());
        if selected != self.selected {
            self.selected = selected;
            cx.notify();
        }
    }

    /// Replaces the option list (used when catalogs are created or deleted).
    pub fn set_options(
        &mut self,
        options: Arc<Vec<SharedString>>,
        selected: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        self.options = options;
        self.selected = selected.filter(|index| *index < self.options.len());
        self.open = false;
        cx.notify();
    }

    #[allow(dead_code)]
    pub fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.enabled != enabled {
            self.enabled = enabled;
            cx.notify();
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.open {
            self.open = false;
            cx.notify();
        }
    }

    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        if !self.enabled {
            return;
        }
        self.selected = Some(index);
        self.open = false;
        cx.emit(DropdownChanged {
            selected: self.selected,
        });
        cx.notify();
    }
}

impl Render for Dropdown {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let label = self
            .selected
            .and_then(|index| self.options.get(index))
            .cloned()
            .filter(|label| !label.is_empty())
            .unwrap_or_else(|| SharedString::from("—"));
        let enabled = self.enabled;
        let open = self.open;

        let mut root = div()
            .id(("dropdown", self.id as usize))
            .relative()
            .w_full()
            .occlude()
            .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, _, cx| {
                this.close(cx);
            }))
            .child(
                div()
                    .id(("dropdown-field", self.id as usize))
                    .h(px(26.))
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px_2()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(if open { ACCENT } else { BORDER }))
                    .bg(rgb(BG))
                    .text_sm()
                    .text_color(rgb(if enabled { TEXT } else { TEXT_DIM }))
                    .when(enabled, |this| {
                        this.cursor_pointer()
                            .hover(|style| style.border_color(rgb(ACCENT)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    if !this.enabled {
                                        return;
                                    }
                                    this.open = !this.open;
                                    cx.notify();
                                }),
                            )
                    })
                    .child(div().overflow_hidden().child(label))
                    .child(div().text_color(rgb(TEXT_DIM)).child("▾")),
            );

        if open && enabled {
            let mut menu = div()
                .id(("dropdown-menu", self.id as usize))
                .absolute()
                .top(px(26.))
                .left_0()
                .right_0()
                .max_h(px(240.))
                .overflow_y_scroll()
                .py(px(3.))
                .rounded_sm()
                .border_1()
                .border_color(rgb(BORDER))
                .bg(rgb(PANEL))
                .shadow_md()
                .occlude();

            for (index, option) in self.options.iter().enumerate() {
                let selected = self.selected == Some(index);
                let text = if option.is_empty() {
                    SharedString::from("—")
                } else {
                    option.clone()
                };
                menu = menu.child(
                    div()
                        .id(("dropdown-option", self.id as usize * 100 + index))
                        .mx(px(3.))
                        .px_2()
                        .h(px(24.))
                        .flex()
                        .items_center()
                        .rounded_sm()
                        .cursor_pointer()
                        .text_sm()
                        .text_color(rgb(TEXT))
                        .when(selected, |this| this.bg(rgb(0x2f4a7a)))
                        .hover(|style| style.bg(rgb(PANEL_HI)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.select(index, cx);
                                cx.stop_propagation();
                            }),
                        )
                        .child(text),
                );
            }

            root = root.child(deferred(menu).priority(3));
        }

        root
    }
}
