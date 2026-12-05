//! Modal style editor: edits one style (script or catalog) with a live libass preview.

use std::sync::Arc;

use gpui_kit::{
    App, Bounds, Context, Entity, MouseButton, Point, Render, RenderImage, SharedString, Size,
    TitlebarOptions, WeakEntity, Window, WindowBounds, WindowHandle, WindowKind, WindowOptions,
    canvas, div, fill, img, point, prelude::*, px, rgb, size,
};

use super::{
    Editor,
    color_picker::{ColorPickerCallbacks, ColorPickerWindow, open_color_picker},
    style_manager::{StyleManagerWindow, StyleTarget},
};
use crate::{
    ass::{AssColor, AssRenderer, AssStyle, ENCODINGS, Rendered, standard_format},
    theme::{ACCENT, BG, BORDER, PANEL, PANEL_HI, TEXT, TEXT_DIM, UI_FONT},
    ui::{
        CaptionButtons, Dropdown, DropdownChanged, FloatChanged, FloatInput, NumberChanged,
        NumberInput, TextChanged, TextInput, TitleAlignment, WindowTitleBar, checkbox,
        dialog_button, form_section, radio_option,
    },
};

const PREVIEW_PLAY_W: f32 = 640.;
const PREVIEW_PLAY_H: f32 = 360.;
const PREVIEW_DISPLAY_W: f32 = 384.;
const PREVIEW_DISPLAY_H: f32 = 130.;

/// Uniform cover scale and centering offsets for fitting the PlayRes frame into
/// the fixed preview display box. Overflow is cropped by the display container.
fn preview_cover(play: (f32, f32), display: (f32, f32)) -> (f32, f32, f32) {
    let scale = (display.0 / play.0).max(display.1 / play.1);
    (
        scale,
        (display.0 - play.0 * scale) / 2.0,
        (display.1 - play.1 * scale) / 2.0,
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NumberField {
    MarginL,
    MarginR,
    MarginV,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FloatField {
    Size,
    ScaleX,
    ScaleY,
    Spacing,
    Angle,
    Outline,
    Shadow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ColorField {
    Primary,
    Secondary,
    Outline,
    Back,
}

/// Who applied the edit, and therefore where it is committed.
#[derive(Clone)]
pub(in crate::editor) enum StyleEditorOwner {
    Manager(WeakEntity<StyleManagerWindow>),
    Editor(WeakEntity<Editor>),
}

impl StyleEditorOwner {
    fn style_usage(&self, name: &str, cx: &App) -> usize {
        match self {
            Self::Manager(manager) => manager
                .read_with(cx, |manager, cx| manager.style_usage(name, cx))
                .unwrap_or(0),
            Self::Editor(editor) => editor
                .read_with(cx, |editor, _| editor.style_usage(name))
                .unwrap_or(0),
        }
    }

    fn commit_style(
        &self,
        target: StyleTarget,
        style: AssStyle,
        retarget: bool,
        cx: &mut App,
    ) -> Result<(), SharedString> {
        match self {
            Self::Manager(manager) => manager
                .update(cx, |manager, cx| {
                    manager.commit_style(target, style, retarget, cx)
                })
                .unwrap_or_else(|_| Err("The style manager is closed".into())),
            Self::Editor(editor) => editor
                .update(cx, |editor, cx| {
                    editor.commit_current_style(target, style, retarget, cx)
                })
                .unwrap_or_else(|_| Err("The subtitle editor is closed".into())),
        }
    }
}

pub(in crate::editor) struct StyleEditorWindow {
    owner: StyleEditorOwner,
    target: StyleTarget,
    format: Vec<String>,
    working: AssStyle,
    name: Entity<TextInput>,
    fonts: Entity<Dropdown>,
    encoding: Entity<Dropdown>,
    size: Entity<FloatInput>,
    scale_x: Entity<FloatInput>,
    scale_y: Entity<FloatInput>,
    spacing: Entity<FloatInput>,
    angle: Entity<FloatInput>,
    outline: Entity<FloatInput>,
    shadow: Entity<FloatInput>,
    margin_l: Entity<NumberInput>,
    margin_r: Entity<NumberInput>,
    margin_v: Entity<NumberInput>,
    colors: [Entity<TextInput>; 4],
    color_valid: [bool; 4],
    color_picker_window: Option<WindowHandle<ColorPickerWindow>>,
    preview_image: Option<Arc<RenderImage>>,
    /// Bitmap rectangle in preview display coordinates (x, y, w, h).
    preview_rect: Option<(f32, f32, f32, f32)>,
    preview_renderer: Option<AssRenderer>,
    preview_dirty: bool,
    /// Pending "retarget dialogue lines after rename" prompt; holds the close flag.
    rename_prompt: Option<bool>,
    error: Option<SharedString>,
}

fn color_text(style: &AssStyle, field: ColorField) -> String {
    match field {
        ColorField::Primary => style.primary_color(),
        ColorField::Secondary => style.secondary_color(),
        ColorField::Outline => style.outline_color(),
        ColorField::Back => style.back_color(),
    }
    .to_ass()
}

fn apply_color(style: &mut AssStyle, field: ColorField, color: AssColor) {
    match field {
        ColorField::Primary => style.set_primary_color(color),
        ColorField::Secondary => style.set_secondary_color(color),
        ColorField::Outline => style.set_outline_color(color),
        ColorField::Back => style.set_back_color(color),
    }
}

fn create_number(
    initial: i32,
    field: NumberField,
    window: &mut Window,
    cx: &mut Context<StyleEditorWindow>,
) -> Entity<NumberInput> {
    let input = cx.new(|cx| NumberInput::new(initial, 0, 9999, 1, window, cx));
    cx.subscribe(&input, move |this, _, change: &NumberChanged, cx| {
        if let Some(value) = change.value {
            match field {
                NumberField::MarginL => this.working.set_margin_l(value),
                NumberField::MarginR => this.working.set_margin_r(value),
                NumberField::MarginV => this.working.set_margin_v(value),
            }
            this.refresh(cx);
        }
    })
    .detach();
    input
}

#[allow(clippy::too_many_arguments)]
fn create_float(
    initial: f64,
    min: f64,
    max: f64,
    step: f64,
    decimals: usize,
    field: FloatField,
    window: &mut Window,
    cx: &mut Context<StyleEditorWindow>,
) -> Entity<FloatInput> {
    let input = cx.new(|cx| FloatInput::new(initial, min, max, step, decimals, window, cx));
    cx.subscribe(&input, move |this, _, change: &FloatChanged, cx| {
        if let Some(value) = change.value {
            match field {
                FloatField::Size => this.working.set_font_size(value),
                FloatField::ScaleX => this.working.set_scale_x(value),
                FloatField::ScaleY => this.working.set_scale_y(value),
                FloatField::Spacing => this.working.set_spacing(value),
                FloatField::Angle => this.working.set_angle(value),
                FloatField::Outline => this.working.set_outline_width(value),
                FloatField::Shadow => this.working.set_shadow_width(value),
            }
            this.refresh(cx);
        }
    })
    .detach();
    input
}

fn create_color(
    style: &AssStyle,
    field: ColorField,
    window: &mut Window,
    cx: &mut Context<StyleEditorWindow>,
) -> Entity<TextInput> {
    let text = cx.new(|cx| TextInput::new(color_text(style, field), window, cx).framed(false));
    cx.subscribe(&text, move |this, _, _: &TextChanged, cx| {
        let index = field_index(field);
        let text = this.colors[index].read(cx).value().trim().to_string();
        match AssColor::parse(&text) {
            Some(color) => {
                apply_color(&mut this.working, field, color);
                this.color_valid[index] = true;
                this.refresh(cx);
            }
            None => {
                this.color_valid[index] = false;
                cx.notify();
            }
        }
    })
    .detach();
    text
}

fn field_index(field: ColorField) -> usize {
    match field {
        ColorField::Primary => 0,
        ColorField::Secondary => 1,
        ColorField::Outline => 2,
        ColorField::Back => 3,
    }
}

impl StyleEditorWindow {
    pub(in crate::editor) fn new(
        owner: StyleEditorOwner,
        target: StyleTarget,
        working: AssStyle,
        format: Vec<String>,
        fonts: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut font_options: Vec<SharedString> =
            fonts.into_iter().map(SharedString::from).collect();
        let font_name = working.font_name().to_string();
        let selected = font_options
            .iter()
            .position(|font| font.eq_ignore_ascii_case(&font_name));
        let selected = selected.or_else(|| {
            if font_name.is_empty() {
                None
            } else {
                font_options.push(SharedString::from(font_name.clone()));
                Some(font_options.len() - 1)
            }
        });
        let fonts = cx.new(|cx| Dropdown::new(Arc::new(font_options), selected, cx));
        cx.subscribe(&fonts, |this, _, change: &DropdownChanged, cx| {
            if let Some(index) = change.selected
                && let Some(font) = this.fonts_option(index, cx)
            {
                this.working.set_font_name(&font);
                this.refresh(cx);
            }
        })
        .detach();

        let encoding_options = Arc::new(
            ENCODINGS
                .iter()
                .map(|(_, label)| SharedString::from(*label))
                .collect::<Vec<_>>(),
        );
        let encoding_value = working.encoding();
        let encoding_selected = ENCODINGS
            .iter()
            .position(|(value, _)| *value == encoding_value)
            .or(Some(0));
        let encoding = cx.new(|cx| Dropdown::new(encoding_options, encoding_selected, cx));
        cx.subscribe(&encoding, |this, _, change: &DropdownChanged, cx| {
            if let Some(index) = change.selected
                && let Some((value, _)) = ENCODINGS.get(index)
            {
                this.working.set_encoding(*value);
                this.refresh(cx);
            }
        })
        .detach();

        let name = cx.new(|cx| TextInput::new(working.name(), window, cx).framed(false));
        cx.subscribe(&name, |this, _, _: &TextChanged, cx| {
            let text = this.name.read(cx).value().to_string();
            this.working.set_name(&text);
            this.refresh(cx);
        })
        .detach();

        let size = create_float(
            working.font_size(),
            0.1,
            1000.0,
            1.0,
            2,
            FloatField::Size,
            window,
            cx,
        );
        let scale_x = create_float(
            working.scale_x(),
            1.0,
            1000.0,
            1.0,
            2,
            FloatField::ScaleX,
            window,
            cx,
        );
        let scale_y = create_float(
            working.scale_y(),
            1.0,
            1000.0,
            1.0,
            2,
            FloatField::ScaleY,
            window,
            cx,
        );
        let spacing = create_float(
            working.spacing(),
            -1000.0,
            1000.0,
            0.5,
            2,
            FloatField::Spacing,
            window,
            cx,
        );
        let angle = create_float(
            working.angle(),
            -3600.0,
            3600.0,
            1.0,
            2,
            FloatField::Angle,
            window,
            cx,
        );
        let outline = create_float(
            working.outline_width(),
            0.0,
            100.0,
            0.5,
            2,
            FloatField::Outline,
            window,
            cx,
        );
        let shadow = create_float(
            working.shadow_width(),
            0.0,
            100.0,
            0.5,
            2,
            FloatField::Shadow,
            window,
            cx,
        );
        let margin_l = create_number(working.margin_l(), NumberField::MarginL, window, cx);
        let margin_r = create_number(working.margin_r(), NumberField::MarginR, window, cx);
        let margin_v = create_number(working.margin_v(), NumberField::MarginV, window, cx);

        let colors = [
            create_color(&working, ColorField::Primary, window, cx),
            create_color(&working, ColorField::Secondary, window, cx),
            create_color(&working, ColorField::Outline, window, cx),
            create_color(&working, ColorField::Back, window, cx),
        ];

        let weak = cx.weak_entity();
        cx.on_window_closed(move |cx, window_id| {
            let _ = weak.update(cx, |this, cx| {
                if this
                    .color_picker_window
                    .is_some_and(|handle| handle.window_id() == window_id)
                {
                    this.color_picker_window = None;
                    cx.notify();
                }
            });
        })
        .detach();

        let weak = cx.weak_entity();
        window.on_window_should_close(cx, move |_, cx| {
            let _ = weak.update(cx, |this, cx| this.close_color_picker(cx));
            true
        });

        Self {
            owner,
            target,
            format,
            working,
            name,
            fonts,
            encoding,
            size,
            scale_x,
            scale_y,
            spacing,
            angle,
            outline,
            shadow,
            margin_l,
            margin_r,
            margin_v,
            colors,
            color_valid: [true; 4],
            color_picker_window: None,
            preview_image: None,
            preview_rect: None,
            preview_renderer: None,
            preview_dirty: true,
            rename_prompt: None,
            error: None,
        }
    }

    fn close_color_picker(&mut self, cx: &mut App) {
        if let Some(handle) = self.color_picker_window.take() {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
    }

    fn apply_picked_color(&mut self, field: ColorField, color: AssColor, cx: &mut Context<Self>) {
        let index = field_index(field);
        apply_color(&mut self.working, field, color);
        self.colors[index].update(cx, |input, cx| {
            input.set_value(color.to_ass(), cx);
        });
        self.color_valid[index] = true;
        self.refresh(cx);
    }

    fn open_style_color_picker(
        &mut self,
        field: ColorField,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let initial = match field {
            ColorField::Primary => self.working.primary_color(),
            ColorField::Secondary => self.working.secondary_color(),
            ColorField::Outline => self.working.outline_color(),
            ColorField::Back => self.working.back_color(),
        };
        let title = match field {
            ColorField::Primary => "Select Primary Color",
            ColorField::Secondary => "Select Secondary Color",
            ColorField::Outline => "Select Outline Color",
            ColorField::Back => "Select Shadow Color",
        };
        let this_change = cx.weak_entity();
        let this_commit = cx.weak_entity();
        let this_cancel = cx.weak_entity();
        let callbacks = ColorPickerCallbacks {
            on_change: Box::new(move |color, cx| {
                let _ = this_change.update(cx, |editor, cx| {
                    editor.apply_picked_color(field, color, cx);
                });
            }),
            on_commit: Box::new(move |color, cx| {
                let _ = this_commit.update(cx, |editor, cx| {
                    editor.apply_picked_color(field, color, cx);
                });
            }),
            on_cancel: Box::new(move |cx| {
                let _ = this_cancel.update(cx, |editor, cx| {
                    editor.apply_picked_color(field, initial, cx);
                });
            }),
        };
        if let Err(error) = open_color_picker(
            &mut self.color_picker_window,
            title,
            initial,
            window,
            cx,
            callbacks,
        ) {
            self.error = Some(format!("Error opening color picker: {error:#}").into());
        }
        cx.notify();
    }

    fn fonts_option(&self, index: usize, cx: &App) -> Option<SharedString> {
        self.fonts.read(cx).option(index)
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.preview_dirty = true;
        cx.notify();
    }

    fn preview_script(&self) -> String {
        let mut style = self.working.clone();
        // Neutralise framing so the preview shows typography, like Aegisub's preview.
        style.set_name("Default");
        style.set_alignment(5);
        style.set_margin_l(0);
        style.set_margin_r(0);
        style.set_margin_v(0);
        let mut format = self.format.clone();
        if format.is_empty() {
            format = standard_format();
        }
        format!(
            "[Script Info]\n\
ScriptType: v4.00+\n\
PlayResX: {PREVIEW_PLAY_W}\n\
PlayResY: {PREVIEW_PLAY_H}\n\
WrapStyle: 0\n\
ScaledBorderAndShadow: yes\n\
\n\
[V4+ Styles]\n\
Format: {}\n\
{}\n\
\n\
[Events]\n\
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n\
Dialogue: 0,0:00:00.00,0:00:10.00,Default,Preview,0,0,0,,The quick brown fox\\Njumps over the lazy dog\n",
            format.join(", "),
            style.to_line()
        )
    }

    fn refresh_preview(&mut self, window: &mut Window) {
        if !self.preview_dirty {
            return;
        }
        self.preview_dirty = false;
        let script = self.preview_script();
        if self.preview_renderer.is_none() {
            match AssRenderer::new() {
                Ok(renderer) => self.preview_renderer = Some(renderer),
                Err(error) => {
                    self.error = Some(format!("Preview renderer failed: {error:#}").into());
                    return;
                }
            }
        }
        let Some(renderer) = self.preview_renderer.as_mut() else {
            return;
        };
        let frame = (PREVIEW_PLAY_W as i32, PREVIEW_PLAY_H as i32);
        if let Err(error) = renderer.load(&script) {
            self.error = Some(format!("Preview failed: {error:#}").into());
            return;
        }
        renderer.set_size(frame, frame);
        match renderer.render(1_000) {
            Rendered::Unchanged => {}
            Rendered::Blank => {
                self.preview_rect = None;
                if let Some(old) = self.preview_image.take() {
                    window.drop_image(old).ok();
                }
            }
            Rendered::Bitmap(bitmap) => {
                let Some(buffer) = image::RgbaImage::from_raw(bitmap.w, bitmap.h, bitmap.bgra)
                else {
                    return;
                };
                let (scale, offset_x, offset_y) = preview_cover(
                    (PREVIEW_PLAY_W, PREVIEW_PLAY_H),
                    (PREVIEW_DISPLAY_W, PREVIEW_DISPLAY_H),
                );
                self.preview_rect = Some((
                    offset_x + bitmap.x as f32 * scale,
                    offset_y + bitmap.y as f32 * scale,
                    bitmap.w as f32 * scale,
                    bitmap.h as f32 * scale,
                ));
                let image = Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]));
                if let Some(old) = self.preview_image.replace(image) {
                    window.drop_image(old).ok();
                }
            }
        }
        self.error = None;
    }

    fn apply(&mut self, close: bool, window: &mut Window, cx: &mut Context<Self>) {
        let new_name = self.working.name().to_string();
        let old_name = self.target.original().cloned();
        let renamed = old_name
            .as_deref()
            .is_some_and(|old| !old.eq_ignore_ascii_case(&new_name));
        if renamed && !self.target.is_storage() && self.rename_prompt.is_none() {
            let old = old_name.unwrap_or_default();
            let used = self.owner.style_usage(&old, cx);
            if used > 0 {
                self.rename_prompt = Some(close);
                cx.notify();
                return;
            }
        }
        self.commit(close, renamed, window, cx);
    }

    fn commit(&mut self, close: bool, retarget: bool, window: &mut Window, cx: &mut Context<Self>) {
        let result =
            self.owner
                .commit_style(self.target.clone(), self.working.clone(), retarget, cx);
        match result {
            Ok(()) => {
                let name = self.working.name().to_string();
                self.target = if self.target.is_storage() {
                    StyleTarget::Storage(name)
                } else {
                    StyleTarget::Current(name)
                };
                self.rename_prompt = None;
                self.error = None;
                if close {
                    self.close_color_picker(cx);
                    window.remove_window();
                } else {
                    cx.notify();
                }
            }
            Err(message) => {
                self.rename_prompt = None;
                self.error = Some(message);
                cx.notify();
            }
        }
    }

    fn rename_overlay(&self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let Some(close) = self.rename_prompt else {
            return div().into_any_element();
        };
        let old = self.target.original().cloned().unwrap_or_default();
        let new = self.working.name().to_string();
        div()
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui_kit::rgba(0x00000099))
            .occlude()
            .child(
                div()
                    .w(px(440.))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .p_4()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(BORDER))
                    .bg(rgb(PANEL))
                    .shadow_md()
                    .child(div().text_sm().whitespace_normal().child(format!(
                        "Do you want to change all instances of the style \"{old}\" to \"{new}\"?"
                    )))
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child(dialog_button(
                                "rename-cancel",
                                "Cancel".into(),
                                false,
                                false,
                                cx.listener(|this, _, _, cx| {
                                    this.rename_prompt = None;
                                    cx.notify();
                                }),
                            ))
                            .child(dialog_button(
                                "rename-no",
                                "No".into(),
                                false,
                                false,
                                cx.listener(move |this, _, window, cx| {
                                    this.rename_prompt = None;
                                    this.commit(close, false, window, cx);
                                }),
                            ))
                            .child(dialog_button(
                                "rename-yes",
                                "Yes".into(),
                                true,
                                false,
                                cx.listener(move |this, _, window, cx| {
                                    this.rename_prompt = None;
                                    this.commit(close, true, window, cx);
                                }),
                            )),
                    ),
            )
            .into_any_element()
    }

    // -----------------------------------------------------------------------
    // Rendering
    // -----------------------------------------------------------------------

    fn field(label: &'static str, control: impl IntoElement) -> gpui_kit::Div {
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .w(px(84.))
                    .flex_none()
                    .text_xs()
                    .text_color(rgb(TEXT_DIM))
                    .child(label),
            )
            .child(div().flex_1().min_w(px(0.)).child(control))
    }

    fn compact_field(label: &'static str, control: impl IntoElement) -> gpui_kit::Div {
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .w(px(60.))
                    .flex_none()
                    .text_xs()
                    .text_color(rgb(TEXT_DIM))
                    .child(label),
            )
            .child(div().flex_1().min_w(px(0.)).child(control))
    }

    fn color_row(
        &self,
        field: ColorField,
        label: &'static str,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Div {
        let index = field_index(field);
        let color = match field {
            ColorField::Primary => self.working.primary_color(),
            ColorField::Secondary => self.working.secondary_color(),
            ColorField::Outline => self.working.outline_color(),
            ColorField::Back => self.working.back_color(),
        };
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .w(px(84.))
                    .flex_none()
                    .text_xs()
                    .text_color(rgb(TEXT_DIM))
                    .child(label),
            )
            .child(
                div()
                    .id(("style-color-swatch", index))
                    .relative()
                    .w(px(22.))
                    .h(px(22.))
                    .flex_none()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(BORDER))
                    .overflow_hidden()
                    .cursor_pointer()
                    .hover(|style| style.border_color(rgb(ACCENT)))
                    .child(swatch_checkerboard())
                    .child(div().size_full().bg(gpui_kit::rgba(color.to_rgba())))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            this.open_style_color_picker(field, window, cx);
                        }),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .h(px(26.))
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(if self.color_valid[index] {
                        BORDER
                    } else {
                        0xdc2626
                    }))
                    .bg(rgb(BG))
                    .child(self.colors[index].clone()),
            )
    }

    fn alignment_grid(&self, cx: &mut Context<Self>) -> gpui_kit::Div {
        let current = self.working.alignment();
        let mut grid = div().flex().flex_col().gap_1();
        for row in [[7, 8, 9], [4, 5, 6], [1, 2, 3]] {
            let mut line = div().flex().gap_1();
            for value in row {
                let selected = current == value;
                line = line.child(
                    div()
                        .id(("alignment", value as usize))
                        .w(px(34.))
                        .h(px(24.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_sm()
                        .border_1()
                        .border_color(rgb(if selected { ACCENT } else { BORDER }))
                        .bg(rgb(if selected { PANEL_HI } else { BG }))
                        .text_xs()
                        .text_color(rgb(if selected { TEXT } else { TEXT_DIM }))
                        .cursor_pointer()
                        .hover(|style| style.border_color(rgb(ACCENT)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.working.set_alignment(value);
                                this.refresh(cx);
                            }),
                        )
                        .child(value.to_string()),
                );
            }
            grid = grid.child(line);
        }
        grid
    }

    fn body(&self, cx: &mut Context<Self>) -> gpui_kit::Stateful<gpui_kit::Div> {
        let name = self.name.clone();
        let font = self.fonts.clone();

        let basic = form_section(
            "Style",
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(Self::field(
                    "Name",
                    div()
                        .h(px(26.))
                        .w_full()
                        .rounded_sm()
                        .border_1()
                        .border_color(rgb(BORDER))
                        .bg(rgb(BG))
                        .child(name),
                ))
                .child(Self::field("Font", font))
                .child(Self::field("Size", self.size.clone()))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(checkbox(
                            "style-bold",
                            "Bold",
                            self.working.bold(),
                            false,
                            cx.listener(|this, _, _, cx| {
                                let value = !this.working.bold();
                                this.working.set_bold(value);
                                this.refresh(cx);
                            }),
                        ))
                        .child(checkbox(
                            "style-italic",
                            "Italic",
                            self.working.italic(),
                            false,
                            cx.listener(|this, _, _, cx| {
                                let value = !this.working.italic();
                                this.working.set_italic(value);
                                this.refresh(cx);
                            }),
                        ))
                        .child(checkbox(
                            "style-underline",
                            "Underline",
                            self.working.underline(),
                            false,
                            cx.listener(|this, _, _, cx| {
                                let value = !this.working.underline();
                                this.working.set_underline(value);
                                this.refresh(cx);
                            }),
                        ))
                        .child(checkbox(
                            "style-strikeout",
                            "Strikeout",
                            self.working.strikeout(),
                            false,
                            cx.listener(|this, _, _, cx| {
                                let value = !this.working.strikeout();
                                this.working.set_strikeout(value);
                                this.refresh(cx);
                            }),
                        )),
                ),
        );

        let colors = form_section(
            "Colors",
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(self.color_row(ColorField::Primary, "Primary", cx))
                .child(self.color_row(ColorField::Secondary, "Secondary", cx))
                .child(self.color_row(ColorField::Outline, "Outline", cx))
                .child(self.color_row(ColorField::Back, "Shadow/Back", cx)),
        );

        let transform = form_section(
            "Misc",
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .child(Self::compact_field("Scale X %", self.scale_x.clone())),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .child(Self::compact_field("Scale Y %", self.scale_y.clone())),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .child(Self::compact_field("Spacing", self.spacing.clone())),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .child(Self::compact_field("Angle", self.angle.clone())),
                        ),
                ),
        );

        let border = form_section(
            "Outline and Shadow",
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .gap_3()
                        .child(radio_option(
                            "border-outline",
                            "Outline",
                            self.working.border_style() == 1,
                            false,
                            cx.listener(|this, _, _, cx| {
                                this.working.set_border_style(1);
                                this.refresh(cx);
                            }),
                        ))
                        .child(radio_option(
                            "border-box",
                            "Opaque box",
                            self.working.border_style() == 3,
                            false,
                            cx.listener(|this, _, _, cx| {
                                this.working.set_border_style(3);
                                this.refresh(cx);
                            }),
                        )),
                )
                .child(Self::field("Outline", self.outline.clone()))
                .child(Self::field("Shadow", self.shadow.clone())),
        );

        let alignment = form_section("Alignment", self.alignment_grid(cx));

        let margins = form_section(
            "Margins",
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(Self::field("Left", self.margin_l.clone()))
                .child(Self::field("Right", self.margin_r.clone()))
                .child(Self::field("Vertical", self.margin_v.clone())),
        );

        let encoding = form_section("Encoding", Self::field("Charset", self.encoding.clone()));

        div()
            .id("style-editor-body")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .px_3()
            .py_2()
            .child(
                div()
                    .mb_3()
                    .flex()
                    .justify_center()
                    .child(self.preview_element()),
            )
            .child(
                div()
                    .flex()
                    .gap_4()
                    .items_start()
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w(px(0.))
                            .flex_col()
                            .gap_4()
                            .child(basic)
                            .child(colors)
                            .child(transform),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w(px(0.))
                            .flex_col()
                            .gap_4()
                            .child(border)
                            .child(
                                div()
                                    .flex()
                                    .gap_3()
                                    .items_start()
                                    .child(alignment)
                                    .child(margins.flex_1().min_w(px(0.))),
                            )
                            .child(encoding),
                    ),
            )
    }

    fn preview_element(&self) -> gpui_kit::Div {
        let mut area = div()
            .w_full()
            .h(px(PREVIEW_DISPLAY_H))
            .flex()
            .items_center()
            .justify_center()
            .rounded_md()
            .border_1()
            .border_color(rgb(BORDER))
            .bg(rgb(0x0b0c0e))
            .overflow_hidden()
            .child(checkerboard_element());
        let mut canvas = div()
            .relative()
            .flex_none()
            .w(px(PREVIEW_DISPLAY_W))
            .h(px(PREVIEW_DISPLAY_H));
        if let (Some(image), Some((x, y, w, h))) = (&self.preview_image, self.preview_rect) {
            canvas = canvas.child(
                div()
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(w))
                    .h(px(h))
                    .child(img(image.clone()).size_full()),
            );
        }
        area = area.child(canvas);
        area
    }
}

/// Opens the style editor window centred on `window`, owned by the caller.
pub(in crate::editor) fn open_style_editor(
    owner: StyleEditorOwner,
    target: StyleTarget,
    working: AssStyle,
    format: Vec<String>,
    window: &mut Window,
    cx: &mut App,
) -> anyhow::Result<WindowHandle<StyleEditorWindow>> {
    const EDITOR_W: f32 = 760.;
    const EDITOR_H: f32 = 684.;
    let parent = window.bounds();
    let x = f32::from(parent.origin.x) + (f32::from(parent.size.width) - EDITOR_W) / 2.0;
    let y = f32::from(parent.origin.y) + (f32::from(parent.size.height) - EDITOR_H) / 2.0;
    let bounds = Bounds {
        origin: Point {
            x: px(x.max(0.0)),
            y: px(y.max(0.0)),
        },
        size: Size {
            width: px(EDITOR_W),
            height: px(EDITOR_H),
        },
    };
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some("Style Editor".into()),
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
    let fonts = cx.text_system().all_font_names();
    cx.open_window(options, move |window, cx| {
        cx.new(|cx| StyleEditorWindow::new(owner, target, working, format, fonts, window, cx))
    })
}

/// Classic transparency checkerboard, painted beneath the libass overlay.
fn checkerboard_element() -> impl IntoElement {
    const CELL: f32 = 12.;
    const LIGHT: u32 = 0x34373d;
    const DARK: u32 = 0x26282d;

    canvas(
        |bounds, _, _| bounds,
        |bounds, _, window, _| {
            let width = f32::from(bounds.size.width);
            let height = f32::from(bounds.size.height);
            let cols = (width / CELL).ceil() as usize;
            let rows = (height / CELL).ceil() as usize;
            for row in 0..rows {
                for col in 0..cols {
                    let x = col as f32 * CELL;
                    let y = row as f32 * CELL;
                    let w = CELL.min(width - x);
                    let h = CELL.min(height - y);
                    if w <= 0. || h <= 0. {
                        continue;
                    }
                    let color = if (row + col) % 2 == 0 { LIGHT } else { DARK };
                    window.paint_quad(fill(
                        Bounds {
                            origin: bounds.origin + point(px(x), px(y)),
                            size: size(px(w), px(h)),
                        },
                        rgb(color),
                    ));
                }
            }
        },
    )
    .absolute()
    .top(px(0.))
    .left(px(0.))
    .w_full()
    .h_full()
}

fn swatch_checkerboard() -> impl IntoElement {
    const CELL: f32 = 6.;
    const LIGHT: u32 = 0x3b3e45;
    const DARK: u32 = 0x26282d;

    canvas(
        |bounds, _, _| bounds,
        |bounds, _, window, _| {
            let width = f32::from(bounds.size.width);
            let height = f32::from(bounds.size.height);
            let cols = (width / CELL).ceil() as usize;
            let rows = (height / CELL).ceil() as usize;
            for row in 0..rows {
                for col in 0..cols {
                    let x = col as f32 * CELL;
                    let y = row as f32 * CELL;
                    let w = CELL.min(width - x);
                    let h = CELL.min(height - y);
                    if w <= 0. || h <= 0. {
                        continue;
                    }
                    let color = if (row + col) % 2 == 0 { LIGHT } else { DARK };
                    window.paint_quad(fill(
                        Bounds {
                            origin: bounds.origin + point(px(x), px(y)),
                            size: size(px(w), px(h)),
                        },
                        rgb(color),
                    ));
                }
            }
        },
    )
    .absolute()
    .top(px(0.))
    .left(px(0.))
    .size_full()
}

impl Render for StyleEditorWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.refresh_preview(window);

        let error = self.error.clone();
        let footer = div()
            .h(px(44.))
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .px_4()
            .border_t_1()
            .border_color(rgb(BORDER))
            .bg(rgb(PANEL))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .text_xs()
                    .text_color(rgb(if error.is_some() { 0xfca5a5 } else { TEXT_DIM }))
                    .child(error.unwrap_or_else(|| {
                        if self.target.is_storage() {
                            "Changes apply to the style catalog.".into()
                        } else {
                            "Changes apply to the current script.".into()
                        }
                    })),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(dialog_button(
                        "style-cancel",
                        "Cancel".into(),
                        false,
                        false,
                        cx.listener(|this, _, window, cx| {
                            this.close_color_picker(cx);
                            window.remove_window();
                        }),
                    ))
                    .child(dialog_button(
                        "style-apply",
                        "Apply".into(),
                        false,
                        false,
                        cx.listener(|this, _, window, cx| this.apply(false, window, cx)),
                    ))
                    .child(dialog_button(
                        "style-ok",
                        "OK".into(),
                        true,
                        false,
                        cx.listener(|this, _, window, cx| this.apply(true, window, cx)),
                    )),
            );

        div()
            .id("style-editor")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .font_family(UI_FONT)
            .child(
                WindowTitleBar::new("Style Editor")
                    .caption_buttons(CaptionButtons::close_only())
                    .title_alignment(TitleAlignment::Start)
                    .render(window),
            )
            .child(self.body(cx))
            .child(footer)
            .child(self.rename_overlay(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::preview_cover;

    #[test]
    fn preview_covers_the_16_9_frame_into_the_display_box() {
        let (scale, offset_x, offset_y) = preview_cover((640.0, 360.0), (384.0, 130.0));
        assert!((scale - 0.6).abs() < 1e-5);
        assert!(offset_x.abs() < 1e-5);
        assert!((offset_y + 43.0).abs() < 1e-4);
    }
}
