//! Visual typesetting tools ported from Aegisub.
//!
//! Two tools are implemented:
//!
//! - **Standard** (`VisualTool::Cross`): a crosshair that shows the script
//!   coordinates under the pointer; double-clicking shifts the selected lines
//!   so the clicked point lands where the active line's anchor was.
//! - **Drag** (`VisualTool::Drag`): position handles for every visible line;
//!   dragging a handle rewrites `\pos`, `\move` or `\org`.
//!
//! The geometry here is independent of the UI: it parses the leading override
//! blocks plus the source text and rewrites the tags in place.

use crate::ass::{AssScript, AssStyleSet};
use crate::subtitles::Cue;

use super::cue_tags::ssa_to_ass;

/// Which Aegisub visual tool is active.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::editor) enum VisualTool {
    /// Crosshair double-click-to-position tool (Aegisub's "Standard").
    #[default]
    Cross,
    /// Draggable position handles (Aegisub's "Drag").
    Drag,
    /// Rotate around the Z axis (Aegisub's "Rotate Z").
    RotateZ,
    /// Rotate around the X and Y axes (Aegisub's "Rotate XY").
    RotateXY,
    /// Scale on the X and Y axes (Aegisub's "Scale").
    Scale,
    /// Clip the line to a rectangle (Aegisub's "Clip").
    Clip,
    /// Clip the line to an editable vector shape.
    ClipVector,
    /// Draw an ASS `\p` vector drawing with the spline editor.
    Draw,
    /// Draw a crop box and OCR it with Gemini.
    OcrCrop,
}

impl VisualTool {
    pub(in crate::editor) fn label(self) -> &'static str {
        match self {
            Self::Cross => "Standard",
            Self::Drag => "Drag",
            Self::RotateZ => "Rotate Z",
            Self::RotateXY => "Rotate XY",
            Self::Scale => "Scale",
            Self::Clip => "Clip",
            Self::ClipVector => "Vector Clip",
            Self::Draw => "Draw",
            Self::OcrCrop => "OCR Crop",
        }
    }

    pub(in crate::editor) fn is_rotate(self) -> bool {
        matches!(self, Self::RotateZ | Self::RotateXY)
    }

    /// Whether the tool edits a spline with the shared vector editor.
    pub(in crate::editor) fn is_shape_editor(self) -> bool {
        matches!(self, Self::ClipVector | Self::Draw)
    }
}

/// A point in script coordinates (ASS `PlayRes` space).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(in crate::editor) struct Point {
    pub x: f32,
    pub y: f32,
}

impl std::ops::Add for Point {
    type Output = Point;

    fn add(self, other: Point) -> Point {
        Point::new(self.x + other.x, self.y + other.y)
    }
}

impl std::ops::Sub for Point {
    type Output = Point;

    fn sub(self, other: Point) -> Point {
        Point::new(self.x - other.x, self.y - other.y)
    }
}

impl std::ops::Mul<f32> for Point {
    type Output = Point;

    fn mul(self, scale: f32) -> Point {
        Point::new(self.x * scale, self.y * scale)
    }
}

impl Point {
    pub(in crate::editor) fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    pub(in crate::editor) fn offset(self, delta: Point) -> Self {
        Self::new(self.x + delta.x, self.y + delta.y)
    }
}

/// One draggable point of a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::editor) enum FeatureKind {
    /// `\move` start, or the `\pos` anchor.
    Start,
    /// `\move` destination.
    End,
    /// `\org`.
    Origin,
}

impl FeatureKind {
    /// Higher layers win hit-testing ties, matching Aegisub.
    pub(in crate::editor) fn layer(self) -> i32 {
        match self {
            Self::Start => 0,
            Self::End => 1,
            Self::Origin => -1,
        }
    }
}

/// The position tags currently on a line.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(in crate::editor) struct LineGeometry {
    /// `\pos` or the `\move` start, or the style-derived default.
    pub start: Point,
    /// The `\move` destination, when the line animates.
    pub end: Option<Point>,
    /// `\move` times in milliseconds, as written (zero when omitted).
    pub times: (i32, i32),
    /// `\org`, when set.
    pub origin: Option<Point>,
}

impl LineGeometry {
    /// Reads `pos`/`move`/`org` from a line and falls back to its style
    /// alignment and margins, mirroring Aegisub's `GetLinePosition`.
    pub(in crate::editor) fn read(cue: &Cue, script: &AssScript, styles: &AssStyleSet) -> Self {
        let text = override_text(cue);
        let mut geometry = Self::from_text(&text);
        if !has_position(&text) {
            geometry.start = default_position(cue, script, styles, &text);
        }
        geometry
    }

    fn from_text(text: &str) -> Self {
        let mv = read_move(text);
        let start = read_point(text, "pos").or_else(|| mv.map(|mv| mv.start));
        Self {
            start: start.unwrap_or_default(),
            end: mv.map(|mv| mv.end),
            times: mv.map_or((0, 0), |mv| (mv.t1, mv.t2)),
            origin: read_point(text, "org"),
        }
    }
}

/// A validated `\move` tag.
#[derive(Clone, Copy, Debug, PartialEq)]
struct MoveTag {
    start: Point,
    end: Point,
    t1: i32,
    t2: i32,
}

/// Rotation, scale and shear read from a line, with style defaults.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::editor) struct LineTransform {
    /// X, Y and Z rotation in degrees.
    pub rotation: (f32, f32, f32),
    /// X and Y scale in percent.
    pub scale: Point,
    /// ASS `\fax` / `\fay`.
    pub shear: Point,
}

impl LineTransform {
    /// Reads rotation/scale/shear from the style and the line's overrides.
    pub(in crate::editor) fn read(cue: &Cue, styles: &AssStyleSet) -> Self {
        let style = styles
            .find(&cue.style)
            .and_then(|index| styles.styles.get(index));
        let text = override_text(cue);

        let mut rotation = (0.0, 0.0, style.map_or(0.0, |style| style.angle() as f32));
        let mut scale = Point::new(
            style.map_or(100.0, |style| style.scale_x() as f32),
            style.map_or(100.0, |style| style.scale_y() as f32),
        );
        let mut shear = Point::default();

        if let Some(value) = read_tag_f32(&text, "frx") {
            rotation.0 = value;
        }
        if let Some(value) = read_tag_f32(&text, "fry") {
            rotation.1 = value;
        }
        if let Some(value) = read_tag_f32(&text, "frz").or_else(|| read_tag_f32(&text, "fr")) {
            rotation.2 = value;
        }
        if let Some(value) = read_tag_f32(&text, "fscx") {
            scale.x = value;
        }
        if let Some(value) = read_tag_f32(&text, "fscy") {
            scale.y = value;
        }
        if let Some(value) = read_tag_f32(&text, "fax") {
            shear.x = value;
        }
        if let Some(value) = read_tag_f32(&text, "fay") {
            shear.y = value;
        }

        Self {
            rotation,
            scale,
            shear,
        }
    }
}

/// The active line's position, origin and rotation transform.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::editor) struct RotationGeometry {
    pub position: Point,
    pub origin: Point,
    pub transform: LineTransform,
}

impl RotationGeometry {
    pub(in crate::editor) fn read(cue: &Cue, script: &AssScript, styles: &AssStyleSet) -> Self {
        let geometry = LineGeometry::read(cue, script, styles);
        Self {
            position: geometry.start,
            origin: geometry.origin.unwrap_or(geometry.start),
            transform: LineTransform::read(cue, styles),
        }
    }
}

/// A pointer hold in progress: a rotate gesture or a scale gesture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::editor) enum VisualHold {
    /// Rotate around Z from a pointer angle.
    RotateZ {
        /// The origin in video-local display pixels.
        origin: Point,
        /// Pointer position at the start of the hold, in display pixels.
        start_pointer: Point,
        /// Z rotation at the start of the hold, in degrees.
        start_angle: f32,
    },
    /// Rotate around X and Y from the pointer delta.
    RotateXY {
        /// Pointer position at the start of the hold, in display pixels.
        start_pointer: Point,
        /// X and Y rotation at the start of the hold, in degrees.
        orig_x: f32,
        orig_y: f32,
    },
    /// Scale X and Y from the pointer delta.
    Scale {
        /// Pointer position at the start of the hold, in display pixels.
        start_pointer: Point,
        /// X and Y scale at the start of the hold, in percent.
        initial_scale: Point,
    },
}

/// A rectangle in display or script coordinates. `min`/`max` are normalized.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(in crate::editor) struct Rect {
    pub min: Point,
    pub max: Point,
}

impl Rect {
    pub(in crate::editor) fn new(a: Point, b: Point) -> Self {
        Self {
            min: Point::new(a.x.min(b.x), a.y.min(b.y)),
            max: Point::new(a.x.max(b.x), a.y.max(b.y)),
        }
    }

    pub(in crate::editor) fn corners(self) -> [Point; 4] {
        [
            self.min,
            Point::new(self.max.x, self.min.y),
            Point::new(self.min.x, self.max.y),
            self.max,
        ]
    }
}

/// A rectangular or new clip drag.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::editor) struct ClipDrag {
    pub kind: ClipDragKind,
    /// The rectangle shown and committed while the drag is in progress, in
    /// video-local display pixels.
    pub draft: Rect,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::editor) enum ClipDragKind {
    /// Dragging from empty space creates a new rectangle.
    New { start: Point },
    /// Dragging one of the four corners keeps the opposite edges fixed.
    Corner { corner: usize, start: Rect },
}

impl ClipDrag {
    /// The draft rectangle for `pointer`, in display pixels.
    pub(in crate::editor) fn update(self, pointer: Point, display: (f32, f32)) -> Self {
        let clamp =
            |point: Point| Point::new(point.x.clamp(0.0, display.0), point.y.clamp(0.0, display.1));
        let pointer = clamp(pointer);
        let mut draft = match self.kind {
            ClipDragKind::New { start } => Rect::new(start, pointer),
            ClipDragKind::Corner { corner, start } => {
                let (mut min, mut max) = (start.min, start.max);
                match corner {
                    0 => {
                        min = pointer;
                    }
                    1 => {
                        max.x = pointer.x;
                        min.y = pointer.y;
                    }
                    2 => {
                        min.x = pointer.x;
                        max.y = pointer.y;
                    }
                    _ => {
                        max = pointer;
                    }
                }
                Rect::new(min, max)
            }
        };
        draft.min = clamp(draft.min);
        draft.max = clamp(draft.max);
        Self { draft, ..self }
    }
}

/// The active line's rectangular clip, in script coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::editor) struct LineClip {
    pub rect: Rect,
    pub inverse: bool,
}

impl LineClip {
    pub(in crate::editor) fn read(cue: &Cue, play_res: (u32, u32)) -> Self {
        let text = override_text(cue);
        let inverse = read_tag_value(&text, "iclip").is_some();
        let args = read_tag_value(&text, "iclip").or_else(|| read_tag_value(&text, "clip"));
        let fallback = Rect {
            min: Point::default(),
            max: Point::new(
                play_res.0.saturating_sub(1) as f32,
                play_res.1.saturating_sub(1) as f32,
            ),
        };
        let rect = args
            .and_then(parse_rect)
            .map(|(a, b)| Rect::new(a, b))
            .unwrap_or(fallback);
        Self { rect, inverse }
    }
}

pub(in crate::editor) fn parse_rect(value: &str) -> Option<(Point, Point)> {
    let values: Vec<f32> = value
        .split(',')
        .map(|part| part.trim().parse::<f32>().ok())
        .collect::<Option<Vec<_>>>()?;
    if values.len() < 4 {
        return None;
    }
    Some((
        Point::new(values[0], values[1]),
        Point::new(values[2], values[3]),
    ))
}

/// The raw argument of a line's `\clip`/`\iclip` tag, plus whether it is
/// inverted. Returns `None` when the line has no clip.
pub(in crate::editor) fn clip_argument(cue: &Cue) -> Option<(String, bool)> {
    let text = override_text(cue);
    let inverse = read_tag_value(&text, "iclip").is_some();
    let value = read_tag_value(&text, "iclip").or_else(|| read_tag_value(&text, "clip"))?;
    Some((value.to_string(), inverse))
}

/// Removes tags from the translation's first override block.
pub(in crate::editor) fn remove_overrides(cue: &mut Cue, names: &[&str]) {
    let (prefix, body) = crate::subtitles::split_ass_prefix(&cue.translation);
    let prefix = prefix.trim_start();
    let Some(close) = prefix.strip_prefix('{').and_then(|rest| rest.find('}')) else {
        return;
    };
    let inner = &prefix[1..1 + close];
    let mut rebuilt = String::with_capacity(inner.len());
    let mut rest = inner;
    while let Some(slash) = rest.find('\\') {
        rebuilt.push_str(&rest[..slash]);
        let token = &rest[slash..];
        let end = token[1..]
            .find('\\')
            .map(|offset| offset + 1)
            .unwrap_or(token.len());
        let (tag_name, _) = split_tag(&token[..end]);
        if !names.iter().any(|name| tag_name.eq_ignore_ascii_case(name)) {
            rebuilt.push_str(&token[..end]);
        }
        rest = &token[end..];
    }
    rebuilt.push_str(rest);
    let prefix = format!("{{{rebuilt}}}{}", &prefix[1 + close + 1..]);
    cue.translation = format!("{prefix}{body}");
}

/// Whether this line already uses an inverse clip.
pub(in crate::editor) fn has_iclip(cue: &Cue) -> bool {
    cue.translation.contains("\\iclip")
}

/// Writes a rectangular clip to `cue`, preserving its `\clip`/`\iclip` mode.
pub(in crate::editor) fn set_clip(cue: &mut Cue, rect: Rect) {
    let tag = if has_iclip(cue) { "\\iclip" } else { "\\clip" };
    set_override(
        cue,
        tag,
        &format!(
            "({},{})",
            format_point(rect.min, true),
            format_point(rect.max, true)
        ),
    );
}

/// Aegisub's scale hold math. `pointer` and `start` are display pixels.
pub(in crate::editor) fn scaled(
    initial: Point,
    start: Point,
    pointer: Point,
    shift: bool,
    alt: bool,
    ctrl: bool,
) -> Point {
    let mut delta = Point::new(pointer.x - start.x, -(pointer.y - start.y));
    if shift {
        delta = single_axis(delta);
    }
    if alt {
        if delta.x.abs() > delta.y.abs() {
            let ratio = if initial.x == 0.0 {
                1.0
            } else {
                initial.y / initial.x
            };
            delta = Point::new(delta.x, delta.x * ratio);
        } else {
            let ratio = if initial.y == 0.0 {
                1.0
            } else {
                initial.x / initial.y
            };
            delta = Point::new(delta.y * ratio, delta.y);
        }
    }
    let mut scale = Point::new(
        (delta.x * 1.25 + initial.x).max(0.0),
        (delta.y * 1.25 + initial.y).max(0.0),
    );
    if ctrl {
        scale = Point::new(
            (scale.x / 25.0).round() * 25.0,
            (scale.y / 25.0).round() * 25.0,
        );
    }
    scale
}

fn single_axis(delta: Point) -> Point {
    if delta.x.abs() < delta.y.abs() {
        Point::new(0.0, delta.y)
    } else {
        Point::new(delta.x, 0.0)
    }
}

/// Keeps the scale guide inside the video, as Aegisub's base point clamp does.
pub(in crate::editor) fn scale_guide_base(position: Point, display: (f32, f32)) -> Point {
    const BASE_HALF: f32 = 80.0;
    const GUIDE: f32 = 10.0;
    let min = BASE_HALF + GUIDE;
    let max_x = (display.0 - BASE_HALF - GUIDE * 3.0).max(min);
    let max_y = (display.1 - BASE_HALF - GUIDE * 3.0).max(min);
    Point::new(position.x.clamp(min, max_x), position.y.clamp(min, max_y))
}

/// A clip corner under the pointer, if any.
pub(in crate::editor) fn hit_clip_corner(pointer: Point, rect: Rect) -> Option<usize> {
    let mut best: Option<(f32, usize)> = None;
    for (index, corner) in rect.corners().into_iter().enumerate() {
        let distance = (corner.x - pointer.x).powi(2) + (corner.y - pointer.y).powi(2);
        if distance <= 100.0 && best.is_none_or(|(best, _)| distance < best) {
            best = Some((distance, index));
        }
    }
    best.map(|(_, index)| index)
}

/// Aegisub's weak perspective projection for the visual tools.
///
/// `gl.SetRotation` composes a perspective matrix with rotations about -Y, -X
/// and -Z, and scales Z by 8. Reproducing it here keeps the ring and grid
/// looking like the original tool.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::editor) struct Projection {
    /// Video-local display origin.
    pub origin: Point,
    /// Scale in percent, as `\fscx` / `\fscy`.
    pub scale: Point,
    /// X, Y and Z rotation in degrees.
    pub rotation: (f32, f32, f32),
    /// `\fax` / `\fay`.
    pub shear: Point,
}

impl Projection {
    pub(in crate::editor) fn project(self, x: f32, y: f32, z: f32) -> Point {
        // Shear, then scale.
        let (mut x, mut y) = (x + self.shear.x * y, self.shear.y * x + y);
        x *= self.scale.x / 100.0;
        y *= self.scale.y / 100.0;

        // Rotate Z about -Z.
        let (sin, cos) = self.rotation.2.to_radians().sin_cos();
        let (x, y) = (x * cos + y * sin, -x * sin + y * cos);

        // Rotate X about -X.
        let (sin, cos) = self.rotation.0.to_radians().sin_cos();
        let (y, z) = (y * cos + z * sin, -y * sin + z * cos);

        // Rotate Y about -Y.
        let (sin, cos) = self.rotation.1.to_radians().sin_cos();
        let (x, z) = (x * cos - z * sin, x * sin + z * cos);

        // The original matrix gives x' = 2500 * x and w = 2500 + 8 * z.
        let w = (z * 8.0 + 2500.0).max(1.0);
        Point::new(
            self.origin.x + 2500.0 * x / w,
            self.origin.y + 2500.0 * y / w,
        )
    }
}

/// Angle of `pointer` around `origin`, in degrees, with screen-down Y.
pub(in crate::editor) fn pointer_angle(origin: Point, pointer: Point) -> f32 {
    (origin.y - pointer.y)
        .atan2(origin.x - pointer.x)
        .to_degrees()
}

/// The Z rotation for a hold that began at `start_angle` and `start_pointer`.
///
/// Aegisub offsets the start angle by the pointer's angle around the origin,
/// so grabbing anywhere and dragging rotates from the current rotation without
/// jumping to the absolute pointer angle.
pub(in crate::editor) fn rotation_z(
    start_angle: f32,
    origin: Point,
    start_pointer: Point,
    pointer: Point,
) -> f32 {
    start_angle + pointer_angle(origin, start_pointer) - pointer_angle(origin, pointer)
}

/// Normalizes an angle to `[0, 360)`.
pub(in crate::editor) fn normalize_angle(angle: f32) -> f32 {
    angle.rem_euclid(360.0)
}

/// Rounds an angle to the nearest 30 degrees, Aegisub's Ctrl snap.
pub(in crate::editor) fn snap_angle(angle: f32) -> f32 {
    (angle / 30.0).round() * 30.0
}

/// Formats a rotation tag value with Aegisub's `%.4g`.
pub(in crate::editor) fn format_angle(angle: f32) -> String {
    let abs = angle.abs();
    let decimals = if abs >= 100.0 {
        1
    } else if abs >= 10.0 {
        2
    } else if abs >= 1.0 {
        3
    } else {
        4
    };
    let mut text = format!("{angle:.decimals$}");
    if text.contains('.') {
        text = text.trim_end_matches('0').trim_end_matches('.').to_string();
    }
    if text == "-0" || text.is_empty() {
        "0".to_string()
    } else {
        text
    }
}

/// Aegisub's `DRAG_BIG_TRIANGLE` hit test for the origin handle.
pub(in crate::editor) fn hit_origin(pointer: Point, origin: Point) -> bool {
    let dx = pointer.x - origin.x;
    let dy = pointer.y - origin.y;
    if !(-10.0..=6.0).contains(&dy) {
        return false;
    }
    let dy = dy - 6.0;
    16.0 * dx + 9.0 * dy < 0.0 && 16.0 * dx - 9.0 * dy > 0.0
}

/// One line's handles in display (video-local) pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::editor) struct VisualLine {
    pub cue_id: u64,
    pub start: Point,
    pub end: Option<Point>,
    pub origin: Option<Point>,
}

impl VisualLine {
    /// Every draggable handle, in Aegisub's hit-test order.
    pub(in crate::editor) fn features(self) -> impl Iterator<Item = (FeatureKind, Point)> {
        let end = self.end.map(|point| (FeatureKind::End, point));
        let origin = self.origin.map(|point| (FeatureKind::Origin, point));
        std::iter::once((FeatureKind::Start, self.start))
            .chain(end)
            .chain(origin)
    }
}

/// The handle currently being dragged, captured when the mouse went down.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::editor) struct DragState {
    pub cue_id: u64,
    pub kind: FeatureKind,
    /// Pointer position at drag start, in display pixels.
    pub pointer_start: Point,
    /// The line's geometry at drag start, in script coordinates.
    pub line: LineGeometry,
    /// The dragged handle's position at drag start, in script coordinates.
    pub start_position: Point,
    /// Rotate tools drag the origin of every selected line, not just one.
    pub all_selected_origins: bool,
    pub moved: bool,
}

fn has_position(text: &str) -> bool {
    read_point(text, "pos").is_some() || read_move(text).is_some()
}

fn override_text(cue: &Cue) -> String {
    cue.translation.clone()
}

/// The line's default anchor from its alignment and margins.
fn default_position(cue: &Cue, script: &AssScript, styles: &AssStyleSet, text: &str) -> Point {
    let (width, height) = script.play_res();
    let width = width as f32;
    let height = height as f32;

    let style = styles
        .find(&cue.style)
        .and_then(|index| styles.styles.get(index));
    let mut margins = [
        parse_i32(script.event_field(cue, "MarginL").unwrap_or("")),
        parse_i32(script.event_field(cue, "MarginR").unwrap_or("")),
        parse_i32(script.event_field(cue, "MarginV").unwrap_or("")),
    ];
    let mut align = style.map_or(2, |style| style.alignment());
    if let Some(style) = style {
        for (margin, default) in
            margins
                .iter_mut()
                .zip([style.margin_l(), style.margin_r(), style.margin_v()])
        {
            if *margin == 0 {
                *margin = default;
            }
        }
    }

    if let Some(override_align) = read_alignment(text)
        && (1..=9).contains(&override_align)
    {
        align = override_align;
    }
    if !(1..=9).contains(&align) {
        align = 2;
    }

    let [margin_l, margin_r, margin_v] = margins;
    let hor = (align - 1) % 3;
    let vert = (align - 1) / 3;
    let x = match hor {
        0 => margin_l as f32,
        1 => (width + margin_l as f32 - margin_r as f32) / 2.0,
        _ => width - margin_r as f32,
    };
    let y = match vert {
        0 => height - margin_v as f32,
        1 => height / 2.0,
        _ => margin_v as f32,
    };
    Point::new(x, y)
}

fn read_alignment(text: &str) -> Option<i32> {
    if let Some(value) = read_tag_value(text, "an") {
        return Some(parse_i32(value));
    }
    read_tag_value(text, "a").map(|value| ssa_to_ass(parse_i32(value)))
}

/// The line's effective numpad alignment, including the style default and any
/// `\an` / `\a` override.
pub(in crate::editor) fn line_alignment(cue: &Cue, styles: &AssStyleSet) -> i32 {
    let style = styles
        .find(&cue.style)
        .and_then(|index| styles.styles.get(index));
    let mut align = style.map_or(2, |style| style.alignment());
    if let Some(override_align) = read_alignment(&override_text(cue))
        && (1..=9).contains(&override_align)
    {
        align = override_align;
    }
    if !(1..=9).contains(&align) {
        align = 2;
    }
    align
}

/// Maps a script point to video-local display pixels.
pub(in crate::editor) fn to_display(
    point: Point,
    play_res: (u32, u32),
    display: (f32, f32),
) -> Point {
    if play_res.0 == 0 || play_res.1 == 0 {
        return point;
    }
    Point::new(
        point.x * display.0 / play_res.0 as f32,
        point.y * display.1 / play_res.1 as f32,
    )
}

/// Maps video-local display pixels to script coordinates.
pub(in crate::editor) fn to_script(
    point: Point,
    play_res: (u32, u32),
    display: (f32, f32),
) -> Point {
    if display.0 == 0.0 || display.1 == 0.0 {
        return point;
    }
    Point::new(
        point.x * play_res.0 as f32 / display.0,
        point.y * play_res.1 as f32 / display.1,
    )
}

/// The feature under `pointer`, preferring the higher layer then the closer
/// handle, as Aegisub's drag tool does.
pub(in crate::editor) fn hit_test(
    lines: &[VisualLine],
    pointer: Point,
) -> Option<(u64, FeatureKind)> {
    let mut best: Option<(i32, f32, u64, FeatureKind)> = None;
    for line in lines {
        for (kind, pos) in line.features() {
            let distance = (pos.x - pointer.x).powi(2) + (pos.y - pointer.y).powi(2);
            if distance > 36.0 {
                continue;
            }
            let layer = kind.layer();
            if best.is_none_or(|(best_layer, best_distance, ..)| {
                layer > best_layer || (layer == best_layer && distance < best_distance)
            }) {
                best = Some((layer, distance, line.cue_id, kind));
            }
        }
    }
    best.map(|(_, _, cue_id, kind)| (cue_id, kind))
}

/// The coordinate readout under the crosshair.
pub(in crate::editor) fn format_readout(point: Point, precise: bool) -> String {
    format_point(point, precise)
}

/// Reads the first `\name` tag's value from every override block in `text`.
fn read_tag_value<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        let after = &rest[open + 1..];
        let close = after.find('}')?;
        let block = &after[..close];
        if let Some(value) = find_in_block(block, name) {
            return Some(value);
        }
        rest = &after[close + 1..];
    }
    None
}

fn find_in_block<'a>(block: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = block;
    while let Some(slash) = rest.find('\\') {
        let token = &rest[slash..];
        let end = token[1..]
            .find('\\')
            .map(|offset| offset + 1)
            .unwrap_or(token.len());
        let (tag, value) = split_tag(&token[..end]);
        if tag.eq_ignore_ascii_case(name) {
            return Some(trim_parens(value.trim()));
        }
        rest = &token[end..];
    }
    None
}

/// Splits a tag token (`\pos(1,2)`) into its name and value (`(1,2)`).
fn split_tag(token: &str) -> (&str, &str) {
    let rest = token.strip_prefix('\\').unwrap_or(token);
    let name_len = rest.bytes().take_while(u8::is_ascii_alphabetic).count();
    (&rest[..name_len], &rest[name_len..])
}

fn trim_parens(value: &str) -> &str {
    let value = value.trim();
    value
        .strip_prefix('(')
        .and_then(|value| value.strip_suffix(')'))
        .unwrap_or(value)
}

fn read_point(text: &str, name: &str) -> Option<Point> {
    parse_point(read_tag_value(text, name)?)
}

fn read_tag_f32(text: &str, name: &str) -> Option<f32> {
    read_tag_value(text, name)?.trim().parse().ok()
}

fn parse_point(value: &str) -> Option<Point> {
    let values: Vec<f32> = value
        .split(',')
        .map(|part| part.trim().parse::<f32>().ok())
        .collect::<Option<Vec<_>>>()?;
    if values.len() < 2 {
        return None;
    }
    Some(Point::new(values[0], values[1]))
}

fn read_move(text: &str) -> Option<MoveTag> {
    let values: Vec<&str> = read_tag_value(text, "move")?.split(',').collect();
    if values.len() < 4 {
        return None;
    }
    let parse = |index: usize| {
        values
            .get(index)
            .and_then(|part| part.trim().parse::<f32>().ok())
    };
    let (Some(x1), Some(y1), Some(x2), Some(y2)) = (parse(0), parse(1), parse(2), parse(3)) else {
        return None;
    };
    Some(MoveTag {
        start: Point::new(x1, y1),
        end: Point::new(x2, y2),
        t1: parse(4).unwrap_or(0.0) as i32,
        t2: parse(5).unwrap_or(0.0) as i32,
    })
}

fn parse_i32(value: &str) -> i32 {
    value.trim().parse().unwrap_or(0)
}

/// Rewrites a tag in the translation's first override block, adding it when
/// absent.
///
/// `\pos` and `\move` replace each other, as in Aegisub's `SetOverride`.
pub(in crate::editor) fn set_override(cue: &mut Cue, tag: &str, value: &str) {
    let name = tag.trim_start_matches('\\');
    let opposite = match name {
        "pos" => Some("move"),
        "move" => Some("pos"),
        "frz" => Some("fr"),
        "clip" => Some("iclip"),
        "iclip" => Some("clip"),
        _ => None,
    };

    let (prefix, body) = crate::subtitles::split_ass_prefix(&cue.translation);
    let prefix = prefix.trim_start();
    let Some(close) = prefix.strip_prefix('{').and_then(|rest| rest.find('}')) else {
        cue.translation = format!("{{{tag}{value}}}{body}");
        return;
    };

    let inner = &prefix[1..1 + close];
    let mut rebuilt = String::with_capacity(inner.len() + tag.len() + value.len());
    let mut rest = inner;
    while let Some(slash) = rest.find('\\') {
        rebuilt.push_str(&rest[..slash]);
        let token = &rest[slash..];
        let end = token[1..]
            .find('\\')
            .map(|offset| offset + 1)
            .unwrap_or(token.len());
        let (tag_name, _) = split_tag(&token[..end]);
        let replace = tag_name.eq_ignore_ascii_case(name)
            || opposite.is_some_and(|opposite| tag_name.eq_ignore_ascii_case(opposite));
        if !replace {
            rebuilt.push_str(&token[..end]);
        }
        rest = &token[end..];
    }
    rebuilt.push_str(rest);
    rebuilt.push_str(tag);
    rebuilt.push_str(value);

    let prefix = format!("{{{rebuilt}}}{}", &prefix[1 + close + 1..]);
    cue.translation = format!("{prefix}{body}");
}

/// Applies Aegisub's standard-mode double click to one line.
///
/// `delta` is the clicked script point minus the active line's anchor. Lines
/// with `\move` shift both ends; a line origin shifts with them.
pub(in crate::editor) fn shift_line(
    cue: &mut Cue,
    script: &AssScript,
    styles: &AssStyleSet,
    delta: Point,
    precise: bool,
) {
    let text = override_text(cue);
    let geometry = LineGeometry::read(cue, script, styles);
    let has_move = read_move(&text);

    if let Some(mv) = has_move {
        set_override(
            cue,
            "\\move",
            &format_move(
                mv.start.offset(delta),
                mv.end.offset(delta),
                mv.t1,
                mv.t2,
                precise,
            ),
        );
    } else {
        set_override(
            cue,
            "\\pos",
            &format!("({})", format_point(geometry.start.offset(delta), precise)),
        );
    }

    if let Some(origin) = geometry.origin {
        set_override(
            cue,
            "\\org",
            &format!("({})", format_point(origin.offset(delta), precise)),
        );
    }
}

/// Writes the dragged handle's new script position back to the line.
pub(in crate::editor) fn set_feature_position(
    cue: &mut Cue,
    kind: FeatureKind,
    start: LineGeometry,
    position: Point,
    precise: bool,
) {
    match kind {
        FeatureKind::Origin => set_override(
            cue,
            "\\org",
            &format!("({})", format_point(position, precise)),
        ),
        FeatureKind::Start => match start.end {
            Some(end) => set_override(
                cue,
                "\\move",
                &format_move(position, end, start.times.0, start.times.1, precise),
            ),
            None => set_override(
                cue,
                "\\pos",
                &format!("({})", format_point(position, precise)),
            ),
        },
        FeatureKind::End => {
            if start.end.is_none() {
                return;
            }
            set_override(
                cue,
                "\\move",
                &format_move(start.start, position, start.times.0, start.times.1, precise),
            );
        }
    }
}

fn format_move(start: Point, end: Point, t1: i32, t2: i32, precise: bool) -> String {
    if t1 > 0 || t2 > 0 {
        format!(
            "({},{},{},{})",
            format_point(start, precise),
            format_point(end, precise),
            t1,
            t2
        )
    } else {
        format!(
            "({},{})",
            format_point(start, precise),
            format_point(end, precise)
        )
    }
}

/// Formats a point the way Aegisub writes it: rounded to whole script pixels
/// while the video is shown at or below 100%, otherwise with up to three
/// decimals.
pub(in crate::editor) fn format_point(point: Point, precise: bool) -> String {
    if precise {
        format!("{},{}", format_coord(point.x), format_coord(point.y))
    } else {
        format!("{},{}", point.x as i32, point.y as i32)
    }
}

fn format_coord(value: f32) -> String {
    let text = format!("{value:.3}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text.is_empty() || text == "-" {
        "0".to_string()
    } else {
        text.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cue(text: &str) -> Cue {
        Cue {
            id: 1,
            start_ms: 0,
            end_ms: 1_000,
            text: text.to_string(),
            translation: text.to_string(),
            style: "Default".to_string(),
            prefix: String::new(),
            ass: None,
        }
    }

    fn script() -> AssScript {
        AssScript::default_for(640, 360)
    }

    fn styles() -> AssStyleSet {
        script().styles()
    }

    #[test]
    fn reads_position_move_and_origin() {
        let geometry =
            LineGeometry::from_text("{\\pos(10,20)\\org(30,40)\\move(1,2,3,4,100,200)}text");
        assert_eq!(geometry.start, Point::new(10.0, 20.0));
        assert_eq!(geometry.origin, Some(Point::new(30.0, 40.0)));
        assert_eq!(geometry.end, Some(Point::new(3.0, 4.0)));
        assert_eq!(geometry.times, (100, 200));

        let move_only = LineGeometry::from_text("{\\move(5,6,7,8)}x");
        assert_eq!(move_only.start, Point::new(5.0, 6.0));
        assert_eq!(move_only.end, Some(Point::new(7.0, 8.0)));
        assert_eq!(move_only.times, (0, 0));
    }

    #[test]
    fn reads_tags_from_any_override_block() {
        assert_eq!(
            read_point("{\\i1}text{\\pos(2,3)}", "pos"),
            Some(Point::new(2.0, 3.0))
        );
    }

    #[test]
    fn default_position_follows_alignment_and_margins() {
        let mut cue = cue("plain");
        cue.style = "Default".to_string();
        let geometry = LineGeometry::read(&cue, &script(), &styles());
        // The generated Default style is bottom-centre with a 15 px margin.
        assert_eq!(geometry.start, Point::new(320.0, 345.0));

        cue.translation = "{\\an9}".to_string();
        let geometry = LineGeometry::read(&cue, &script(), &styles());
        assert_eq!(geometry.start, Point::new(630.0, 15.0));
    }

    #[test]
    fn ssa_alignment_is_converted() {
        assert_eq!(read_alignment("{\\a6}"), Some(8));
        assert_eq!(read_alignment("{\\a10}"), Some(5));
        assert_eq!(read_alignment("{\\an7}"), Some(7));
    }

    #[test]
    fn set_override_replaces_pos_and_move() {
        let mut cue = cue("plain");
        set_override(&mut cue, "\\pos", "(10,20)");
        assert_eq!(cue.translation, "{\\pos(10,20)}plain");

        set_override(&mut cue, "\\pos", "(30,40)");
        assert_eq!(cue.translation, "{\\pos(30,40)}plain");

        set_override(&mut cue, "\\move", "(1,2,3,4)");
        assert_eq!(cue.translation, "{\\move(1,2,3,4)}plain");
    }

    #[test]
    fn set_override_keeps_other_tags() {
        let mut cue = cue("plain");
        cue.translation = "{\\an8\\i1}".to_string();
        set_override(&mut cue, "\\pos", "(10,20)");
        assert_eq!(cue.translation, "{\\an8\\i1\\pos(10,20)}");
    }

    #[test]
    fn double_click_shifts_move_and_origin() {
        let mut cue = cue("plain");
        cue.translation = "{\\move(10,20,30,40,100,200)\\org(5,6)}".to_string();
        shift_line(&mut cue, &script(), &styles(), Point::new(2.0, -3.0), false);
        assert_eq!(cue.translation, "{\\move(12,17,32,37,100,200)\\org(7,3)}");
    }

    #[test]
    fn double_click_sets_pos_when_missing() {
        let mut cue = cue("plain");
        let default = LineGeometry::read(&cue, &script(), &styles()).start;
        shift_line(&mut cue, &script(), &styles(), Point::new(10.0, 20.0), true);
        assert_eq!(
            cue.translation,
            format!(
                "{{\\pos({},{})}}plain",
                format_coord(default.x + 10.0),
                format_coord(default.y + 20.0)
            )
        );
    }

    #[test]
    fn drag_end_keeps_move_start_and_times() {
        let mut cue = cue("plain");
        cue.translation = "{\\move(10,20,30,40,100,200)}".to_string();
        let geometry = LineGeometry::from_text(&cue.translation);
        set_feature_position(
            &mut cue,
            FeatureKind::End,
            geometry,
            Point::new(90.5, 80.5),
            true,
        );
        assert_eq!(cue.translation, "{\\move(10,20,90.5,80.5,100,200)}");
    }

    #[test]
    fn drag_start_writes_pos_for_static_lines() {
        let mut cue = cue("plain");
        set_feature_position(
            &mut cue,
            FeatureKind::Start,
            LineGeometry::default(),
            Point::new(12.0, 34.0),
            false,
        );
        assert_eq!(cue.translation, "{\\pos(12,34)}plain");
    }

    #[test]
    fn formats_coordinates_like_aegisub() {
        assert_eq!(format_point(Point::new(10.0, 20.0), false), "10,20");
        assert_eq!(format_point(Point::new(10.5, 20.25), true), "10.5,20.25");
        assert_eq!(format_coord(10.0), "10");
        assert_eq!(format_coord(-0.0), "-0");
    }

    #[test]
    fn display_and_script_coordinates_round_trip() {
        let play_res = (1920, 1080);
        let display = (480.0, 270.0);
        let script_point = Point::new(960.0, 540.0);
        assert_eq!(
            to_display(script_point, play_res, display),
            Point::new(240.0, 135.0)
        );
        assert_eq!(
            to_script(Point::new(240.0, 135.0), play_res, display),
            script_point
        );
    }

    #[test]
    fn hit_test_prefers_move_end_over_start() {
        let line = VisualLine {
            cue_id: 7,
            start: Point::new(50.0, 50.0),
            end: Some(Point::new(52.0, 50.0)),
            origin: Some(Point::new(50.0, 50.0)),
        };
        assert_eq!(
            hit_test(&[line], Point::new(51.0, 50.0)),
            Some((7, FeatureKind::End))
        );
        assert_eq!(hit_test(&[line], Point::new(100.0, 100.0)), None);
    }

    #[test]
    fn readout_mirrors_for_shift() {
        // Aegisub shows video_res - mouse before converting to script space.
        let display = (640.0, 360.0);
        let mirrored = Point::new(display.0 - 100.0, display.1 - 50.0);
        assert_eq!(
            format_readout(to_script(mirrored, (640, 360), display), false),
            "540,310"
        );
    }

    #[test]
    fn generated_default_style_has_no_rotation() {
        let transform = LineTransform::read(&cue("plain"), &styles());
        assert_eq!(transform.rotation, (0.0, 0.0, 0.0));
        assert_eq!(transform.scale, Point::new(100.0, 100.0));
        assert_eq!(transform.shear, Point::default());
    }

    #[test]
    fn reads_rotation_scale_and_shear_tags() {
        let mut cue = cue("plain");
        cue.translation = "{\\frx15\\fry-30\\frz45\\fscx150\\fscy75\\fax0.2\\fay0.1}".to_string();
        let transform = LineTransform::read(&cue, &styles());
        assert_eq!(transform.rotation, (15.0, -30.0, 45.0));
        assert_eq!(transform.scale, Point::new(150.0, 75.0));
        assert_eq!(transform.shear, Point::new(0.2, 0.1));
    }

    #[test]
    fn legacy_fr_is_the_z_rotation() {
        let mut cue = cue("plain");
        cue.translation = "{\\fr30}".to_string();
        assert_eq!(LineTransform::read(&cue, &styles()).rotation.2, 30.0);
    }

    #[test]
    fn projection_identity_and_rotations() {
        let projection = Projection {
            origin: Point::new(100.0, 50.0),
            scale: Point::new(100.0, 100.0),
            rotation: (0.0, 0.0, 0.0),
            shear: Point::default(),
        };
        let point = projection.project(10.0, 20.0, 0.0);
        assert!((point.x - 110.0).abs() < 0.001);
        assert!((point.y - 70.0).abs() < 0.001);

        // A positive Z rotation takes +X to -Y, Aegisub's FromAngle direction.
        let projection = Projection {
            rotation: (0.0, 0.0, 90.0),
            ..projection
        };
        let point = projection.project(10.0, 0.0, 0.0);
        assert!((point.x - 100.0).abs() < 0.001);
        assert!((point.y - (50.0 - 10.0)).abs() < 0.001);

        // A 90 degree X rotation collapses the Y axis.
        let projection = Projection {
            rotation: (90.0, 0.0, 0.0),
            ..projection
        };
        let point = projection.project(0.0, 10.0, 0.0);
        assert!((point.x - 100.0).abs() < 0.001);
        assert!((point.y - 50.0).abs() < 0.001);
    }

    #[test]
    fn projection_applies_scale_and_shear() {
        let projection = Projection {
            origin: Point::default(),
            scale: Point::new(50.0, 200.0),
            rotation: (0.0, 0.0, 0.0),
            shear: Point::new(1.0, 0.0),
        };
        let point = projection.project(0.0, 10.0, 0.0);
        assert!((point.x - 5.0).abs() < 0.001);
        assert!((point.y - 20.0).abs() < 0.001);
    }

    #[test]
    fn angles_snap_normalize_and_format_like_aegisub() {
        assert_eq!(snap_angle(44.0), 30.0);
        assert_eq!(snap_angle(46.0), 60.0);
        assert_eq!(normalize_angle(-30.0), 330.0);
        assert_eq!(normalize_angle(720.0), 0.0);
        assert_eq!(format_angle(0.0), "0");
        assert_eq!(format_angle(45.0), "45");
        assert_eq!(format_angle(45.6789), "45.68");
        assert_eq!(format_angle(359.999), "360");
    }

    #[test]
    fn rotation_z_starts_at_the_current_angle() {
        let origin = Point::new(100.0, 100.0);
        let start = Point::new(200.0, 100.0);
        assert_eq!(rotation_z(42.0, origin, start, start), 42.0);

        // A quarter turn of the pointer around the origin changes the angle by
        // the same amount instead of jumping to the pointer's absolute angle.
        // `atan2` wraps through 360 degrees here, which normalize_angle folds
        // back to the same value.
        let below = Point::new(100.0, 200.0);
        assert_eq!(rotation_z(42.0, origin, start, below), 312.0);
        assert_eq!(normalize_angle(312.0), 312.0);
        assert_eq!(normalize_angle(-48.0), 312.0);
    }

    #[test]
    fn origin_hit_test_uses_the_triangle_shape() {
        let origin = Point::new(50.0, 50.0);
        assert!(hit_origin(Point::new(50.0, 45.0), origin));
        assert!(hit_origin(Point::new(50.0, 55.0), origin));
        assert!(!hit_origin(Point::new(50.0, 30.0), origin));
        assert!(!hit_origin(Point::new(60.0, 50.0), origin));
    }

    #[test]
    fn frz_replaces_the_legacy_fr_tag() {
        let mut cue = cue("plain");
        cue.translation = "{\\fr45\\i1}".to_string();
        set_override(&mut cue, "\\frz", "30");
        assert_eq!(cue.translation, "{\\i1\\frz30}");
    }

    #[test]
    fn scale_hold_follows_the_pointer() {
        let initial = Point::new(100.0, 100.0);
        let start = Point::new(10.0, 10.0);
        let scale = scaled(initial, start, Point::new(18.0, 10.0), false, false, false);
        assert_eq!(scale, Point::new(110.0, 100.0));

        // Moving up grows Y, because Aegisub flips the pointer's Y delta.
        let scale = scaled(initial, start, Point::new(10.0, 2.0), false, false, false);
        assert_eq!(scale, Point::new(100.0, 110.0));

        // Scale cannot go below zero.
        let scale = scaled(
            initial,
            start,
            Point::new(-1000.0, 1000.0),
            false,
            false,
            false,
        );
        assert_eq!(scale, Point::new(0.0, 0.0));
    }

    #[test]
    fn scale_hold_shift_alt_and_ctrl() {
        let initial = Point::new(100.0, 50.0);

        // Shift keeps the dominant axis.
        let scale = scaled(
            initial,
            Point::default(),
            Point::new(20.0, 5.0),
            true,
            false,
            false,
        );
        assert_eq!(scale, Point::new(125.0, 50.0));

        // Alt keeps the initial X:Y ratio.
        let scale = scaled(
            initial,
            Point::default(),
            Point::new(20.0, 0.0),
            false,
            true,
            false,
        );
        assert_eq!(scale, Point::new(125.0, 62.5));

        // Ctrl rounds to 25% steps.
        let scale = scaled(
            Point::new(100.0, 100.0),
            Point::default(),
            Point::new(10.0, 0.0),
            false,
            false,
            true,
        );
        assert_eq!(scale, Point::new(125.0, 100.0));
    }

    #[test]
    fn scale_guide_stays_inside_small_videos() {
        let display = (640.0, 360.0);
        assert_eq!(
            scale_guide_base(Point::new(5.0, 5.0), display),
            Point::new(90.0, 90.0)
        );
        assert_eq!(
            scale_guide_base(Point::new(900.0, 900.0), display),
            Point::new(530.0, 250.0)
        );
    }

    #[test]
    fn reads_rectangular_clips() {
        let cue_plain = cue("plain");
        let clip = LineClip::read(&cue_plain, (640, 360));
        assert_eq!(clip.rect.min, Point::default());
        assert_eq!(clip.rect.max, Point::new(639.0, 359.0));
        assert!(!clip.inverse);

        let mut cue_clip = cue("plain");
        cue_clip.translation = "{\\clip(10,20,30,40)}plain".to_string();
        let clip = LineClip::read(&cue_clip, (640, 360));
        assert_eq!(clip.rect.min, Point::new(10.0, 20.0));
        assert_eq!(clip.rect.max, Point::new(30.0, 40.0));
        assert!(!clip.inverse);

        let mut cue_iclip = cue("plain");
        cue_iclip.translation = "{\\iclip(10,20,30,40)}plain".to_string();
        let clip = LineClip::read(&cue_iclip, (640, 360));
        assert_eq!(clip.rect.min, Point::new(10.0, 20.0));
        assert!(clip.inverse);
    }

    #[test]
    fn set_clip_preserves_the_lines_mode() {
        let mut normal = cue("plain");
        set_clip(
            &mut normal,
            Rect::new(Point::new(1.0, 2.0), Point::new(3.0, 4.0)),
        );
        assert_eq!(normal.translation, "{\\clip(1,2,3,4)}plain");

        let mut inverse = cue("plain");
        inverse.translation = "{\\iclip(0,0,10,10)}plain".to_string();
        set_clip(
            &mut inverse,
            Rect::new(Point::new(1.0, 2.0), Point::new(3.0, 4.0)),
        );
        assert_eq!(inverse.translation, "{\\iclip(1,2,3,4)}plain");
    }

    #[test]
    fn clip_drag_builds_and_normalizes_rectangles() {
        let new = ClipDrag {
            kind: ClipDragKind::New {
                start: Point::new(50.0, 60.0),
            },
            draft: Rect::default(),
        };
        let drag = new.update(Point::new(10.0, 20.0), (640.0, 360.0));
        assert_eq!(drag.draft.min, Point::new(10.0, 20.0));
        assert_eq!(drag.draft.max, Point::new(50.0, 60.0));

        let start = Rect::new(Point::new(10.0, 20.0), Point::new(100.0, 200.0));
        let corner = ClipDrag {
            kind: ClipDragKind::Corner { corner: 3, start },
            draft: start,
        };
        let drag = corner.update(Point::new(80.0, 150.0), (640.0, 360.0));
        assert_eq!(drag.draft.min, Point::new(10.0, 20.0));
        assert_eq!(drag.draft.max, Point::new(80.0, 150.0));

        // A drag outside the video is clamped.
        let drag = corner.update(Point::new(900.0, 900.0), (640.0, 360.0));
        assert_eq!(drag.draft.max, Point::new(640.0, 360.0));
    }

    #[test]
    fn clip_corners_are_hit_tested() {
        let rect = Rect::new(Point::new(10.0, 20.0), Point::new(100.0, 200.0));
        assert_eq!(hit_clip_corner(Point::new(10.0, 20.0), rect), Some(0));
        assert_eq!(hit_clip_corner(Point::new(100.0, 20.0), rect), Some(1));
        assert_eq!(hit_clip_corner(Point::new(10.0, 200.0), rect), Some(2));
        assert_eq!(hit_clip_corner(Point::new(100.0, 200.0), rect), Some(3));
        assert_eq!(hit_clip_corner(Point::new(50.0, 50.0), rect), None);
    }
}
