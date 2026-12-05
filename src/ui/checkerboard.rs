use gpui_kit::{Bounds, IntoElement, canvas, fill, point, prelude::*, px, rgb, size};

/// Paints a two-tone transparency checkerboard filling its parent.
pub fn checkerboard(cell: f32, light: u32, dark: u32) -> impl IntoElement {
    canvas(
        |bounds, _, _| bounds,
        move |bounds, _, window, _| {
            let width = f32::from(bounds.size.width);
            let height = f32::from(bounds.size.height);
            let cols = (width / cell).ceil() as usize;
            let rows = (height / cell).ceil() as usize;
            for row in 0..rows {
                for col in 0..cols {
                    let x = col as f32 * cell;
                    let y = row as f32 * cell;
                    let w = cell.min(width - x);
                    let h = cell.min(height - y);
                    if w <= 0. || h <= 0. {
                        continue;
                    }
                    let color = if (row + col) % 2 == 0 { light } else { dark };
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

/// Small checkerboard used behind colour swatches.
pub fn swatch_checkerboard() -> impl IntoElement {
    checkerboard(6., 0x3b3e45, 0x26282d)
}

/// Larger checkerboard used behind the style preview.
pub fn preview_checkerboard() -> impl IntoElement {
    checkerboard(12., 0x34373d, 0x26282d)
}
