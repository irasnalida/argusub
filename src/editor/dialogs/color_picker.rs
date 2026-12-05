//! Separate color-picker dialog window used by the cue toolbar and style editor.

use std::sync::{Arc, Mutex, OnceLock};

use gpui_kit::{
    App, Bounds, Context, Entity, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ObjectFit, Pixels, Point, Render, RenderImage, SharedString, Size,
    TitlebarOptions, Window, WindowBounds, WindowHandle, WindowKind, WindowOptions, canvas, div,
    fill, img, point, prelude::*, px, rgb, rgba, size,
};
use image::{Frame, RgbaImage};
use parking_lot::Mutex as BoundsMutex;

use crate::{
    ass::AssColor,
    theme::{ACCENT, BG, BORDER, PANEL, TEXT, TEXT_DIM, UI_FONT},
    ui::{
        CaptionButtons, Dropdown, DropdownChanged, NumberChanged, NumberInput, TextChanged,
        TextInput, TitleAlignment, WindowTitleBar, dialog_button, form_section,
    },
};

const PANEL_W: f32 = 616.;
const PANEL_H: f32 = 426.;
const SPECTRUM_SIZE: usize = 224;
const BAR_W: usize = 20;
const PALETTE_LEN: usize = 24;

type PreviewCallback = Box<dyn Fn(AssColor, &mut App) + 'static>;
type CommitCallback = Box<dyn Fn(AssColor, &mut App) + 'static>;
type CancelCallback = Box<dyn Fn(&mut App) + 'static>;

pub(in crate::editor) struct ColorPickerCallbacks {
    pub on_change: PreviewCallback,
    pub on_commit: CommitCallback,
    pub on_cancel: CancelCallback,
}

/// Session-wide color swatches: seeded with defaults and updated as colors are confirmed.
fn session_palette_store() -> &'static Mutex<Vec<AssColor>> {
    static STORE: OnceLock<Mutex<Vec<AssColor>>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(default_palette().to_vec()))
}

const fn c(r: u8, g: u8, b: u8) -> AssColor {
    AssColor { r, g, b, a: 0 }
}

const fn default_palette() -> [AssColor; PALETTE_LEN] {
    [
        c(255, 255, 255),
        c(204, 204, 204),
        c(153, 153, 153),
        c(102, 102, 102),
        c(51, 51, 51),
        c(0, 0, 0),
        c(255, 255, 0),
        c(255, 192, 0),
        c(255, 0, 0),
        c(0, 255, 0),
        c(0, 128, 255),
        c(0, 255, 255),
        c(255, 0, 255),
        c(255, 128, 0),
        c(128, 255, 0),
        c(0, 128, 128),
        c(128, 0, 255),
        c(255, 128, 192),
        c(139, 69, 19),
        c(252, 165, 165),
        c(253, 224, 71),
        c(134, 239, 172),
        c(147, 197, 253),
        c(216, 180, 254),
    ]
}

fn palette_snapshot() -> Vec<AssColor> {
    session_palette_store()
        .lock()
        .expect("session palette lock poisoned")
        .clone()
}

fn push_recent_color(palette: &mut Vec<AssColor>, color: AssColor) {
    if let Some(pos) = palette.iter().position(|&existing| existing == color) {
        palette.remove(pos);
    }
    palette.insert(0, color);
    palette.truncate(PALETTE_LEN);
}

fn record_session_color(color: AssColor) {
    let mut palette = session_palette_store()
        .lock()
        .expect("session palette lock poisoned");
    push_recent_color(&mut palette, color);
}

/// Applies a palette swatch's RGB while keeping the picker's current alpha.
fn palette_color(swatch: AssColor, current_alpha: u8) -> AssColor {
    AssColor {
        a: current_alpha,
        ..swatch
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SpectrumMode {
    HsvH,
    HsvS,
    HsvV,
    HslH,
    HslS,
    HslL,
    RgbR,
    RgbG,
    RgbB,
}

impl SpectrumMode {
    const ALL: [Self; 9] = [
        Self::HsvH,
        Self::HsvS,
        Self::HsvV,
        Self::HslH,
        Self::HslS,
        Self::HslL,
        Self::RgbR,
        Self::RgbG,
        Self::RgbB,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::HsvH => "HSV/H",
            Self::HsvS => "HSV/S",
            Self::HsvV => "HSV/V",
            Self::HslH => "HSL/H",
            Self::HslS => "HSL/S",
            Self::HslL => "HSL/L",
            Self::RgbR => "RGB/R",
            Self::RgbG => "RGB/G",
            Self::RgbB => "RGB/B",
        }
    }

    fn from_index(index: usize) -> Option<Self> {
        Self::ALL.get(index).copied()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DragTarget {
    Spectrum,
    Axis,
    Alpha,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SpectrumKey {
    mode: SpectrumMode,
    quantized_z: u16,
    scale: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AxisKey {
    mode: SpectrumMode,
    quantized_x: u16,
    quantized_y: u16,
    scale: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AlphaKey {
    r: u8,
    g: u8,
    b: u8,
    scale: u32,
}

/// A hex text field that owns its validation state.
///
/// Programmatic writes always install a canonical, parseable value, so they can
/// safely mark the field valid. User edits derive validity from the actual parse
/// result. Keeping the text and its validity behind the same type stops the two
/// from drifting apart when a new caller rewrites the field.
struct HexField {
    input: Entity<TextInput>,
    valid: bool,
}

impl HexField {
    fn new(input: Entity<TextInput>) -> Self {
        Self { input, valid: true }
    }

    fn entity(&self) -> Entity<TextInput> {
        self.input.clone()
    }

    fn is_valid(&self) -> bool {
        self.valid
    }

    /// Write a canonical value generated by the dialog (always parseable).
    fn set_canonical(&mut self, text: String, cx: &mut App) {
        self.input.update(cx, |input, cx| input.set_value(text, cx));
        self.valid = true;
    }

    /// Read the current text and derive validity from parsing it.
    fn read_user_edit<T>(&mut self, cx: &App, parse: impl FnOnce(&str) -> Option<T>) -> Option<T> {
        let text = self.input.read(cx).value().to_string();
        let parsed = parse(&text);
        self.valid = parsed.is_some();
        parsed
    }
}

pub(in crate::editor) struct ColorPickerWindow {
    title: SharedString,
    initial: AssColor,
    color: AssColor,
    /// Preserves hue/saturation smoothly across grayscale and dark corners.
    hsv: (f32, f32, f32),
    /// Preserves HSL coordinates for `HSL/*` spectrum modes.
    hsl: (f32, f32, f32),
    mode: SpectrumMode,
    mode_dropdown: Entity<Dropdown>,
    red: Entity<NumberInput>,
    green: Entity<NumberInput>,
    blue: Entity<NumberInput>,
    alpha: Entity<NumberInput>,
    ass_field: HexField,
    html_field: HexField,
    syncing_inputs: bool,
    drag: Option<DragTarget>,
    spectrum_bounds: Arc<BoundsMutex<Bounds<Pixels>>>,
    axis_bounds: Arc<BoundsMutex<Bounds<Pixels>>>,
    alpha_bounds: Arc<BoundsMutex<Bounds<Pixels>>>,
    spectrum_image: Option<Arc<RenderImage>>,
    spectrum_key: Option<SpectrumKey>,
    axis_image: Option<Arc<RenderImage>>,
    axis_key: Option<AxisKey>,
    alpha_image: Option<Arc<RenderImage>>,
    alpha_key: Option<AlphaKey>,
    palette: Vec<AssColor>,
    focus_handle: gpui_kit::FocusHandle,
    closed_by_confirm: bool,
    on_change: PreviewCallback,
    on_commit: CommitCallback,
    on_cancel: CancelCallback,
}

impl ColorPickerWindow {
    fn new(
        title: SharedString,
        initial: AssColor,
        callbacks: ColorPickerCallbacks,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mode_options = Arc::new(
            SpectrumMode::ALL
                .iter()
                .map(|mode| SharedString::from(mode.label()))
                .collect::<Vec<_>>(),
        );
        let mode_dropdown = cx.new(|cx| Dropdown::new(mode_options, Some(0), cx));
        cx.subscribe(&mode_dropdown, |this, _, change: &DropdownChanged, cx| {
            if let Some(index) = change.selected
                && let Some(mode) = SpectrumMode::from_index(index)
                && this.mode != mode
            {
                this.mode = mode;
                cx.notify();
            }
        })
        .detach();

        let red = cx.new(|cx| NumberInput::new(i32::from(initial.r), 0, 255, 1, window, cx));
        let green = cx.new(|cx| NumberInput::new(i32::from(initial.g), 0, 255, 1, window, cx));
        let blue = cx.new(|cx| NumberInput::new(i32::from(initial.b), 0, 255, 1, window, cx));
        let alpha = cx.new(|cx| NumberInput::new(i32::from(initial.a), 0, 255, 1, window, cx));
        let ass_input =
            cx.new(|cx| TextInput::new(initial.to_override_color(), window, cx).framed(false));
        let html_input =
            cx.new(|cx| TextInput::new(format_html_hex(initial), window, cx).framed(false));

        cx.subscribe(&red, |this, _, change: &NumberChanged, cx| {
            this.on_rgb_channel_changed(0, change.value, cx);
        })
        .detach();
        cx.subscribe(&green, |this, _, change: &NumberChanged, cx| {
            this.on_rgb_channel_changed(1, change.value, cx);
        })
        .detach();
        cx.subscribe(&blue, |this, _, change: &NumberChanged, cx| {
            this.on_rgb_channel_changed(2, change.value, cx);
        })
        .detach();
        cx.subscribe(&alpha, |this, _, change: &NumberChanged, cx| {
            this.on_alpha_changed(change.value, cx);
        })
        .detach();
        cx.subscribe(&ass_input, |this, _, _: &TextChanged, cx| {
            this.on_ass_text_changed(cx);
        })
        .detach();
        cx.subscribe(&html_input, |this, _, _: &TextChanged, cx| {
            this.on_html_text_changed(cx);
        })
        .detach();

        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);

        let weak = cx.weak_entity();
        window.on_window_should_close(cx, move |_, cx| {
            let _ = weak.update(cx, |this, cx| {
                if !this.closed_by_confirm {
                    this.closed_by_confirm = true;
                    (this.on_cancel)(cx);
                }
            });
            true
        });

        let hsv = rgb_to_hsv(initial.r, initial.g, initial.b);
        let hsl = rgb_to_hsl(initial.r, initial.g, initial.b);

        Self {
            title,
            initial,
            color: initial,
            hsv,
            hsl,
            mode: SpectrumMode::HsvH,
            mode_dropdown,
            red,
            green,
            blue,
            alpha,
            ass_field: HexField::new(ass_input),
            html_field: HexField::new(html_input),
            syncing_inputs: false,
            drag: None,
            spectrum_bounds: Arc::new(BoundsMutex::new(Bounds::default())),
            axis_bounds: Arc::new(BoundsMutex::new(Bounds::default())),
            alpha_bounds: Arc::new(BoundsMutex::new(Bounds::default())),
            spectrum_image: None,
            spectrum_key: None,
            axis_image: None,
            axis_key: None,
            alpha_image: None,
            alpha_key: None,
            palette: palette_snapshot(),
            focus_handle,
            closed_by_confirm: false,
            on_change: callbacks.on_change,
            on_commit: callbacks.on_commit,
            on_cancel: callbacks.on_cancel,
        }
    }

    fn on_rgb_channel_changed(
        &mut self,
        channel: usize,
        value: Option<i32>,
        cx: &mut Context<Self>,
    ) {
        if self.syncing_inputs {
            return;
        }
        let Some(value) = value else {
            return;
        };
        let byte = value.clamp(0, 255) as u8;
        let mut next = self.color;
        match channel {
            0 => next.r = byte,
            1 => next.g = byte,
            _ => next.b = byte,
        }
        self.set_color_from_rgb(next, true, true, cx);
    }

    fn on_alpha_changed(&mut self, value: Option<i32>, cx: &mut Context<Self>) {
        if self.syncing_inputs {
            return;
        }
        let Some(value) = value else {
            return;
        };
        self.color.a = value.clamp(0, 255) as u8;
        self.sync_inputs(cx);
        (self.on_change)(self.color, cx);
        cx.notify();
    }

    fn on_ass_text_changed(&mut self, cx: &mut Context<Self>) {
        if self.syncing_inputs {
            return;
        }
        let current_alpha = self.color.a;
        let Some(parsed) = self.ass_field.read_user_edit(cx, |text| {
            let mut parsed = AssColor::parse(text)?;
            if !hex_includes_alpha(text) {
                parsed.a = current_alpha;
            }
            Some(parsed)
        }) else {
            cx.notify();
            return;
        };
        self.set_color_internal(parsed, false, true, true, cx);
    }

    fn on_html_text_changed(&mut self, cx: &mut Context<Self>) {
        if self.syncing_inputs {
            return;
        }
        let current_alpha = self.color.a;
        let Some(parsed) = self
            .html_field
            .read_user_edit(cx, |text| parse_html_hex(text, current_alpha))
        else {
            cx.notify();
            return;
        };
        self.set_color_internal(parsed, true, false, true, cx);
    }

    fn set_color_from_rgb(
        &mut self,
        next: AssColor,
        update_all: bool,
        emit_change: bool,
        cx: &mut Context<Self>,
    ) {
        self.set_color_internal(next, update_all, update_all, emit_change, cx);
    }

    fn set_color_internal(
        &mut self,
        next: AssColor,
        update_ass: bool,
        update_html: bool,
        emit_change: bool,
        cx: &mut Context<Self>,
    ) {
        let rgb_changed =
            next.r != self.color.r || next.g != self.color.g || next.b != self.color.b;
        self.color = next;
        if rgb_changed {
            let (h, s, v) = rgb_to_hsv(next.r, next.g, next.b);
            self.hsv = (
                if s > 0.0 { h } else { self.hsv.0 },
                if v > 0.0 { s } else { self.hsv.1 },
                v,
            );
            let (lh, ls, ll) = rgb_to_hsl(next.r, next.g, next.b);
            self.hsl = (
                if ls > 0.0 { lh } else { self.hsl.0 },
                if ll > 0.0 && ll < 1.0 { ls } else { self.hsl.1 },
                ll,
            );
        }
        self.sync_selected_inputs(update_ass, update_html, cx);
        if emit_change {
            (self.on_change)(self.color, cx);
        }
        cx.notify();
    }

    fn sync_inputs(&mut self, cx: &mut Context<Self>) {
        self.sync_selected_inputs(true, true, cx);
    }

    fn sync_selected_inputs(
        &mut self,
        update_ass: bool,
        update_html: bool,
        cx: &mut Context<Self>,
    ) {
        self.syncing_inputs = true;
        let color = self.color;
        self.red
            .update(cx, |input, cx| input.set_value(i32::from(color.r), cx));
        self.green
            .update(cx, |input, cx| input.set_value(i32::from(color.g), cx));
        self.blue
            .update(cx, |input, cx| input.set_value(i32::from(color.b), cx));
        self.alpha
            .update(cx, |input, cx| input.set_value(i32::from(color.a), cx));
        if update_ass {
            self.ass_field.set_canonical(color.to_override_color(), cx);
        }
        if update_html {
            self.html_field.set_canonical(format_html_hex(color), cx);
        }
        self.syncing_inputs = false;
    }

    fn axis_coords(&self) -> (f32, f32, f32) {
        match self.mode {
            SpectrumMode::HsvH => (self.hsv.1, self.hsv.2, self.hsv.0 / 360.0),
            SpectrumMode::HsvS => (self.hsv.0 / 360.0, self.hsv.2, self.hsv.1),
            SpectrumMode::HsvV => (self.hsv.0 / 360.0, self.hsv.1, self.hsv.2),
            SpectrumMode::HslH => (self.hsl.1, self.hsl.2, self.hsl.0 / 360.0),
            SpectrumMode::HslS => (self.hsl.0 / 360.0, self.hsl.2, self.hsl.1),
            SpectrumMode::HslL => (self.hsl.0 / 360.0, self.hsl.1, self.hsl.2),
            SpectrumMode::RgbR => (
                f32::from(self.color.b) / 255.0,
                f32::from(self.color.g) / 255.0,
                f32::from(self.color.r) / 255.0,
            ),
            SpectrumMode::RgbG => (
                f32::from(self.color.b) / 255.0,
                f32::from(self.color.r) / 255.0,
                f32::from(self.color.g) / 255.0,
            ),
            SpectrumMode::RgbB => (
                f32::from(self.color.r) / 255.0,
                f32::from(self.color.g) / 255.0,
                f32::from(self.color.b) / 255.0,
            ),
        }
    }

    fn apply_spectrum_xy(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        let x = x.clamp(0.0, 1.0);
        let y = y.clamp(0.0, 1.0);
        let (_, _, z) = self.axis_coords();
        self.apply_xyz(x, y, z, cx);
    }

    fn apply_axis_z(&mut self, z: f32, cx: &mut Context<Self>) {
        let z = z.clamp(0.0, 1.0);
        let (x, y, _) = self.axis_coords();
        self.apply_xyz(x, y, z, cx);
    }

    fn apply_xyz(&mut self, x: f32, y: f32, z: f32, cx: &mut Context<Self>) {
        match self.mode {
            SpectrumMode::HsvH => self.hsv = (z * 360.0, x, y),
            SpectrumMode::HsvS => self.hsv = (x * 360.0, z, y),
            SpectrumMode::HsvV => self.hsv = (x * 360.0, y, z),
            SpectrumMode::HslH => self.hsl = (z * 360.0, x, y),
            SpectrumMode::HslS => self.hsl = (x * 360.0, z, y),
            SpectrumMode::HslL => self.hsl = (x * 360.0, y, z),
            SpectrumMode::RgbR | SpectrumMode::RgbG | SpectrumMode::RgbB => {}
        }

        let (r, g, b) = sample_spectrum(self.mode, x, y, z);
        let next = AssColor {
            r,
            g,
            b,
            a: self.color.a,
        };
        self.color = next;

        match self.mode {
            SpectrumMode::HsvH | SpectrumMode::HsvS | SpectrumMode::HsvV => {
                let (lh, ls, ll) = rgb_to_hsl(r, g, b);
                self.hsl = (
                    if ls > 0.0 { lh } else { self.hsl.0 },
                    if ll > 0.0 && ll < 1.0 { ls } else { self.hsl.1 },
                    ll,
                );
            }
            SpectrumMode::HslH | SpectrumMode::HslS | SpectrumMode::HslL => {
                let (h, s, v) = rgb_to_hsv(r, g, b);
                self.hsv = (
                    if s > 0.0 { h } else { self.hsv.0 },
                    if v > 0.0 { s } else { self.hsv.1 },
                    v,
                );
            }
            SpectrumMode::RgbR | SpectrumMode::RgbG | SpectrumMode::RgbB => {
                let (h, s, v) = rgb_to_hsv(r, g, b);
                self.hsv = (
                    if s > 0.0 { h } else { self.hsv.0 },
                    if v > 0.0 { s } else { self.hsv.1 },
                    v,
                );
                let (lh, ls, ll) = rgb_to_hsl(r, g, b);
                self.hsl = (
                    if ls > 0.0 { lh } else { self.hsl.0 },
                    if ll > 0.0 && ll < 1.0 { ls } else { self.hsl.1 },
                    ll,
                );
            }
        }

        self.sync_inputs(cx);
        (self.on_change)(self.color, cx);
        cx.notify();
    }

    fn apply_alpha_ratio(&mut self, ratio: f32, cx: &mut Context<Self>) {
        let a = (ratio.clamp(0.0, 1.0) * 255.0).round() as u8;
        if self.color.a != a {
            self.color.a = a;
            self.sync_inputs(cx);
            (self.on_change)(self.color, cx);
            cx.notify();
        }
    }

    fn update_drag(&mut self, target: DragTarget, pos: Point<Pixels>, cx: &mut Context<Self>) {
        match target {
            DragTarget::Spectrum => {
                let bounds = *self.spectrum_bounds.lock();
                let w = f32::from(bounds.size.width);
                let h = f32::from(bounds.size.height);
                if w > 0.0 && h > 0.0 {
                    let x = (f32::from(pos.x - bounds.origin.x) / w).clamp(0.0, 1.0);
                    let y = (f32::from(pos.y - bounds.origin.y) / h).clamp(0.0, 1.0);
                    self.apply_spectrum_xy(x, y, cx);
                }
            }
            DragTarget::Axis => {
                let bounds = *self.axis_bounds.lock();
                let h = f32::from(bounds.size.height);
                if h > 0.0 {
                    let z = (f32::from(pos.y - bounds.origin.y) / h).clamp(0.0, 1.0);
                    self.apply_axis_z(z, cx);
                }
            }
            DragTarget::Alpha => {
                let bounds = *self.alpha_bounds.lock();
                let h = f32::from(bounds.size.height);
                if h > 0.0 {
                    let ratio = (f32::from(pos.y - bounds.origin.y) / h).clamp(0.0, 1.0);
                    self.apply_alpha_ratio(ratio, cx);
                }
            }
        }
    }

    fn refresh_images(&mut self, window: &mut Window) {
        let (x, y, z) = self.axis_coords();
        let scale = window.scale_factor();
        let scale_key = (scale * 100.0).round().max(1.0) as u32;
        let spectrum_key = SpectrumKey {
            mode: self.mode,
            quantized_z: (z * 1024.0).round() as u16,
            scale: scale_key,
        };
        if self.spectrum_key != Some(spectrum_key) {
            self.spectrum_key = Some(spectrum_key);
            let image = build_spectrum_image(self.mode, z, scale);
            if let Some(old) = self.spectrum_image.replace(image) {
                window.drop_image(old).ok();
            }
        }

        let axis_key = AxisKey {
            mode: self.mode,
            quantized_x: match self.mode {
                SpectrumMode::HsvH | SpectrumMode::HslH => 0,
                _ => (x * 255.0).round() as u16,
            },
            quantized_y: match self.mode {
                SpectrumMode::HsvH | SpectrumMode::HslH => 0,
                _ => (y * 255.0).round() as u16,
            },
            scale: scale_key,
        };
        if self.axis_key != Some(axis_key) {
            self.axis_key = Some(axis_key);
            let image = build_axis_image(self.mode, x, y, scale);
            if let Some(old) = self.axis_image.replace(image) {
                window.drop_image(old).ok();
            }
        }

        let alpha_key = AlphaKey {
            r: self.color.r,
            g: self.color.g,
            b: self.color.b,
            scale: scale_key,
        };
        if self.alpha_key != Some(alpha_key) {
            self.alpha_key = Some(alpha_key);
            let image = build_alpha_image(self.color.r, self.color.g, self.color.b, scale);
            if let Some(old) = self.alpha_image.replace(image) {
                window.drop_image(old).ok();
            }
        }
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ass_field.is_valid() || !self.html_field.is_valid() {
            return;
        }
        self.closed_by_confirm = true;
        record_session_color(self.color);
        (self.on_commit)(self.color, cx);
        window.remove_window();
    }

    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.closed_by_confirm {
            self.closed_by_confirm = true;
            (self.on_cancel)(cx);
        }
        window.remove_window();
    }

    fn render_spectrum_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (x, y, z) = self.axis_coords();
        let alpha_ratio = f32::from(self.color.a) / 255.0;
        let spectrum_bounds = self.spectrum_bounds.clone();
        let axis_bounds = self.axis_bounds.clone();
        let alpha_bounds = self.alpha_bounds.clone();

        let spectrum_box = div()
            .id("color-spectrum-2d")
            .relative()
            .size(px(SPECTRUM_SIZE as f32 + 2.0))
            .flex_none()
            .border_1()
            .border_color(rgb(BORDER))
            .overflow_hidden()
            .cursor_crosshair()
            .children(
                self.spectrum_image
                    .as_ref()
                    .map(|image| img(image.clone()).size_full().object_fit(ObjectFit::Fill)),
            )
            .child(
                canvas(
                    move |bounds, _, _| {
                        *spectrum_bounds.lock() = bounds;
                        bounds
                    },
                    move |bounds, _, window, _| {
                        let px_x = f32::from(bounds.origin.x) + x * f32::from(bounds.size.width);
                        let px_y = f32::from(bounds.origin.y) + y * f32::from(bounds.size.height);
                        paint_crosshair(window, px_x, px_y);
                    },
                )
                .absolute()
                .top(px(0.))
                .left(px(0.))
                .size_full(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.drag = Some(DragTarget::Spectrum);
                    this.update_drag(DragTarget::Spectrum, event.position, cx);
                }),
            );

        let axis_bar = div()
            .id("color-spectrum-axis")
            .relative()
            .w(px(BAR_W as f32 + 2.0))
            .h(px(SPECTRUM_SIZE as f32 + 2.0))
            .flex_none()
            .border_1()
            .border_color(rgb(BORDER))
            .overflow_hidden()
            .cursor_pointer()
            .children(
                self.axis_image
                    .as_ref()
                    .map(|image| img(image.clone()).size_full().object_fit(ObjectFit::Fill)),
            )
            .child(bar_thumb_overlay(axis_bounds, z))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.drag = Some(DragTarget::Axis);
                    this.update_drag(DragTarget::Axis, event.position, cx);
                }),
            );

        let alpha_bar = div()
            .id("color-spectrum-alpha")
            .relative()
            .w(px(BAR_W as f32 + 2.0))
            .h(px(SPECTRUM_SIZE as f32 + 2.0))
            .flex_none()
            .border_1()
            .border_color(rgb(BORDER))
            .overflow_hidden()
            .cursor_pointer()
            .children(
                self.alpha_image
                    .as_ref()
                    .map(|image| img(image.clone()).size_full().object_fit(ObjectFit::Fill)),
            )
            .child(bar_thumb_overlay(alpha_bounds, alpha_ratio))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.drag = Some(DragTarget::Alpha);
                    this.update_drag(DragTarget::Alpha, event.position, cx);
                }),
            );

        let header = div()
            .w_full()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(TEXT_DIM))
                    .child("Spectrum mode"),
            )
            .child(
                div()
                    .w(px(96.))
                    .flex_none()
                    .child(self.mode_dropdown.clone()),
            )
            .child(
                div()
                    .ml_auto()
                    .relative()
                    .w(px((BAR_W as f32 + 2.0) * 2.0 + 8.0))
                    .h(px(26.))
                    .flex_none()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(BORDER))
                    .overflow_hidden()
                    .child(small_checkerboard())
                    .child(div().size_full().bg(rgba(self.color.to_rgba()))),
            );

        form_section(
            "COLOR SPECTRUM",
            div().flex().flex_col().gap_2().child(header).child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(spectrum_box)
                    .child(axis_bar)
                    .child(alpha_bar),
            ),
        )
        .flex_none()
    }

    fn render_right_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let rgb_section = form_section(
            "RGB COLOR",
            div()
                .flex()
                .gap_3()
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .child(labeled_row("Red", self.red.clone()))
                        .child(labeled_row("Green", self.green.clone()))
                        .child(labeled_row("Blue", self.blue.clone())),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .child(hex_row(
                            "ASS",
                            self.ass_field.entity(),
                            self.ass_field.is_valid(),
                        ))
                        .child(hex_row(
                            "HTML",
                            self.html_field.entity(),
                            self.html_field.is_valid(),
                        ))
                        .child(labeled_row("Alpha", self.alpha.clone())),
                ),
        );

        let mut grid = div().w(px(204.)).flex_none().flex().flex_wrap().gap(px(4.));
        for (index, &swatch) in self.palette.iter().enumerate() {
            let selected = palette_color(swatch, self.color.a) == self.color;
            grid = grid.child(
                div()
                    .id(("color-palette-swatch", index))
                    .relative()
                    .size(px(22.))
                    .flex_none()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(if selected { ACCENT } else { BORDER }))
                    .overflow_hidden()
                    .cursor_pointer()
                    .hover(|style| style.border_color(rgb(ACCENT)))
                    .child(small_checkerboard())
                    .child(div().size_full().bg(rgba(swatch.to_rgba())))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            let picked = palette_color(swatch, this.color.a);
                            this.set_color_from_rgb(picked, true, true, cx);
                            if event.click_count >= 2 {
                                this.confirm(window, cx);
                            }
                        }),
                    ),
            );
        }

        let initial = self.initial;
        let comparison = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .id("color-initial-swatch")
                    .relative()
                    .w(px(44.))
                    .h(px(35.))
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(BORDER))
                    .overflow_hidden()
                    .cursor_pointer()
                    .hover(|style| style.border_color(rgb(ACCENT)))
                    .child(small_checkerboard())
                    .child(div().size_full().bg(rgba(initial.to_rgba())))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.set_color_from_rgb(initial, true, true, cx);
                        }),
                    ),
            )
            .child(
                div()
                    .relative()
                    .w(px(44.))
                    .h(px(35.))
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(BORDER))
                    .overflow_hidden()
                    .child(small_checkerboard())
                    .child(div().size_full().bg(rgba(self.color.to_rgba()))),
            );

        let palette_section = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT_DIM))
                            .child("PALETTE"),
                    )
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(rgb(TEXT_DIM))
                            .child("0 = opaque"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(comparison)
                    .child(grid),
            )
            .child(
                div()
                    .text_size(px(10.))
                    .text_color(rgb(
                        if self.ass_field.is_valid() && self.html_field.is_valid() {
                            TEXT_DIM
                        } else {
                            0xfca5a5
                        },
                    ))
                    .child(if !self.ass_field.is_valid() {
                        "Invalid ASS colour"
                    } else if !self.html_field.is_valid() {
                        "Invalid HTML colour"
                    } else {
                        "Click initial to revert · Double-click swatch to apply"
                    }),
            );

        div()
            .flex_1()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .gap_4()
            .child(rgb_section)
            .child(palette_section)
    }
}

impl Render for ColorPickerWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.refresh_images(window);
        let valid = self.ass_field.is_valid() && self.html_field.is_valid();

        let body = div()
            .flex_1()
            .min_h(px(0.))
            .flex()
            .gap_4()
            .p_3()
            .child(self.render_spectrum_panel(cx))
            .child(self.render_right_panel(cx));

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
                "color-picker-cancel",
                "Cancel".into(),
                false,
                false,
                cx.listener(|this, _, window, cx| this.cancel(window, cx)),
            ))
            .child(dialog_button(
                "color-picker-ok",
                "OK".into(),
                true,
                !valid,
                cx.listener(|this, _, window, cx| this.confirm(window, cx)),
            ));

        div()
            .id("color-picker-window")
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .font_family(UI_FONT)
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.cancel(window, cx);
                }
            }))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                let Some(target) = this.drag else {
                    return;
                };
                if event.pressed_button != Some(MouseButton::Left) {
                    this.drag = None;
                    return;
                }
                this.update_drag(target, event.position, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, _| {
                    this.drag = None;
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, _| {
                    this.drag = None;
                }),
            )
            .child(
                WindowTitleBar::new(self.title.clone())
                    .caption_buttons(CaptionButtons::close_only())
                    .title_alignment(TitleAlignment::Start)
                    .render(window),
            )
            .child(body)
            .child(footer)
    }
}

/// Opens the color-picker dialog centered on `window`.
pub(in crate::editor) fn open_color_picker(
    slot: &mut Option<WindowHandle<ColorPickerWindow>>,
    title: impl Into<SharedString>,
    initial: AssColor,
    window: &mut Window,
    cx: &mut App,
    callbacks: ColorPickerCallbacks,
) -> anyhow::Result<()> {
    let title = title.into();

    let parent = window.bounds();
    let x = f32::from(parent.origin.x) + (f32::from(parent.size.width) - PANEL_W) / 2.0;
    let y = f32::from(parent.origin.y) + (f32::from(parent.size.height) - PANEL_H) / 2.0;
    let bounds = Bounds {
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
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some(title.clone()),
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

    let handle = cx.open_window(options, move |picker_window, cx| {
        cx.new(|cx| ColorPickerWindow::new(title, initial, callbacks, picker_window, cx))
    })?;
    *slot = Some(handle);
    Ok(())
}

fn labeled_row(label: &'static str, control: impl IntoElement) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap_1p5()
        .child(
            div()
                .w(px(38.))
                .flex_none()
                .text_xs()
                .text_color(rgb(TEXT_DIM))
                .child(label),
        )
        .child(div().flex_1().min_w(px(0.)).child(control))
}

fn hex_row(label: &'static str, input: Entity<TextInput>, valid: bool) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap_1p5()
        .child(
            div()
                .w(px(38.))
                .flex_none()
                .text_xs()
                .text_color(rgb(TEXT_DIM))
                .child(label),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .h(px(26.))
                .rounded_sm()
                .border_1()
                .border_color(rgb(if valid { BORDER } else { 0xdc2626 }))
                .bg(rgb(BG))
                .child(input),
        )
}

fn small_checkerboard() -> impl IntoElement {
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

fn bar_thumb_overlay(bounds_ref: Arc<BoundsMutex<Bounds<Pixels>>>, ratio: f32) -> impl IntoElement {
    canvas(
        move |bounds, _, _| {
            *bounds_ref.lock() = bounds;
            bounds
        },
        move |bounds, _, window, _| {
            let top = f32::from(bounds.origin.y);
            let h = f32::from(bounds.size.height);
            let y = (top + ratio * h).clamp(top + 2.0, top + (h - 2.0).max(2.0));
            let left = f32::from(bounds.origin.x);
            let w = f32::from(bounds.size.width);
            window.paint_quad(fill(
                Bounds {
                    origin: point(px(left), px(y - 2.0)),
                    size: size(px(w), px(4.0)),
                },
                rgb(0x000000),
            ));
            window.paint_quad(fill(
                Bounds {
                    origin: point(px(left), px(y - 1.0)),
                    size: size(px(w), px(2.0)),
                },
                rgb(0xffffff),
            ));
        },
    )
    .absolute()
    .top(px(0.))
    .left(px(0.))
    .size_full()
}

fn paint_crosshair(window: &mut Window, cx: f32, cy: f32) {
    let arms = [
        (cx - 6.0, cy - 1.5, 4.0, 3.0),
        (cx + 2.0, cy - 1.5, 4.0, 3.0),
        (cx - 1.5, cy - 6.0, 3.0, 4.0),
        (cx - 1.5, cy + 2.0, 3.0, 4.0),
    ];
    for (x, y, w, h) in arms {
        window.paint_quad(fill(
            Bounds {
                origin: point(px(x), px(y)),
                size: size(px(w), px(h)),
            },
            rgb(0x000000),
        ));
    }
    let inner = [
        (cx - 5.0, cy - 0.5, 3.0, 1.0),
        (cx + 2.0, cy - 0.5, 3.0, 1.0),
        (cx - 0.5, cy - 5.0, 1.0, 3.0),
        (cx - 0.5, cy + 2.0, 1.0, 3.0),
    ];
    for (x, y, w, h) in inner {
        window.paint_quad(fill(
            Bounds {
                origin: point(px(x), px(y)),
                size: size(px(w), px(h)),
            },
            rgb(0xffffff),
        ));
    }
}

/// Device-pixel size for a logical dimension at the window's scale factor.
fn scaled_pixels(logical: f32, scale: f32) -> usize {
    (logical * scale).ceil().max(1.0) as usize
}

fn build_spectrum_image(mode: SpectrumMode, z: f32, scale: f32) -> Arc<RenderImage> {
    let side = scaled_pixels(SPECTRUM_SIZE as f32, scale);
    let mut bgra = vec![0u8; side * side * 4];
    let denom = (side - 1).max(1) as f32;
    for py in 0..side {
        let y = py as f32 / denom;
        for px in 0..side {
            let x = px as f32 / denom;
            let (r, g, b) = sample_spectrum(mode, x, y, z);
            let i = (py * side + px) * 4;
            bgra[i] = b;
            bgra[i + 1] = g;
            bgra[i + 2] = r;
            bgra[i + 3] = 255;
        }
    }
    let buffer = RgbaImage::from_raw(side as u32, side as u32, bgra)
        .expect("spectrum buffer dimensions match");
    Arc::new(RenderImage::new(vec![Frame::new(buffer)]))
}

fn build_axis_image(mode: SpectrumMode, x: f32, y: f32, scale: f32) -> Arc<RenderImage> {
    let width = scaled_pixels(BAR_W as f32, scale);
    let height = scaled_pixels(SPECTRUM_SIZE as f32, scale);
    let mut bgra = vec![0u8; width * height * 4];
    let denom = (height - 1).max(1) as f32;
    for py in 0..height {
        let z = py as f32 / denom;
        let (r, g, b) = match mode {
            SpectrumMode::HsvH | SpectrumMode::HslH => hsv_to_rgb(z * 360.0, 1.0, 1.0),
            _ => sample_spectrum(mode, x, y, z),
        };
        for px in 0..width {
            let i = (py * width + px) * 4;
            bgra[i] = b;
            bgra[i + 1] = g;
            bgra[i + 2] = r;
            bgra[i + 3] = 255;
        }
    }
    let buffer = RgbaImage::from_raw(width as u32, height as u32, bgra)
        .expect("axis buffer dimensions match");
    Arc::new(RenderImage::new(vec![Frame::new(buffer)]))
}

fn build_alpha_image(r: u8, g: u8, b: u8, scale: f32) -> Arc<RenderImage> {
    let width = scaled_pixels(BAR_W as f32, scale);
    let height = scaled_pixels(SPECTRUM_SIZE as f32, scale);
    let mut bgra = vec![0u8; width * height * 4];
    let denom = (height - 1).max(1) as f32;
    let cell = scaled_pixels(5.0, scale);
    for py in 0..height {
        // Top of bar = 0 (opaque), bottom = 255 (transparent), matching ASS alpha.
        let opacity = 1.0 - (py as f32 / denom);
        for px in 0..width {
            let check = ((px / cell) + (py / cell)).is_multiple_of(2);
            let bg = if check { 59.0 } else { 38.0 };
            let cr = (f32::from(r) * opacity + bg * (1.0 - opacity)).round() as u8;
            let cg = (f32::from(g) * opacity + bg * (1.0 - opacity)).round() as u8;
            let cb = (f32::from(b) * opacity + bg * (1.0 - opacity)).round() as u8;
            let i = (py * width + px) * 4;
            bgra[i] = cb;
            bgra[i + 1] = cg;
            bgra[i + 2] = cr;
            bgra[i + 3] = 255;
        }
    }
    let buffer = RgbaImage::from_raw(width as u32, height as u32, bgra)
        .expect("alpha buffer dimensions match");
    Arc::new(RenderImage::new(vec![Frame::new(buffer)]))
}

fn sample_spectrum(mode: SpectrumMode, x: f32, y: f32, z: f32) -> (u8, u8, u8) {
    let x = x.clamp(0.0, 1.0);
    let y = y.clamp(0.0, 1.0);
    let z = z.clamp(0.0, 1.0);
    match mode {
        SpectrumMode::HsvH => hsv_to_rgb(z * 360.0, x, y),
        SpectrumMode::HsvS => hsv_to_rgb(x * 360.0, z, y),
        SpectrumMode::HsvV => hsv_to_rgb(x * 360.0, y, z),
        SpectrumMode::HslH => hsl_to_rgb(z * 360.0, x, y),
        SpectrumMode::HslS => hsl_to_rgb(x * 360.0, z, y),
        SpectrumMode::HslL => hsl_to_rgb(x * 360.0, y, z),
        SpectrumMode::RgbR => (unit_to_u8(z), unit_to_u8(y), unit_to_u8(x)),
        SpectrumMode::RgbG => (unit_to_u8(y), unit_to_u8(z), unit_to_u8(x)),
        SpectrumMode::RgbB => (unit_to_u8(x), unit_to_u8(y), unit_to_u8(z)),
    }
}

fn unit_to_u8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn rgb_to_hsv(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let rf = f32::from(r) / 255.0;
    let gf = f32::from(g) / 255.0;
    let bf = f32::from(b) / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let delta = max - min;

    let h = if delta <= f32::EPSILON {
        0.0
    } else if (max - rf).abs() <= f32::EPSILON {
        60.0 * (((gf - bf) / delta).rem_euclid(6.0))
    } else if (max - gf).abs() <= f32::EPSILON {
        60.0 * (((bf - rf) / delta) + 2.0)
    } else {
        60.0 * (((rf - gf) / delta) + 4.0)
    };
    let s = if max <= f32::EPSILON {
        0.0
    } else {
        delta / max
    };
    (h, s, max)
}

fn hsv_to_rgb(h_deg: f32, s: f32, v: f32) -> (u8, u8, u8) {
    let s = s.clamp(0.0, 1.0);
    let v = v.clamp(0.0, 1.0);
    let h = h_deg.rem_euclid(360.0);
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = v - c;
    let (rf, gf, bf) = match (h / 60.0).floor() as u8 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    (unit_to_u8(rf + m), unit_to_u8(gf + m), unit_to_u8(bf + m))
}

fn rgb_to_hsl(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let rf = f32::from(r) / 255.0;
    let gf = f32::from(g) / 255.0;
    let bf = f32::from(b) / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let delta = max - min;
    let l = (max + min) * 0.5;

    let h = if delta <= f32::EPSILON {
        0.0
    } else if (max - rf).abs() <= f32::EPSILON {
        60.0 * (((gf - bf) / delta).rem_euclid(6.0))
    } else if (max - gf).abs() <= f32::EPSILON {
        60.0 * (((bf - rf) / delta) + 2.0)
    } else {
        60.0 * (((rf - gf) / delta) + 4.0)
    };
    let s = if delta <= f32::EPSILON {
        0.0
    } else {
        delta / (1.0 - (2.0 * l - 1.0).abs()).max(f32::EPSILON)
    };
    (h, s.clamp(0.0, 1.0), l)
}

fn hsl_to_rgb(h_deg: f32, s: f32, l: f32) -> (u8, u8, u8) {
    let s = s.clamp(0.0, 1.0);
    let l = l.clamp(0.0, 1.0);
    let h = h_deg.rem_euclid(360.0);
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c * 0.5;
    let (rf, gf, bf) = match (h / 60.0).floor() as u8 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    (unit_to_u8(rf + m), unit_to_u8(gf + m), unit_to_u8(bf + m))
}

fn format_html_hex(color: AssColor) -> String {
    format!("#{:02X}{:02X}{:02X}", color.r, color.g, color.b)
}

fn parse_html_hex(value: &str, fallback_ass_alpha: u8) -> Option<AssColor> {
    let value = value.trim();
    let hex = value.strip_prefix('#').unwrap_or(value);
    if !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    match hex.len() {
        3 => {
            let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 0x11;
            let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 0x11;
            let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 0x11;
            Some(AssColor {
                r,
                g,
                b,
                a: fallback_ass_alpha,
            })
        }
        6 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            Some(AssColor {
                r,
                g,
                b,
                a: fallback_ass_alpha,
            })
        }
        8 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            let opacity = u8::from_str_radix(&hex[6..8], 16).ok()?;
            Some(AssColor {
                r,
                g,
                b,
                a: 255u8.saturating_sub(opacity),
            })
        }
        _ => None,
    }
}

/// Whether a colour value spells out alpha (seven or eight hex digits).
pub(in crate::editor) fn hex_includes_alpha(value: &str) -> bool {
    let value = value.trim();
    let hex = value
        .strip_prefix("&H")
        .or_else(|| value.strip_prefix("&h"))
        .unwrap_or(value);
    let hex = hex.strip_suffix('&').unwrap_or(hex);
    hex.len() >= 7
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgb_hsv_round_trips_across_primaries_and_grays() {
        let samples = [
            (255, 0, 0),
            (0, 255, 0),
            (0, 0, 255),
            (134, 82, 82),
            (42, 179, 211),
            (0, 0, 0),
            (128, 128, 128),
            (255, 255, 255),
        ];
        for (r, g, b) in samples {
            let (h, s, v) = rgb_to_hsv(r, g, b);
            assert_eq!(hsv_to_rgb(h, s, v), (r, g, b));
        }
    }

    #[test]
    fn rgb_hsl_round_trips_across_primaries_and_grays() {
        let samples = [
            (255, 0, 0),
            (0, 255, 0),
            (0, 0, 255),
            (134, 82, 82),
            (42, 179, 211),
            (0, 0, 0),
            (128, 128, 128),
            (255, 255, 255),
        ];
        for (r, g, b) in samples {
            let (h, s, l) = rgb_to_hsl(r, g, b);
            assert_eq!(hsl_to_rgb(h, s, l), (r, g, b));
        }
    }

    #[test]
    fn html_hex_parses_rgb_short_and_alpha_forms() {
        assert_eq!(
            parse_html_hex("#865252", 17),
            Some(AssColor {
                r: 134,
                g: 82,
                b: 82,
                a: 17,
            })
        );
        assert_eq!(
            parse_html_hex("f80", 9),
            Some(AssColor {
                r: 255,
                g: 136,
                b: 0,
                a: 9,
            })
        );
        assert_eq!(
            parse_html_hex("#11223380", 0),
            Some(AssColor {
                r: 0x11,
                g: 0x22,
                b: 0x33,
                a: 0x7f,
            })
        );
        assert_eq!(parse_html_hex("#12345", 0), None);
    }

    #[test]
    fn canonical_hex_text_always_parses() {
        // `HexField::set_canonical` marks a field valid on the strength of this
        // invariant, so every dialog-generated value must round-trip through the
        // matching parser.
        let samples = [
            AssColor {
                r: 0,
                g: 0,
                b: 0,
                a: 0,
            },
            AssColor::WHITE,
            AssColor {
                r: 12,
                g: 34,
                b: 56,
                a: 200,
            },
            AssColor {
                r: 255,
                g: 128,
                b: 0,
                a: 17,
            },
        ];
        for color in samples {
            assert!(AssColor::parse(&color.to_override_color()).is_some());
            assert!(parse_html_hex(&format_html_hex(color), color.a).is_some());
        }
    }

    #[test]
    fn spectrum_and_bar_bitmaps_follow_the_device_scale() {
        let spectrum = build_spectrum_image(SpectrumMode::HsvH, 0.5, 2.0);
        assert_eq!(spectrum.size(0).width.0, (SPECTRUM_SIZE * 2) as i32);
        assert_eq!(spectrum.size(0).height.0, (SPECTRUM_SIZE * 2) as i32);

        let axis = build_axis_image(SpectrumMode::HsvH, 0.5, 0.5, 2.0);
        assert_eq!(axis.size(0).width.0, (BAR_W * 2) as i32);
        assert_eq!(axis.size(0).height.0, (SPECTRUM_SIZE * 2) as i32);

        let alpha = build_alpha_image(12, 34, 56, 1.25);
        assert_eq!(
            alpha.size(0).width.0,
            scaled_pixels(BAR_W as f32, 1.25) as i32
        );
        assert_eq!(
            alpha.size(0).height.0,
            scaled_pixels(SPECTRUM_SIZE as f32, 1.25) as i32
        );
    }

    #[test]
    fn palette_swatch_keeps_current_alpha() {
        let swatch = AssColor {
            r: 12,
            g: 34,
            b: 56,
            a: 0,
        };
        let picked = palette_color(swatch, 0x80);
        assert_eq!(
            picked,
            AssColor {
                r: 12,
                g: 34,
                b: 56,
                a: 0x80,
            }
        );
        // Selection uses the same rule, so the swatch stays highlighted even
        // though its stored alpha differs from the current one.
        assert_eq!(palette_color(swatch, 0x80), picked);
    }

    #[test]
    fn session_palette_starts_full_and_promotes_recent_colors() {
        let mut palette = default_palette().to_vec();
        assert_eq!(palette.len(), PALETTE_LEN);

        let custom = AssColor {
            r: 12,
            g: 34,
            b: 56,
            a: 0,
        };
        push_recent_color(&mut palette, custom);
        assert_eq!(palette.len(), PALETTE_LEN);
        assert_eq!(palette[0], custom);

        let existing = AssColor::WHITE;
        push_recent_color(&mut palette, existing);
        assert_eq!(palette.len(), PALETTE_LEN);
        assert_eq!(palette[0], existing);
        assert_eq!(palette.iter().filter(|&&c| c == existing).count(), 1);
    }

    #[test]
    fn spectrum_modes_map_corners_cleanly() {
        assert_eq!(
            sample_spectrum(SpectrumMode::HsvH, 0.0, 0.0, 0.0),
            (0, 0, 0)
        );
        assert_eq!(
            sample_spectrum(SpectrumMode::HsvH, 0.0, 1.0, 0.0),
            (255, 255, 255)
        );
        assert_eq!(
            sample_spectrum(SpectrumMode::HsvH, 1.0, 1.0, 0.0),
            (255, 0, 0)
        );
        assert_eq!(
            sample_spectrum(SpectrumMode::RgbB, 1.0, 0.0, 1.0),
            (255, 0, 255)
        );
    }
}
