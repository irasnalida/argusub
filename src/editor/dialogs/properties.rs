use std::sync::Arc;

use gpui_kit::{
    Bounds, Context, Div, Entity, Point, Render, SharedString, Size, TitlebarOptions, WeakEntity,
    Window, WindowBounds, WindowKind, WindowOptions, div, prelude::*, px, rgb,
};
use gpui_video::ColorInfo;

use super::Editor;
use crate::{
    ass::{AspectRatioMode, Margins, ResampleSettings, YcbcrMatrix},
    theme::{BG, BORDER, PANEL, TEXT, TEXT_DIM, UI_FONT},
    ui::{
        CaptionButtons, Dropdown, DropdownChanged, NumberChanged, NumberInput, TitleAlignment,
        WindowTitleBar, checkbox, dialog_button, form_section, radio_option,
    },
};

const PANEL_W: f32 = 500.;
const PANEL_H: f32 = 600.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NumberField {
    SourceX,
    SourceY,
    DestX,
    DestY,
    MarginLeft,
    MarginRight,
    MarginTop,
    MarginBottom,
}

struct PropertiesInit {
    source: (u32, u32),
    dest: (u32, u32),
    source_matrix: Option<YcbcrMatrix>,
    dest_matrix: Option<YcbcrMatrix>,
    script_size: (u32, u32),
    video_size: Option<(u32, u32)>,
    video_matrix: Option<YcbcrMatrix>,
}

pub(in crate::editor) struct PropertiesWindow {
    editor: WeakEntity<Editor>,
    source_x: Entity<NumberInput>,
    source_y: Entity<NumberInput>,
    dest_x: Entity<NumberInput>,
    dest_y: Entity<NumberInput>,
    margin_left: Entity<NumberInput>,
    margin_right: Entity<NumberInput>,
    margin_top: Entity<NumberInput>,
    margin_bottom: Entity<NumberInput>,
    source_matrix: Entity<Dropdown>,
    dest_matrix: Entity<Dropdown>,
    aspect_mode: AspectRatioMode,
    symmetrical: bool,
    script_size: (u32, u32),
    script_matrix: Option<YcbcrMatrix>,
    video_size: Option<(u32, u32)>,
    video_matrix: Option<YcbcrMatrix>,
    error: Option<SharedString>,
}

fn create_number(
    field: NumberField,
    value: i32,
    min: i32,
    max: i32,
    window: &mut Window,
    cx: &mut Context<PropertiesWindow>,
) -> Entity<NumberInput> {
    let input = cx.new(|cx| NumberInput::new(value, min, max, 1, window, cx));
    cx.subscribe(&input, move |state, _, change: &NumberChanged, cx| {
        state.on_number_changed(field, change.value, cx);
    })
    .detach();
    input
}

fn create_dropdown(
    options: Arc<Vec<SharedString>>,
    selected: Option<usize>,
    cx: &mut Context<PropertiesWindow>,
) -> Entity<Dropdown> {
    let dropdown = cx.new(|cx| Dropdown::new(options, selected, cx));
    cx.subscribe(&dropdown, |state, _, change: &DropdownChanged, cx| {
        state.on_matrix_changed(change.selected, cx);
    })
    .detach();
    dropdown
}

fn matrix_options() -> Arc<Vec<SharedString>> {
    let mut options = vec![SharedString::from("None")];
    options.extend(
        YcbcrMatrix::ALL
            .iter()
            .map(|matrix| SharedString::from(matrix.label())),
    );
    Arc::new(options)
}

fn matrix_index(matrix: Option<YcbcrMatrix>) -> Option<usize> {
    matrix
        .and_then(|matrix| YcbcrMatrix::ALL.iter().position(|item| *item == matrix))
        .map(|index| index + 1)
        .or(Some(0))
}

fn matrix_from_index(index: Option<usize>) -> Option<YcbcrMatrix> {
    match index {
        Some(0) | None => None,
        Some(index) => YcbcrMatrix::ALL.get(index - 1).copied(),
    }
}

fn matrix_from_color(color: ColorInfo) -> YcbcrMatrix {
    match (color.bt709, color.full_range) {
        (true, true) => YcbcrMatrix::Pc709,
        (true, false) => YcbcrMatrix::Tv709,
        (false, true) => YcbcrMatrix::Pc601,
        (false, false) => YcbcrMatrix::Tv601,
    }
}

fn aspect_label(mode: AspectRatioMode) -> &'static str {
    match mode {
        AspectRatioMode::Stretch => "Stretch",
        AspectRatioMode::AddBorders => "Add borders",
        AspectRatioMode::RemoveBorders => "Remove borders",
        AspectRatioMode::Manual => "Manual",
    }
}

impl PropertiesWindow {
    fn new(
        editor: WeakEntity<Editor>,
        init: PropertiesInit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let PropertiesInit {
            source,
            dest,
            source_matrix,
            dest_matrix,
            script_size,
            video_size,
            video_matrix,
        } = init;
        let options = matrix_options();
        let me = Self {
            editor,
            source_x: create_number(
                NumberField::SourceX,
                source.0 as i32,
                1,
                i32::MAX,
                window,
                cx,
            ),
            source_y: create_number(
                NumberField::SourceY,
                source.1 as i32,
                1,
                i32::MAX,
                window,
                cx,
            ),
            dest_x: create_number(NumberField::DestX, dest.0 as i32, 1, i32::MAX, window, cx),
            dest_y: create_number(NumberField::DestY, dest.1 as i32, 1, i32::MAX, window, cx),
            margin_left: create_number(NumberField::MarginLeft, 0, -9999, 9999, window, cx),
            margin_right: create_number(NumberField::MarginRight, 0, -9999, 9999, window, cx),
            margin_top: create_number(NumberField::MarginTop, 0, -9999, 9999, window, cx),
            margin_bottom: create_number(NumberField::MarginBottom, 0, -9999, 9999, window, cx),
            source_matrix: create_dropdown(options.clone(), matrix_index(source_matrix), cx),
            dest_matrix: create_dropdown(options, matrix_index(dest_matrix), cx),
            aspect_mode: AspectRatioMode::Stretch,
            symmetrical: true,
            script_size,
            script_matrix: source_matrix,
            video_size,
            video_matrix,
            error: None,
        };
        me.update_controls(cx);
        me
    }

    fn value(&self, field: NumberField, cx: &Context<Self>) -> Option<i32> {
        match field {
            NumberField::SourceX => self.source_x.read(cx).value(),
            NumberField::SourceY => self.source_y.read(cx).value(),
            NumberField::DestX => self.dest_x.read(cx).value(),
            NumberField::DestY => self.dest_y.read(cx).value(),
            NumberField::MarginLeft => self.margin_left.read(cx).value(),
            NumberField::MarginRight => self.margin_right.read(cx).value(),
            NumberField::MarginTop => self.margin_top.read(cx).value(),
            NumberField::MarginBottom => self.margin_bottom.read(cx).value(),
        }
    }

    fn set_value(&self, field: NumberField, value: i32, cx: &mut Context<Self>) {
        let input = match field {
            NumberField::SourceX => &self.source_x,
            NumberField::SourceY => &self.source_y,
            NumberField::DestX => &self.dest_x,
            NumberField::DestY => &self.dest_y,
            NumberField::MarginLeft => &self.margin_left,
            NumberField::MarginRight => &self.margin_right,
            NumberField::MarginTop => &self.margin_top,
            NumberField::MarginBottom => &self.margin_bottom,
        };
        input.update(cx, |input, cx| input.set_value(value, cx));
    }

    fn source(&self, cx: &Context<Self>) -> Option<(u32, u32)> {
        let x = u32::try_from(self.value(NumberField::SourceX, cx)?).ok()?;
        let y = u32::try_from(self.value(NumberField::SourceY, cx)?).ok()?;
        (x > 0 && y > 0).then_some((x, y))
    }

    fn dest(&self, cx: &Context<Self>) -> Option<(u32, u32)> {
        let x = u32::try_from(self.value(NumberField::DestX, cx)?).ok()?;
        let y = u32::try_from(self.value(NumberField::DestY, cx)?).ok()?;
        (x > 0 && y > 0).then_some((x, y))
    }

    fn margins(&self, cx: &Context<Self>) -> Margins {
        Margins {
            left: self.value(NumberField::MarginLeft, cx).unwrap_or(0),
            right: self.value(NumberField::MarginRight, cx).unwrap_or(0),
            top: self.value(NumberField::MarginTop, cx).unwrap_or(0),
            bottom: self.value(NumberField::MarginBottom, cx).unwrap_or(0),
        }
    }

    fn ar_changed(&self, cx: &Context<Self>) -> bool {
        let (Some(source), Some(dest)) = (self.source(cx), self.dest(cx)) else {
            return false;
        };
        let old_ar = f64::from(source.0) / f64::from(source.1);
        let new_ar = f64::from(dest.0) / f64::from(dest.1);
        (old_ar - new_ar).abs() / new_ar > 0.01
    }

    fn margins_enabled(&self, cx: &Context<Self>) -> bool {
        self.ar_changed(cx) && self.aspect_mode == AspectRatioMode::Manual
    }

    fn update_controls(&self, cx: &mut Context<Self>) {
        let margins = self.margins_enabled(cx);
        let sides = margins && !self.symmetrical;
        self.margin_left
            .update(cx, |input, cx| input.set_enabled(margins, cx));
        self.margin_top
            .update(cx, |input, cx| input.set_enabled(margins, cx));
        self.margin_right
            .update(cx, |input, cx| input.set_enabled(sides, cx));
        self.margin_bottom
            .update(cx, |input, cx| input.set_enabled(sides, cx));
    }

    fn mirror_margins(&self, field: NumberField, value: Option<i32>, cx: &mut Context<Self>) {
        let opposite = match field {
            NumberField::MarginLeft => NumberField::MarginRight,
            NumberField::MarginRight => NumberField::MarginLeft,
            NumberField::MarginTop => NumberField::MarginBottom,
            NumberField::MarginBottom => NumberField::MarginTop,
            _ => return,
        };
        if let Some(value) = value {
            self.set_value(opposite, value, cx);
        }
    }

    fn matrix(&self, source: bool, cx: &Context<Self>) -> Option<YcbcrMatrix> {
        if source {
            matrix_from_index(self.source_matrix.read(cx).selected())
        } else {
            matrix_from_index(self.dest_matrix.read(cx).selected())
        }
    }

    fn settings(&self, cx: &Context<Self>) -> Result<ResampleSettings, String> {
        let source = self
            .source(cx)
            .ok_or_else(|| "Source resolution must be greater than zero".to_string())?;
        let dest = self
            .dest(cx)
            .ok_or_else(|| "Destination resolution must be greater than zero".to_string())?;
        let margins = self.margins(cx);
        for margin in [margins.left, margins.right, margins.top, margins.bottom] {
            if !(-9999..=9999).contains(&margin) {
                return Err("Margins must be between -9999 and 9999".to_string());
            }
        }
        Ok(ResampleSettings {
            source_x: source.0,
            source_y: source.1,
            dest_x: dest.0,
            dest_y: dest.1,
            source_matrix: self.matrix(true, cx),
            dest_matrix: self.matrix(false, cx),
            aspect_mode: self.aspect_mode,
            margins,
        })
    }

    fn on_number_changed(
        &mut self,
        field: NumberField,
        value: Option<i32>,
        cx: &mut Context<Self>,
    ) {
        self.error = None;
        if self.symmetrical && matches!(field, NumberField::MarginLeft | NumberField::MarginTop) {
            self.mirror_margins(field, value, cx);
        }
        if matches!(
            field,
            NumberField::SourceX | NumberField::SourceY | NumberField::DestX | NumberField::DestY
        ) {
            self.update_controls(cx);
        }
        cx.notify();
    }

    fn on_matrix_changed(&mut self, _selected: Option<usize>, cx: &mut Context<Self>) {
        self.error = None;
        cx.notify();
    }

    fn set_aspect(&mut self, mode: AspectRatioMode, cx: &mut Context<Self>) {
        self.aspect_mode = mode;
        self.error = None;
        self.update_controls(cx);
        cx.notify();
    }

    fn toggle_symmetrical(&mut self, cx: &mut Context<Self>) {
        self.symmetrical = !self.symmetrical;
        if !self.symmetrical {
            for field in [NumberField::MarginLeft, NumberField::MarginTop] {
                let value = self.value(field, cx);
                self.mirror_margins(field, value, cx);
            }
        }
        self.update_controls(cx);
        cx.notify();
    }

    fn use_script(&mut self, cx: &mut Context<Self>) {
        let (width, height) = self.script_size;
        self.set_value(NumberField::SourceX, width.max(1) as i32, cx);
        self.set_value(NumberField::SourceY, height.max(1) as i32, cx);
        let matrix = self.script_matrix;
        self.source_matrix.update(cx, move |dropdown, cx| {
            dropdown.set_selected(matrix_index(matrix), cx);
        });
        self.error = None;
        self.update_controls(cx);
        cx.notify();
    }

    fn use_video(&mut self, cx: &mut Context<Self>) {
        let Some((width, height)) = self.video_size else {
            return;
        };
        self.set_value(NumberField::DestX, width as i32, cx);
        self.set_value(NumberField::DestY, height as i32, cx);
        if let Some(matrix) = self.video_matrix {
            self.dest_matrix.update(cx, move |dropdown, cx| {
                dropdown.set_selected(matrix_index(Some(matrix)), cx);
            });
        }
        self.error = None;
        self.update_controls(cx);
        cx.notify();
    }

    fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let settings = match self.settings(cx) {
            Ok(settings) => settings,
            Err(error) => {
                self.error = Some(error.into());
                cx.notify();
                return;
            }
        };
        let Some(editor) = self.editor.upgrade() else {
            window.remove_window();
            return;
        };
        match editor.update(cx, |editor, cx| editor.resample_subtitles(settings, cx)) {
            Ok(_) => window.remove_window(),
            Err(error) => {
                self.error = Some(error.into());
                cx.notify();
            }
        }
    }

    fn body(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let ar_changed = self.ar_changed(cx);
        let margins_enabled = self.margins_enabled(cx);
        let from_script_disabled = self.source(cx) == Some(self.script_size);
        let from_video_disabled = self.video_size.is_none() || self.dest(cx) == self.video_size;
        let mut body = div()
            .id("properties-body")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_4()
            .p_4();

        body = body.child(form_section(
            "Source resolution",
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().flex_1().min_w(px(0.)).child(self.source_x.clone()))
                .child(div().text_sm().text_color(rgb(TEXT_DIM)).child("×"))
                .child(div().flex_1().min_w(px(0.)).child(self.source_y.clone()))
                .child(dialog_button(
                    "properties-source-script",
                    "From script".into(),
                    false,
                    from_script_disabled,
                    cx.listener(|this, _, _, cx| this.use_script(cx)),
                )),
        ));

        body = body.child(form_section(
            "Destination resolution",
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().flex_1().min_w(px(0.)).child(self.dest_x.clone()))
                .child(div().text_sm().text_color(rgb(TEXT_DIM)).child("×"))
                .child(div().flex_1().min_w(px(0.)).child(self.dest_y.clone()))
                .child(dialog_button(
                    "properties-dest-video",
                    "From video".into(),
                    false,
                    from_video_disabled,
                    cx.listener(|this, _, _, cx| this.use_video(cx)),
                )),
        ));

        body = body.child(form_section(
            "YCbCr matrix",
            div()
                .flex()
                .gap_3()
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(div().text_xs().text_color(rgb(TEXT_DIM)).child("Source"))
                        .child(self.source_matrix.clone()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(TEXT_DIM))
                                .child("Destination"),
                        )
                        .child(self.dest_matrix.clone()),
                ),
        ));

        let mut aspect = div().flex().flex_wrap().gap_x_4().gap_y_1();
        for (index, mode) in [
            AspectRatioMode::Stretch,
            AspectRatioMode::AddBorders,
            AspectRatioMode::RemoveBorders,
            AspectRatioMode::Manual,
        ]
        .into_iter()
        .enumerate()
        {
            aspect = aspect.child(radio_option(
                ("properties-aspect", index),
                aspect_label(mode),
                self.aspect_mode == mode,
                !ar_changed,
                cx.listener(move |this, _, _, cx| this.set_aspect(mode, cx)),
            ));
        }
        body = body.child(form_section("Aspect ratio", aspect));

        let margin_fields = div()
            .flex()
            .gap_2()
            .child(margin_field("Left", &self.margin_left))
            .child(margin_field("Right", &self.margin_right))
            .child(margin_field("Top", &self.margin_top))
            .child(margin_field("Bottom", &self.margin_bottom));
        body = body.child(form_section(
            "Margins",
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(margin_fields)
                .child(checkbox(
                    "properties-symmetrical",
                    "Symmetrical",
                    self.symmetrical,
                    !margins_enabled,
                    cx.listener(|this, _, _, cx| this.toggle_symmetrical(cx)),
                )),
        ));

        if let Some(error) = &self.error {
            body = body.child(
                div()
                    .text_sm()
                    .text_color(rgb(0xfca5a5))
                    .child(error.clone()),
            );
        }

        body
    }
}

impl Render for PropertiesWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let footer = div()
            .h(px(44.))
            .flex_none()
            .flex()
            .items_center()
            .justify_end()
            .gap_2()
            .px_4()
            .border_t_1()
            .border_color(rgb(BORDER))
            .bg(rgb(PANEL))
            .child(dialog_button(
                "properties-cancel",
                "Cancel".into(),
                false,
                false,
                cx.listener(|_, _, window, _| window.remove_window()),
            ))
            .child(dialog_button(
                "properties-ok",
                "OK".into(),
                true,
                false,
                cx.listener(|this, _, window, cx| this.apply(window, cx)),
            ));

        div()
            .id("properties-window")
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .font_family(UI_FONT)
            .child(
                WindowTitleBar::new("Resample Resolution")
                    .caption_buttons(CaptionButtons::close_only())
                    .title_alignment(TitleAlignment::Start)
                    .render(window),
            )
            .child(self.body(cx))
            .child(footer)
    }
}

impl Editor {
    pub(in crate::editor) fn open_properties(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(handle) = self.properties_window {
            if handle
                .update(cx, |_, window, _| window.activate_window())
                .is_ok()
            {
                self.open_menu = None;
                return;
            }
            self.properties_window = None;
        }

        let video_size = self
            .player
            .as_ref()
            .map(|player| player.video_size())
            .filter(|(width, height)| *width > 0 && *height > 0);
        let source = self
            .ass_builder
            .as_ref()
            .map(|builder| builder.play_res())
            .filter(|(width, height)| *width > 0 && *height > 0)
            .or(video_size)
            .unwrap_or((1920, 1080));
        let dest = video_size.unwrap_or(source);
        let matrix_header = self
            .ass_builder
            .as_ref()
            .and_then(|builder| builder.matrix_header());
        let source_matrix = YcbcrMatrix::from_script_info(matrix_header.as_deref());
        let color = self.player.as_ref().and_then(|player| player.color_info());
        let video_matrix =
            video_size.map(|_| color.map(matrix_from_color).unwrap_or(YcbcrMatrix::Tv709));
        let dest_matrix = if video_size.is_some() {
            video_matrix
        } else {
            source_matrix
        };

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
                title: Some("Resample Resolution".into()),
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

        let editor = cx.weak_entity();
        let result = cx.open_window(options, move |window, cx| {
            cx.new(|cx| {
                PropertiesWindow::new(
                    editor,
                    PropertiesInit {
                        source,
                        dest,
                        source_matrix,
                        dest_matrix,
                        script_size: source,
                        video_size,
                        video_matrix,
                    },
                    window,
                    cx,
                )
            })
        });

        self.open_menu = None;
        match result {
            Ok(handle) => {
                self.properties_window = Some(handle);
            }
            Err(error) => {
                self.status = format!("Error opening properties: {error:#}").into();
            }
        }
        cx.notify();
    }
}

fn margin_field(label: &'static str, input: &Entity<NumberInput>) -> Div {
    div()
        .flex_1()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap_1()
        .child(div().text_xs().text_color(rgb(TEXT_DIM)).child(label))
        .child(input.clone())
}
