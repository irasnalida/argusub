//! The GPUI side: a native composition surface whose visual shows the video
//! swap chain, and an element that keeps it positioned and sized.

use std::{
    any::Any,
    cell::RefCell,
    path::PathBuf,
    rc::Rc,
    sync::{Arc, atomic::Ordering, mpsc},
    thread::{self, JoinHandle},
};

use anyhow::{Context as _, Result, anyhow};
use gpui::{
    App, Bounds, Element, ElementId, GlobalElementId, IntoElement, LayoutId, Pixels, Style, Window,
    WindowCompositionSurface, relative,
};
use windows::{
    Win32::Graphics::DirectComposition::IDCompositionVisual,
    core::{IUnknown, Interface},
};

use crate::{
    decoder::{self, CacheStats, Command, Shared},
    render::Renderer,
};

/// The swap chain's size until the element has been laid out.
const INITIAL_SIZE: (u32, u32) = (1280, 720);

/// A playing video in one window. Cheap to clone; the player stops when the last
/// clone is dropped.
///
/// Create it while building the window (it needs the [`Window`]), and place it
/// with [`video`]. The surface sits above the window's base content and below
/// deferred GPUI elements, so overlays such as controls, menus and dialogs draw
/// over the video.
#[derive(Clone)]
pub struct VideoSurface(Rc<Inner>);

struct Inner {
    surface: WindowCompositionSurface,
    playback: Playback,
}

/// One decoder session showing a file in a surface.
struct Playback {
    shared: Arc<Shared>,
    commands: mpsc::Sender<Command>,
    thread: RefCell<Option<JoinHandle<()>>>,
}

impl Playback {
    fn into_surface(self, surface: WindowCompositionSurface) -> VideoSurface {
        VideoSurface(Rc::new(Inner {
            surface,
            playback: self,
        }))
    }
}

impl Drop for Playback {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        self.commands.send(Command::Stop).ok();
        if let Some(thread) = self.thread.get_mut().take() {
            thread.join().ok();
        }
    }
}

impl VideoSurface {
    /// Opens `path` and starts playing it into a new composition surface of
    /// `window`.
    pub fn open(window: &Window, path: impl Into<PathBuf>) -> Result<Self> {
        Self::open_with(window, path, true)
    }

    /// Opens `path` paused, showing its first frame.
    pub fn open_paused(window: &Window, path: impl Into<PathBuf>) -> Result<Self> {
        Self::open_with(window, path, false)
    }

    fn open_with(window: &Window, path: impl Into<PathBuf>, autoplay: bool) -> Result<Self> {
        let composition = window.enable_window_composition()?;
        let surface = composition.create_native_surface()?;
        match Self::attach(&surface, path, autoplay) {
            Ok(playback) => Ok(playback.into_surface(surface)),
            Err(error) => {
                composition.remove_surface(surface.id()).ok();
                Err(error)
            }
        }
    }

    /// Shows `path` in this surface instead, keeping its composition surface.
    ///
    /// Opening each file into a new surface would be the obvious thing to do,
    /// but gpui-fast hides a removed native surface with
    /// `IDCompositionVisual3::SetOpacity2`, and a visual from
    /// `IDCompositionDevice::CreateVisual` does not implement
    /// `IDCompositionVisual3` on every system. `remove_surface` then fails
    /// before unlinking the surface and the previous video stays on screen.
    /// Reusing the surface never asks for a removal, so nothing can linger.
    ///
    /// The returned surface shares this one's composition surface and is an
    /// independent player: dropping it stops this file, as usual.
    pub fn reopen(&self, path: impl Into<PathBuf>, autoplay: bool) -> Result<Self> {
        let playback = Self::attach(&self.0.surface, path, autoplay)?;
        Ok(playback.into_surface(self.0.surface.clone()))
    }

    /// Starts `path` in `surface`, replacing what its visual shows.
    fn attach(
        surface: &WindowCompositionSurface,
        path: impl Into<PathBuf>,
        autoplay: bool,
    ) -> Result<Playback> {
        let path = path.into();
        let renderer = Renderer::new(INITIAL_SIZE.0, INITIAL_SIZE.1)?;
        let swap_chain = renderer.swap_chain().clone();
        let shared = Arc::new(Shared::new(INITIAL_SIZE));
        let (commands, receiver) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("gpui_video".into())
            .spawn({
                let shared = shared.clone();
                move || decoder::run(path, renderer, shared, receiver, autoplay)
            })
            .context("starting the video thread")?;

        let attached = (|| -> Result<()> {
            let platform_surface = surface.platform_surface()?;
            let visual = visual_of(platform_surface.platform_handle()?)?;
            unsafe { visual.SetContent(&swap_chain)? };
            // After the compositor is rebuilt (device loss), the surface gets a
            // new visual that has to be given the swap chain again.
            let swap_chain = swap_chain.clone();
            platform_surface.set_compositor_recreated_callback(Rc::new(move |handle| {
                let visual = visual_of(handle)?;
                unsafe { visual.SetContent(&swap_chain)? };
                Ok(())
            }))
        })();
        if let Err(error) = attached {
            // The session is already running; stop it before reporting failure.
            shared.stop.store(true, Ordering::Relaxed);
            commands.send(Command::Stop).ok();
            thread.join().ok();
            return Err(error);
        }

        Ok(Playback {
            shared,
            commands,
            thread: RefCell::new(Some(thread)),
        })
    }

    fn send(&self, command: Command) {
        // A disconnected session already stopped; there is nothing to report.
        self.0.playback.commands.send(command).ok();
    }

    pub fn paused(&self) -> bool {
        !self.0.playback.shared.playing.load(Ordering::Relaxed)
    }

    pub fn play(&self) {
        self.send(Command::Play);
    }

    pub fn pause(&self) {
        self.send(Command::Pause);
    }

    pub fn set_playing(&self, playing: bool) {
        if playing {
            self.play();
        } else {
            self.pause();
        }
    }

    pub fn toggle_pause(&self) {
        self.send(Command::TogglePlay);
    }

    /// Replaces the ASS script the overlay should draw.
    ///
    /// The video thread loads it and, while paused, presents the current frame
    /// again so edits show up immediately. `None` clears the subtitles.
    #[cfg(feature = "subtitles")]
    pub fn set_subtitles(&self, script: Option<Arc<String>>) {
        *self.0.playback.shared.subtitles.lock() = script;
        self.0
            .playback
            .shared
            .subtitles_gen
            .fetch_add(1, Ordering::Relaxed);
        self.send(Command::SubtitlesChanged);
    }

    /// The output gain, between 0 and 1.
    pub fn volume(&self) -> f32 {
        f32::from_bits(self.0.playback.shared.volume_bits.load(Ordering::Relaxed))
    }

    /// Sets the output gain. This only scales the samples the sound card plays,
    /// so the audio clock — and with it A/V sync — does not move.
    pub fn set_volume(&self, volume: f32) {
        let volume = volume.clamp(0.0, 1.0);
        self.0
            .playback
            .shared
            .volume_bits
            .store(volume.to_bits(), Ordering::Relaxed);
    }

    pub fn muted(&self) -> bool {
        self.0.playback.shared.muted.load(Ordering::Relaxed)
    }

    pub fn set_muted(&self, muted: bool) {
        self.0.playback.shared.muted.store(muted, Ordering::Relaxed);
    }

    pub fn toggle_mute(&self) {
        self.0
            .playback
            .shared
            .muted
            .fetch_xor(true, Ordering::Relaxed);
    }

    /// Whether playback starts over at the end.
    pub fn set_looping(&self, looping: bool) {
        self.send(Command::SetLooping(looping));
    }

    /// Seeks to `target_us`; playback continues if it was playing.
    pub fn seek_to_us(&self, target_us: i64) {
        self.send(Command::SeekUs(target_us));
    }

    /// Seeks to a frame index and pauses there.
    pub fn seek_to_frame(&self, frame: usize) {
        self.send(Command::SeekFrame(frame));
    }

    /// Pauses and moves `delta` frames from the current one.
    pub fn step_frames(&self, delta: isize) {
        self.send(Command::StepFrames(delta));
    }

    /// The position last presented, in microseconds.
    pub fn position_us(&self) -> i64 {
        self.0.playback.shared.position_us.load(Ordering::Relaxed)
    }

    /// The file's duration in microseconds, or a negative value if unknown.
    pub fn duration_us(&self) -> i64 {
        self.0.playback.shared.duration_us.load(Ordering::Relaxed)
    }

    pub fn current_frame(&self) -> usize {
        self.0.playback.shared.current_frame.load(Ordering::Relaxed)
    }

    pub fn frame_count(&self) -> usize {
        self.0.playback.shared.frame_count.load(Ordering::Relaxed)
    }

    pub fn fps(&self) -> f64 {
        f64::from_bits(self.0.playback.shared.fps_bits.load(Ordering::Relaxed))
    }

    /// The encoded frame size, `(0, 0)` before the stream is parsed.
    pub fn video_size(&self) -> (u32, u32) {
        (
            self.0.playback.shared.width.load(Ordering::Relaxed),
            self.0.playback.shared.height.load(Ordering::Relaxed),
        )
    }

    /// How the source's frames are to be read, once the first frame has
    /// described them.
    pub fn color_info(&self) -> Option<decoder::ColorInfo> {
        let shared = &self.0.playback.shared;
        shared
            .color_known
            .load(Ordering::Relaxed)
            .then(|| decoder::ColorInfo {
                bt709: shared.color_bt709.load(Ordering::Relaxed),
                full_range: shared.color_full_range.load(Ordering::Relaxed),
            })
    }

    /// The size software-cached frames are scaled to (device-fitted).
    pub fn scaled_size(&self) -> (u32, u32) {
        (
            self.0.playback.shared.scaled_width.load(Ordering::Relaxed),
            self.0.playback.shared.scaled_height.load(Ordering::Relaxed),
        )
    }

    pub fn cache_stats(&self) -> CacheStats {
        self.0.playback.shared.cache_stats()
    }

    /// Whether frames are decoded by D3D11VA and converted on the GPU without
    /// a copy. `false` before the first frame and with software decoding.
    pub fn hardware_decoding(&self) -> bool {
        self.0.playback.shared.hw_active.load(Ordering::Relaxed)
    }

    pub fn ended(&self) -> bool {
        self.0.playback.shared.ended.load(Ordering::Relaxed)
    }

    /// Why playback stopped, if it failed.
    pub fn error(&self) -> Option<String> {
        self.0.playback.shared.error.lock().clone()
    }

    /// Stops playback and removes the surface from `window`. Dropping the last
    /// clone stops the player too, but only this takes the surface out of the
    /// window's composition tree.
    pub fn close(&self, window: &Window) -> Result<()> {
        self.0.playback.shared.stop.store(true, Ordering::Relaxed);
        self.send(Command::Stop);
        window
            .enable_window_composition()?
            .remove_surface(self.0.surface.id())
    }
}

fn visual_of(handle: Box<dyn Any>) -> Result<IDCompositionVisual> {
    let unknown = handle
        .downcast::<IUnknown>()
        .map_err(|_| anyhow!("the native surface did not provide a DirectComposition visual"))?;
    Ok(unknown.cast::<IDCompositionVisual>()?)
}

/// The element that shows `surface`: it fills its parent, and positions and
/// sizes the video to match.
pub fn video(surface: &VideoSurface) -> VideoElement {
    VideoElement {
        surface: surface.clone(),
    }
}

pub struct VideoElement {
    surface: VideoSurface,
}

impl IntoElement for VideoElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for VideoElement {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        _cx: &mut App,
    ) -> Self::PrepaintState {
        let scale_factor = window.scale_factor();
        let device_bounds = bounds.to_device_pixels(scale_factor);

        // A native composition surface is not part of GPUI's scene, so ancestor
        // `overflow_hidden` clipping does not apply to it. Clip the visual to
        // the intersection with the current content mask; otherwise the video
        // would draw over the surrounding UI when the window is too small for
        // its fixed size.
        let visible = bounds.intersect(&window.content_mask().bounds);
        let clip_size = visible.size.to_device_pixels(scale_factor);
        let visual_bounds = Bounds {
            origin: device_bounds.origin,
            size: clip_size,
        };

        // Positioning the visual also commits the composition, which is what
        // makes the swap chain set as its content in `open` appear.
        match self.surface.0.surface.platform_surface() {
            Ok(platform_surface) => {
                if let Err(error) = platform_surface.set_bounds(visual_bounds) {
                    log::error!("failed to position the video surface: {error:#}");
                }
            }
            Err(error) => log::error!("the video surface is gone: {error:#}"),
        }

        // Keep presenting at the video's full (fixed) size even when clipped, so
        // shrinking the window cuts the video off instead of scaling it down.
        self.surface.0.playback.shared.set_size(
            device_bounds.size.width.0.max(1) as u32,
            device_bounds.size.height.0.max(1) as u32,
        );
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        _window: &mut Window,
        _cx: &mut App,
    ) {
    }
}
