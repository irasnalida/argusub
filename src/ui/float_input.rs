use std::sync::atomic::{AtomicU64, Ordering};

use gpui_kit::{
    Context, Entity, EventEmitter, IntoElement, MouseButton, Render, Window, div, prelude::*, px,
    rgb,
};

use super::text_input::{TextChanged, TextInput};
use crate::theme::{BORDER, PANEL_HI, TEXT, TEXT_DIM};

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug)]
pub struct FloatChanged {
    pub value: Option<f64>,
}

/// Decimal sibling of [`NumberInput`], for ASS fields that allow fractions.
pub struct FloatInput {
    id: u64,
    input: Entity<TextInput>,
    value: Option<f64>,
    min: f64,
    max: f64,
    step: f64,
    decimals: usize,
    enabled: bool,
}

impl EventEmitter<FloatChanged> for FloatInput {}

impl FloatInput {
    pub fn new(
        initial: f64,
        min: f64,
        max: f64,
        step: f64,
        decimals: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial = initial.clamp(min, max);
        let text = format_decimal(initial, decimals);
        let input = cx.new(|cx| TextInput::new(text, window, cx).framed(false));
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
            decimals,
            enabled: true,
        }
    }

    #[allow(dead_code)]
    pub fn value(&self) -> Option<f64> {
        self.value
    }

    pub fn set_value(&mut self, value: f64, cx: &mut Context<Self>) {
        let value = value.clamp(self.min, self.max);
        let text = format_decimal(value, self.decimals);
        if self.value == Some(value) {
            return;
        }
        self.value = Some(value);
        self.input.update(cx, |input, cx| input.set_value(text, cx));
        cx.notify();
    }

    #[allow(dead_code)]
    pub fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.enabled != enabled {
            self.enabled = enabled;
            self.input
                .update(cx, |input, cx| input.set_enabled(enabled, cx));
            cx.notify();
        }
    }

    fn sync_from_text(&mut self, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value().trim().replace(',', ".");
        let value = text
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite() && (self.min..=self.max).contains(value));
        if value != self.value {
            self.value = value;
            cx.emit(FloatChanged { value });
        }
        cx.notify();
    }

    fn step_by(&mut self, direction: i32, cx: &mut Context<Self>) {
        if !self.enabled {
            return;
        }
        let value = self.value.unwrap_or(self.min);
        self.set_value(value + self.step * f64::from(direction), cx);
        cx.emit(FloatChanged { value: self.value });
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

impl Render for FloatInput {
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
                    .child(Self::stepper(("float-up", self.id), "▲").on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| this.step_by(1, cx)),
                    ))
                    .child(Self::stepper(("float-down", self.id), "▼").on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| this.step_by(-1, cx)),
                    )),
            )
    }
}

fn format_decimal(value: f64, decimals: usize) -> String {
    if !value.is_finite() {
        return "0".to_string();
    }
    let mut text = format!("{value:.decimals$}");
    while text.contains('.') && text.ends_with('0') {
        text.pop();
    }
    if text.ends_with('.') {
        text.pop();
    }
    if text == "-0" { "0".to_string() } else { text }
}
