use gpui_kit::{SharedString, div, prelude::*, px};

pub const TITLEBAR: u32 = 0x121316;
pub const BG: u32 = 0x17181c;
pub const PANEL: u32 = 0x1c1e23;
pub const PANEL_HI: u32 = 0x262930;
pub const BORDER: u32 = 0x2a2d35;
pub const TEXT: u32 = 0xd4d7de;
pub const TEXT_DIM: u32 = 0x7f8594;
pub const ACCENT: u32 = 0x3b82f6;
/// Accent for text on dark panels; [`ACCENT`] is tuned for fills and borders.
pub const ACCENT_TEXT: u32 = 0x60a5fa;

// Cue table row states.
pub const ROW_SELECTED: u32 = 0x213c2c;
pub const ROW_ACTIVE: u32 = 0x3a3620;

pub const UI_FONT: &str = "Inter";
pub const TAG_FONT: &str = "Consolas";

// ASS override tags in the cue editor's syntax highlighting.
pub const ASS_TAG_NAME: u32 = ACCENT_TEXT;
pub const ASS_TAG_PARAM: u32 = 0x9ece6a;
pub const ASS_TAG_COLOR: u32 = 0xe0af68;
pub const ASS_TAG_PUNCT: u32 = TEXT_DIM;
pub const ASS_TAG_ESCAPE: u32 = 0x7dcfff;
pub const ASS_TAG_ERROR: u32 = 0xf87171;

// Layout (px). The render() height math uses these.
pub const TITLEBAR_H: f32 = 32.;
pub const SIDE_W: f32 = 342.;
pub const TABLE_H: f32 = 260.;
pub const TRANSPORT_H: f32 = 32.;
pub const STATUS_H: f32 = 25.;
pub const GLOBAL_H: f32 = 10.;
pub const TOOLBAR_H: f32 = 30.;
pub const TOOLBAR_W: f32 = 40.;
pub const TIMELINE_PANEL_H: f32 = 180.;
pub const CUE_EDITOR_H: f32 = 220.;
pub const DICTIONARY_W: f32 = 342.;

pub fn cell(width: f32, text: impl Into<SharedString>) -> gpui_kit::Div {
    div().w(px(width)).flex_none().child(text.into())
}
