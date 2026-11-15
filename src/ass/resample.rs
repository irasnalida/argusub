use super::AssScript;
use crate::subtitles::Cue;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum YcbcrMatrix {
    Tv601,
    Pc601,
    Tv709,
    Pc709,
    TvFcc,
    PcFcc,
    Tv240M,
    Pc240M,
}

impl YcbcrMatrix {
    pub const ALL: [Self; 8] = [
        Self::Tv601,
        Self::Pc601,
        Self::Tv709,
        Self::Pc709,
        Self::TvFcc,
        Self::PcFcc,
        Self::Tv240M,
        Self::Pc240M,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Tv601 => "TV.601",
            Self::Pc601 => "PC.601",
            Self::Tv709 => "TV.709",
            Self::Pc709 => "PC.709",
            Self::TvFcc => "TV.FCC",
            Self::PcFcc => "PC.FCC",
            Self::Tv240M => "TV.240M",
            Self::Pc240M => "PC.240M",
        }
    }

    pub fn from_label(value: &str) -> Option<Self> {
        let value = value.trim();
        Self::ALL
            .into_iter()
            .find(|matrix| matrix.label().eq_ignore_ascii_case(value))
    }

    pub fn from_script_info(value: Option<&str>) -> Option<Self> {
        match value.map(str::trim).filter(|value| !value.is_empty()) {
            None => Some(Self::Tv709),
            Some(value) => Self::from_label(value),
        }
    }

    fn coefficients(self) -> [f64; 3] {
        match self {
            Self::Tv601 | Self::Pc601 => [0.299, 0.587, 0.114],
            Self::Tv709 | Self::Pc709 => [0.2126, 0.7152, 0.0722],
            Self::TvFcc | Self::PcFcc => [0.3, 0.59, 0.11],
            Self::Tv240M | Self::Pc240M => [0.212, 0.701, 0.087],
        }
    }

    fn full_range(self) -> bool {
        matches!(self, Self::Pc601 | Self::Pc709 | Self::PcFcc | Self::Pc240M)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AspectRatioMode {
    Stretch,
    AddBorders,
    RemoveBorders,
    Manual,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Margins {
    pub left: i32,
    pub right: i32,
    pub top: i32,
    pub bottom: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResampleSettings {
    pub source_x: u32,
    pub source_y: u32,
    pub dest_x: u32,
    pub dest_y: u32,
    pub source_matrix: Option<YcbcrMatrix>,
    pub dest_matrix: Option<YcbcrMatrix>,
    pub aspect_mode: AspectRatioMode,
    pub margins: Margins,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResampleReport {
    pub destination: (u32, u32),
    pub horizontal_stretch: f64,
    pub layout_res: Option<(u32, u32)>,
    pub matrix_converted: bool,
}

#[derive(Clone, Copy)]
struct State {
    margins: Margins,
    rx: f64,
    ry: f64,
    horizontal_stretch: f64,
}

impl State {
    fn margin(self, index: usize) -> i32 {
        match index {
            0 => self.margins.left,
            1 => self.margins.right,
            2 => self.margins.top,
            _ => self.margins.bottom,
        }
    }
}

struct Converter {
    to_ycbcr: [[f64; 3]; 3],
    from_ycbcr: [[f64; 3]; 3],
    shift_to: [f64; 3],
    shift_from: [f64; 3],
}

impl Converter {
    fn new(source: YcbcrMatrix, destination: YcbcrMatrix) -> Self {
        let to_ycbcr = {
            let [kr, kg, kb] = source.coefficients();
            [
                [kr, kg, kb],
                [-kr / (1.0 - kb), -kg / (1.0 - kb), 1.0],
                [1.0, -kg / (1.0 - kr), -kb / (1.0 - kr)],
            ]
        };
        let (to_ycbcr, shift_to) = if source.full_range() {
            (row_mult(to_ycbcr, [1.0, 0.5, 0.5]), [0.0, 128.0, 128.0])
        } else {
            (
                row_mult(to_ycbcr, [219.0 / 255.0, 112.0 / 255.0, 112.0 / 255.0]),
                [16.0, 128.0, 128.0],
            )
        };

        let from_ycbcr = {
            let [kr, kg, kb] = destination.coefficients();
            [
                [1.0, 0.0, 1.0 - kr],
                [1.0, -(1.0 - kb) * kb / kg, -(1.0 - kr) * kr / kg],
                [1.0, 1.0 - kb, 0.0],
            ]
        };
        let (from_ycbcr, shift_from) = if destination.full_range() {
            (col_mult(from_ycbcr, [1.0, 2.0, 2.0]), [0.0, -128.0, -128.0])
        } else {
            (
                col_mult(from_ycbcr, [255.0 / 219.0, 255.0 / 112.0, 255.0 / 112.0]),
                [-16.0, -128.0, -128.0],
            )
        };

        Self {
            to_ycbcr,
            from_ycbcr,
            shift_to,
            shift_from,
        }
    }

    fn convert(&self, [r, g, b]: [u8; 3]) -> [u8; 3] {
        let input = [f64::from(r), f64::from(g), f64::from(b)];
        let ycbcr = product(self.to_ycbcr, input);
        let ycbcr = [
            ycbcr[0] + self.shift_to[0],
            ycbcr[1] + self.shift_to[1],
            ycbcr[2] + self.shift_to[2],
        ];
        let ycbcr = [
            ycbcr[0] + self.shift_from[0],
            ycbcr[1] + self.shift_from[1],
            ycbcr[2] + self.shift_from[2],
        ];
        let rgb = product(self.from_ycbcr, ycbcr);
        [
            clamp_channel(rgb[0]),
            clamp_channel(rgb[1]),
            clamp_channel(rgb[2]),
        ]
    }
}

fn row_mult(mut matrix: [[f64; 3]; 3], values: [f64; 3]) -> [[f64; 3]; 3] {
    for (row, factor) in matrix.iter_mut().zip(values) {
        for value in row {
            *value *= factor;
        }
    }
    matrix
}

fn col_mult(mut matrix: [[f64; 3]; 3], values: [f64; 3]) -> [[f64; 3]; 3] {
    for (index, value) in values.into_iter().enumerate() {
        for row in &mut matrix {
            row[index] *= value;
        }
    }
    matrix
}

fn product(matrix: [[f64; 3]; 3], value: [f64; 3]) -> [f64; 3] {
    [
        matrix[0][0] * value[0] + matrix[0][1] * value[1] + matrix[0][2] * value[2],
        matrix[1][0] * value[0] + matrix[1][1] * value[1] + matrix[1][2] * value[2],
        matrix[2][0] * value[0] + matrix[2][1] * value[1] + matrix[2][2] * value[2],
    ]
}

fn clamp_channel(value: f64) -> u8 {
    (value + 0.5).clamp(0.0, 255.0) as u8
}

pub fn resample(
    script: &mut AssScript,
    cues: &mut [Cue],
    settings: &ResampleSettings,
) -> Result<ResampleReport, String> {
    if settings.source_x == 0 || settings.source_y == 0 {
        return Err("Source resolution must be greater than zero".into());
    }
    if settings.dest_x == 0 || settings.dest_y == 0 {
        return Err("Destination resolution must be greater than zero".into());
    }
    for margin in [
        settings.margins.left,
        settings.margins.right,
        settings.margins.top,
        settings.margins.bottom,
    ] {
        if !(-9999..=9999).contains(&margin) {
            return Err("Margins must be between -9999 and 9999".into());
        }
    }

    let old_ar = f64::from(settings.source_x) / f64::from(settings.source_y);
    let new_ar = f64::from(settings.dest_x) / f64::from(settings.dest_y);
    let mut margins = settings.margins;
    let mut horizontal_stretch = 1.0;
    let mut border_horizontally = new_ar > old_ar;

    if (old_ar - new_ar).abs() / new_ar > 0.01 {
        match settings.aspect_mode {
            AspectRatioMode::RemoveBorders => {
                border_horizontally = !border_horizontally;
                apply_borders(
                    &mut margins,
                    border_horizontally,
                    settings.source_x,
                    settings.source_y,
                    new_ar,
                );
            }
            AspectRatioMode::AddBorders => {
                apply_borders(
                    &mut margins,
                    border_horizontally,
                    settings.source_x,
                    settings.source_y,
                    new_ar,
                );
            }
            AspectRatioMode::Stretch => horizontal_stretch = new_ar / old_ar,
            AspectRatioMode::Manual => {
                let manual_ar = (settings.source_x as i64
                    + i64::from(margins.left)
                    + i64::from(margins.right)) as f64
                    / (settings.source_y as i64
                        + i64::from(margins.top)
                        + i64::from(margins.bottom)) as f64;
                if (manual_ar - new_ar).abs() / new_ar > 0.01 {
                    horizontal_stretch = new_ar / manual_ar;
                }
            }
        }
    }

    let mut new_layout = None;
    if let Some((layout_x, layout_y)) = script.layout_res() {
        let new_layout_y = i64::from(layout_y)
            + (f64::from(layout_y) * f64::from(margins.top + margins.bottom)
                / f64::from(settings.source_y))
            .round() as i64;
        let new_layout_x = (f64::from(layout_x)
            * (new_layout_y as f64 / f64::from(layout_y))
            * (f64::from(settings.dest_x) / f64::from(settings.dest_y))
            / old_ar)
            .round() as i64;
        if new_layout_x > 0 && new_layout_y > 0 {
            new_layout = Some((
                u32::try_from(new_layout_x).unwrap_or(u32::MAX),
                u32::try_from(new_layout_y).unwrap_or(u32::MAX),
            ));
        }
    }

    let effective_x =
        i64::from(settings.source_x) + i64::from(margins.left) + i64::from(margins.right);
    let effective_y =
        i64::from(settings.source_y) + i64::from(margins.top) + i64::from(margins.bottom);
    if effective_x <= 0 || effective_y <= 0 {
        return Err("The margins leave no source image to sample".into());
    }

    let rx = f64::from(settings.dest_x) / effective_x as f64;
    let ry = f64::from(settings.dest_y) / effective_y as f64;
    let state = State {
        margins,
        rx,
        ry,
        horizontal_stretch,
    };
    let converter = match (settings.source_matrix, settings.dest_matrix) {
        (Some(source), Some(destination)) if source != destination => {
            Some(Converter::new(source, destination))
        }
        _ => None,
    };

    resample_styles(&mut script.header, state, converter.as_ref());
    resample_events(script, cues, state, converter.as_ref());

    script.set_play_res(settings.dest_x, settings.dest_y);
    if let Some(destination) = settings.dest_matrix
        && converter.is_some()
    {
        script.set_matrix_header(destination.label());
    }
    if let Some((layout_x, layout_y)) = new_layout {
        script.set_layout_res(layout_x, layout_y);
    }

    Ok(ResampleReport {
        destination: (settings.dest_x, settings.dest_y),
        horizontal_stretch,
        layout_res: new_layout,
        matrix_converted: converter.is_some(),
    })
}

fn apply_borders(
    margins: &mut Margins,
    horizontally: bool,
    source_x: u32,
    source_y: u32,
    new_ar: f64,
) {
    if horizontally {
        let border = ((f64::from(source_y) * new_ar - f64::from(source_x)) / 2.0) as i32;
        margins.left = border;
        margins.right = border;
    } else {
        let border = ((f64::from(source_x) / new_ar - f64::from(source_y)) / 2.0) as i32;
        margins.top = border;
        margins.bottom = border;
    }
}

fn resample_styles(header: &mut String, state: State, converter: Option<&Converter>) {
    let mut lines: Vec<String> = header.split('\n').map(str::to_string).collect();
    let mut in_styles = false;
    let mut format: Option<Vec<String>> = None;

    for line in &mut lines {
        let trimmed = line.trim();
        if is_section_line(trimmed) {
            in_styles = trimmed.eq_ignore_ascii_case("[V4+ Styles]")
                || trimmed.eq_ignore_ascii_case("[V4 Styles]");
            format = None;
            continue;
        }
        if !in_styles {
            continue;
        }
        if let Some(rest) = strip_prefix_ci(trimmed, "Format:") {
            format = Some(
                rest.split(',')
                    .map(|field| field.trim().to_string())
                    .collect(),
            );
            continue;
        }
        let Some(rest) = strip_prefix_ci(trimmed, "Style:") else {
            continue;
        };
        let Some(format) = &format else {
            continue;
        };
        let mut fields: Vec<String> = rest
            .splitn(format.len(), ',')
            .map(|field| field.trim().to_string())
            .collect();
        if fields.len() != format.len() {
            continue;
        }

        for (field, name) in fields.iter_mut().zip(format) {
            match name.to_ascii_lowercase().as_str() {
                "fontsize" => {
                    let value = parse_atof(field);
                    *field = (((value * state.ry) + 0.5) as i64).to_string();
                }
                "outline" | "shadow" => {
                    *field = format_float(parse_atof(field) * state.ry);
                }
                "spacing" => {
                    *field = format_float(parse_atof(field) * state.rx);
                }
                "scalex" => {
                    *field = format_float(parse_atof(field) * state.horizontal_stretch);
                }
                "marginl" => {
                    *field = scale_margin(field, state.margins.left, state.rx);
                }
                "marginr" => {
                    *field = scale_margin(field, state.margins.right, state.rx);
                }
                "marginv" => {
                    *field = scale_margin(field, state.margins.top, state.ry);
                }
                "primarycolour" | "secondarycolour" | "outlinecolour" | "backcolour" => {
                    if let Some(converter) = converter
                        && let Some(color) = parse_color(field)
                    {
                        let [r, g, b] = converter.convert(color.rgb);
                        *field = format!("&H{:02X}{b:02X}{g:02X}{r:02X}", color.alpha);
                    }
                }
                _ => {}
            }
        }

        let indent = &line[..line.len() - line.trim_start().len()];
        *line = format!("{indent}Style: {}", fields.join(","));
    }

    *header = lines.join("\n");
}

fn scale_margin(value: &str, margin: i32, scale: f64) -> String {
    (((parse_atoi(value) + i64::from(margin)) as f64 * scale + 0.5) as i64).to_string()
}

fn resample_events(
    script: &mut AssScript,
    cues: &mut [Cue],
    state: State,
    converter: Option<&Converter>,
) {
    let event_format = script.event_format.clone();
    let text_index = event_format
        .iter()
        .position(|field| field.eq_ignore_ascii_case("Text"))
        .unwrap_or(event_format.len().saturating_sub(1));
    let effect_index = event_format
        .iter()
        .position(|field| field.eq_ignore_ascii_case("Effect"));
    let margin_indices = [
        event_format
            .iter()
            .position(|field| field.eq_ignore_ascii_case("MarginL")),
        event_format
            .iter()
            .position(|field| field.eq_ignore_ascii_case("MarginR")),
        event_format
            .iter()
            .position(|field| field.eq_ignore_ascii_case("MarginV")),
    ];

    for cue in cues.iter_mut() {
        let mut prefix_level = 0;
        if let Some(meta) = cue.ass.as_mut() {
            let (prefix, level) = resample_text(&meta.prefix, 0, state, converter, false);
            let (body, _) = resample_text(&meta.body, level, state, converter, true);
            meta.prefix = prefix;
            meta.body = body;
            prefix_level = level;
            if meta.fields.len() == event_format.len() {
                resample_margins(&mut meta.fields, &margin_indices, state);
                if text_index < meta.fields.len() {
                    meta.fields[text_index] = format!("{}{}", meta.prefix, meta.body);
                }
            }
        }

        match &cue.ass {
            Some(meta) if !meta.source_dirty => {}
            Some(_) => {
                cue.text = resample_text(&cue.text, prefix_level, state, converter, true).0;
            }
            None => {
                cue.text = resample_text(&cue.text, 0, state, converter, true).0;
            }
        }
        if !cue.translation.is_empty() {
            cue.translation =
                resample_text(&cue.translation, prefix_level, state, converter, true).0;
        }
    }

    for comment in &mut script.comments {
        let Some(rest) = strip_prefix_ci(comment.trim_start(), "Comment:") else {
            continue;
        };
        let mut fields: Vec<String> = rest
            .splitn(event_format.len(), ',')
            .map(|field| field.trim().to_string())
            .collect();
        if fields.len() != event_format.len() {
            continue;
        }
        if let Some(effect_index) = effect_index
            && fields
                .get(effect_index)
                .is_some_and(|effect| effect.starts_with("template") || effect.starts_with("code"))
        {
            continue;
        }
        resample_margins(&mut fields, &margin_indices, state);
        if let Some(text) = fields.get_mut(text_index) {
            *text = resample_text(text, 0, state, converter, true).0;
        }
        *comment = format!("Comment: {}", fields.join(","));
    }
}

fn resample_margins(fields: &mut [String], margin_indices: &[Option<usize>; 3], state: State) {
    for (index, slot) in margin_indices.iter().enumerate() {
        let Some(slot) = slot else {
            continue;
        };
        let Some(value) = fields.get_mut(*slot) else {
            continue;
        };
        let margin = parse_atoi(value);
        if margin == 0 {
            continue;
        }
        let scale = if index < 2 { state.rx } else { state.ry };
        *value =
            (((margin + i64::from(state.margin(index))) as f64 * scale + 0.5) as i64).to_string();
    }
}

fn resample_text(
    text: &str,
    initial_drawing_level: i32,
    state: State,
    converter: Option<&Converter>,
    transform_drawings: bool,
) -> (String, i32) {
    let mut output = String::with_capacity(text.len() + 8);
    let mut drawing_level = initial_drawing_level;
    let mut cursor = 0;

    while cursor < text.len() {
        if text.as_bytes()[cursor] == b'{'
            && let Some(offset) = text[cursor..].find('}')
        {
            let end = cursor + offset;
            let contents = &text[cursor + 1..end];
            if contents.contains('\\') {
                output.push('{');
                output.push_str(&process_override_block(
                    contents,
                    state,
                    converter,
                    &mut drawing_level,
                ));
                output.push('}');
            } else {
                output.push_str(&text[cursor..=end]);
            }
            cursor = end + 1;
            continue;
        }

        let step = text[cursor..].chars().next().map_or(1, char::len_utf8);
        let end = text[cursor + step..]
            .find('{')
            .map(|offset| cursor + step + offset)
            .unwrap_or(text.len());
        let segment = &text[cursor..end];
        if transform_drawings && drawing_level > 0 {
            output.push_str(&transform_drawing(
                segment,
                0,
                0,
                state.rx / state.horizontal_stretch,
                state.ry,
            ));
        } else {
            output.push_str(segment);
        }
        cursor = end;
    }

    (output, drawing_level)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ParameterKind {
    Float,
    Int,
    Text,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ParameterClass {
    Normal,
    SizeY,
    PositionX,
    PositionY,
    RelativeX,
    Drawing,
    Color,
    Block,
}

#[derive(Clone, Copy)]
struct ParameterSpec {
    kind: ParameterKind,
    class: ParameterClass,
    optional: u8,
}

#[derive(Clone, Copy)]
struct TagSpec {
    name: &'static str,
    parameters: &'static [ParameterSpec],
}

const NOT_OPTIONAL: u8 = 0xFF;
const OPTIONAL_2: u8 = 0x02;
const OPTIONAL_3: u8 = 0x04;
const OPTIONAL_4: u8 = 0x08;

const fn parameter(kind: ParameterKind, class: ParameterClass) -> ParameterSpec {
    ParameterSpec {
        kind,
        class,
        optional: NOT_OPTIONAL,
    }
}

const fn optional_parameter(
    kind: ParameterKind,
    class: ParameterClass,
    optional: u8,
) -> ParameterSpec {
    ParameterSpec {
        kind,
        class,
        optional,
    }
}

const MOVE_PARAMETERS: [ParameterSpec; 6] = [
    parameter(ParameterKind::Float, ParameterClass::PositionX),
    parameter(ParameterKind::Float, ParameterClass::PositionY),
    parameter(ParameterKind::Float, ParameterClass::PositionX),
    parameter(ParameterKind::Float, ParameterClass::PositionY),
    parameter(ParameterKind::Int, ParameterClass::Normal),
    parameter(ParameterKind::Int, ParameterClass::Normal),
];

const CLIP_RECT_PARAMETERS: [ParameterSpec; 4] = [
    parameter(ParameterKind::Int, ParameterClass::PositionX),
    parameter(ParameterKind::Int, ParameterClass::PositionY),
    parameter(ParameterKind::Int, ParameterClass::PositionX),
    parameter(ParameterKind::Int, ParameterClass::PositionY),
];

const CLIP_VECTOR_PARAMETERS: [ParameterSpec; 2] = [
    optional_parameter(ParameterKind::Int, ParameterClass::Normal, OPTIONAL_2),
    parameter(ParameterKind::Text, ParameterClass::Drawing),
];

const POSITION_PARAMETERS: [ParameterSpec; 2] = [
    parameter(ParameterKind::Float, ParameterClass::PositionX),
    parameter(ParameterKind::Float, ParameterClass::PositionY),
];

const ORG_PARAMETERS: [ParameterSpec; 2] = [
    parameter(ParameterKind::Int, ParameterClass::PositionX),
    parameter(ParameterKind::Int, ParameterClass::PositionY),
];

const TRANSFORM_PARAMETERS: [ParameterSpec; 4] = [
    optional_parameter(
        ParameterKind::Int,
        ParameterClass::Normal,
        OPTIONAL_3 | OPTIONAL_4,
    ),
    optional_parameter(
        ParameterKind::Int,
        ParameterClass::Normal,
        OPTIONAL_3 | OPTIONAL_4,
    ),
    optional_parameter(
        ParameterKind::Float,
        ParameterClass::Normal,
        OPTIONAL_2 | OPTIONAL_4,
    ),
    parameter(ParameterKind::Text, ParameterClass::Block),
];

const TAGS: [TagSpec; 29] = [
    TagSpec {
        name: "\\fscx",
        parameters: &[parameter(ParameterKind::Float, ParameterClass::RelativeX)],
    },
    TagSpec {
        name: "\\fscy",
        parameters: &[parameter(ParameterKind::Float, ParameterClass::Normal)],
    },
    TagSpec {
        name: "\\fs+",
        parameters: &[parameter(ParameterKind::Float, ParameterClass::Normal)],
    },
    TagSpec {
        name: "\\fs-",
        parameters: &[parameter(ParameterKind::Float, ParameterClass::Normal)],
    },
    TagSpec {
        name: "\\xbord",
        parameters: &[parameter(ParameterKind::Float, ParameterClass::SizeY)],
    },
    TagSpec {
        name: "\\ybord",
        parameters: &[parameter(ParameterKind::Float, ParameterClass::SizeY)],
    },
    TagSpec {
        name: "\\xshad",
        parameters: &[parameter(ParameterKind::Float, ParameterClass::SizeY)],
    },
    TagSpec {
        name: "\\yshad",
        parameters: &[parameter(ParameterKind::Float, ParameterClass::SizeY)],
    },
    TagSpec {
        name: "\\move",
        parameters: &MOVE_PARAMETERS,
    },
    TagSpec {
        name: "\\iclip",
        parameters: &CLIP_RECT_PARAMETERS,
    },
    TagSpec {
        name: "\\iclip",
        parameters: &CLIP_VECTOR_PARAMETERS,
    },
    TagSpec {
        name: "\\clip",
        parameters: &CLIP_RECT_PARAMETERS,
    },
    TagSpec {
        name: "\\clip",
        parameters: &CLIP_VECTOR_PARAMETERS,
    },
    TagSpec {
        name: "\\bord",
        parameters: &[parameter(ParameterKind::Float, ParameterClass::SizeY)],
    },
    TagSpec {
        name: "\\shad",
        parameters: &[parameter(ParameterKind::Float, ParameterClass::SizeY)],
    },
    TagSpec {
        name: "\\be",
        parameters: &[parameter(ParameterKind::Int, ParameterClass::SizeY)],
    },
    TagSpec {
        name: "\\blur",
        parameters: &[parameter(ParameterKind::Float, ParameterClass::SizeY)],
    },
    TagSpec {
        name: "\\pbo",
        parameters: &[parameter(ParameterKind::Int, ParameterClass::PositionY)],
    },
    TagSpec {
        name: "\\fsp",
        parameters: &[parameter(ParameterKind::Float, ParameterClass::SizeY)],
    },
    TagSpec {
        name: "\\pos",
        parameters: &POSITION_PARAMETERS,
    },
    TagSpec {
        name: "\\org",
        parameters: &ORG_PARAMETERS,
    },
    TagSpec {
        name: "\\1c",
        parameters: &[parameter(ParameterKind::Text, ParameterClass::Color)],
    },
    TagSpec {
        name: "\\2c",
        parameters: &[parameter(ParameterKind::Text, ParameterClass::Color)],
    },
    TagSpec {
        name: "\\3c",
        parameters: &[parameter(ParameterKind::Text, ParameterClass::Color)],
    },
    TagSpec {
        name: "\\4c",
        parameters: &[parameter(ParameterKind::Text, ParameterClass::Color)],
    },
    TagSpec {
        name: "\\fs",
        parameters: &[parameter(ParameterKind::Float, ParameterClass::SizeY)],
    },
    TagSpec {
        name: "\\t",
        parameters: &TRANSFORM_PARAMETERS,
    },
    TagSpec {
        name: "\\c",
        parameters: &[parameter(ParameterKind::Text, ParameterClass::Color)],
    },
    TagSpec {
        name: "\\p",
        parameters: &[parameter(ParameterKind::Int, ParameterClass::Normal)],
    },
];

fn match_tag(tag: &str) -> Option<(&'static TagSpec, Vec<String>)> {
    for spec in TAGS.iter() {
        if !tag.starts_with(spec.name) {
            continue;
        }
        let tokens = tokenize(&tag[spec.name.len()..]);
        if (spec.name == "\\clip" || spec.name == "\\iclip")
            && tokens.len() != spec.parameters.len()
            && (tokens.len() == 4) != (spec.parameters.len() == 4)
        {
            continue;
        }
        return Some((spec, tokens));
    }
    None
}

fn process_override_block(
    contents: &str,
    state: State,
    converter: Option<&Converter>,
    drawing_level: &mut i32,
) -> String {
    let mut output = String::with_capacity(contents.len() + 8);
    for tag in split_tags(contents) {
        if tag.is_empty() {
            continue;
        }
        let Some((spec, tokens)) = match_tag(tag) else {
            output.push_str(tag);
            continue;
        };
        if spec.name == "\\p" {
            let value = tokens
                .first()
                .map(|value| parse_atoi(value) as i32)
                .unwrap_or(0);
            *drawing_level = value;
            output.push_str(tag);
            continue;
        }
        output.push_str(&rebuild_tag(spec, tokens, state, converter));
    }
    output
}

fn rebuild_tag(
    spec: &'static TagSpec,
    tokens: Vec<String>,
    state: State,
    converter: Option<&Converter>,
) -> String {
    let total = tokens.len();
    let flag = if (1..=8).contains(&total) {
        1u8 << (total - 1)
    } else {
        0
    };
    let mut token_index = 0;
    let mut parameters: Vec<Option<String>> = Vec::with_capacity(spec.parameters.len());

    for parameter in spec.parameters {
        if parameter.optional & flag == 0 || token_index >= total {
            parameters.push(None);
            continue;
        }
        let raw = &tokens[token_index];
        token_index += 1;
        parameters.push(Some(transform_parameter(raw, *parameter, state, converter)));
    }

    let parentheses = spec.parameters.len() > 1;
    let mut output = String::with_capacity(spec.name.len() + 16);
    output.push_str(spec.name);
    if parentheses {
        output.push('(');
    }
    output.push_str(
        &parameters
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(","),
    );
    if parentheses {
        output.push(')');
    }
    output
}

fn transform_parameter(
    raw: &str,
    parameter: ParameterSpec,
    state: State,
    converter: Option<&Converter>,
) -> String {
    let (factor, shift) = match parameter.class {
        ParameterClass::SizeY => (state.ry, 0.0),
        ParameterClass::PositionX => (state.rx, f64::from(state.margins.left)),
        ParameterClass::PositionY => (state.ry, f64::from(state.margins.top)),
        ParameterClass::RelativeX => (state.horizontal_stretch, 0.0),
        ParameterClass::Drawing => {
            return transform_drawing(
                raw,
                state.margins.left,
                state.margins.top,
                state.rx,
                state.ry,
            );
        }
        ParameterClass::Color => {
            return match converter {
                Some(converter) => convert_override_color(raw, converter),
                None => raw.to_string(),
            };
        }
        ParameterClass::Block => {
            let inner = raw
                .strip_prefix('{')
                .and_then(|value| value.strip_suffix('}'))
                .unwrap_or(raw);
            let mut level = 0;
            return process_override_block(inner, state, converter, &mut level);
        }
        ParameterClass::Normal => return raw.to_string(),
    };

    match parameter.kind {
        ParameterKind::Float => format_float((parse_atof(raw) + shift) * factor),
        ParameterKind::Int => {
            ((((parse_atoi(raw) as f64) + shift) * factor + 0.5) as i64).to_string()
        }
        ParameterKind::Text => raw.to_string(),
    }
}

fn split_tags(text: &str) -> Vec<&str> {
    let mut tags = Vec::new();
    let mut depth = 0;
    let mut start = 0;
    for (index, character) in text.char_indices() {
        if index == 0 {
            continue;
        }
        if depth > 0 {
            if character == ')' {
                depth -= 1;
            }
        } else if character == '\\' {
            tags.push(&text[start..index]);
            start = index;
        } else if character == '(' {
            depth += 1;
        }
    }
    if !text.is_empty() {
        tags.push(&text[start..]);
    }
    tags
}

fn tokenize(text: &str) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    if !text.starts_with('(') {
        return vec![text.trim().to_string()];
    }

    let mut parameters = Vec::new();
    let bytes = text.as_bytes();
    let mut index = 0;
    let mut depth = 1usize;
    while index < bytes.len() && depth > 0 {
        index += 1;
        let start = index;
        while index < bytes.len() && depth > 0 {
            let byte = bytes[index];
            if byte == b',' && depth == 1 {
                break;
            }
            if byte == b'(' {
                depth += 1;
            } else if byte == b')' {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            index += 1;
        }
        parameters.push(text[start..index].trim().to_string());
    }
    if index + 1 < text.len() {
        parameters.push(text[index + 1..].to_string());
    }
    parameters
}

fn transform_drawing(
    drawing: &str,
    shift_x: i32,
    shift_y: i32,
    scale_x: f64,
    scale_y: f64,
) -> String {
    let mut is_x = true;
    let mut output = String::with_capacity(drawing.len());
    for token in drawing.split(' ') {
        if let Ok(mut value) = token.parse::<f64>() {
            value = if is_x {
                (value + f64::from(shift_x)) * scale_x
            } else {
                (value + f64::from(shift_y)) * scale_y
            };
            value = (value * 8.0).round() / 8.0;
            output.push_str(&format_float(value));
            output.push(' ');
            is_x = !is_x;
        } else if token.chars().count() == 1 {
            let command = token.chars().next().unwrap().to_ascii_lowercase();
            if matches!(command, 'm' | 'n' | 'l' | 'b' | 's' | 'p' | 'c') {
                is_x = true;
                output.push(command);
                output.push(' ');
            }
        }
    }
    if output.ends_with(' ') {
        output.pop();
    }
    output
}

fn parse_number_prefix(value: &str) -> Option<f64> {
    for end in (1..=value.len()).rev() {
        if let Some(prefix) = value.get(..end)
            && let Ok(parsed) = prefix.parse::<f64>()
        {
            return Some(parsed);
        }
    }
    None
}

fn parse_atof(value: &str) -> f64 {
    parse_number_prefix(value.trim_start()).unwrap_or(0.0)
}

fn parse_atoi(value: &str) -> i64 {
    let value = value.trim_start();
    let (sign, digits) = match value.as_bytes().first() {
        Some(b'-') => (-1i64, &value[1..]),
        Some(b'+') => (1, &value[1..]),
        _ => (1, value),
    };
    let length = digits.bytes().take_while(u8::is_ascii_digit).count();
    if length == 0 {
        return 0;
    }
    digits[..length].parse::<i64>().unwrap_or(0) * sign
}

fn format_float(value: f64) -> String {
    if !value.is_finite() {
        return "0".to_string();
    }
    let mut output = format!("{value:.3}");
    while output.ends_with('0') {
        output.pop();
    }
    if output.ends_with('.') {
        output.pop();
    }
    if output == "-0" {
        "0".to_string()
    } else {
        output
    }
}

struct ParsedColor {
    rgb: [u8; 3],
    alpha: u8,
}

fn parse_color(value: &str) -> Option<ParsedColor> {
    let value = value.trim();
    if let Some(hex) = value
        .strip_prefix("&H")
        .or_else(|| value.strip_prefix("&h"))
    {
        let hex = hex.strip_suffix('&').unwrap_or(hex);
        if !hex.chars().all(|character| character.is_ascii_hexdigit()) {
            return None;
        }
        return match hex.len() {
            6 => {
                let number = u32::from_str_radix(hex, 16).ok()?;
                Some(ParsedColor {
                    rgb: [
                        (number & 0xff) as u8,
                        ((number >> 8) & 0xff) as u8,
                        ((number >> 16) & 0xff) as u8,
                    ],
                    alpha: 0,
                })
            }
            8 => {
                let number = u32::from_str_radix(hex, 16).ok()?;
                Some(ParsedColor {
                    rgb: [
                        (number & 0xff) as u8,
                        ((number >> 8) & 0xff) as u8,
                        ((number >> 16) & 0xff) as u8,
                    ],
                    alpha: ((number >> 24) & 0xff) as u8,
                })
            }
            _ => None,
        };
    }
    if let Some(hex) = value.strip_prefix('#') {
        if !hex.chars().all(|character| character.is_ascii_hexdigit()) {
            return None;
        }
        let number = u32::from_str_radix(hex, 16).ok()?;
        return match hex.len() {
            6 => Some(ParsedColor {
                rgb: [
                    ((number >> 16) & 0xff) as u8,
                    ((number >> 8) & 0xff) as u8,
                    (number & 0xff) as u8,
                ],
                alpha: 0,
            }),
            8 => Some(ParsedColor {
                rgb: [
                    ((number >> 24) & 0xff) as u8,
                    ((number >> 16) & 0xff) as u8,
                    ((number >> 8) & 0xff) as u8,
                ],
                alpha: (number & 0xff) as u8,
            }),
            _ => None,
        };
    }
    None
}

fn convert_override_color(value: &str, converter: &Converter) -> String {
    let Some(color) = parse_color(value) else {
        return value.to_string();
    };
    let [r, g, b] = converter.convert(color.rgb);
    format!("&H{b:02X}{g:02X}{r:02X}&")
}

fn strip_prefix_ci<'a>(value: &'a str, prefix: &str) -> Option<&'a str> {
    let head = value.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &value[prefix.len()..])
}

fn is_section_line(line: &str) -> bool {
    line.starts_with('[') && line.ends_with(']')
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "[Script Info]\n\
ScriptType: v4.00+\n\
PlayResX: 640\n\
PlayResY: 480\n\
LayoutResX: 640\n\
LayoutResY: 480\n\
YCbCr Matrix: None\n\
\n\
[V4+ Styles]\n\
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n\
Style: Default,Arial,40,&H800000FF,&H000000FF,&H00000000,&H80000000,0,0,0,0,100,100,2,0,1,2,1,2,10,20,15,1\n\
\n\
[Events]\n\
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n\
Dialogue: 0,0:00:00.00,0:00:01.00,Default,,10,20,30,,{\\p1}m 0 0 l 10 20{\\p0}{\\fscx100\\fs40\\bord2\\shad1\\pos(100,200)\\org(320,240)\\move(10,20,30,40,100,200)\\clip(0,0,100,100)\\clip(m 0 0 l 40 20)\\1c&H0000FF&\\t(\\fscx100\\fs40)\\t(0,500,\\fscx100)\\foo&HFF&}{\\p1}m 10 20 l 30 40\n\
Comment: 0,0:00:00.00,0:00:01.00,Default,,0,0,0,template,{\\pos(100,200)}template\n\
Comment: 0,0:00:00.00,0:00:01.00,Default,,0,0,0,code,{\\pos(100,200)}code\n\
Comment: 0,0:00:00.00,0:00:01.00,Default,,0,0,0,,{\\pos(100,200)}normal\n";

    fn parse_sample() -> (AssScript, Vec<Cue>) {
        AssScript::parse(SAMPLE).unwrap()
    }

    fn settings(
        source_x: u32,
        source_y: u32,
        dest_x: u32,
        dest_y: u32,
        aspect_mode: AspectRatioMode,
        margins: Margins,
    ) -> ResampleSettings {
        ResampleSettings {
            source_x,
            source_y,
            dest_x,
            dest_y,
            source_matrix: None,
            dest_matrix: None,
            aspect_mode,
            margins,
        }
    }

    #[test]
    fn stretch_scales_styles_events_tags_and_drawings() {
        let (mut script, mut cues) = parse_sample();
        let report = resample(
            &mut script,
            &mut cues,
            &settings(
                640,
                480,
                1280,
                720,
                AspectRatioMode::Stretch,
                Margins::default(),
            ),
        )
        .unwrap();

        assert_eq!(script.play_res, (1280, 720));
        assert_eq!(script.layout_res(), Some((853, 480)));
        assert_eq!(report.layout_res, Some((853, 480)));
        assert!((report.horizontal_stretch - 4.0 / 3.0).abs() < 1e-9);
        assert!(!report.matrix_converted);

        assert!(script.header.contains(
            "Style: Default,Arial,60,&H800000FF,&H000000FF,&H00000000,&H80000000,0,0,0,0,133.333,100,4,0,1,3,1.5,2,20,40,23,1"
        ));

        let meta = cues[0].ass.as_ref().unwrap();
        assert_eq!(meta.prefix, "{\\p1}");
        assert_eq!(meta.fields[5], "20");
        assert_eq!(meta.fields[6], "40");
        assert_eq!(meta.fields[7], "45");
        assert_eq!(
            meta.body,
            "m 0 0 l 15 30{\\p0}{\\fscx133.333\\fs60\\bord3\\shad1.5\\pos(200,300)\\org(640,360)\\move(20,30,60,60,100,200)\\clip(0,0,200,150)\\clip(m 0 0 l 80 30)\\1c&H0000FF&\\t(\\fscx133.333\\fs60)\\t(0,500,\\fscx133.333)\\foo&HFF&}{\\p1}m 15 30 l 45 60"
        );

        let normal_comment = script
            .comments
            .iter()
            .find(|comment| comment.contains("normal"))
            .unwrap();
        assert!(normal_comment.contains("{\\pos(200,300)}normal"));
        for skipped in ["template", "code"] {
            let comment = script
                .comments
                .iter()
                .find(|comment| comment.contains(skipped))
                .unwrap();
            assert!(comment.contains("{\\pos(100,200)}"));
        }
    }

    #[test]
    fn add_borders_scales_and_updates_layout_resolution() {
        let source = SAMPLE
            .replace("PlayResX: 640", "PlayResX: 1280")
            .replace("PlayResY: 480", "PlayResY: 720")
            .replace("LayoutResX: 640", "LayoutResX: 1280")
            .replace("LayoutResY: 480", "LayoutResY: 720");
        let (mut script, mut cues) = AssScript::parse(&source).unwrap();
        let report = resample(
            &mut script,
            &mut cues,
            &settings(
                1280,
                720,
                640,
                480,
                AspectRatioMode::AddBorders,
                Margins::default(),
            ),
        )
        .unwrap();

        assert_eq!(script.play_res, (640, 480));
        assert_eq!(script.layout_res(), Some((1280, 960)));
        assert_eq!(report.layout_res, Some((1280, 960)));
        assert!(script.header.contains(
            "Style: Default,Arial,20,&H800000FF,&H000000FF,&H00000000,&H80000000,0,0,0,0,100,100,1,0,1,1,0.5,2,5,10,68,1"
        ));

        let meta = cues[0].ass.as_ref().unwrap();
        assert_eq!(meta.fields[5], "5");
        assert_eq!(meta.fields[6], "10");
        assert_eq!(meta.fields[7], "75");
        assert!(meta.body.starts_with("m 0 0 l 5 10"));
        assert!(meta.body.contains("\\pos(50,160)"));
        assert!(meta.body.contains("\\clip(m 0 60 l 20 70)"));
        assert!(meta.body.contains("{\\p1}m 5 10 l 15 20"));
    }

    #[test]
    fn remove_borders_uses_negative_margins() {
        let source = SAMPLE
            .replace("PlayResX: 640", "PlayResX: 1280")
            .replace("PlayResY: 480", "PlayResY: 720")
            .replace("LayoutResX: 640", "LayoutResX: 1280")
            .replace("LayoutResY: 480", "LayoutResY: 720");
        let (mut script, mut cues) = AssScript::parse(&source).unwrap();
        let report = resample(
            &mut script,
            &mut cues,
            &settings(
                1280,
                720,
                640,
                480,
                AspectRatioMode::RemoveBorders,
                Margins::default(),
            ),
        )
        .unwrap();

        assert_eq!(script.play_res, (640, 480));
        assert_eq!(script.layout_res(), Some((960, 720)));
        assert_eq!(report.layout_res, Some((960, 720)));
        assert!(script.header.contains(
            "Style: Default,Arial,27,&H800000FF,&H000000FF,&H00000000,&H80000000,0,0,0,0,100,100,1.333,0,1,1.333,0.667,2,-99,-92,10,1"
        ));

        let meta = cues[0].ass.as_ref().unwrap();
        assert_eq!(meta.fields[5], "-99");
        assert_eq!(meta.fields[6], "-92");
        assert_eq!(meta.fields[7], "20");
        assert!(meta.body.contains("\\pos(-40,133.333)"));
    }

    #[test]
    fn manual_aspect_ratio_stretches_to_match_destination() {
        let source = SAMPLE
            .replace("PlayResX: 640", "PlayResX: 1280")
            .replace("PlayResY: 480", "PlayResY: 720");
        let (mut script, mut cues) = AssScript::parse(&source).unwrap();
        let report = resample(
            &mut script,
            &mut cues,
            &settings(
                1280,
                720,
                640,
                480,
                AspectRatioMode::Manual,
                Margins {
                    left: 100,
                    right: 100,
                    ..Margins::default()
                },
            ),
        )
        .unwrap();

        let expected_stretch = (640.0 / 480.0) / (1480.0 / 720.0);
        assert!((report.horizontal_stretch - expected_stretch).abs() < 1e-9);
    }

    #[test]
    fn converts_colors_and_updates_matrix_header() {
        let (mut script, mut cues) = parse_sample();
        let mut settings = settings(
            640,
            480,
            1280,
            720,
            AspectRatioMode::Stretch,
            Margins::default(),
        );
        settings.source_matrix = Some(YcbcrMatrix::Tv601);
        settings.dest_matrix = Some(YcbcrMatrix::Pc709);

        let report = resample(&mut script, &mut cues, &settings).unwrap();

        assert!(report.matrix_converted);
        assert_eq!(script.matrix_header().as_deref(), Some("PC.709"));
        assert_eq!(
            Converter::new(YcbcrMatrix::Tv601, YcbcrMatrix::Pc709).convert([255, 0, 0]),
            [255, 36, 11]
        );
        assert!(script.header.contains("&H800B24FF"));
        assert!(script.header.contains("&H000B24FF"));
        assert!(cues[0].ass.as_ref().unwrap().body.contains("\\1c&H0B24FF&"));
    }

    #[test]
    fn resample_text_handles_cjk_text_and_override_blocks() {
        let state = State {
            margins: Margins::default(),
            rx: 2.0,
            ry: 2.0,
            horizontal_stretch: 1.0,
        };

        let (text, level) = resample_text("头文字{\\an8}中文字幕", 0, state, None, true);

        assert_eq!(text, "头文字{\\an8}中文字幕");
        assert_eq!(level, 0);
    }

    #[test]
    fn resample_text_handles_cjk_after_numeric_tag() {
        let state = State {
            margins: Margins::default(),
            rx: 2.0,
            ry: 3.0,
            horizontal_stretch: 1.0,
        };

        let (text, _) = resample_text("{\\fs12中}", 0, state, None, true);

        assert_eq!(text, "{\\fs36}");
    }

    #[test]
    fn resample_preserves_cjk_dialogue_and_translation() {
        let source = "\
[Script Info]\n\
ScriptType: v4.00+\n\
PlayResX: 640\n\
PlayResY: 480\n\
\n\
[V4+ Styles]\n\
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n\
Style: Default,Arial,40,&H800000FF,&H000000FF,&H00000000,&H80000000,0,0,0,0,100,100,0,0,1,2,1,2,10,20,15,1\n\
\n\
[Events]\n\
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n\
Dialogue: 0,0:00:00.00,0:00:01.00,Default,,0,0,0,,{\\an8}中文字幕\n";
        let (mut script, mut cues) = AssScript::parse(source).unwrap();
        cues[0].translation = "{\\an8}翻译字幕".to_string();

        resample(
            &mut script,
            &mut cues,
            &settings(
                640,
                480,
                1280,
                720,
                AspectRatioMode::Stretch,
                Margins::default(),
            ),
        )
        .unwrap();

        let meta = cues[0].ass.as_ref().unwrap();
        assert_eq!(meta.prefix, "{\\an8}");
        assert_eq!(meta.body, "中文字幕");
        assert_eq!(cues[0].translation, "{\\an8}翻译字幕");
    }

    #[test]
    fn fractional_fontsize_is_parsed_before_scaling() {
        let source = SAMPLE.replace("Default,Arial,40,", "Default,Arial,40.5,");
        let (mut script, mut cues) = AssScript::parse(&source).unwrap();

        resample(
            &mut script,
            &mut cues,
            &settings(
                640,
                480,
                1280,
                720,
                AspectRatioMode::Stretch,
                Margins::default(),
            ),
        )
        .unwrap();

        assert!(script.header.contains("Style: Default,Arial,61,"));
    }

    #[test]
    fn resample_tags_follow_aegisub_parameter_classes() {
        let state = State {
            margins: Margins {
                left: 20,
                right: 0,
                top: 100,
                bottom: 0,
            },
            rx: 0.5,
            ry: 0.5,
            horizontal_stretch: 1.0,
        };
        let mut drawing_level = 0;

        let output = process_override_block(
            "\\xbord10\\xshad5\\be2\\blur1.5\\pbo10\\org(100,50)",
            state,
            None,
            &mut drawing_level,
        );

        assert_eq!(
            output,
            "\\xbord5\\xshad2.5\\be1\\blur0.75\\pbo55\\org(60,75)"
        );
    }

    #[test]
    fn drawing_coordinates_round_to_eighth_pixels() {
        assert_eq!(
            transform_drawing("m 0.1 0.1 l 0.33 0.33", 0, 0, 1.0, 1.0),
            "m 0.125 0.125 l 0.375 0.375"
        );
    }

    #[test]
    fn matrix_labels_and_header_defaults_match_aegisub() {
        assert_eq!(YcbcrMatrix::from_label("tv.709"), Some(YcbcrMatrix::Tv709));
        assert_eq!(
            YcbcrMatrix::from_label("PC.240M"),
            Some(YcbcrMatrix::Pc240M)
        );
        assert_eq!(YcbcrMatrix::from_label("TV.2020"), None);
        assert_eq!(
            YcbcrMatrix::from_script_info(None),
            Some(YcbcrMatrix::Tv709)
        );
        assert_eq!(
            YcbcrMatrix::from_script_info(Some("")),
            Some(YcbcrMatrix::Tv709)
        );
        assert_eq!(YcbcrMatrix::from_script_info(Some("None")), None);
        assert_eq!(
            YcbcrMatrix::from_script_info(Some("TV.FCC")),
            Some(YcbcrMatrix::TvFcc)
        );
    }

    #[test]
    fn matrix_header_is_written_only_when_colors_are_converted() {
        let (mut script, mut cues) = parse_sample();
        let mut settings = settings(
            640,
            480,
            1280,
            720,
            AspectRatioMode::Stretch,
            Margins::default(),
        );
        settings.source_matrix = Some(YcbcrMatrix::TvFcc);
        settings.dest_matrix = Some(YcbcrMatrix::TvFcc);
        let report = resample(&mut script, &mut cues, &settings).unwrap();
        assert!(!report.matrix_converted);
        assert_eq!(script.matrix_header().as_deref(), Some("None"));

        let (mut script, mut cues) = parse_sample();
        settings.dest_matrix = Some(YcbcrMatrix::Pc240M);
        let report = resample(&mut script, &mut cues, &settings).unwrap();
        assert!(report.matrix_converted);
        assert_eq!(script.matrix_header().as_deref(), Some("PC.240M"));
    }
}
