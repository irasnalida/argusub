//! Vector clip editing ported from Aegisub's spline tools.
//!
//! The spline is kept in video-local display pixels, like Aegisub's visual
//! tools. Encoding maps it back to script coordinates (times the clip's
//! power-of-two scale) and decoding does the reverse.

use std::collections::BTreeSet;

use crate::ass::AssScript;
use crate::subtitles::Cue;

use super::vector_draw::{self, DrawingFrame, ShapePreset};
use super::visual_tool::{self, Point, Rect};

/// The vector clip edit modes from Aegisub's subtoolbar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::editor) enum VectorMode {
    /// Drag control points, with a box selection on empty space.
    #[default]
    Drag,
    /// Append straight line segments.
    Line,
    /// Append bicubic Bezier segments.
    Bicubic,
    /// Convert the segment under the pointer between line and bicubic.
    Convert,
    /// Insert a control point on the segment under the pointer.
    Insert,
    /// Remove a control point under the pointer.
    Remove,
    /// Draw a freehand line.
    Freehand,
    /// Draw a smoothed freehand line.
    FreehandSmooth,
}

impl VectorMode {
    pub(in crate::editor) const ALL: [Self; 8] = [
        Self::Drag,
        Self::Line,
        Self::Bicubic,
        Self::Convert,
        Self::Insert,
        Self::Remove,
        Self::Freehand,
        Self::FreehandSmooth,
    ];

    pub(in crate::editor) fn label(self) -> &'static str {
        match self {
            Self::Drag => "Drag",
            Self::Line => "Line",
            Self::Bicubic => "Bicubic",
            Self::Convert => "Convert",
            Self::Insert => "Insert",
            Self::Remove => "Remove",
            Self::Freehand => "Freehand",
            Self::FreehandSmooth => "Smooth",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::editor) enum CurveType {
    Point,
    Line,
    Bicubic,
}

/// One curve of a vector drawing. A `Point` starts a new subpath; the first
/// curve after it is the segment leaving that point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::editor) struct SplineCurve {
    pub kind: CurveType,
    pub p1: Point,
    pub p2: Point,
    pub p3: Point,
    pub p4: Point,
}

impl SplineCurve {
    pub(in crate::editor) fn point(point: Point) -> Self {
        Self {
            kind: CurveType::Point,
            p1: point,
            p2: Point::default(),
            p3: Point::default(),
            p4: Point::default(),
        }
    }

    pub(in crate::editor) fn line(p1: Point, p2: Point) -> Self {
        Self {
            kind: CurveType::Line,
            p1,
            p2,
            p3: Point::default(),
            p4: Point::default(),
        }
    }

    pub(in crate::editor) fn bicubic(p1: Point, p2: Point, p3: Point, p4: Point) -> Self {
        Self {
            kind: CurveType::Bicubic,
            p1,
            p2,
            p3,
            p4,
        }
    }

    pub(in crate::editor) fn end(self) -> Point {
        match self.kind {
            CurveType::Point => self.p1,
            CurveType::Line => self.p2,
            CurveType::Bicubic => self.p4,
        }
    }

    pub(in crate::editor) fn set_end(&mut self, point: Point) {
        match self.kind {
            CurveType::Point => self.p1 = point,
            CurveType::Line => self.p2 = point,
            CurveType::Bicubic => self.p4 = point,
        }
    }

    pub(in crate::editor) fn point_at(self, t: f32) -> Point {
        match self.kind {
            CurveType::Point => self.p1,
            CurveType::Line => lerp(self.p1, self.p2, t),
            CurveType::Bicubic => {
                let u = 1.0 - t;
                self.p1 * (u * u * u)
                    + self.p2 * (3.0 * t * u * u)
                    + self.p3 * (3.0 * t * t * u)
                    + self.p4 * (t * t * t)
            }
        }
    }

    /// Samples used to draw this curve. `p1` is omitted because the path
    /// already ends there.
    pub(in crate::editor) fn samples(self) -> Vec<Point> {
        match self.kind {
            CurveType::Point => vec![self.p1],
            CurveType::Line => vec![self.p1, self.p2],
            CurveType::Bicubic => {
                let length = distance(self.p2, self.p1)
                    + distance(self.p3, self.p2)
                    + distance(self.p4, self.p3);
                let steps = (length / 8.0).max(4.0) as usize;
                (0..=steps)
                    .map(|index| self.point_at(index as f32 / steps as f32))
                    .collect()
            }
        }
    }

    pub(in crate::editor) fn closest_param(self, reference: Point) -> f32 {
        match self.kind {
            CurveType::Point => 0.0,
            CurveType::Line => closest_segment_part(self.p1, self.p2, reference),
            CurveType::Bicubic => {
                let steps = 100;
                let mut best = f32::MAX;
                let mut best_t = 0.0;
                for index in 0..=steps {
                    let t = index as f32 / steps as f32;
                    let distance = squared_distance(self.point_at(t), reference);
                    if distance < best {
                        best = distance;
                        best_t = t;
                    }
                }
                best_t
            }
        }
    }

    /// Splits the curve with de Casteljau's algorithm.
    pub(in crate::editor) fn split(self, t: f32) -> (Self, Self) {
        match self.kind {
            CurveType::Point => (self, self),
            CurveType::Line => {
                let mid = lerp(self.p1, self.p2, t);
                (Self::line(self.p1, mid), Self::line(mid, self.p2))
            }
            CurveType::Bicubic => {
                let p12 = lerp(self.p1, self.p2, t);
                let p23 = lerp(self.p2, self.p3, t);
                let p34 = lerp(self.p3, self.p4, t);
                let p123 = lerp(p12, p23, t);
                let p234 = lerp(p23, p34, t);
                let p1234 = lerp(p123, p234, t);
                (
                    Self::bicubic(self.p1, p12, p123, p1234),
                    Self::bicubic(p1234, p234, p34, self.p4),
                )
            }
        }
    }

    /// Aegisub's antigrain-style smoothing: only line curves become bicubic.
    pub(in crate::editor) fn smooth(&mut self, previous: Point, next: Point) {
        if self.kind != CurveType::Line || self.p1 == self.p2 {
            return;
        }
        let c1 = lerp(previous, self.p1, 0.5);
        let c2 = lerp(self.p1, self.p2, 0.5);
        let c3 = lerp(self.p2, next, 0.5);
        let len1 = distance(self.p1, previous);
        let len2 = distance(self.p2, self.p1);
        let len3 = distance(next, self.p2);
        let k1 = if len1 + len2 == 0.0 {
            0.0
        } else {
            len1 / (len1 + len2)
        };
        let k2 = if len2 + len3 == 0.0 {
            0.0
        } else {
            len2 / (len2 + len3)
        };
        let m1 = c1 + (c2 - c1) * k1;
        let m2 = c2 + (c3 - c2) * k2;
        self.p4 = self.p2;
        self.p3 = m2 + (c2 - m2) + self.p2 - m2;
        self.p2 = m1 + (c2 - m1) + self.p1 - m1;
        self.kind = CurveType::Bicubic;
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::editor) struct Spline {
    pub curves: Vec<SplineCurve>,
}

impl Spline {
    pub(in crate::editor) fn end(&self) -> Option<Point> {
        self.curves.last().map(|curve| curve.end())
    }

    pub(in crate::editor) fn start(&self) -> Option<Point> {
        self.curves
            .iter()
            .find(|curve| curve.kind == CurveType::Point)
            .map(|curve| curve.p1)
    }

    /// Subpaths sampled for drawing and shading.
    pub(in crate::editor) fn paths(&self) -> Vec<Vec<Point>> {
        let mut paths = Vec::new();
        let mut current: Vec<Point> = Vec::new();
        for curve in &self.curves {
            match curve.kind {
                CurveType::Point => {
                    if current.len() > 1 {
                        paths.push(current);
                    }
                    current = vec![curve.p1];
                }
                CurveType::Line => {
                    if current.is_empty() {
                        current.push(curve.p1);
                    }
                    current.push(curve.p2);
                }
                CurveType::Bicubic => {
                    if current.is_empty() {
                        current.push(curve.p1);
                    }
                    for point in curve.samples().into_iter().skip(1) {
                        current.push(point);
                    }
                }
            }
        }
        if current.len() > 1 {
            paths.push(current);
        }
        paths
    }

    /// The draggable points, in Aegisub's feature order.
    pub(in crate::editor) fn features(&self) -> Vec<VectorFeature> {
        let mut features = Vec::new();
        for (index, curve) in self.curves.iter().enumerate() {
            match curve.kind {
                CurveType::Point => features.push(VectorFeature {
                    curve: index,
                    point: 0,
                    pos: curve.p1,
                    square: false,
                }),
                CurveType::Line => features.push(VectorFeature {
                    curve: index,
                    point: 1,
                    pos: curve.p2,
                    square: false,
                }),
                CurveType::Bicubic => {
                    features.push(VectorFeature {
                        curve: index,
                        point: 1,
                        pos: curve.p2,
                        square: true,
                    });
                    features.push(VectorFeature {
                        curve: index,
                        point: 2,
                        pos: curve.p3,
                        square: true,
                    });
                    features.push(VectorFeature {
                        curve: index,
                        point: 3,
                        pos: curve.p4,
                        square: false,
                    });
                }
            }
        }
        features
    }

    /// Moves a point, keeping shared endpoints and adjacent curves in step.
    pub(in crate::editor) fn move_point(&mut self, curve_index: usize, point: u8, pos: Point) {
        let Some(curve) = self.curves.get(curve_index).copied() else {
            return;
        };
        let previous = curve_index.checked_sub(1);
        let mut next = curve_index + 1;
        if next < self.curves.len() && self.curves[next].kind == CurveType::Point {
            next = self.curves.len();
        }
        let next = (next < self.curves.len()).then_some(next);

        match point {
            0 => {
                if let Some(curve) = self.curves.get_mut(curve_index) {
                    curve.p1 = pos;
                }
                if let Some(prev) = previous
                    && curve.kind != CurveType::Point
                    && let Some(previous) = self.curves.get_mut(prev)
                {
                    previous.set_end(pos);
                }
                if curve.kind == CurveType::Point
                    && let Some(next) = next
                    && let Some(next) = self.curves.get_mut(next)
                {
                    next.p1 = pos;
                }
            }
            1 => {
                if let Some(curve) = self.curves.get_mut(curve_index) {
                    curve.p2 = pos;
                }
                if curve.kind == CurveType::Line
                    && let Some(next) = next
                    && let Some(next) = self.curves.get_mut(next)
                {
                    next.p1 = pos;
                }
            }
            2 => {
                if let Some(curve) = self.curves.get_mut(curve_index) {
                    curve.p3 = pos;
                }
            }
            _ => {
                if let Some(curve) = self.curves.get_mut(curve_index) {
                    curve.p4 = pos;
                }
                if let Some(next) = next
                    && let Some(next) = self.curves.get_mut(next)
                {
                    next.p1 = pos;
                }
            }
        }
    }

    /// The curve (or closing segment) and parameter closest to `reference`.
    pub(in crate::editor) fn closest(
        &self,
        reference: Point,
    ) -> Option<(Option<usize>, f32, Point)> {
        if self.curves.is_empty() {
            return None;
        }
        let last = self.curves.last()?;
        let first = self
            .curves
            .iter()
            .find(|curve| curve.kind == CurveType::Point)
            .copied();
        let closing = first.map(|first| SplineCurve::line(last.end(), first.p1));

        let mut best: Option<(Option<usize>, f32, Point, f32)> = None;
        for (index, curve) in self.curves.iter().copied().enumerate() {
            let t = curve.closest_param(reference);
            let point = curve.point_at(t);
            let distance = squared_distance(point, reference);
            if best.is_none_or(|(_, _, _, best_distance)| distance < best_distance) {
                best = Some((Some(index), t, point, distance));
            }
        }
        if let Some(closing) = closing {
            let t = closing.closest_param(reference);
            let point = closing.point_at(t);
            let distance = squared_distance(point, reference);
            if best.is_none_or(|(_, _, _, best_distance)| distance < best_distance) {
                best = Some((None, t, point, distance));
            }
        }
        best.map(|(index, t, point, _)| (index, t, point))
    }

    /// Toggles the segment under `reference` between line and bicubic.
    pub(in crate::editor) fn convert_at(&mut self, reference: Point) -> bool {
        let Some((Some(index), _, _)) = self.closest(reference) else {
            return false;
        };
        let Some(curve) = self.curves.get_mut(index) else {
            return false;
        };
        match curve.kind {
            CurveType::Line => {
                curve.kind = CurveType::Bicubic;
                curve.p4 = curve.p2;
                curve.p2 = lerp(curve.p1, curve.p4, 0.25);
                curve.p3 = lerp(curve.p1, curve.p4, 0.75);
                true
            }
            CurveType::Bicubic => {
                curve.kind = CurveType::Line;
                curve.p2 = curve.p4;
                true
            }
            CurveType::Point => false,
        }
    }

    /// Inserts a point on the segment under `reference`.
    pub(in crate::editor) fn insert_at(&mut self, reference: Point) -> bool {
        let Some((index, t, _)) = self.closest(reference) else {
            return false;
        };
        match index {
            Some(index) => {
                let Some(curve) = self.curves.get(index).copied() else {
                    return false;
                };
                let (first, second) = curve.split(t);
                self.curves[index] = first;
                self.curves.insert(index + 1, second);
                true
            }
            None => {
                let (Some(first), Some(last)) = (self.start(), self.end()) else {
                    return false;
                };
                let mut curve = SplineCurve::line(last, first);
                curve.p2 = lerp(curve.p1, curve.p2, t);
                self.curves.push(curve);
                true
            }
        }
    }

    /// Removes a feature, converting a bicubic handle removal to a line.
    pub(in crate::editor) fn remove_feature(&mut self, feature: VectorFeature) -> bool {
        let Some(curve) = self.curves.get(feature.curve).copied() else {
            return false;
        };
        if curve.kind == CurveType::Bicubic && (feature.point == 1 || feature.point == 2) {
            if let Some(curve) = self.curves.get_mut(feature.curve) {
                curve.kind = CurveType::Line;
                curve.p2 = curve.p4;
            }
            return true;
        }

        let next = feature.curve + 1;
        if next < self.curves.len() {
            if curve.kind == CurveType::Point {
                let next_end = self.curves[next].end();
                self.curves[next].p1 = next_end;
                self.curves[next].kind = CurveType::Point;
            } else {
                self.curves[next].p1 = curve.p1;
            }
        }
        self.curves.remove(feature.curve);
        true
    }

    pub(in crate::editor) fn smooth(&mut self) {
        if self.curves.len() < 3 {
            return;
        }
        let len = self.curves.len();
        for index in 0..len {
            let previous = if index == 0 { len - 1 } else { index - 1 };
            let next = if index + 1 == len { 0 } else { index + 1 };
            let previous_start = self.curves[previous].p1;
            let next_end = self.curves[next].end();
            self.curves[index].smooth(previous_start, next_end);
        }
    }

    /// Encodes the spline as an ASS drawing. `map` converts display pixels to
    /// script coordinates already multiplied by the clip's pixel scale.
    pub(in crate::editor) fn encode(&self, map: impl Fn(Point) -> Point) -> String {
        let mut result = String::new();
        let mut last = '\0';
        for curve in &self.curves {
            match curve.kind {
                CurveType::Point => {
                    if last != 'm' {
                        result.push_str("m ");
                        last = 'm';
                    }
                    push_ass_point(&mut result, map(curve.p1));
                }
                CurveType::Line => {
                    if last != 'l' {
                        result.push_str("l ");
                        last = 'l';
                    }
                    push_ass_point(&mut result, map(curve.p2));
                }
                CurveType::Bicubic => {
                    if last != 'b' {
                        result.push_str("b ");
                        last = 'b';
                    }
                    push_ass_point(&mut result, map(curve.p2));
                    result.push(' ');
                    push_ass_point(&mut result, map(curve.p3));
                    result.push(' ');
                    push_ass_point(&mut result, map(curve.p4));
                }
            }
            result.push(' ');
        }
        result.trim_end().to_string()
    }

    /// Decodes an ASS drawing. `map` converts raw path coordinates to display
    /// pixels (including the inverse pixel scale).
    pub(in crate::editor) fn decode(text: &str, map: impl Fn(Point) -> Point) -> Self {
        let mut curves = Vec::new();
        let mut stack: Vec<f32> = Vec::new();
        let mut command = 'm';
        let mut current = Point::default();

        for token in text.split_whitespace() {
            if let Ok(value) = token.parse::<f32>() {
                stack.push(value);
                if stack.len() == 2 && command == 'm' {
                    current = map(Point::new(stack[0], stack[1]));
                    stack.clear();
                    curves.push(SplineCurve::point(current));
                } else if stack.len() == 2 && command == 'l' {
                    if curves.is_empty() {
                        curves.push(SplineCurve::point(current));
                    }
                    let curve = SplineCurve::line(current, map(Point::new(stack[0], stack[1])));
                    current = curve.p2;
                    curves.push(curve);
                    stack.clear();
                } else if stack.len() == 6 && command == 'b' {
                    if curves.is_empty() {
                        curves.push(SplineCurve::point(current));
                    }
                    let curve = SplineCurve::bicubic(
                        current,
                        map(Point::new(stack[0], stack[1])),
                        map(Point::new(stack[2], stack[3])),
                        map(Point::new(stack[4], stack[5])),
                    );
                    current = curve.p4;
                    curves.push(curve);
                    stack.clear();
                }
            } else if token.chars().count() == 1 {
                command = token.chars().next().unwrap_or('m').to_ascii_lowercase();
                stack.clear();
            }
        }
        Self { curves }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::editor) struct VectorFeature {
    pub curve: usize,
    pub point: u8,
    pub pos: Point,
    pub square: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(in crate::editor) enum VectorInteraction {
    /// Box selection in Drag mode.
    Box {
        start: Point,
        initial: BTreeSet<usize>,
    },
    /// Dragging one or more control points. `start` is in display pixels.
    Points {
        start: Point,
        spline: Spline,
        points: Vec<(usize, u8, Point)>,
    },
    /// Extending the last curve in Line or Bicubic mode. `origin` is the
    /// display point the curve started from.
    NewCurve { mode: VectorMode, origin: Point },
    /// Freehand drawing; `smooth` smooths on release.
    Freehand {
        smooth: bool,
        start: Point,
        origin: Point,
    },
    /// Dragging a shape preset into a rectangle. `start` and `origin` are the
    /// local and display drag origins.
    Preset {
        preset: ShapePreset,
        start: Point,
        origin: Point,
    },
}

/// What a shape editor's spline belongs to. Clip splines are kept in display
/// pixels like Aegisub's vector clip tool; drawings are kept in drawing-local
/// script coordinates and mapped through `\pos`, `\an` and the rest.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::editor) enum ShapeTarget {
    Clip { inverse: bool },
    Drawing { frame: DrawingFrame },
}

#[derive(Clone, Debug)]
pub(in crate::editor) struct VectorShapeState {
    pub cue_id: u64,
    pub spline: Spline,
    pub raw_scale: i32,
    pub target: ShapeTarget,
    pub selected: BTreeSet<usize>,
    pub interaction: Option<VectorInteraction>,
    /// Playhead time the state was read at, for `\move` drawings.
    pub read_ms: u64,
    /// Translation text the state was read from, to notice editor edits.
    pub text: String,
}

impl VectorShapeState {
    pub(in crate::editor) fn is_empty(&self) -> bool {
        self.spline.curves.is_empty()
    }

    /// The drawing's bounding box in local coordinates, for the guide box.
    pub(in crate::editor) fn local_bounds(&self) -> Option<Rect> {
        if self.is_clip() {
            return None;
        }
        let (min, max) = vector_draw::bounds(&self.spline)?;
        Some(Rect { min, max })
    }

    pub(in crate::editor) fn is_clip(&self) -> bool {
        matches!(self.target, ShapeTarget::Clip { .. })
    }

    pub(in crate::editor) fn is_inverse(&self) -> bool {
        matches!(self.target, ShapeTarget::Clip { inverse: true })
    }

    pub(in crate::editor) fn frame(&self) -> Option<&DrawingFrame> {
        match &self.target {
            ShapeTarget::Clip { .. } => None,
            ShapeTarget::Drawing { frame } => Some(frame),
        }
    }

    /// Maps a spline point to video-local display pixels.
    pub(in crate::editor) fn to_display(&self, point: Point) -> Point {
        match self.frame() {
            Some(frame) => frame.to_display(point, &self.spline),
            None => point,
        }
    }

    /// Maps a video-local display point to the spline's coordinate space.
    pub(in crate::editor) fn to_local(&self, point: Point) -> Point {
        match self.frame() {
            Some(frame) => frame.to_local(point, &self.spline),
            None => point,
        }
    }

    /// Maps a pointer delta in display pixels to the spline's space.
    pub(in crate::editor) fn local_delta(&self, delta: Point) -> Point {
        match self.frame() {
            Some(frame) => frame.local_delta(delta, &self.spline),
            None => delta,
        }
    }

    /// Display pixels per spline unit, used to scale hit thresholds.
    pub(in crate::editor) fn display_scale(&self) -> f32 {
        match self.frame() {
            Some(frame) => frame.local_pixels(&self.spline),
            None => 1.0,
        }
    }

    /// A copy of the spline in display pixels, for painting and hit-testing.
    pub(in crate::editor) fn display_spline(&self) -> Spline {
        if self.is_clip() {
            return self.spline.clone();
        }
        let map = |point: Point| self.to_display(point);
        Spline {
            curves: self
                .spline
                .curves
                .iter()
                .map(|curve| SplineCurve {
                    kind: curve.kind,
                    p1: map(curve.p1),
                    p2: map(curve.p2),
                    p3: map(curve.p3),
                    p4: map(curve.p4),
                })
                .collect(),
        }
    }
}

/// Reads a cue's rectangular or vector clip into display coordinates.
pub(in crate::editor) fn read(
    cue: &Cue,
    script: &AssScript,
    display: (f32, f32),
) -> VectorShapeState {
    let play_res = script.play_res();
    let (value, inverse) = visual_tool::clip_argument(cue).unwrap_or_default();
    let value = value.trim().to_string();
    let target = ShapeTarget::Clip { inverse };

    if value.is_empty() {
        return VectorShapeState {
            cue_id: cue.id,
            spline: Spline::default(),
            raw_scale: 1,
            target,
            selected: BTreeSet::new(),
            interaction: None,
            read_ms: 0,
            text: cue.translation.clone(),
        };
    }

    if let Some((a, b)) = visual_tool::parse_rect(&value) {
        let to_display = |point: Point| visual_tool::to_display(point, play_res, display);
        let top_left = to_display(a);
        let bottom_right = to_display(b);
        let top_right = Point::new(bottom_right.x, top_left.y);
        let bottom_left = Point::new(top_left.x, bottom_right.y);
        return VectorShapeState {
            cue_id: cue.id,
            spline: Spline {
                curves: vec![
                    SplineCurve::point(top_left),
                    SplineCurve::line(top_left, top_right),
                    SplineCurve::line(top_right, bottom_right),
                    SplineCurve::line(bottom_right, bottom_left),
                ],
            },
            raw_scale: 1,
            target,
            selected: BTreeSet::new(),
            interaction: None,
            read_ms: 0,
            text: cue.translation.clone(),
        };
    }

    let (raw_scale, path) = split_scale(&value);
    let scale = (1u32 << (raw_scale.max(1) - 1) as u32) as f32;
    let spline = Spline::decode(&path, |raw| {
        visual_tool::to_display(Point::new(raw.x / scale, raw.y / scale), play_res, display)
    });
    VectorShapeState {
        cue_id: cue.id,
        spline,
        raw_scale,
        target,
        selected: BTreeSet::new(),
        interaction: None,
        read_ms: 0,
        text: cue.translation.clone(),
    }
}

/// Splits `scale,path` (or a bare path) into the scale exponent and drawing.
fn split_scale(value: &str) -> (i32, String) {
    if let Some((head, tail)) = value.split_once(',')
        && let Ok(scale) = head.trim().parse::<i32>()
    {
        let tail = tail.trim();
        if scale >= 1 && tail.starts_with(['m', 'l', 'b']) {
            return (scale, tail.to_string());
        }
    }
    (1, value.to_string())
}

/// Writes a vector clip to `cue`, preserving its `\clip`/`\iclip` mode.
pub(in crate::editor) fn save(
    cue: &mut Cue,
    state: &VectorShapeState,
    script: &AssScript,
    display: (f32, f32),
) {
    let play_res = script.play_res();
    let raw_scale = state.raw_scale;
    let scale = (1u32 << (raw_scale.max(1) - 1) as u32) as f32;
    let path = state.spline.encode(|point| {
        let point = visual_tool::to_script(point, play_res, display);
        Point::new(point.x * scale, point.y * scale)
    });
    let value = if raw_scale != 1 {
        format!("({raw_scale},{path})")
    } else {
        format!("({path})")
    };
    let tag = if state.is_inverse() {
        "\\iclip"
    } else {
        "\\clip"
    };
    visual_tool::set_override(cue, tag, &value);
}

/// Removes `\clip` and `\iclip` from a cue when the last point is deleted.
pub(in crate::editor) fn clear(cue: &mut Cue) {
    visual_tool::remove_overrides(cue, &["clip", "iclip"]);
}

fn push_ass_point(out: &mut String, point: Point) {
    out.push_str(&format!("{} {}", point.x as i32, point.y as i32));
}

fn lerp(a: Point, b: Point, t: f32) -> Point {
    a + (b - a) * t
}

fn distance(a: Point, b: Point) -> f32 {
    ((a.x - b.x).powi(2) + (a.y - b.y).powi(2)).sqrt()
}

fn squared_distance(a: Point, b: Point) -> f32 {
    (a.x - b.x).powi(2) + (a.y - b.y).powi(2)
}

fn closest_segment_part(a: Point, b: Point, reference: Point) -> f32 {
    let delta = b - a;
    let length = delta.x * delta.x + delta.y * delta.y;
    if length == 0.0 {
        return 0.0;
    }
    let t = ((reference - a).x * delta.x + (reference - a).y * delta.y) / length;
    t.clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ass::AssScript;
    use crate::subtitles::{Cue, DEFAULT_STYLE_NAME};

    fn script() -> AssScript {
        AssScript::default_for(640, 360)
    }

    fn cue(prefix: &str) -> Cue {
        Cue {
            id: 1,
            start_ms: 0,
            end_ms: 1_000,
            text: "plain".to_string(),
            translation: prefix.to_string(),
            style: DEFAULT_STYLE_NAME.to_string(),
            prefix: String::new(),
            ass: None,
        }
    }

    fn rectangle() -> Spline {
        Spline::decode("m 0 0 l 10 0 10 10 0 10", |point| point)
    }

    fn clip_state(spline: Spline, raw_scale: i32, inverse: bool) -> VectorShapeState {
        VectorShapeState {
            cue_id: 1,
            spline,
            raw_scale,
            target: ShapeTarget::Clip { inverse },
            selected: BTreeSet::new(),
            interaction: None,
            read_ms: 0,
            text: String::new(),
        }
    }

    #[test]
    fn decodes_and_encodes_paths() {
        let spline = rectangle();
        assert_eq!(spline.curves.len(), 4);
        assert_eq!(
            spline.paths(),
            vec![vec![
                Point::new(0.0, 0.0),
                Point::new(10.0, 0.0),
                Point::new(10.0, 10.0),
                Point::new(0.0, 10.0),
            ]]
        );
        assert_eq!(spline.encode(|point| point), "m 0 0 l 10 0 10 10 0 10");
    }

    #[test]
    fn inserts_points_on_lines_and_curves() {
        let mut spline = rectangle();
        assert!(spline.insert_at(Point::new(5.0, 0.0)));
        assert_eq!(spline.curves.len(), 5);
        assert_eq!(spline.curves[1].p2, Point::new(5.0, 0.0));
        assert_eq!(spline.curves[2].p1, Point::new(5.0, 0.0));
    }

    #[test]
    fn converts_segments_between_line_and_bicubic() {
        let mut spline = rectangle();
        assert!(spline.convert_at(Point::new(5.0, 0.0)));
        assert_eq!(spline.curves[1].kind, CurveType::Bicubic);
        assert_eq!(spline.curves[1].p4, Point::new(10.0, 0.0));
        assert!(spline.convert_at(Point::new(5.0, 0.0)));
        assert_eq!(spline.curves[1].kind, CurveType::Line);
        assert_eq!(spline.curves[1].p2, Point::new(10.0, 0.0));
    }

    #[test]
    fn removes_control_points_and_bicubic_handles() {
        let mut spline = rectangle();
        let features = spline.features();
        assert!(spline.remove_feature(features[1]));
        assert_eq!(spline.curves.len(), 3);
        assert_eq!(spline.curves[1].p1, Point::new(0.0, 0.0));

        let mut spline = rectangle();
        spline.convert_at(Point::new(5.0, 0.0));
        let features = spline.features();
        let handle = features
            .iter()
            .copied()
            .find(|feature| feature.square)
            .expect("bicubic handle");
        assert!(spline.remove_feature(handle));
        assert_eq!(spline.curves[1].kind, CurveType::Line);
        assert_eq!(spline.curves[1].p2, spline.curves[1].p4);
    }

    #[test]
    fn moving_a_shared_endpoint_moves_the_next_curve() {
        let mut spline = Spline::decode("m 0 0 l 10 0 10 10", |point| point);
        spline.move_point(1, 1, Point::new(20.0, 0.0));
        assert_eq!(spline.curves[1].p2, Point::new(20.0, 0.0));
        assert_eq!(spline.curves[2].p1, Point::new(20.0, 0.0));
    }

    #[test]
    fn smoothing_turns_lines_into_bicubics() {
        let mut spline = Spline::decode("m 0 0 l 10 0 10 10 0 0", |point| point);
        spline.smooth();
        assert!(
            spline
                .curves
                .iter()
                .any(|curve| curve.kind == CurveType::Bicubic)
        );
    }

    #[test]
    fn reads_rectangles_and_vector_clips() {
        let script = script();
        let state = read(&cue("{\\clip(10,20,30,40)}"), &script, (640.0, 360.0));
        assert_eq!(state.raw_scale, 1);
        assert!(!state.is_inverse());
        assert_eq!(state.spline.curves.len(), 4);
        assert_eq!(state.spline.curves[0].p1, Point::new(10.0, 20.0));
        assert_eq!(state.spline.curves[1].p2, Point::new(30.0, 20.0));
        assert_eq!(state.spline.curves[2].p2, Point::new(30.0, 40.0));
        assert_eq!(state.spline.curves[3].p2, Point::new(10.0, 40.0));

        let state = read(
            &cue("{\\clip(m 0 0 l 640 0 640 360 0 360)}"),
            &script,
            (640.0, 360.0),
        );
        assert_eq!(state.spline.paths()[0].len(), 4);
        assert_eq!(state.spline.paths()[0][2], Point::new(640.0, 360.0));

        let state = read(
            &cue("{\\iclip(2,m 0 0 l 640 0 640 360 0 360)}"),
            &script,
            (640.0, 360.0),
        );
        assert!(state.is_inverse());
        assert_eq!(state.raw_scale, 2);
        assert_eq!(state.spline.curves[1].p2, Point::new(320.0, 0.0));
    }

    #[test]
    fn saves_vector_clips_with_the_lines_mode() {
        let script = script();
        let mut normal = cue("");
        save(
            &mut normal,
            &clip_state(rectangle(), 1, false),
            &script,
            (640.0, 360.0),
        );
        assert_eq!(normal.translation, "{\\clip(m 0 0 l 10 0 10 10 0 10)}");

        let mut inverse = cue("{\\iclip(0,0,1,1)}");
        save(
            &mut inverse,
            &clip_state(rectangle(), 2, true),
            &script,
            (640.0, 360.0),
        );
        assert_eq!(inverse.translation, "{\\iclip(2,m 0 0 l 20 0 20 20 0 20)}");
    }

    #[test]
    fn clearing_removes_both_clip_tags() {
        let mut cue = cue("{\\clip(1,2,3,4)\\i1}");
        clear(&mut cue);
        assert_eq!(cue.translation, "{\\i1}");
    }
}
