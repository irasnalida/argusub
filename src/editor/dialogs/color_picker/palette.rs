//! Session-wide colour palette.

use std::sync::OnceLock;

use parking_lot::Mutex;

use crate::ass::AssColor;

const PALETTE_LEN: usize = 24;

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

pub(super) fn palette_snapshot() -> Vec<AssColor> {
    session_palette_store().lock().clone()
}

fn push_recent_color(palette: &mut Vec<AssColor>, color: AssColor) {
    if let Some(pos) = palette.iter().position(|&existing| existing == color) {
        palette.remove(pos);
    }
    palette.insert(0, color);
    palette.truncate(PALETTE_LEN);
}

pub(super) fn record_session_color(color: AssColor) {
    let mut palette = session_palette_store().lock();
    push_recent_color(&mut palette, color);
}

/// Applies a palette swatch's RGB while keeping the picker's current alpha.
pub(super) fn palette_color(swatch: AssColor, current_alpha: u8) -> AssColor {
    AssColor {
        a: current_alpha,
        ..swatch
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
