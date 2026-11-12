#![allow(non_camel_case_types, non_snake_case, dead_code)]
//! Minimal hand-written bindings for the parts of libass this app uses (libass 0.15+).

use std::os::raw::{c_char, c_int, c_longlong, c_uchar, c_void};

#[repr(C)]
pub struct ASS_Library {
    _private: [u8; 0],
}

#[repr(C)]
pub struct ASS_Renderer {
    _private: [u8; 0],
}

/// Only the leading fields are declared; the struct is always accessed through a pointer
/// returned by libass, so the unknown tail does not matter.
#[repr(C)]
pub struct ASS_Track {
    pub n_styles: c_int,
    pub max_styles: c_int,
    pub n_events: c_int,
    pub max_events: c_int,
    pub styles: *mut c_void,
    pub events: *mut ASS_Event,
}

#[repr(C)]
pub struct ASS_Event {
    pub Start: c_longlong,    // ms
    pub Duration: c_longlong, // ms
    pub ReadOrder: c_int,
    pub Layer: c_int,
    pub Style: c_int,
    pub Name: *mut c_char,
    pub MarginL: c_int,
    pub MarginR: c_int,
    pub MarginV: c_int,
    pub Effect: *mut c_char,
    pub Text: *mut c_char,
    pub render_priv: *mut c_void,
}

#[repr(C)]
pub struct ASS_Image {
    pub w: c_int,
    pub h: c_int,
    pub stride: c_int,
    /// 8-bit coverage mask, `stride * h` bytes.
    pub bitmap: *mut c_uchar,
    /// `0xRRGGBBAA`, where AA is *transparency* (0 = opaque, 255 = invisible).
    pub color: u32,
    pub dst_x: c_int,
    pub dst_y: c_int,
    pub next: *mut ASS_Image,
    pub type_: c_int,
}

pub const ASS_FONTPROVIDER_AUTODETECT: c_int = 1;

unsafe extern "C" {
    pub fn ass_library_init() -> *mut ASS_Library;
    pub fn ass_library_done(library: *mut ASS_Library);
    pub fn ass_set_extract_fonts(library: *mut ASS_Library, extract: c_int);

    pub fn ass_renderer_init(library: *mut ASS_Library) -> *mut ASS_Renderer;
    pub fn ass_renderer_done(renderer: *mut ASS_Renderer);
    pub fn ass_set_frame_size(renderer: *mut ASS_Renderer, w: c_int, h: c_int);
    pub fn ass_set_storage_size(renderer: *mut ASS_Renderer, w: c_int, h: c_int);
    pub fn ass_set_fonts(
        renderer: *mut ASS_Renderer,
        default_font: *const c_char,
        default_family: *const c_char,
        default_font_provider: c_int,
        config: *const c_char,
        update: c_int,
    );

    pub fn ass_read_memory(
        library: *mut ASS_Library,
        buf: *mut c_char,
        bufsize: usize,
        codepage: *const c_char,
    ) -> *mut ASS_Track;
    pub fn ass_free_track(track: *mut ASS_Track);

    pub fn ass_render_frame(
        renderer: *mut ASS_Renderer,
        track: *mut ASS_Track,
        now: c_longlong,
        detect_change: *mut c_int,
    ) -> *mut ASS_Image;
}
