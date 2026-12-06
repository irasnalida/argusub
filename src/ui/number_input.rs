use std::sync::atomic::{AtomicU64, Ordering};

use gpui_kit::{
    Context, Entity, EventEmitter, IntoElement, MouseButton, Render, Window, div, prelude::*, px,
    rgb,
};

use super::text_input::{TextChanged, TextInput};
use crate::theme::{BORDER, PANEL_HI, TEXT, TEXT_DIM};

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug)]
pub struct NumberChanged {
    pub value: Option<i32>,
}

/// Integer field with step buttons, built on [`TextInput`].
pub struct NumberInput {
    id: u64,
    input: Entity<TextInput>,
    value: Option<i32>,
    min: i32,
    max: i32,
    step: i32,
    enabled: bool,
}

impl EventEmitter<NumberChanged> for NumberInput {}

impl NumberInput {
    pub fn new(
        initial: i32,
        min: i32,
        max: i32,
        step: i32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial = initial.clamp(min, max);
        let input = cx.new(|cx| TextInput::new(initial.to_string(), window, cx).framed(false));
        cx.subscribe(&input, |this, _, _: &TextChanged, cx| {
            this.sync_from_text(cx);
        })
        .detach();
        Self {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            input,
            value: Some(initial),
            min,
            max,
            step,
            enabled: true,
        }
    }

    pub fn value(&self) -> Option<i32> {
        self.value
    }

    /// Replaces the value without emitting [`NumberChanged`]. Callers can push
    /// derived values back into the input without re-triggering their own
    /// change handlers.
    pub fn set_value(&mut self, value: i32, cx: &mut Context<Self>) {
        let value = value.clamp(self.min, self.max);
        if self.value == Some(value) {
            return;
        }
        self.value = Some(value);
        self.input
            .update(cx, |input, cx| input.set_value(value.to_string(), cx));
        cx.notify();
    }

    pub fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.enabled != enabled {
            self.enabled = enabled;
            self.input
                .update(cx, |input, cx| input.set_enabled(enabled, cx));
            cx.notify();
        }
    }

    fn sync_from_text(&mut self, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value().trim().to_string();
        let value = text
            .parse::<i32>()
            .ok()
            .filter(|value| (self.min..=self.max).contains(value));
        if value != self.value {
            self.value = value;
            cx.emit(NumberChanged { value });
        }
        cx.notify();
    }

    fn step_by(&mut self, direction: i32, cx: &mut Context<Self>) {
        if !self.enabled {
            return;
        }
        let value = self
            .value
            .unwrap_or(self.min)
            .saturating_add(self.step.saturating_mul(direction));
        self.set_value(value, cx);
        cx.emit(NumberChanged { value: self.value });
    }

    fn stepper(id: (&'static str, u64), glyph: &'static str) -> gpui_kit::Stateful<gpui_kit::Div> {
        div()
            .id(id)
            .w(px(18.))
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .text_size(px(8.))
            .text_color(rgb(TEXT_DIM))
            .hover(|style| style.bg(rgb(PANEL_HI)).text_color(rgb(TEXT)))
            .child(glyph)
    }
}

impl Render for NumberInput {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let invalid = self.value.is_none();
        let enabled = self.enabled;
        div()
            .h(px(26.))
            .w_full()
            .flex()
            .items_center()
            .rounded_sm()
            .border_1()
            .border_color(rgb(if invalid { 0xdc2626 } else { BORDER }))
            .when(!enabled, |this| this.opacity(0.55))
            .child(div().flex_1().min_w(px(0.)).child(self.input.clone()))
            .child(
                div()
                    .h_full()
                    .w(px(18.))
                    .flex()
                    .flex_col()
                    .border_l_1()
                    .border_color(rgb(BORDER))
                    .child(Self::stepper(("number-up", self.id), "▲").on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| this.step_by(1, cx)),
                    ))
                    .child(Self::stepper(("number-down", self.id), "▼").on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| this.step_by(-1, cx)),
                    )),
            )
    }
}
