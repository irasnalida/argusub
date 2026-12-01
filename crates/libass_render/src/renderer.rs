//! libass-backed subtitle renderer.
//!
//! libass has no API for mutating event text after the first render, so the editor publishes
//! the script it wants drawn and the renderer reloads it with `ass_read_memory`.

use std::ptr;

use anyhow::{Result, bail};

use super::ffi;

pub struct AssRenderer {
    library: *mut ffi::ASS_Library,
    renderer: *mut ffi::ASS_Renderer,
    track: *mut ffi::ASS_Track,
    /// Old track kept alive until the next render, because libass may still reference it.
    pending_free: *mut ffi::ASS_Track,
    /// (frame size, storage size) last given to libass.
    sizes: ((i32, i32), (i32, i32)),
    /// Render even when libass reports no change (after a reload or resize).
    force: bool,
}

/// A rendered subtitle frame, cropped to the area that actually contains pixels.
pub struct AssBitmap {
    /// Top-left of the bitmap inside the libass frame (physical pixels).
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    /// Straight-alpha BGRA, `w * h * 4` bytes.
    pub bgra: Vec<u8>,
}

pub enum Rendered {
    /// Same picture as the previous call; keep showing the old bitmap.
    Unchanged,
    /// Nothing to draw at this time.
    Blank,
    Bitmap(AssBitmap),
}

// SAFETY: the handles are opaque libass objects with no thread affinity. The
// only cross-thread move in this app is the one-time hand-off from the font
// warm-up thread to the video thread, after which exactly one thread owns and
// uses the renderer (and drops it). It is never accessed concurrently.
unsafe impl Send for AssRenderer {}

impl AssRenderer {
    pub fn new() -> Result<Self> {
        // SAFETY: Initializes an `ASS_Library` and `ASS_Renderer` with a
        // static NUL-terminated fallback font name; null init results are
        // checked and cleaned up on failure.
        unsafe {
            let library = ffi::ass_library_init();
            if library.is_null() {
                bail!("ass_library_init failed");
            }
            // Use fonts embedded in the [Fonts] section of the script.
            ffi::ass_set_extract_fonts(library, 1);

            let renderer = ffi::ass_renderer_init(library);
            if renderer.is_null() {
                ffi::ass_library_done(library);
                bail!("ass_renderer_init failed");
            }
            ffi::ass_set_fonts(
                renderer,
                ptr::null(),
                c"Arial".as_ptr(),
                ffi::ASS_FONTPROVIDER_AUTODETECT,
                ptr::null(),
                1,
            );

            Ok(Self {
                library,
                renderer,
                track: ptr::null_mut(),
                pending_free: ptr::null_mut(),
                sizes: ((0, 0), (0, 0)),
                force: true,
            })
        }
    }

    /// Replaces the current script. `script` must be UTF-8 ASS; `ass_read_memory` copies it.
    pub fn load(&mut self, script: &str) -> Result<()> {
        let mut bytes = script.as_bytes().to_vec();
        // SAFETY: `self.library` is live and `bytes` is valid for `bytes.len()`
        // bytes during the call (`ass_read_memory` copies the buffer).
        let track = unsafe {
            ffi::ass_read_memory(
                self.library,
                bytes.as_mut_ptr().cast(),
                bytes.len(),
                ptr::null(),
            )
        };
        if track.is_null() {
            bail!("libass could not parse the script");
        }
        // SAFETY: Exclusive `&mut self` guarantees no concurrent access to
        // `pending_free` or `track`; any previous `pending_free` is freed once.
        unsafe {
            self.free_pending();
            if !self.track.is_null() {
                self.pending_free = self.track;
            }
        }
        self.track = track;
        self.sizes = ((0, 0), (0, 0));
        self.force = true;
        Ok(())
    }

    /// Releases the current track; later renders are blank until a new script loads.
    pub fn clear(&mut self) {
        // SAFETY: `self.track` and `self.pending_free` are non-null only when
        // owned by `self`, and each is freed at most once before nulling.
        unsafe {
            if !self.track.is_null() {
                ffi::ass_free_track(self.track);
            }
            self.track = ptr::null_mut();
            self.free_pending();
        }
        self.force = true;
    }

    /// `frame` is the size the subtitles are drawn at (the displayed video, in physical
    /// pixels); `storage` is the native video size, which libass uses to scale blur/outlines.
    pub fn set_size(&mut self, frame: (i32, i32), storage: (i32, i32)) {
        if self.sizes != (frame, storage) {
            // SAFETY: `self.renderer` is live and uniquely accessed via `&mut self`.
            unsafe {
                ffi::ass_set_frame_size(self.renderer, frame.0, frame.1);
                ffi::ass_set_storage_size(self.renderer, storage.0, storage.1);
            }
            self.sizes = (frame, storage);
        }
    }

    /// Sets both sizes and renders one frame, for callers that own the whole frame.
    pub fn render_at(&mut self, now_ms: i64, frame: (i32, i32), storage: (i32, i32)) -> Rendered {
        self.set_size(frame, storage);
        self.render(now_ms)
    }

    pub fn render(&mut self, now_ms: i64) -> Rendered {
        if self.track.is_null() {
            return Rendered::Blank;
        }
        let (frame_w, frame_h) = self.sizes.0;
        if frame_w <= 0 || frame_h <= 0 {
            return Rendered::Blank;
        }
        // SAFETY: `self.renderer` and `self.track` are live and non-null, and
        // `build_bitmap` only borrows the returned `ASS_Image` list before the
        // next libass call (`free_pending`).
        unsafe {
            let mut change = 0;
            let first = ffi::ass_render_frame(self.renderer, self.track, now_ms, &mut change);
            if change == 0 && !self.force {
                return Rendered::Unchanged;
            }
            self.force = false;
            let rendered = build_bitmap(first, frame_w, frame_h);
            self.free_pending();
            rendered
        }
    }

    unsafe fn free_pending(&mut self) {
        if !self.pending_free.is_null() {
            // SAFETY: `self.pending_free` is a valid, unfreed `ASS_Track`
            // uniquely owned by `self` and nulled immediately after freeing.
            unsafe {
                ffi::ass_free_track(self.pending_free);
            }
            self.pending_free = ptr::null_mut();
        }
    }
}

unsafe fn build_bitmap(first: *mut ffi::ASS_Image, frame_w: i32, frame_h: i32) -> Rendered {
    // Bounding box of everything libass wants drawn.
    let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    let mut p = first;
    while !p.is_null() {
        // SAFETY: `p` is a non-null node in the linked list returned by
        // `ass_render_frame`, valid until the next libass call.
        let image = unsafe { &*p };
        if image.w > 0 && image.h > 0 {
            x0 = x0.min(image.dst_x);
            y0 = y0.min(image.dst_y);
            x1 = x1.max(image.dst_x + image.w);
            y1 = y1.max(image.dst_y + image.h);
        }
        p = image.next;
    }
    let (x0, y0) = (x0.max(0), y0.max(0));
    let (x1, y1) = (x1.min(frame_w), y1.min(frame_h));
    if x0 >= x1 || y0 >= y1 {
        return Rendered::Blank;
    }

    let (w, h) = ((x1 - x0) as u32, (y1 - y0) as u32);
    let mut buf = vec![0u8; (w * h * 4) as usize];

    let mut p = first;
    while !p.is_null() {
        // SAFETY: `p` is a non-null node in the `ASS_Image` linked list.
        let image = unsafe { &*p };
        p = image.next;
        if image.w <= 0 || image.h <= 0 || image.bitmap.is_null() || image.stride < image.w {
            continue;
        }

        let c = image.color;
        let (sr, sg, sb) = ((c >> 24) & 0xff, (c >> 16) & 0xff, (c >> 8) & 0xff);
        let opacity = 255 - (c & 0xff);

        for row in 0..image.h {
            let dy = image.dst_y + row - y0;
            if dy < 0 || dy >= h as i32 {
                continue;
            }
            // SAFETY: `image.bitmap` is valid for `image.h` rows of `image.stride`
            // bytes (`0 <= row < image.h` and `image.stride >= image.w > 0`).
            let src_row = unsafe { image.bitmap.add((row * image.stride) as usize) };
            for col in 0..image.w {
                let dx = image.dst_x + col - x0;
                if dx < 0 || dx >= w as i32 {
                    continue;
                }
                // SAFETY: `0 <= col < image.w <= image.stride`, so `src_row.add(col)`
                // stays within the current row of `image.bitmap`.
                let coverage = u32::from(unsafe { *src_row.add(col as usize) });
                let a = (coverage * opacity + 127) / 255;
                if a == 0 {
                    continue;
                }
                let i = ((dy as u32 * w + dx as u32) * 4) as usize;
                let inv = 255 - a;
                // "over" operator on premultiplied colour.
                let over = |dst: u8, src: u32| -> u8 {
                    ((src * a + 127) / 255 + (u32::from(dst) * inv + 127) / 255).min(255) as u8
                };
                buf[i] = over(buf[i], sb);
                buf[i + 1] = over(buf[i + 1], sg);
                buf[i + 2] = over(buf[i + 2], sr);
                buf[i + 3] = (a + (u32::from(buf[i + 3]) * inv + 127) / 255).min(255) as u8;
            }
        }
    }

    // GPUI draws images with straight-alpha blending and expects BGRA.
    unpremultiply_bgra(&mut buf);

    Rendered::Bitmap(AssBitmap {
        x: x0,
        y: y0,
        w,
        h,
        bgra: buf,
    })
}

fn unpremultiply_bgra(buf: &mut [u8]) {
    for px in buf.as_chunks_mut::<4>().0 {
        let a = u32::from(px[3]);
        if a > 0 && a < 255 {
            for channel in &mut px[..3] {
                *channel = ((u32::from(*channel) * 255) / a).min(255) as u8;
            }
        }
    }
}

impl Drop for AssRenderer {
    fn drop(&mut self) {
        // SAFETY: `self` owns `track`, `pending_free`, `renderer`, and `library`
        // exclusively and releases each in reverse initialization order once.
        unsafe {
            if !self.track.is_null() {
                ffi::ass_free_track(self.track);
            }
            self.free_pending();
            ffi::ass_renderer_done(self.renderer);
            ffi::ass_library_done(self.library);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCRIPT: &str = "[Script Info]\n\
ScriptType: v4.00+\n\
PlayResX: 640\n\
PlayResY: 360\n\
\n\
[V4+ Styles]\n\
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n\
Style: Default,Arial,40,&H00FFFFFF,&H000000FF,&H00000000,&H80000000,0,0,0,0,100,100,0,0,1,2,1,2,10,10,10,1\n\
\n\
[Events]\n\
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n\
Dialogue: 0,0:00:00.50,0:00:02.00,Default,,0,0,0,,one\n\
Dialogue: 0,0:00:02.00,0:00:04.50,Default,,0,0,0,,two\n";

    fn script(text: &str) -> String {
        SCRIPT.replace(",,one", &format!(",,{text}"))
    }

    #[test]
    fn renders_a_script() {
        let mut renderer = AssRenderer::new().unwrap();
        renderer.load(SCRIPT).unwrap();
        renderer.set_size((640, 360), (640, 360));
        match renderer.render(1_000) {
            Rendered::Bitmap(bitmap) => assert!(bitmap.w > 0 && bitmap.h > 0),
            Rendered::Blank | Rendered::Unchanged => panic!("the cue was not drawn"),
        }
    }

    #[test]
    fn renders_cues_at_their_times() {
        let mut renderer = AssRenderer::new().unwrap();
        renderer.load(SCRIPT).unwrap();
        renderer.set_size((800, 450), (640, 360));

        assert!(matches!(renderer.render(0), Rendered::Blank));
        match renderer.render(1_000) {
            Rendered::Bitmap(bitmap) => assert!(bitmap.w > 0 && bitmap.h > 0),
            Rendered::Blank | Rendered::Unchanged => panic!("first cue was not drawn"),
        }
        match renderer.render(3_000) {
            Rendered::Bitmap(bitmap) => assert!(bitmap.w > 0 && bitmap.h > 0),
            Rendered::Blank | Rendered::Unchanged => panic!("second cue was not drawn"),
        }
        assert!(matches!(renderer.render(9_000), Rendered::Blank));
    }

    #[test]
    fn reloads_scripts_in_one_renderer() {
        let mut renderer = AssRenderer::new().unwrap();
        renderer.load(&script("first")).unwrap();
        renderer.set_size((640, 360), (640, 360));
        assert!(matches!(renderer.render(1_000), Rendered::Bitmap(_)));

        // The same renderer accepts a replacement script; the previous track is
        // only released after this render.
        renderer.load(&script("second")).unwrap();
        renderer.set_size((640, 360), (640, 360));
        assert!(matches!(renderer.render(1_000), Rendered::Bitmap(_)));
        assert!(matches!(renderer.render(5_000), Rendered::Blank));
    }

    #[test]
    fn clears_the_current_track() {
        let mut renderer = AssRenderer::new().unwrap();
        renderer.load(SCRIPT).unwrap();
        renderer.set_size((640, 360), (640, 360));
        assert!(matches!(renderer.render(1_000), Rendered::Bitmap(_)));

        renderer.clear();
        assert!(matches!(renderer.render(1_000), Rendered::Blank));
    }

    #[test]
    fn converts_premultiplied_bgra_to_straight_alpha() {
        let mut pixels = [32, 64, 128, 128, 32, 64, 128, 255, 32, 64, 128, 0];
        unpremultiply_bgra(&mut pixels);
        assert_eq!(&pixels[..4], &[63, 127, 255, 128]);
        assert_eq!(&pixels[4..8], &[32, 64, 128, 255]);
        assert_eq!(&pixels[8..], &[32, 64, 128, 0]);
    }
}
