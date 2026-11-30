//! Subtitle rendering for the video thread.
//!
//! The renderer is warmed on its own thread (font enumeration is the slow part
//! of libass initialization) and then handed to the video thread, which renders
//! the overlay for each presented frame's exact timestamp.

use std::{
    sync::{
        atomic::Ordering,
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
};

use libass_render::{AssRenderer, Rendered};

use crate::{decoder::Shared, overlay_gpu::OverlayFrame, render::fit};

pub(crate) struct SubtitleOverlay {
    renderer: Option<AssRenderer>,
    warm: Option<Receiver<Result<AssRenderer, String>>>,
    /// The script generation already loaded into the renderer.
    applied_gen: u64,
    /// The script changed (or the renderer just became ready): render next time.
    dirty: bool,
    cache: Option<OverlayFrame>,
    next_generation: u64,
    geometry: Option<((i32, i32), (i32, i32))>,
    last_pts: Option<i64>,
    failed: bool,
}

impl SubtitleOverlay {
    pub(crate) fn new() -> Self {
        let (sender, receiver) = mpsc::channel();
        let warm = thread::Builder::new()
            .name("libass-warmup".into())
            .spawn(move || {
                let result = AssRenderer::new().map_err(|error| format!("{error:#}"));
                let _ = sender.send(result);
            })
            .ok()
            .map(|_| receiver);

        Self {
            renderer: None,
            warm,
            applied_gen: 0,
            dirty: true,
            cache: None,
            next_generation: 0,
            geometry: None,
            last_pts: None,
            failed: false,
        }
    }

    /// Loads a new script and reports whether a paused frame must be re-presented.
    pub(crate) fn sync(&mut self, shared: &Shared) -> bool {
        if self.failed {
            return false;
        }
        let mut changed = self.poll();

        let generation = shared.subtitles_gen.load(Ordering::Relaxed);
        if generation == self.applied_gen {
            return changed;
        }
        let Some(renderer) = self.renderer.as_mut() else {
            // The script is kept; it loads as soon as the warm-up finishes.
            return changed;
        };
        let script = shared.subtitles.lock().clone();
        match script {
            Some(script) => {
                if let Err(error) = renderer.load(&script) {
                    log::error!("loading subtitle script: {error:#}");
                }
            }
            None => renderer.clear(),
        }
        self.applied_gen = generation;
        self.dirty = true;
        self.cache = None;
        changed = true;
        changed
    }

    /// The overlay for `pts_us`, or `None` when nothing is on screen.
    ///
    /// The frame position is in swapchain pixels; libass draws into the same
    /// fitted rectangle the video processor uses, then the bitmap is offset by
    /// that rectangle's origin.
    pub(crate) fn frame(
        &mut self,
        pts_us: i64,
        source: (u32, u32),
        display: (u32, u32),
    ) -> Option<&OverlayFrame> {
        let renderer = self.renderer.as_mut()?;
        let destination = fit(source, display);
        let frame = (
            (destination.right - destination.left).max(1),
            (destination.bottom - destination.top).max(1),
        );
        let geometry = (frame, (source.0 as i32, source.1 as i32));
        let geometry_changed = self.geometry != Some(geometry);
        if !self.dirty && !geometry_changed && self.last_pts == Some(pts_us) {
            return self.cache.as_ref();
        }
        self.geometry = Some(geometry);
        self.last_pts = Some(pts_us);
        self.dirty = false;

        match renderer.render_at(pts_us / 1000, frame, (source.0 as i32, source.1 as i32)) {
            Rendered::Bitmap(bitmap) => {
                self.next_generation = self.next_generation.wrapping_add(1);
                self.cache = Some(OverlayFrame {
                    x: destination.left + bitmap.x,
                    y: destination.top + bitmap.y,
                    w: bitmap.w,
                    h: bitmap.h,
                    bgra: bitmap.bgra,
                    generation: self.next_generation,
                });
                self.cache.as_ref()
            }
            Rendered::Blank => {
                self.cache = None;
                None
            }
            Rendered::Unchanged => self.cache.as_ref(),
        }
    }

    /// Polls the warm-up thread, then falls back to creating the renderer here.
    fn poll(&mut self) -> bool {
        if self.renderer.is_some() {
            return false;
        }
        if let Some(receiver) = &self.warm {
            match receiver.try_recv() {
                Ok(Ok(renderer)) => {
                    self.renderer = Some(renderer);
                    self.warm = None;
                    self.dirty = true;
                    return true;
                }
                Ok(Err(error)) => {
                    log::error!("subtitle font warm-up failed: {error}");
                    self.warm = None;
                    self.failed = true;
                    return false;
                }
                Err(TryRecvError::Empty) => return false,
                Err(TryRecvError::Disconnected) => self.warm = None,
            }
        }

        match AssRenderer::new() {
            Ok(renderer) => {
                self.renderer = Some(renderer);
                self.dirty = true;
                true
            }
            Err(error) => {
                log::error!("creating the subtitle renderer: {error:#}");
                self.failed = true;
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{Arc, atomic::Ordering},
        thread,
        time::Duration,
    };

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
Dialogue: 0,0:00:00.00,0:00:05.00,Default,,0,0,0,,overlay\n";

    fn publish(shared: &Shared, script: Option<&str>) {
        *shared.subtitles.lock() = script.map(|script| Arc::new(script.to_string()));
        shared.subtitles_gen.fetch_add(1, Ordering::Relaxed);
    }

    #[test]
    fn warms_up_and_renders_a_script() {
        let shared = Shared::new((640, 360), None);
        publish(&shared, Some(SCRIPT));
        let mut overlay = SubtitleOverlay::new();

        let mut rendered = None;
        for _ in 0..500 {
            overlay.sync(&shared);
            if let Some(frame) = overlay.frame(1_000_000, (640, 360), (800, 450)) {
                rendered = Some(frame.clone());
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }

        let frame = rendered.expect("the overlay was rendered");
        assert!(frame.w > 0 && frame.h > 0);
        assert!(frame.x >= 0 && frame.y >= 0);
        assert_eq!(frame.bgra.len(), (frame.w * frame.h * 4) as usize);
    }

    #[test]
    fn clearing_the_script_removes_the_overlay() {
        let shared = Shared::new((640, 360), None);
        publish(&shared, Some(SCRIPT));
        let mut overlay = SubtitleOverlay::new();

        for _ in 0..500 {
            overlay.sync(&shared);
            if overlay.frame(1_000_000, (640, 360), (800, 450)).is_some() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }

        publish(&shared, None);
        overlay.sync(&shared);
        assert!(overlay.frame(1_000_000, (640, 360), (800, 450)).is_none());
    }
}
