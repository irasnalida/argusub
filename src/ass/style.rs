//! ASS style model, `[V4+ Styles]` block editing, and persistent `.sty` catalogs.
//!
//! A style is kept as an ordered list of `Format:` column/value pairs rather than fixed
//! fields. That lets SSA scripts and unknown columns round-trip without loss, while the
//! typed accessors below expose the fields the editor understands.

use std::path::{Path, PathBuf};

/// The standard ASS V4+ `[V4+ Styles]` column order.
pub const STANDARD_FORMAT: &[&str] = &[
    "Name",
    "Fontname",
    "Fontsize",
    "PrimaryColour",
    "SecondaryColour",
    "OutlineColour",
    "BackColour",
    "Bold",
    "Italic",
    "Underline",
    "StrikeOut",
    "ScaleX",
    "ScaleY",
    "Spacing",
    "Angle",
    "BorderStyle",
    "Outline",
    "Shadow",
    "Alignment",
    "MarginL",
    "MarginR",
    "MarginV",
    "Encoding",
];

/// Font encodings Aegisub offers, as `(ASS value, label)`.
pub const ENCODINGS: &[(i32, &str)] = &[
    (1, "Default"),
    (0, "ANSI"),
    (128, "Shift-JIS"),
    (134, "GB2312"),
    (136, "Big5"),
    (161, "Greek"),
    (162, "Turkish"),
    (177, "Hebrew"),
    (178, "Arabic"),
    (186, "Baltic"),
    (204, "Russian"),
    (222, "Thai"),
    (238, "East European"),
    (255, "OEM"),
];

pub fn standard_format() -> Vec<String> {
    STANDARD_FORMAT
        .iter()
        .map(|field| (*field).to_string())
        .collect()
}

// ---------------------------------------------------------------------------
// Colour
// ---------------------------------------------------------------------------

/// An ASS colour (`&HAABBGGRR`). Alpha is stored the ASS way: 0 is opaque.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AssColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl AssColor {
    pub const WHITE: Self = Self {
        r: 255,
        g: 255,
        b: 255,
        a: 0,
    };
    pub const BLACK: Self = Self {
        r: 0,
        g: 0,
        b: 0,
        a: 0,
    };

    /// Alpha as GPUI expects it (0 transparent, 255 opaque).
    pub fn opacity(self) -> u8 {
        255u8.saturating_sub(self.a)
    }

    /// `0xRRGGBBAA`, ready for [`gpui::rgba`].
    pub fn to_rgba(self) -> u32 {
        (u32::from(self.r) << 24)
            | (u32::from(self.g) << 16)
            | (u32::from(self.b) << 8)
            | u32::from(self.opacity())
    }

    pub fn to_ass(self) -> String {
        format!("&H{:02X}{:02X}{:02X}{:02X}", self.a, self.b, self.g, self.r)
    }

    /// The RGB part of an override colour tag (`\1c`), without alpha.
    pub fn to_override_color(self) -> String {
        format!("&H{:02X}{:02X}{:02X}&", self.b, self.g, self.r)
    }

    /// An override alpha tag value (`\1a`), ASS style.
    pub fn to_override_alpha(self) -> String {
        format!("&H{:02X}&", self.a)
    }

    /// Accepts `&HAABBGGRR`, `&HBBGGRR`, `&HBBGGRR&`, and plain decimal values.
    pub fn parse(value: &str) -> Option<Self> {
        let value = value.trim();
        if let Some(hex) = value
            .strip_prefix("&H")
            .or_else(|| value.strip_prefix("&h"))
        {
            let hex = hex.strip_suffix('&').unwrap_or(hex);
            if hex.is_empty() || !hex.chars().all(|character| character.is_ascii_hexdigit()) {
                return None;
            }
            let number = u32::from_str_radix(hex, 16).ok()?;
            return Some(match hex.len() {
                1..=6 => Self {
                    r: (number & 0xff) as u8,
                    g: ((number >> 8) & 0xff) as u8,
                    b: ((number >> 16) & 0xff) as u8,
                    a: 0,
                },
                7..=8 => Self {
                    r: (number & 0xff) as u8,
                    g: ((number >> 8) & 0xff) as u8,
                    b: ((number >> 16) & 0xff) as u8,
                    a: ((number >> 24) & 0xff) as u8,
                },
                _ => return None,
            });
        }
        let number = value.parse::<u32>().ok()?;
        Some(Self {
            r: (number & 0xff) as u8,
            g: ((number >> 8) & 0xff) as u8,
            b: ((number >> 16) & 0xff) as u8,
            a: ((number >> 24) & 0xff) as u8,
        })
    }
}

// ---------------------------------------------------------------------------
// Style
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct AssStyle {
    fields: Vec<(String, String)>,
}

impl AssStyle {
    /// Parses the part of a `Style:` line after the colon.
    pub fn parse(value: &str, format: &[String]) -> Option<Self> {
        let value = value.trim();
        if value.is_empty() {
            return None;
        }
        let mut parts = value.splitn(format.len().max(1), ',');
        let fields = format
            .iter()
            .map(|name| {
                (
                    name.clone(),
                    parts.next().unwrap_or_default().trim().to_string(),
                )
            })
            .collect();
        Some(Self { fields })
    }

    pub fn new_default(format: &[String]) -> Self {
        let fields = format
            .iter()
            .map(|name| (name.clone(), default_field_value(name).to_string()))
            .collect();
        Self { fields }
    }

    /// Copies this style into another column layout, filling unknown columns with defaults.
    pub fn rebased(&self, format: &[String]) -> Self {
        let fields = format
            .iter()
            .map(|name| {
                let value = if self.has_field(name) {
                    self.get(name).to_string()
                } else {
                    default_field_value(name).to_string()
                };
                (name.clone(), value)
            })
            .collect();
        Self { fields }
    }

    pub fn to_line(&self) -> String {
        let values: Vec<&str> = self
            .fields
            .iter()
            .map(|(_, value)| value.as_str())
            .collect();
        format!("Style: {}", values.join(","))
    }

    pub fn has_field(&self, name: &str) -> bool {
        self.fields
            .iter()
            .any(|(key, _)| key.eq_ignore_ascii_case(name))
    }

    pub fn get(&self, name: &str) -> &str {
        self.fields
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
            .unwrap_or_default()
    }

    /// Only changes columns that already exist, so a style never gains fields its
    /// `Format:` line does not describe.
    pub fn set(&mut self, name: &str, value: impl Into<String>) {
        if let Some((_, slot)) = self
            .fields
            .iter_mut()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
        {
            *slot = value.into();
        }
    }

    pub fn name(&self) -> &str {
        self.get("Name")
    }

    pub fn set_name(&mut self, name: &str) {
        self.set("Name", sanitize_name(name));
    }

    pub fn font_name(&self) -> &str {
        self.get("Fontname")
    }

    pub fn set_font_name(&mut self, name: &str) {
        self.set("Fontname", sanitize_name(name));
    }

    pub fn font_size(&self) -> f64 {
        parse_f64(self.get("Fontsize"))
    }

    pub fn set_font_size(&mut self, value: f64) {
        self.set("Fontsize", format_number(value));
    }

    fn color(&self, field: &str, default: AssColor) -> AssColor {
        let value = self.get(field);
        let value = if value.is_empty() {
            // SSA names the outline colour `TertiaryColour`.
            match field {
                "OutlineColour" => self.get("TertiaryColour"),
                _ => value,
            }
        } else {
            value
        };
        AssColor::parse(value).unwrap_or(default)
    }

    pub fn primary_color(&self) -> AssColor {
        self.color("PrimaryColour", AssColor::WHITE)
    }

    pub fn set_primary_color(&mut self, color: AssColor) {
        self.set("PrimaryColour", color.to_ass());
    }

    pub fn secondary_color(&self) -> AssColor {
        self.color(
            "SecondaryColour",
            AssColor {
                r: 255,
                g: 0,
                b: 0,
                a: 0,
            },
        )
    }

    pub fn set_secondary_color(&mut self, color: AssColor) {
        self.set("SecondaryColour", color.to_ass());
    }

    pub fn outline_color(&self) -> AssColor {
        self.color("OutlineColour", AssColor::BLACK)
    }

    pub fn set_outline_color(&mut self, color: AssColor) {
        if self.has_field("OutlineColour") {
            self.set("OutlineColour", color.to_ass());
        } else {
            self.set("TertiaryColour", color.to_ass());
        }
    }

    pub fn back_color(&self) -> AssColor {
        self.color(
            "BackColour",
            AssColor {
                r: 0,
                g: 0,
                b: 0,
                a: 128,
            },
        )
    }

    pub fn set_back_color(&mut self, color: AssColor) {
        self.set("BackColour", color.to_ass());
    }

    fn flag(&self, field: &str) -> bool {
        parse_f64(self.get(field)) != 0.0
    }

    fn set_flag(&mut self, field: &str, value: bool) {
        self.set(field, if value { "-1" } else { "0" });
    }

    pub fn bold(&self) -> bool {
        self.flag("Bold")
    }

    pub fn set_bold(&mut self, value: bool) {
        self.set_flag("Bold", value);
    }

    pub fn italic(&self) -> bool {
        self.flag("Italic")
    }

    pub fn set_italic(&mut self, value: bool) {
        self.set_flag("Italic", value);
    }

    pub fn underline(&self) -> bool {
        self.flag("Underline")
    }

    pub fn set_underline(&mut self, value: bool) {
        self.set_flag("Underline", value);
    }

    pub fn strikeout(&self) -> bool {
        self.flag("StrikeOut")
    }

    pub fn set_strikeout(&mut self, value: bool) {
        self.set_flag("StrikeOut", value);
    }

    pub fn scale_x(&self) -> f64 {
        parse_f64(self.get("ScaleX")).max(1.0)
    }

    pub fn set_scale_x(&mut self, value: f64) {
        self.set("ScaleX", format_number(value));
    }

    pub fn scale_y(&self) -> f64 {
        parse_f64(self.get("ScaleY")).max(1.0)
    }

    pub fn set_scale_y(&mut self, value: f64) {
        self.set("ScaleY", format_number(value));
    }

    pub fn spacing(&self) -> f64 {
        parse_f64(self.get("Spacing"))
    }

    pub fn set_spacing(&mut self, value: f64) {
        self.set("Spacing", format_number(value));
    }

    pub fn angle(&self) -> f64 {
        parse_f64(self.get("Angle"))
    }

    pub fn set_angle(&mut self, value: f64) {
        self.set("Angle", format_number(value));
    }

    pub fn border_style(&self) -> i32 {
        let value = parse_f64(self.get("BorderStyle")) as i32;
        if value == 3 { 3 } else { 1 }
    }

    pub fn set_border_style(&mut self, value: i32) {
        self.set("BorderStyle", if value == 3 { "3" } else { "1" });
    }

    pub fn outline_width(&self) -> f64 {
        parse_f64(self.get("Outline"))
    }

    pub fn set_outline_width(&mut self, value: f64) {
        self.set("Outline", format_number(value));
    }

    pub fn shadow_width(&self) -> f64 {
        parse_f64(self.get("Shadow"))
    }

    pub fn set_shadow_width(&mut self, value: f64) {
        self.set("Shadow", format_number(value));
    }

    pub fn alignment(&self) -> i32 {
        let value = parse_f64(self.get("Alignment")) as i32;
        if (1..=9).contains(&value) { value } else { 2 }
    }

    pub fn set_alignment(&mut self, value: i32) {
        self.set("Alignment", (value.clamp(1, 9)).to_string());
    }

    pub fn margin_l(&self) -> i32 {
        parse_f64(self.get("MarginL")) as i32
    }

    pub fn set_margin_l(&mut self, value: i32) {
        self.set("MarginL", value.to_string());
    }

    pub fn margin_r(&self) -> i32 {
        parse_f64(self.get("MarginR")) as i32
    }

    pub fn set_margin_r(&mut self, value: i32) {
        self.set("MarginR", value.to_string());
    }

    pub fn margin_v(&self) -> i32 {
        parse_f64(self.get("MarginV")) as i32
    }

    pub fn set_margin_v(&mut self, value: i32) {
        self.set("MarginV", value.to_string());
    }

    pub fn encoding(&self) -> i32 {
        let value = parse_f64(self.get("Encoding")) as i32;
        if value == 0 { 0 } else { value.max(1) }
    }

    pub fn set_encoding(&mut self, value: i32) {
        self.set("Encoding", value.max(0).to_string());
    }
}

fn default_field_value(name: &str) -> &'static str {
    match name.to_ascii_lowercase().as_str() {
        "name" => "Default",
        "fontname" => "Arial",
        "fontsize" => "52",
        "primarycolour" => "&H00FFFFFF",
        "secondarycolour" => "&H000000FF",
        "outlinecolour" => "&H00000000",
        "backcolour" => "&H80000000",
        "bold" | "italic" | "underline" | "strikeout" => "0",
        "scalex" | "scaley" => "100",
        "spacing" | "angle" => "0",
        "borderstyle" => "1",
        "outline" => "1",
        "shadow" => "0",
        "alignment" => "2",
        "marginl" | "marginr" => "10",
        "marginv" => "15",
        "encoding" => "1",
        _ => "",
    }
}

fn sanitize_name(name: &str) -> String {
    name.trim().replace(',', ";")
}

fn parse_f64(value: &str) -> f64 {
    let value = value.trim();
    if let Ok(number) = value.parse::<f64>() {
        return number;
    }
    let prefix: String = value
        .chars()
        .take_while(|character| character.is_ascii_digit() || matches!(character, '.' | '-' | '+'))
        .collect();
    prefix.parse().unwrap_or(0.0)
}

fn format_number(value: f64) -> String {
    if !value.is_finite() {
        return "0".to_string();
    }
    let mut text = format!("{value:.3}");
    while text.contains('.') && text.ends_with('0') {
        text.pop();
    }
    if text.ends_with('.') {
        text.pop();
    }
    if text == "-0" { "0".to_string() } else { text }
}

// ---------------------------------------------------------------------------
// Style set
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StyleMove {
    Up,
    Down,
    Top,
    Bottom,
    Sort,
}

/// The styles of one script (or catalog) plus the `Format:` line that describes them.
#[derive(Clone, Debug, PartialEq)]
pub struct AssStyleSet {
    pub format: Vec<String>,
    /// The original `Format:` line, preserved verbatim when rewriting the script header.
    format_line: Option<String>,
    pub styles: Vec<AssStyle>,
}

impl Default for AssStyleSet {
    fn default() -> Self {
        Self {
            format: standard_format(),
            format_line: None,
            styles: Vec::new(),
        }
    }
}

impl AssStyleSet {
    /// An empty set with the standard V4+ column layout.
    pub fn standard() -> Self {
        Self::default()
    }

    pub fn with_default_style() -> Self {
        let mut set = Self::standard();
        set.styles.push(AssStyle::new_default(&set.format));
        set
    }

    /// Reads `[V4+ Styles]` (or `[V4 Styles]`) from a script header. A header without a
    /// styles section is given a single `Default` style.
    pub fn from_header(header: &str) -> Self {
        let mut format: Option<Vec<String>> = None;
        let mut format_line: Option<String> = None;
        let mut styles = Vec::new();
        let mut in_styles = false;
        let mut saw_section = false;

        for line in header.lines() {
            let trimmed = trim_line(line);
            if is_section_line(trimmed) {
                in_styles = is_styles_section(trimmed);
                saw_section |= in_styles;
                if in_styles {
                    format = None;
                    format_line = None;
                }
                continue;
            }
            if !in_styles {
                continue;
            }
            if let Some(rest) = strip_prefix_ci(trimmed, "Format:") {
                let fields = split_format(rest);
                if !fields.is_empty() {
                    format = Some(fields);
                    format_line = Some(trimmed.to_string());
                }
                continue;
            }
            if let Some(rest) = strip_prefix_ci(trimmed, "Style:") {
                let columns = format.clone().unwrap_or_else(standard_format);
                if let Some(style) = AssStyle::parse(rest, &columns) {
                    styles.push(style);
                }
            }
        }

        if !saw_section {
            return Self::with_default_style();
        }

        Self {
            format: format.unwrap_or_else(standard_format),
            format_line,
            styles,
        }
    }

    /// Reads the contents of a `.sty` catalog. Aegisub writes bare `Style:` lines, but a
    /// full `[V4+ Styles]` block is accepted too.
    pub fn parse_catalog(text: &str) -> Self {
        let mut set = Self::standard();
        let mut format: Option<Vec<String>> = None;
        for line in text.lines() {
            let trimmed = trim_line(line);
            if is_section_line(trimmed) {
                continue;
            }
            if let Some(rest) = strip_prefix_ci(trimmed, "Format:") {
                let fields = split_format(rest);
                if !fields.is_empty() {
                    format = Some(fields);
                }
                continue;
            }
            if let Some(rest) = strip_prefix_ci(trimmed, "Style:") {
                let columns = format.clone().unwrap_or_else(standard_format);
                if let Some(style) = AssStyle::parse(rest, &columns) {
                    set.styles.push(style);
                }
            }
        }
        if let Some(format) = format {
            set.format = format;
        }
        set
    }

    /// Replaces the styles section in `header`, leaving every other section untouched.
    pub fn write_into_header(&self, header: &mut String) {
        let mut lines: Vec<String> = header.split('\n').map(str::to_string).collect();
        let format_line = self
            .format_line
            .clone()
            .unwrap_or_else(|| format!("Format: {}", self.format.join(", ")));

        if let Some(start) = lines.iter().position(|line| is_styles_section(line.trim())) {
            let end = lines
                .iter()
                .enumerate()
                .skip(start + 1)
                .find(|(_, line)| is_section_line(line.trim()))
                .map(|(index, _)| index)
                .unwrap_or(lines.len());

            let section_name = lines[start].trim().to_string();
            let comments: Vec<String> = lines[start + 1..end]
                .iter()
                .filter(|line| line.trim_start().starts_with(';'))
                .cloned()
                .collect();

            let mut block = vec![section_name];
            block.extend(comments);
            block.push(format_line);
            for style in &self.styles {
                block.push(style.to_line());
            }
            block.push(String::new());
            lines.splice(start..end, block);
        } else {
            let mut block = vec!["[V4+ Styles]".to_string(), format_line];
            for style in &self.styles {
                block.push(style.to_line());
            }
            block.push(String::new());
            let at = lines
                .iter()
                .position(|line| line.trim().eq_ignore_ascii_case("[Events]"))
                .unwrap_or(lines.len());
            lines.splice(at..at, block);
        }

        *header = lines.join("\n");
    }

    pub fn names(&self) -> Vec<&str> {
        self.styles
            .iter()
            .map(|style| style.name())
            .collect::<Vec<_>>()
    }

    pub fn find(&self, name: &str) -> Option<usize> {
        self.styles
            .iter()
            .position(|style| style.name().eq_ignore_ascii_case(name))
    }

    pub fn unique_name(&self, base: &str) -> String {
        let base = base.trim();
        let base = if base.is_empty() { "Style" } else { base };
        let mut candidate = format!("{base} - Copy");
        if self.find(&candidate).is_none() {
            return candidate;
        }
        let mut counter = 2;
        loop {
            candidate = format!("{base} - Copy ({counter})");
            if self.find(&candidate).is_none() {
                return candidate;
            }
            counter += 1;
        }
    }

    /// Moves the style at `index`. `Sort` ignores `index` and sorts the whole list.
    pub fn move_style(&mut self, index: usize, movement: StyleMove) {
        let len = self.styles.len();
        match movement {
            StyleMove::Up if index > 0 && index < len => self.styles.swap(index - 1, index),
            StyleMove::Down if index + 1 < len => self.styles.swap(index, index + 1),
            StyleMove::Top if index > 0 && index < len => {
                let style = self.styles.remove(index);
                self.styles.insert(0, style);
            }
            StyleMove::Bottom if index + 1 < len => {
                let style = self.styles.remove(index);
                self.styles.push(style);
            }
            StyleMove::Sort => self.styles.sort_by(|left, right| {
                left.name()
                    .to_lowercase()
                    .cmp(&right.name().to_lowercase())
                    .then_with(|| left.name().cmp(right.name()))
            }),
            _ => {}
        }
    }
}

fn trim_line(line: &str) -> &str {
    line.trim().trim_start_matches('\u{feff}').trim()
}

fn split_format(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(|field| field.trim().to_string())
        .filter(|field| !field.is_empty())
        .collect()
}

fn is_section_line(line: &str) -> bool {
    line.starts_with('[') && line.ends_with(']')
}

fn is_styles_section(line: &str) -> bool {
    line.eq_ignore_ascii_case("[V4+ Styles]") || line.eq_ignore_ascii_case("[V4 Styles]")
}

fn strip_prefix_ci<'a>(value: &'a str, prefix: &str) -> Option<&'a str> {
    let head = value.get(..prefix.len())?;
    if head.eq_ignore_ascii_case(prefix) {
        Some(&value[prefix.len()..])
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// `\r` override tags
// ---------------------------------------------------------------------------

/// Whether `text` contains a `\r<name>` override tag.
pub fn text_uses_style(text: &str, name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    let mut rest = text;
    while let Some(position) = rest.find("\\r") {
        let after = &rest[position + 2..];
        if let Some(head) = after.get(..name.len())
            && head.eq_ignore_ascii_case(name)
            && tag_boundary(after.get(name.len()..).unwrap_or_default())
        {
            return true;
        }
        rest = after;
    }
    false
}

/// Rewrites `\rOld` override tags to `\rNew`.
pub fn rename_style_in_text(text: &str, old: &str, new: &str) -> String {
    if old.is_empty() || old.eq_ignore_ascii_case(new) {
        return text.to_string();
    }
    let mut output = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(position) = rest.find("\\r") {
        output.push_str(&rest[..position + 2]);
        let after = &rest[position + 2..];
        let matches = after
            .get(..old.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(old))
            && tag_boundary(after.get(old.len()..).unwrap_or_default());
        if matches {
            output.push_str(new);
            rest = &after[old.len()..];
        } else {
            rest = after;
        }
    }
    output.push_str(rest);
    output
}

fn tag_boundary(tail: &str) -> bool {
    tail.is_empty() || tail.starts_with('}') || tail.starts_with('\\')
}

// ---------------------------------------------------------------------------
// Style catalogs
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct StyleCatalog {
    /// Catalog display name; the file stem is authoritative on disk.
    #[allow(dead_code)]
    pub name: String,
    pub path: PathBuf,
    pub styles: AssStyleSet,
}

impl StyleCatalog {
    pub fn path_for(name: &str) -> PathBuf {
        catalog_dir().join(format!("{name}.sty"))
    }

    pub fn load(name: &str) -> Self {
        Self::read(name.to_string(), Self::path_for(name))
    }

    fn read(name: String, path: PathBuf) -> Self {
        let styles = std::fs::read(&path)
            .ok()
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
            .map(|text| AssStyleSet::parse_catalog(&text))
            .unwrap_or_else(AssStyleSet::standard);
        Self { name, path, styles }
    }

    pub fn save(&self) -> std::io::Result<()> {
        self.save_to(&self.path)
    }

    fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut text = String::from('\u{feff}');
        for style in &self.styles.styles {
            text.push_str(&style.to_line());
            text.push('\n');
        }
        std::fs::write(path, text)
    }
}

/// `%LOCALAPPDATA%\Argusub`, with portable fallbacks.
pub fn catalog_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("LOCALAPPDATA") {
        return PathBuf::from(dir).join("Argusub");
    }
    if let Some(dir) = std::env::var_os("XDG_DATA_HOME") {
        return PathBuf::from(dir).join("Argusub");
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("Argusub");
    }
    PathBuf::from("catalog")
}

/// Catalog names found on disk, sorted case-insensitively.
pub fn list_catalogs() -> Vec<String> {
    let mut names = Vec::new();
    if let Ok(entries) = std::fs::read_dir(catalog_dir()) {
        for entry in entries.flatten() {
            let path = entry.path();
            let is_sty = path
                .extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| extension.eq_ignore_ascii_case("sty"));
            if !is_sty {
                continue;
            }
            if let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) {
                names.push(stem.to_string());
            }
        }
    }
    names.sort_by(|left, right| {
        left.to_lowercase()
            .cmp(&right.to_lowercase())
            .then_with(|| left.cmp(right))
    });
    names.dedup_by(|left, right| left.eq_ignore_ascii_case(right));
    names
}

/// Replaces characters Windows forbids in file names.
pub fn sanitize_catalog_name(name: &str) -> String {
    name.trim()
        .chars()
        .map(|character| {
            if matches!(
                character,
                '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|'
            ) {
                '_'
            } else {
                character
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &str = "[Script Info]\n\
PlayResX: 640\n\
PlayResY: 360\n\
\n\
[V4+ Styles]\n\
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n\
Style: Default,Arial,52,&H00FFFFFF,&H000000FF,&H00000000,&H80000000,0,0,0,0,100,100,0,0,1,1,0,2,10,10,15,1\n\
\n\
[Events]\n\
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n";

    #[test]
    fn parses_styles_from_header() {
        let set = AssStyleSet::from_header(HEADER);
        assert_eq!(set.styles.len(), 1);
        let style = &set.styles[0];
        assert_eq!(style.name(), "Default");
        assert_eq!(style.font_name(), "Arial");
        assert_eq!(style.font_size(), 52.0);
        assert_eq!(style.primary_color(), AssColor::WHITE);
        assert_eq!(style.alignment(), 2);
        assert_eq!(style.margin_v(), 15);
        assert_eq!(set.format.len(), STANDARD_FORMAT.len());
    }

    #[test]
    fn writes_styles_back_in_place() {
        let mut header = HEADER.to_string();
        let mut set = AssStyleSet::from_header(&header);
        set.styles[0].set_font_size(60.0);
        set.styles[0].set_bold(true);
        set.write_into_header(&mut header);

        assert!(header.contains("Style: Default,Arial,60,"));
        assert!(header.contains(",-1,0,0,0,100,100,0,0,1,1,0,2,10,10,15,1"));
        assert!(header.contains("PlayResX: 640"));
        assert!(header.ends_with(
            "Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n"
        ));
        assert_eq!(AssStyleSet::from_header(&header), set);
    }

    #[test]
    fn adds_missing_styles_section() {
        let mut header = "[Script Info]\nPlayResX: 640\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n".to_string();
        let mut set = AssStyleSet::standard();
        set.styles.push(AssStyle::new_default(&set.format));
        set.write_into_header(&mut header);

        assert!(header.contains("[V4+ Styles]\nFormat: "));
        assert!(header.contains("Style: Default,Arial,52,"));
        assert_eq!(AssStyleSet::from_header(&header).styles.len(), 1);
        assert_eq!(
            header.lines().filter(|line| line.starts_with("[")).count(),
            3
        );
    }

    #[test]
    fn missing_section_yields_default_style() {
        let set = AssStyleSet::from_header("[Script Info]\n[Events]\n");
        assert_eq!(set.styles.len(), 1);
        assert_eq!(set.styles[0].name(), "Default");
    }

    #[test]
    fn keeps_unknown_columns() {
        let header = "[V4+ Styles]\nFormat: Name, Fontname, Fontsize, Marker\nStyle: Default,Arial,24,keep-me\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n";
        let mut set = AssStyleSet::from_header(header);
        assert_eq!(set.styles[0].get("Marker"), "keep-me");
        set.styles[0].set_font_size(30.0);
        let mut written = header.to_string();
        set.write_into_header(&mut written);
        assert!(written.contains("Style: Default,Arial,30,keep-me"));
    }

    #[test]
    fn parses_ssa_style_section() {
        let header = "[V4 Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, TertiaryColour, BackColour, Bold, Italic, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, AlphaLevel, Encoding\nStyle: Default,Arial,20,&H00FFFFFF,&H0000FFFF,&H00000000,&H00000000,0,0,1,1,0,2,10,10,10,0,1\n\n[Events]\nFormat: Marked, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n";
        let mut set = AssStyleSet::from_header(header);
        assert_eq!(set.styles[0].alignment(), 2);
        set.styles[0].set_alignment(8);
        let mut written = header.to_string();
        set.write_into_header(&mut written);
        assert!(written.contains("[V4 Styles]"));
        assert!(written.contains(",8,10,10,10,0,1"));
    }

    #[test]
    fn rebases_between_formats() {
        let source = AssStyle::new_default(&standard_format());
        let ssa = vec!["Name".to_string(), "Fontname".to_string()];
        let rebased = source.rebased(&ssa);
        assert_eq!(rebased.name(), "Default");
        assert_eq!(rebased.font_name(), "Arial");
        assert!(!rebased.has_field("Fontsize"));
    }

    #[test]
    fn unique_names_avoid_collisions() {
        let mut set = AssStyleSet::with_default_style();
        assert_eq!(set.unique_name("Default"), "Default - Copy");
        let mut copy = set.styles[0].clone();
        copy.set_name("Default - Copy");
        set.styles.push(copy);
        assert_eq!(set.unique_name("Default"), "Default - Copy (2)");
    }

    #[test]
    fn moves_and_sorts_styles() {
        let mut set = AssStyleSet::standard();
        for name in ["Charlie", "alpha", "Bravo"] {
            let mut style = AssStyle::new_default(&set.format);
            style.set_name(name);
            set.styles.push(style);
        }
        set.move_style(2, StyleMove::Top);
        assert_eq!(set.styles[0].name(), "Bravo");
        set.move_style(0, StyleMove::Down);
        assert_eq!(set.styles[1].name(), "Bravo");
        set.move_style(0, StyleMove::Sort);
        assert_eq!(
            set.names(),
            vec!["alpha", "Bravo", "Charlie"],
            "sorting is case-insensitive"
        );
    }

    #[test]
    fn writes_override_colour_tags() {
        let color = AssColor {
            r: 1,
            g: 2,
            b: 3,
            a: 0x80,
        };
        assert_eq!(color.to_ass(), "&H80030201");
        assert_eq!(color.to_override_color(), "&H030201&");
        assert_eq!(color.to_override_alpha(), "&H80&");
    }

    #[test]
    fn catalog_round_trips() {
        let path = std::env::temp_dir().join(format!(
            "gpui-video-player-style-test-{}.sty",
            std::process::id()
        ));
        let catalog = StyleCatalog {
            name: "Test".to_string(),
            path: path.clone(),
            styles: AssStyleSet::with_default_style(),
        };
        catalog.save().unwrap();

        let bytes = std::fs::read(&path).unwrap();
        assert!(bytes.starts_with(&[0xEF, 0xBB, 0xBF]));

        let loaded = StyleCatalog::read("Test".to_string(), path.clone());
        assert_eq!(loaded.styles.styles.len(), 1);
        assert_eq!(loaded.styles.styles[0].name(), "Default");

        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn parses_catalog_with_section_header() {
        let text = "\u{feff}[V4+ Styles]\nFormat: Name, Fontname, Fontsize\nStyle: Sign,Arial,40\n";
        let set = AssStyleSet::parse_catalog(text);
        assert_eq!(set.styles.len(), 1);
        assert_eq!(set.styles[0].name(), "Sign");
        assert_eq!(set.styles[0].font_size(), 40.0);
    }

    #[test]
    fn renames_override_tags() {
        let text = "{\\rSign}Hello {\\i1}world{\\r}";
        assert!(text_uses_style(text, "Sign"));
        assert!(!text_uses_style(text, "Sig"));
        assert_eq!(
            rename_style_in_text(text, "Sign", "Title"),
            "{\\rTitle}Hello {\\i1}world{\\r}"
        );
    }

    #[test]
    fn colour_parsing_matches_ass_byte_order() {
        let color = AssColor::parse("&H80FF4020").unwrap();
        assert_eq!(
            (color.r, color.g, color.b, color.a),
            (0x20, 0x40, 0xFF, 0x80)
        );
        assert_eq!(color.to_ass(), "&H80FF4020");
        assert_eq!(AssColor::parse("&HFFFFFF").unwrap(), AssColor::WHITE);
    }

    #[test]
    fn format_number_keeps_fractions_short() {
        assert_eq!(format_number(52.0), "52");
        assert_eq!(format_number(52.5), "52.5");
        assert_eq!(format_number(-0.0), "0");
        assert_eq!(format_number(1.2345), "1.234");
    }
}
