//! Gemini OCR for a drawn video region.
//!
//! The API key is passed in by the editor after reading it from Windows
//! Credential Manager. This module never looks at environment variables.

use anyhow::{Context as _, Result, bail};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use gpui_video::CapturedFrame;
use image::{RgbaImage, imageops};
use serde::Deserialize;

pub const DEFAULT_GEMINI_MODEL: &str = "gemini-3.1-flash-lite";
pub const DEFAULT_TARGET_LANGUAGE: &str = "English";

/// A normalized rectangle inside the video frame, used for the OCR crop.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct OcrArea {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl OcrArea {
    pub fn is_empty(&self) -> bool {
        self.w <= 0.0 || self.h <= 0.0
    }
}

#[derive(Clone, Debug, Default)]
pub struct OcrResult {
    pub text: String,
    pub translation: String,
}

#[derive(Deserialize, Default)]
struct OcrJson {
    #[serde(default)]
    text: String,
    #[serde(default)]
    translation: String,
}

pub fn recognize_frame(
    api_key: &str,
    model: &str,
    target_language: &str,
    frame: &CapturedFrame,
    area: OcrArea,
) -> Result<OcrResult> {
    let api_key = api_key.trim();
    if api_key.is_empty() {
        bail!("Gemini API key is not configured");
    }
    if area.is_empty() {
        bail!("the selected OCR area is empty");
    }

    let cropped = crop_bgra(frame, area)?;
    let image = if cropped.width() < 900 {
        let height = ((cropped.height() as f32 * 900.0) / cropped.width() as f32)
            .round()
            .max(1.0) as u32;
        imageops::resize(&cropped, 900, height, imageops::FilterType::Lanczos3)
    } else {
        cropped
    };

    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 90)
        .encode_image(&image)
        .context("encoding OCR crop as JPEG")?;
    let data = STANDARD.encode(&jpeg);

    let url =
        format!("https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent");
    let payload = serde_json::json!({
        "contents": [{
            "parts": [
                {
                    "text": format!(
                        "Extract the text from this image and translate it into {target_language}. Return ONLY valid JSON with keys \"text\" and \"translation\". If there is no text, return empty strings."
                    )
                },
                {
                    "inline_data": {
                        "mime_type": "image/jpeg",
                        "data": data,
                    }
                }
            ]
        }],
        "generationConfig": {
            "response_mime_type": "application/json",
            "response_schema": {
                "type": "OBJECT",
                "properties": {
                    "text": { "type": "STRING" },
                    "translation": { "type": "STRING" }
                },
                "required": ["text", "translation"]
            }
        }
    });

    // The key travels in a header rather than the query string so it cannot end
    // up in a URL log.
    let response = match ureq::post(&url)
        .set("Content-Type", "application/json")
        .set("x-goog-api-key", api_key)
        .send_json(payload)
    {
        Ok(response) => response,
        Err(ureq::Error::Status(code, response)) => {
            let body = response.into_string().unwrap_or_default();
            bail!("Gemini API error {code}: {body}");
        }
        Err(error) => bail!("Gemini request failed: {error}"),
    };
    let body = response
        .into_string()
        .context("reading Gemini response body")?;
    let value: serde_json::Value =
        serde_json::from_str(&body).context("parsing Gemini response")?;
    let raw = value
        .pointer("/candidates/0/content/parts/0/text")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("{}");
    let parsed: OcrJson = serde_json::from_str(strip_code_fence(raw)).unwrap_or_default();
    Ok(OcrResult {
        text: parsed.text.trim().to_string(),
        translation: parsed.translation.trim().to_string(),
    })
}

fn crop_bgra(frame: &CapturedFrame, area: OcrArea) -> Result<RgbaImage> {
    let width = frame.width as f32;
    let height = frame.height as f32;
    let x0 = (area.x.clamp(0.0, 1.0) * width).floor() as u32;
    let y0 = (area.y.clamp(0.0, 1.0) * height).floor() as u32;
    let x1 = ((area.x + area.w).clamp(0.0, 1.0) * width).ceil() as u32;
    let y1 = ((area.y + area.h).clamp(0.0, 1.0) * height).ceil() as u32;
    if x1 <= x0 || y1 <= y0 {
        bail!("the selected OCR area is empty");
    }
    let crop_w = x1 - x0;
    let crop_h = y1 - y0;
    let stride = frame.width as usize * 4;
    let mut rgba = vec![0u8; crop_w as usize * crop_h as usize * 4];
    for y in 0..crop_h as usize {
        let src_row = (y0 as usize + y) * stride + x0 as usize * 4;
        let dst_row = y * crop_w as usize * 4;
        for x in 0..crop_w as usize {
            let src = src_row + x * 4;
            let dst = dst_row + x * 4;
            rgba[dst] = frame.bgra[src + 2];
            rgba[dst + 1] = frame.bgra[src + 1];
            rgba[dst + 2] = frame.bgra[src];
            rgba[dst + 3] = frame.bgra[src + 3];
        }
    }
    RgbaImage::from_raw(crop_w, crop_h, rgba).context("building OCR crop image")
}

fn strip_code_fence(raw: &str) -> &str {
    let raw = raw.trim();
    let Some(rest) = raw.strip_prefix("```") else {
        return raw;
    };
    let rest = rest.strip_prefix("json").unwrap_or(rest).trim_start();
    rest.strip_suffix("```").unwrap_or(rest).trim()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn frame() -> CapturedFrame {
        // 2x2 BGRA: red, green, blue, white.
        let pixels = vec![
            0, 0, 255, 255, // red (BGR)
            0, 255, 0, 255, // green
            255, 0, 0, 255, // blue
            255, 255, 255, 255,
        ];
        CapturedFrame {
            width: 2,
            height: 2,
            bgra: Arc::new(pixels),
        }
    }

    #[test]
    fn crops_and_converts_bgra_to_rgba() {
        let image = crop_bgra(
            &frame(),
            OcrArea {
                x: 0.0,
                y: 0.0,
                w: 1.0,
                h: 1.0,
            },
        )
        .unwrap();
        assert_eq!(image.dimensions(), (2, 2));
        assert_eq!(image.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(image.get_pixel(1, 0).0, [0, 255, 0, 255]);
    }

    #[test]
    fn rejects_empty_areas() {
        assert!(
            crop_bgra(
                &frame(),
                OcrArea {
                    x: 0.5,
                    y: 0.5,
                    w: 0.0,
                    h: 0.5,
                },
            )
            .is_err()
        );
    }

    #[test]
    fn strips_markdown_fences() {
        assert_eq!(
            strip_code_fence("```json\n{\"text\":\"hi\"}\n```"),
            "{\"text\":\"hi\"}"
        );
        assert_eq!(strip_code_fence("{\"text\":\"hi\"}"), "{\"text\":\"hi\"}");
    }
}
