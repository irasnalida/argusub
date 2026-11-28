//! ASS `\p` drawings for the visual drawing tool.
//!
//! Unlike a vector clip, drawing coordinates are not video coordinates: libass
//! places a drawing through the line's position, alignment and transform. The
//! spline is kept in drawing-local script coordinates and mapped to display
//! pixels for painting and hit-testing.

use std::collections::BTreeSet;

use crate::ass::{AssScript, AssStyleSet};
use crate::subtitles::Cue;

use super::vector_clip::{ShapeTarget, Spline, SplineCurve, VectorShapeState};
use super::visual_tool::{self, LineGeometry, LineTransform, Point};

/// A shape the drawing tool can stamp into a drag rectangle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::editor) enum ShapePreset {
    Rectangle,
    Ellipse,
    Triangle,
    Star,
}

impl ShapePreset {
    pub(in crate::editor) const ALL: [Self; 4] =
        [Self::Rectangle, Self::Ellipse, Self::Triangle, Self::Star];

    pub(in crate::editor) fn label(self) -> &'static str {
        match self {
            Self::Rectangle => "Rect",
            Self::Ellipse => "Ellipse",
            Self::Triangle => "Triangle",
            Self::Star => "Star",
        }
    }
}

/// Where a drawing sits on screen and how its coordinates map to the video.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::editor) struct DrawingFrame {
    play_res: (u32, u32),
    display: (f32, f32),
    /// `\pos`, or the `\move` position at the playhead, in script pixels.
    position: Point,
    /// `\org`, or the position when the line has no origin.
    origin: Point,
    /// Numpad alignment from `\an` or the style.
    alignment: i32,
    /// `\fscx` / `\fscy` in percent.
    scale: Point,
    /// `\fax` / `\fay`.
    shear: Point,
    /// `\frz` / `\fr` in degrees.
    rotation: f32,
}

impl DrawingFrame {
    pub(in crate::editor) fn read(
        cue: &Cue,
        script: &AssScript,
        styles: &AssStyleSet,
        display: (f32, f32),
        now: u64,
    ) -> Self {
        let geometry = LineGeometry::read(cue, script, styles);
        let transform = LineTransform::read(cue, styles);
        let position = move_position(&geometry, cue, now);
        Self {
            play_res: script.play_res(),
            display,
            position,
            origin: geometry.origin.unwrap_or(position),
            alignment: visual_tool::line_alignment(cue, styles),
            scale: transform.scale,
            shear: transform.shear,
            rotation: transform.rotation.2,
        }
    }

    /// The drawing's on-screen point before the script-to-display scale.
    pub(in crate::editor) fn to_script(self, point: Point, spline: &Spline) -> Point {
        let anchor = self.anchor(spline);
        let local = Point::new(point.x - anchor.x, point.y - anchor.y);
        let sheared = Point::new(
            local.x + self.shear.x * local.y,
            self.shear.y * local.x + local.y,
        );
        let scaled = Point::new(
            sheared.x * self.scale.x / 100.0,
            sheared.y * self.scale.y / 100.0,
        );
        let base = self.position + scaled;
        self.origin + rotate(base - self.origin, self.rotation)
    }

    pub(in crate::editor) fn to_display(self, point: Point, spline: &Spline) -> Point {
        visual_tool::to_display(self.to_script(point, spline), self.play_res, self.display)
    }

    pub(in crate::editor) fn to_local(self, point: Point, spline: &Spline) -> Point {
        let screen = visual_tool::to_script(point, self.play_res, self.display);
        let base = rotate(screen - self.origin, -self.rotation) + self.origin;
        let mut delta = base - self.position;
        if self.scale.x.abs() > 0.0001 {
            delta.x /= self.scale.x / 100.0;
        }
        if self.scale.y.abs() > 0.0001 {
            delta.y /= self.scale.y / 100.0;
        }
        let determinant = 1.0 - self.shear.x * self.shear.y;
        if determinant.abs() > 0.0001 {
            let x = (delta.x - self.shear.x * delta.y) / determinant;
            let y = (delta.y - self.shear.y * delta.x) / determinant;
            delta = Point::new(x, y);
        }
        let anchor = self.anchor(spline);
        Point::new(delta.x + anchor.x, delta.y + anchor.y)
    }

    pub(in crate::editor) fn local_delta(self, delta: Point, _spline: &Spline) -> Point {
        let delta = visual_tool::to_script(delta, self.play_res, self.display);
        let delta = rotate(delta, -self.rotation);
        let delta = Point::new(
            if self.scale.x.abs() > 0.0001 {
                delta.x / (self.scale.x / 100.0)
            } else {
                delta.x
            },
            if self.scale.y.abs() > 0.0001 {
                delta.y / (self.scale.y / 100.0)
            } else {
                delta.y
            },
        );
        let determinant = 1.0 - self.shear.x * self.shear.y;
        if determinant.abs() > 0.0001 {
            Point::new(
                (delta.x - self.shear.x * delta.y) / determinant,
                (delta.y - self.shear.y * delta.x) / determinant,
            )
        } else {
            delta
        }
    }

    /// Approximate display pixels per drawing unit, for hit thresholds.
    pub(in crate::editor) fn local_pixels(self, _spline: &Spline) -> f32 {
        if self.play_res.0 == 0 || self.play_res.1 == 0 {
            return 1.0;
        }
        let x = self.scale.x.abs() / 100.0 * self.display.0 / self.play_res.0 as f32;
        let y = self.scale.y.abs() / 100.0 * self.display.1 / self.play_res.1 as f32;
        x.max(y).max(0.01)
    }

    /// The alignment point in drawing-local coordinates.
    ///
    /// libass places a drawing's coordinate origin through the line's position
    /// and alignment. It uses the drawing's *size*, not the bounding box's min
    /// corner, so a point dragged past the old origin does not move the rest of
    /// the shape.
    fn anchor(&self, spline: &Spline) -> Point {
        let (min, max) = bounds(spline).unwrap_or_default();
        let width = max.x - min.x;
        let height = max.y - min.y;
        let hor = (self.alignment - 1) % 3;
        let vert = (self.alignment - 1) / 3;
        Point::new(
            match hor {
                0 => 0.0,
                1 => width / 2.0,
                _ => width,
            },
            match vert {
                0 => height,
                1 => height / 2.0,
                _ => 0.0,
            },
        )
    }
}

fn rotate(point: Point, degrees: f32) -> Point {
    let (sin, cos) = degrees.to_radians().sin_cos();
    Point::new(
        point.x * cos + point.y * sin,
        -point.x * sin + point.y * cos,
    )
}

fn move_position(geometry: &LineGeometry, cue: &Cue, now: u64) -> Point {
    let Some(end) = geometry.end else {
        return geometry.start;
    };
    let elapsed = now.saturating_sub(cue.start_ms);
    let (t1, t2) = if geometry.times == (0, 0) {
        (0, cue.end_ms.saturating_sub(cue.start_ms))
    } else {
        (
            geometry.times.0.max(0) as u64,
            geometry.times.1.max(0) as u64,
        )
    };
    if t2 <= t1 || elapsed <= t1 {
        return geometry.start;
    }
    if elapsed >= t2 {
        return end;
    }
    let t = (elapsed - t1) as f32 / (t2 - t1) as f32;
    geometry.start + (end - geometry.start) * t
}

/// The drawing's bounding box in local coordinates, or `None` when there are
/// no points yet. `Spline::paths` samples curves, which matches libass more
/// closely than the control-point hull.
pub(in crate::editor) fn bounds(spline: &Spline) -> Option<(Point, Point)> {
    let mut min = Point::new(f32::MAX, f32::MAX);
    let mut max = Point::new(f32::MIN, f32::MIN);
    let mut any = false;
    for path in spline.paths() {
        for point in path {
            min.x = min.x.min(point.x);
            min.y = min.y.min(point.y);
            max.x = max.x.max(point.x);
            max.y = max.y.max(point.y);
            any = true;
        }
    }
    if !any && let Some(curve) = spline.curves.first() {
        for point in [curve.p1, curve.end()] {
            min.x = min.x.min(point.x);
            min.y = min.y.min(point.y);
            max.x = max.x.max(point.x);
            max.y = max.y.max(point.y);
            any = true;
        }
    }
    if any { Some((min, max)) } else { None }
}

/// One drawing in an event's text and the blocks that turn `\p` on and off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::editor) struct DrawingSpan {
    pub level: i32,
    pub path_start: usize,
    pub path_end: usize,
    pub block_start: usize,
    pub block_end: usize,
}

/// Finds the first `\pN` drawing in `text`.
pub(in crate::editor) fn find_drawing(text: &str) -> Option<DrawingSpan> {
    let mut position = 0;
    let mut open: Option<(i32, usize, usize)> = None;
    while let Some(relative) = text[position..].find('{') {
        let start = position + relative;
        let Some(close_relative) = text[start..].find('}') else {
            break;
        };
        let close = start + close_relative;
        if let Some(level) = p_level(&text[start + 1..close]) {
            if open.is_none() {
                if level > 0 {
                    open = Some((level, start, close + 1));
                }
            } else if level == 0
                && let Some((level, block_start, path_start)) = open
            {
                return Some(DrawingSpan {
                    level,
                    path_start,
                    path_end: start,
                    block_start,
                    block_end: close + 1,
                });
            }
        }
        position = close + 1;
    }
    open.map(|(level, block_start, path_start)| DrawingSpan {
        level,
        path_start,
        path_end: text.len(),
        block_start,
        block_end: text.len(),
    })
}

/// The last `\p` value in an override block. `\pbo` is a different tag.
fn p_level(block: &str) -> Option<i32> {
    let mut level = None;
    let mut rest = block;
    while let Some(slash) = rest.find('\\') {
        let token = &rest[slash + 1..];
        let end = token.find('\\').unwrap_or(token.len());
        let tag = &token[..end];
        let name_len = tag.bytes().take_while(u8::is_ascii_alphabetic).count();
        if tag[..name_len].eq_ignore_ascii_case("p") {
            let value = tag[name_len..].trim();
            if let Ok(parsed) = value.parse::<i32>() {
                level = Some(parsed);
            } else if let Ok(parsed) = value.parse::<f32>() {
                level = Some(parsed as i32);
            }
        }
        rest = &token[end..];
    }
    level
}

/// Reads a drawing from the cue's translation. An unsupported b-spline
/// command is reported rather than silently dropped.
pub(in crate::editor) fn read(
    cue: &Cue,
    script: &AssScript,
    styles: &AssStyleSet,
    display: (f32, f32),
    now: u64,
) -> Result<VectorShapeState, &'static str> {
    let frame = DrawingFrame::read(cue, script, styles, display, now);
    let (level, spline) = match find_drawing(&cue.translation) {
        None => (1, Spline::default()),
        Some(span) => {
            let path = &cue.translation[span.path_start..span.path_end];
            if let Some(command) = unsupported_command(path) {
                return Err(match command {
                    's' | 'p' | 'c' => {
                        "This drawing uses b-spline commands, which Draw cannot edit yet"
                    }
                    _ => "This drawing uses an unsupported drawing command",
                });
            }
            let scale = 2f32.powi(span.level.max(1) - 1);
            let spline = Spline::decode(path, |raw| Point::new(raw.x / scale, raw.y / scale));
            (span.level.max(1), spline)
        }
    };
    Ok(VectorShapeState {
        cue_id: cue.id,
        spline,
        raw_scale: level,
        target: ShapeTarget::Drawing { frame },
        selected: BTreeSet::new(),
        interaction: None,
        read_ms: now,
        text: cue.translation.clone(),
    })
}

/// The first drawing command this tool cannot represent.
fn unsupported_command(path: &str) -> Option<char> {
    for token in path.split_whitespace() {
        if token.parse::<f32>().is_ok() {
            continue;
        }
        let command = token.chars().next()?.to_ascii_lowercase();
        if !matches!(command, 'm' | 'l' | 'b') {
            return Some(command);
        }
    }
    None
}

/// Writes a drawing into the cue's translation.
pub(in crate::editor) fn save(cue: &mut Cue, state: &VectorShapeState) {
    if state.spline.curves.is_empty() {
        return;
    }
    let level = state.raw_scale.max(1);
    let scale = 2f32.powi(level - 1);
    let path = state
        .spline
        .encode(|point| Point::new(point.x * scale, point.y * scale));
    let text = cue.translation.clone();
    if let Some(span) = find_drawing(&text) {
        let mut updated = String::with_capacity(text.len() + path.len());
        updated.push_str(&text[..span.path_start]);
        updated.push_str(&path);
        updated.push_str(&text[span.path_end..]);
        cue.translation = updated;
    } else {
        cue.translation
            .push_str(&format!("{{\\p{level}}}{path}{{\\p0}}"));
    }
}

/// Removes the drawing block when the last point is deleted.
pub(in crate::editor) fn clear(cue: &mut Cue) {
    let text = cue.translation.clone();
    if let Some(span) = find_drawing(&text) {
        let mut updated = String::with_capacity(text.len());
        updated.push_str(&text[..span.block_start]);
        updated.push_str(&text[span.block_end..]);
        cue.translation = updated;
    }
}

/// Anchors a fresh drawing at the click: `\an7\pos(click)` makes the first
/// point (0, 0) land under the pointer, and the style's rotation and scale are
/// reset so the drawing starts in video coordinates.
pub(in crate::editor) fn set_origin(
    cue: &mut Cue,
    script: &AssScript,
    styles: &AssStyleSet,
    display: (f32, f32),
    click: Point,
    now: u64,
) -> DrawingFrame {
    let script_point = visual_tool::to_script(click, script.play_res(), display);
    let value = format!("({})", visual_tool::format_point(script_point, false));
    visual_tool::set_override(cue, "\\an", "7");
    visual_tool::set_override(cue, "\\pos", &value);
    visual_tool::set_override(cue, "\\fscx", "100");
    visual_tool::set_override(cue, "\\fscy", "100");
    visual_tool::set_override(cue, "\\frz", "0");
    DrawingFrame::read(cue, script, styles, display, now)
}

/// Whether the line's position moves, so the overlay must follow the playhead.
pub(in crate::editor) fn uses_move(cue: &Cue, script: &AssScript, styles: &AssStyleSet) -> bool {
    LineGeometry::read(cue, script, styles).end.is_some()
}

/// Builds a preset shape between two drag corners, in local coordinates.
pub(in crate::editor) fn preset_spline(preset: ShapePreset, start: Point, end: Point) -> Spline {
    let min = Point::new(start.x.min(end.x), start.y.min(end.y));
    let max = Point::new(start.x.max(end.x), start.y.max(end.y));
    let center = Point::new((min.x + max.x) / 2.0, (min.y + max.y) / 2.0);
    match preset {
        ShapePreset::Rectangle => Spline {
            curves: vec![
                SplineCurve::point(min),
                SplineCurve::line(min, Point::new(max.x, min.y)),
                SplineCurve::line(Point::new(max.x, min.y), max),
                SplineCurve::line(max, Point::new(min.x, max.y)),
            ],
        },
        ShapePreset::Ellipse => {
            let rx = (max.x - min.x) / 2.0;
            let ry = (max.y - min.y) / 2.0;
            let k = 0.552_284_8;
            let top = Point::new(center.x, min.y);
            let right = Point::new(max.x, center.y);
            let bottom = Point::new(center.x, max.y);
            let left = Point::new(min.x, center.y);
            Spline {
                curves: vec![
                    SplineCurve::point(top),
                    SplineCurve::bicubic(
                        top,
                        Point::new(center.x + k * rx, min.y),
                        Point::new(max.x, center.y - k * ry),
                        right,
                    ),
                    SplineCurve::bicubic(
                        right,
                        Point::new(max.x, center.y + k * ry),
                        Point::new(center.x + k * rx, max.y),
                        bottom,
                    ),
                    SplineCurve::bicubic(
                        bottom,
                        Point::new(center.x - k * rx, max.y),
                        Point::new(min.x, center.y + k * ry),
                        left,
                    ),
                    SplineCurve::bicubic(
                        left,
                        Point::new(min.x, center.y - k * ry),
                        Point::new(center.x - k * rx, min.y),
                        top,
                    ),
                ],
            }
        }
        ShapePreset::Triangle => {
            let top = Point::new(center.x, min.y);
            let right = Point::new(max.x, max.y);
            let left = Point::new(min.x, max.y);
            Spline {
                curves: vec![
                    SplineCurve::point(top),
                    SplineCurve::line(top, right),
                    SplineCurve::line(right, left),
                ],
            }
        }
        ShapePreset::Star => {
            let rx = (max.x - min.x) / 2.0;
            let ry = (max.y - min.y) / 2.0;
            let mut points = Vec::with_capacity(10);
            for index in 0..10 {
                let radius = if index % 2 == 0 { 1.0 } else { 0.4 };
                let angle =
                    -std::f32::consts::FRAC_PI_2 + index as f32 * std::f32::consts::PI / 5.0;
                points.push(Point::new(
                    center.x + radius * rx * angle.cos(),
                    center.y + radius * ry * angle.sin(),
                ));
            }
            let mut curves = Vec::with_capacity(points.len());
            curves.push(SplineCurve::point(points[0]));
            for pair in points.windows(2) {
                curves.push(SplineCurve::line(pair[0], pair[1]));
            }
            curves.push(SplineCurve::line(points[points.len() - 1], points[0]));
            Spline { curves }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ass::AssScript;
    use crate::subtitles::{Cue, DEFAULT_STYLE_NAME};

    fn script() -> AssScript {
        AssScript::default_for(640, 360)
    }

    fn cue(text: &str) -> Cue {
        Cue {
            id: 1,
            start_ms: 0,
            end_ms: 1_000,
            text: String::new(),
            translation: text.to_string(),
            style: DEFAULT_STYLE_NAME.to_string(),
            prefix: String::new(),
            ass: None,
        }
    }

    #[test]
    fn finds_drawings_and_ignores_pbo() {
        assert!(find_drawing("{\\pbo10}text").is_none());
        let span = find_drawing("{\\an7\\p2}m 0 0 l 10 0{\\p0}text").unwrap();
        assert_eq!(span.level, 2);
        assert_eq!(
            &"{\\an7\\p2}m 0 0 l 10 0{\\p0}text"[span.path_start..span.path_end],
            "m 0 0 l 10 0"
        );

        let open = find_drawing("{\\p1}m 0 0 l 1 1").unwrap();
        assert_eq!(open.block_end, 16);
    }

    #[test]
    fn reads_and_saves_drawings_at_their_level() {
        let script = script();
        let styles = script.styles();
        let state = read(
            &cue("{\\p2}m 0 0 l 20 0"),
            &script,
            &styles,
            (640.0, 360.0),
            0,
        )
        .unwrap();
        assert_eq!(state.raw_scale, 2);
        assert_eq!(state.spline.curves[1].p2, Point::new(10.0, 0.0));

        let mut cue = cue("{\\p2}m 0 0 l 20 0");
        save(&mut cue, &state);
        assert!(cue.translation.contains("l 20 0"));
    }

    #[test]
    fn saving_appends_a_block_and_preserves_text() {
        let script = script();
        let styles = script.styles();
        let state = read(
            &cue("{\\p1}m 0 0 l 10 0 10 10 0 10"),
            &script,
            &styles,
            (640.0, 360.0),
            0,
        )
        .unwrap();
        let mut cue = cue("hello");
        save(&mut cue, &state);
        assert_eq!(cue.translation, "hello{\\p1}m 0 0 l 10 0 10 10 0 10{\\p0}");
    }

    #[test]
    fn clearing_removes_the_drawing_block() {
        let mut cue = cue("{\\an7\\pos(0,0)}{\\p1}m 0 0 l 10 0{\\p0}");
        clear(&mut cue);
        assert_eq!(cue.translation, "{\\an7\\pos(0,0)}");
    }

    #[test]
    fn refuses_b_spline_drawings() {
        let script = script();
        let styles = script.styles();
        assert!(
            read(
                &cue("{\\p1}m 0 0 s 10 0 10 10 0 10 c"),
                &script,
                &styles,
                (640.0, 360.0),
                0
            )
            .is_err()
        );
    }

    #[test]
    fn frame_round_trips_through_pos_alignment_and_rotation() {
        let script = script();
        let styles = script.styles();
        let mut cue = cue("{\\an7\\pos(100,50)\\fscx200\\fscy50\\frz30}");
        cue.translation.push_str("{\\p1}m 0 0 l 20 0 20 20 0 20");
        let state = read(&cue, &script, &styles, (640.0, 360.0), 0).unwrap();
        let frame = state.frame().unwrap();
        for point in [
            Point::new(0.0, 0.0),
            Point::new(20.0, 0.0),
            Point::new(20.0, 20.0),
            Point::new(5.0, 15.0),
        ] {
            let display = frame.to_display(point, &state.spline);
            let back = frame.to_local(display, &state.spline);
            assert!((back.x - point.x).abs() < 0.01, "{back:?} != {point:?}");
            assert!((back.y - point.y).abs() < 0.01, "{back:?} != {point:?}");
        }
    }

    #[test]
    fn alignment_uses_the_drawing_size_not_its_min_corner() {
        let script = script();
        let styles = script.styles();

        // an7\pos(100,100) puts the drawing's (0,0) at the position, so a path
        // that starts at 50,50 lands at 150,150.
        let first = cue("{\\an7\\pos(100,100)}{\\p1}m 50 50 l 150 50 150 150 50 150");
        let state = read(&first, &script, &styles, (640.0, 360.0), 0).unwrap();
        let frame = state.frame().unwrap();
        let point = frame.to_script(Point::new(50.0, 50.0), &state.spline);
        assert!((point.x - 150.0).abs() < 0.01, "{point:?}");
        assert!((point.y - 150.0).abs() < 0.01, "{point:?}");

        // an5\pos(320,180) centres the drawing's 100x100 box on the position;
        // its local origin maps to the box's top-left (270,130).
        let second = cue("{\\an5\\pos(320,180)}{\\p1}m 100 100 l 200 100 200 200 100 200");
        let state = read(&second, &script, &styles, (640.0, 360.0), 0).unwrap();
        let frame = state.frame().unwrap();
        let origin = frame.to_script(Point::new(0.0, 0.0), &state.spline);
        assert!((origin.x - 270.0).abs() < 0.01, "{origin:?}");
        assert!((origin.y - 130.0).abs() < 0.01, "{origin:?}");
        let back = frame.to_local(
            frame.to_display(Point::new(150.0, 150.0), &state.spline),
            &state.spline,
        );
        assert!((back.x - 150.0).abs() < 0.01, "{back:?}");
        assert!((back.y - 150.0).abs() < 0.01, "{back:?}");
    }

    #[test]
    fn bounds_cover_negative_coordinates() {
        let spline = Spline::decode("m -10 5 l 20 5 20 40 -10 40", |point| point);
        let (min, max) = bounds(&spline).unwrap();
        assert_eq!(min, Point::new(-10.0, 5.0));
        assert_eq!(max, Point::new(20.0, 40.0));
        let point = Spline::decode("m 7 9", |point| point);
        let (min, max) = bounds(&point).unwrap();
        assert_eq!(min, Point::new(7.0, 9.0));
        assert_eq!(max, Point::new(7.0, 9.0));
        assert!(bounds(&Spline::default()).is_none());
    }

    #[test]
    fn move_position_follows_the_playhead() {
        let script = script();
        let styles = script.styles();
        let mut cue = cue("{\\move(0,0,100,0,0,1000)\\p1}m 0 0 l 10 0");
        cue.start_ms = 1_000;
        cue.end_ms = 2_000;
        let state = read(&cue, &script, &styles, (640.0, 360.0), 1_500).unwrap();
        assert!((state.frame().unwrap().position.x - 50.0).abs() < 0.01);
    }

    #[test]
    fn presets_build_closed_shapes() {
        for preset in ShapePreset::ALL {
            let spline = preset_spline(preset, Point::new(10.0, 20.0), Point::new(110.0, 120.0));
            assert!(!spline.curves.is_empty(), "{preset:?}");
            assert!(!spline.paths().is_empty(), "{preset:?}");
        }
    }
}
