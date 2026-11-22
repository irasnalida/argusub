//! A minimal libass renderer shared by the subtitle editor and the video surface.
//!
//! Most of the app's ASS model lives in `argusub`; this crate only owns the C
//! library handles and the bitmap conversion so the same renderer can live on
//! the video thread when subtitles are composited into the swap chain.

mod ffi;
mod renderer;

pub use renderer::{AssBitmap, AssRenderer, Rendered};
