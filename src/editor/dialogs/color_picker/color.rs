//! Colour conversions, spectrum sampling, and hex parsing.

use crate::ass::AssColor;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SpectrumMode {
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
    pub(super) const ALL: [Self; 9] = [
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

    pub(super) fn label(self) -> &'static str {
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

    pub(super) fn from_index(index: usize) -> Option<Self> {
        Self::ALL.get(index).copied()
    }
}

pub(super) fn sample_spectrum(mode: SpectrumMode, x: f32, y: f32, z: f32) -> (u8, u8, u8) {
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

pub(super) fn rgb_to_hsv(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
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

pub(super) fn hsv_to_rgb(h_deg: f32, s: f32, v: f32) -> (u8, u8, u8) {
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

pub(super) fn rgb_to_hsl(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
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

pub(super) fn format_html_hex(color: AssColor) -> String {
    format!("#{:02X}{:02X}{:02X}", color.r, color.g, color.b)
}

pub(super) fn parse_html_hex(value: &str, fallback_ass_alpha: u8) -> Option<AssColor> {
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
