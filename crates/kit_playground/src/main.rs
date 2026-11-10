//! A small playground for trying gpui-kit's unstyled `base` controls.
//!
//! The window hosts the base code editor (`gpui_kit::base::input::Editor`).
//! The styled `component` layer is intentionally not enabled, so there is no
//! syntax highlighting or chrome from gpui-component.

use gpui_kit::base::input::{Editor, EditorState, InputEditorStyle, InputEvent, TabSize};
use gpui_kit::*;

const SAMPLE: &str = r#"// gpui-kit base editor playground
//
// Things to try:
//   - type, select with the mouse, Shift+Arrow
//   - Ctrl+Z / Ctrl+Shift+Z
//   - Ctrl+F to search
//   - Tab / Shift+Tab to indent
//   - scroll this file
//   - toggle line numbers and line height in the header

fn main() {
    let greeting = "hello";
    println!("{greeting}, gpui-kit!");
}

struct Point {
    x: f32,
    y: f32,
}

impl Point {
    fn length(&self) -> f32 {
        (self.x * self.x + self.y * self.y).sqrt()
    }
}
"#;

/// Line-height multipliers cycled by the header control.
const LINE_HEIGHTS: [f32; 4] = [1.2, 1.6, 2.0, 2.6];

struct Playground {
    editor: Entity<EditorState>,
    _events: Subscription,
    status: String,
    line_numbers: bool,
    line_height: f32,
}

impl Playground {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let line_numbers = true;
        let line_height = 1.6;

        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .line_number(line_numbers)
                .tab_size(TabSize {
                    tab_size: 4,
                    hard_tabs: false,
                })
                .default_value(SAMPLE)
        });

        // Base never projects an `InputEditorStyle`, so its `resolved` fallback
        // paints the selection with the Light theme's `accent` — a near-white
        // grey that disappears on the editor surface. Project the palette's
        // dedicated selection token instead (this is what the styled component
        // layer does on every render).
        let selection = gpui_kit::base::Theme::global(cx).tokens.colors.selection;
        editor.update(cx, |state, _| {
            state.set_editor_style(InputEditorStyle {
                selection,
                ..Default::default()
            });
        });

        let _events = cx.subscribe(&editor, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.refresh_status(cx);
                cx.notify();
            }
        });

        let mut this = Self {
            editor,
            _events,
            status: String::new(),
            line_numbers,
            line_height,
        };
        this.refresh_status(cx);
        this
    }

    fn refresh_status(&mut self, cx: &mut Context<Self>) {
        let (lines, chars) = {
            let state = self.editor.read(cx);
            let text = state.value();
            (text.lines().count().max(1), text.chars().count())
        };
        self.status = format!("{lines} lines · {chars} chars");
    }

    fn toggle_line_numbers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.line_numbers = !self.line_numbers;
        let show = self.line_numbers;
        self.editor
            .update(cx, |state, cx| state.set_line_number(show, window, cx));
        cx.notify();
    }

    fn cycle_line_height(&mut self, cx: &mut Context<Self>) {
        let current = LINE_HEIGHTS
            .iter()
            .position(|height| *height == self.line_height)
            .unwrap_or(0);
        self.line_height = LINE_HEIGHTS[(current + 1) % LINE_HEIGHTS.len()];
        cx.notify();
    }
}

fn chip(
    id: &'static str,
    label: String,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .px(px(8.))
        .py(px(3.))
        .rounded(px(4.))
        .border_1()
        .border_color(rgb(0xe0e0e0))
        .bg(rgb(0xffffff))
        .text_xs()
        .text_color(rgb(0x404040))
        .cursor_pointer()
        .hover(|style| style.bg(rgb(0xf0f0f0)))
        .child(label)
        .on_click(on_click)
}

impl Render for Playground {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(0xffffff))
            .text_color(rgb(0x171717))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(14.))
                    .py(px(10.))
                    .bg(rgb(0xfafafa))
                    .border_b_1()
                    .border_color(rgb(0xe5e5e5))
                    .child(div().text_sm().child("gpui-kit · base editor"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(chip(
                                "toggle-line-numbers",
                                format!("lines: {}", if self.line_numbers { "on" } else { "off" }),
                                cx.listener(|this, _, window, cx| {
                                    this.toggle_line_numbers(window, cx)
                                }),
                            ))
                            .child(chip(
                                "cycle-line-height",
                                format!("line height: {:.1}×", self.line_height),
                                cx.listener(|this, _, _, cx| this.cycle_line_height(cx)),
                            )),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .m(px(12.))
                    .border_1()
                    .border_color(rgb(0xe5e5e5))
                    .overflow_hidden()
                    .font_family("Consolas")
                    .text_size(px(13.))
                    // The base editor reads the ambient GPUI text style, so
                    // line height is inherited from this wrapper rather than
                    // configured on `EditorState`. `relative` multiplies the
                    // inherited font size; `px(..)` would give absolute rows.
                    .line_height(relative(self.line_height))
                    .child(Editor::new(&self.editor)),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(14.))
                    .py(px(6.))
                    .text_xs()
                    .text_color(rgb(0x737373))
                    .child(self.status.clone())
                    .child("Ctrl+F search · Ctrl+Z undo · Tab indent"),
            )
    }
}

fn main() {
    gpui_kit::application().run(|cx| {
        gpui_kit::init(cx);

        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(size(px(1000.), px(680.)), cx)),
            titlebar: Some(TitlebarOptions {
                title: Some("gpui-kit base editor".into()),
                ..Default::default()
            }),
            ..Default::default()
        };

        gpui_kit::open_window(options, cx, |window, cx| {
            cx.new(|cx| Playground::new(window, cx))
        })
        .expect("failed to open the playground window");
    });
}
