//! Pre-rendered spectrum and bar bitmaps.

use std::sync::Arc;

use gpui_kit::RenderImage;
use image::{Frame, RgbaImage};

use super::{
    BAR_W, SPECTRUM_SIZE,
    color::{SpectrumMode, hsv_to_rgb, sample_spectrum},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct SpectrumKey {
    pub(super) mode: SpectrumMode,
    pub(super) quantized_z: u16,
    pub(super) scale: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct AxisKey {
    pub(super) mode: SpectrumMode,
    pub(super) quantized_x: u16,
    pub(super) quantized_y: u16,
    pub(super) scale: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct AlphaKey {
    pub(super) r: u8,
    pub(super) g: u8,
    pub(super) b: u8,
    pub(super) scale: u32,
}

pub(super) fn scaled_pixels(logical: f32, scale: f32) -> usize {
    (logical * scale).ceil().max(1.0) as usize
}

pub(super) fn build_spectrum_image(mode: SpectrumMode, z: f32, scale: f32) -> Arc<RenderImage> {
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

pub(super) fn build_axis_image(mode: SpectrumMode, x: f32, y: f32, scale: f32) -> Arc<RenderImage> {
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

pub(super) fn build_alpha_image(r: u8, g: u8, b: u8, scale: f32) -> Arc<RenderImage> {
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
