use std::sync::atomic::{AtomicU64, Ordering};

use gpui_kit::base::input::{Input, InputEvent, InputState};
use gpui_kit::{
    Context, Entity, EventEmitter, IntoElement, Render, SharedString, Subscription, Window, div,
    prelude::*, px, rgb,
};

use super::controls::{INPUT_LINE_H, input_style};
use crate::theme::{BORDER, PANEL_HI, TEXT};

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// Emitted after the user edits the text. Read the value back with
/// [`TextInput::value`].
#[derive(Clone, Copy, Debug)]
pub struct TextChanged;

/// A themed single-line text field built on gpui-base's own [`InputState`].
pub struct TextInput {
    id: u64,
    state: Entity<InputState>,
    value: SharedString,
    /// A value to push into the state on the next render. Programmatic updates
    /// happen from handlers that have no `Window`, and `InputState::set_value`
    /// needs one.
    pending: Option<SharedString>,
    enabled: bool,
    framed: bool,
    _events: Subscription,
}

impl EventEmitter<TextChanged> for TextInput {}

impl TextInput {
    pub fn new(
        initial: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::create(initial, None, false, window, cx)
    }

    pub fn with_placeholder(
        initial: impl Into<SharedString>,
        placeholder: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::create(initial, Some(placeholder.into()), false, window, cx)
    }

    /// A password-style field with placeholder text.
    pub fn new_masked_with_placeholder(
        initial: impl Into<SharedString>,
        placeholder: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::create(initial, Some(placeholder.into()), true, window, cx)
    }

    fn create(
        initial: impl Into<SharedString>,
        placeholder: Option<SharedString>,
        masked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial = initial.into();
        let state = cx.new(|cx| {
            let state = InputState::new(window, cx)
                .default_value(initial.clone())
                .masked(masked);
            match placeholder {
                Some(placeholder) => state.placeholder(placeholder),
                None => state,
            }
        });
        state.update(cx, |state, _| state.set_editor_style(input_style()));
        let _events = cx.subscribe(&state, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.value = this.state.read(cx).value();
                cx.emit(TextChanged);
            }
        });
        Self {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            state,
            value: initial,
            pending: None,
            enabled: true,
            framed: true,
            _events,
        }
    }

    /// Draws the 26 px bordered field around the input. Turn it off to let a
    /// parent own the frame, as the number inputs do.
    pub fn framed(mut self, framed: bool) -> Self {
        self.framed = framed;
        self
    }

    pub fn value(&self) -> SharedString {
        self.value.clone()
    }

    /// Replaces the text without emitting [`TextChanged`].
    pub fn set_value(&mut self, value: impl Into<SharedString>, cx: &mut Context<Self>) {
        let value = value.into();
        if value == self.value {
            return;
        }
        self.value = value.clone();
        self.pending = Some(value);
        cx.notify();
    }

    pub fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.enabled != enabled {
            self.enabled = enabled;
            cx.notify();
        }
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(value) = self.pending.take() {
            self.state
                .update(cx, |state, cx| state.set_value(value.clone(), window, cx));
        }
        self.state
            .update(cx, |state, cx| state.set_readonly(!self.enabled, cx));
        let enabled = self.enabled;

        let field = div()
            .id(("text-input", self.id as usize))
            .h(px(26.))
            .w_full()
            .flex()
            .items_center()
            .px_2()
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .h_full()
                    .flex()
                    .items_center()
                    .text_sm()
                    .line_height(px(INPUT_LINE_H))
                    .text_color(rgb(TEXT))
                    .child(Input::new(&self.state)),
            );

        let field = if self.framed {
            field
                .rounded_sm()
                .border_1()
                .border_color(rgb(BORDER))
                .bg(rgb(PANEL_HI))
        } else {
            field
        };

        field.when(!enabled, |this| this.opacity(0.55))
    }
}
