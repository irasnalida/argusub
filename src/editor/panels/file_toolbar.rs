//! The New, Open and Save buttons at the left of the top toolbar.
//!
//! They reuse the look of the vertical visual-tool strip: 24 px square
//! buttons with hand-drawn geometry, since the app has no icon set.

use gpui_kit::{
    AnyElement, Bounds, Context, MouseButton, MouseDownEvent, PathBuilder, Pixels, Point, Rgba,
    Window, canvas, div, prelude::*, px, rgb,
};

use crate::{
    actions::{NewSubtitles, OpenSubtitles, SaveSubtitles},
    theme::*,
};

use super::Editor;

/// Edge length of a file button, matching the vertical tool strip.
const FILE_BUTTON: f32 = 24.;

#[derive(Clone, Copy)]
enum FileIcon {
    New,
    Open,
    Save,
}

impl Editor {
    /// The document buttons shown ahead of the tool-specific toolbar content.
    pub(in crate::editor) fn file_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .gap(px(4.))
            .child(file_button(
                "new-subtitles",
                FileIcon::New,
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    this.on_new_subtitles(&NewSubtitles, window, cx)
                }),
            ))
            .child(file_button(
                "open-subtitles",
                FileIcon::Open,
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    this.on_open_subtitles(&OpenSubtitles, window, cx)
                }),
            ))
            .child(file_button(
                "save-subtitles",
                FileIcon::Save,
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    this.on_save_subtitles(&SaveSubtitles, window, cx)
                }),
            ))
    }
}

fn file_button(
    id: &'static str,
    icon: FileIcon,
    on_click: impl Fn(&MouseDownEvent, &mut Window, &mut gpui_kit::App) + 'static,
) -> AnyElement {
    div()
        .id(id)
        .size(px(FILE_BUTTON))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_sm()
        .border_1()
        .border_color(rgb(BORDER))
        .bg(rgb(PANEL_HI))
        .cursor_pointer()
        .hover(|style| style.border_color(rgb(ACCENT)))
        .on_mouse_down(MouseButton::Left, on_click)
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    paint_file_icon(icon, bounds, window, rgb(TEXT_DIM));
                },
            )
            .size_full(),
        )
        .into_any_element()
}

/// Paints a page with a plus, a folder and a floppy disk using plain geometry.
fn paint_file_icon(icon: FileIcon, bounds: Bounds<Pixels>, window: &mut Window, color: Rgba) {
    let x = f32::from(bounds.origin.x);
    let y = f32::from(bounds.origin.y);
    let w = f32::from(bounds.size.width);
    let h = f32::from(bounds.size.height);
    let cx = x + w / 2.0;
    let cy = y + h / 2.0;
    let point = |x: f32, y: f32| Point { x: px(x), y: px(y) };

    let mut path = PathBuilder::stroke(px(1.3));
    match icon {
        FileIcon::New => {
            // A page with a folded corner and a plus sign.
            path.move_to(point(cx - 5.5, cy - 8.0));
            path.line_to(point(cx + 2.0, cy - 8.0));
            path.line_to(point(cx + 5.5, cy - 4.5));
            path.line_to(point(cx + 5.5, cy + 8.0));
            path.line_to(point(cx - 5.5, cy + 8.0));
            path.close();
            path.move_to(point(cx + 2.0, cy - 8.0));
            path.line_to(point(cx + 2.0, cy - 4.5));
            path.line_to(point(cx + 5.5, cy - 4.5));
            path.move_to(point(cx - 2.5, cy + 1.5));
            path.line_to(point(cx + 2.5, cy + 1.5));
            path.move_to(point(cx, cy - 1.0));
            path.line_to(point(cx, cy + 4.0));
        }
        FileIcon::Open => {
            // A folder with its tab.
            path.move_to(point(cx - 8.0, cy + 6.0));
            path.line_to(point(cx - 8.0, cy - 6.0));
            path.line_to(point(cx - 2.5, cy - 6.0));
            path.line_to(point(cx - 0.5, cy - 3.5));
            path.line_to(point(cx + 8.0, cy - 3.5));
            path.line_to(point(cx + 8.0, cy + 6.0));
            path.close();
        }
        FileIcon::Save => {
            // A floppy disk: clipped corner, shutter and label.
            path.move_to(point(cx - 7.0, cy - 7.0));
            path.line_to(point(cx + 4.0, cy - 7.0));
            path.line_to(point(cx + 7.0, cy - 4.0));
            path.line_to(point(cx + 7.0, cy + 7.0));
            path.line_to(point(cx - 7.0, cy + 7.0));
            path.close();
            path.move_to(point(cx - 3.0, cy - 7.0));
            path.line_to(point(cx - 3.0, cy - 1.5));
            path.line_to(point(cx + 3.0, cy - 1.5));
            path.line_to(point(cx + 3.0, cy - 7.0));
            path.move_to(point(cx - 4.0, cy + 7.0));
            path.line_to(point(cx - 4.0, cy + 2.0));
            path.line_to(point(cx + 4.0, cy + 2.0));
            path.line_to(point(cx + 4.0, cy + 7.0));
        }
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}
