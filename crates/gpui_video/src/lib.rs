//! A video surface for GPUI Fast on Windows.
//!
//! FFmpeg decodes with D3D11VA into textures on a D3D11 device this crate owns.
//! A `ID3D11VideoProcessor` converts each frame to BGRA straight into a
//! composition swap chain, which is the content of a DirectComposition visual
//! GPUI Fast hosts between its base content and its overlays (see
//! `gpui::WindowComposition`). Frames never reach the CPU, and none of GPUI's
//! renderer is involved, so GPUI menus, popovers and dialogs still draw above
//! the video.
//!
//! When D3D11VA is unavailable (no device, unsupported codec or profile), the
//! same pipeline runs from software-decoded frames: the planes are uploaded as
//! NV12 and converted by the same video processor.
//!
//! With the `subtitles` feature, the player thread can also render an ASS
//! script with libass for each frame's exact timestamp and composite the bitmap
//! into the same swap-chain buffer, so subtitles and video are presented
//! together. libass warms up on its own thread at session start.
//!
//! The crate is empty on other platforms.
//!
//! ```text
//! cargo run -p gpui_video --release --example player -- path\to\video.mp4
//! ```

#[cfg(target_os = "windows")]
mod audio;
#[cfg(target_os = "windows")]
mod decoder;
#[cfg(target_os = "windows")]
mod hw;
#[cfg(target_os = "windows")]
mod notify;
#[cfg(target_os = "windows")]
mod overlay_gpu;
#[cfg(target_os = "windows")]
mod render;
#[cfg(all(target_os = "windows", feature = "subtitles"))]
mod subtitle_overlay;
#[cfg(target_os = "windows")]
mod surface;

#[cfg(target_os = "windows")]
pub use decoder::CacheStats;
#[cfg(target_os = "windows")]
pub use decoder::ColorInfo;
#[cfg(target_os = "windows")]
pub use decoder::{CapturedFrame, capture_frame};
#[cfg(target_os = "windows")]
pub use notify::{ChangedFuture, VideoEvents};
#[cfg(target_os = "windows")]
pub use surface::{VideoElement, VideoSurface, video};
