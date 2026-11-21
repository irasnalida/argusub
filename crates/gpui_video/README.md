# gpui_video

A video surface for GPUI Fast on Windows. FFmpeg decodes with D3D11VA, a
`ID3D11VideoProcessor` converts each frame to BGRA straight into a composition
swap chain, and that swap chain is the content of a DirectComposition visual that
GPUI Fast hosts in its window. No browser engine, no GPU-to-CPU readback, and no
change to GPUI: GPUI menus, popovers and dialogs still draw above the video.

```text
cargo run -p gpui_video --release --example player -- C:\path\to\video.mp4
```

## How it fits together

```text
GPUI thread                              player thread ("gpui_video")
-----------                              ----------------------------
VideoSurface::open                       ffmpeg demux -> decoder (D3D11VA)
  Renderer::new  (D3D11 device,   --->     frame = texture array slice
                  swap chain)              ID3D11VideoProcessor
  enable_window_composition()                NV12 -> BGRA, scale, letterbox
  create_native_surface()                    into the swap chain's back buffer
  visual.SetContent(swap chain)            Present(1)   (paces the thread)
video(&surface)  element
  prepaint: set_bounds + target size ->  resize + redraw
```

- **Zero-copy path**: the decoder and the video processor share one D3D11 device
  (`hw.rs` hands FFmpeg our device), so a decoded frame is a texture slice the
  video processor reads directly (`render.rs`, `present_texture`).
- **Software fallback**: if D3D11VA cannot be created, or the decoder does not
  choose it for the stream (profile or size the GPU lacks), the stream restarts
  in software. Frames are converted to NV12 on the CPU (a plane interleave for
  4:2:0), uploaded through a staging texture, and go through the same video
  processor (`present_nv12`).
- **Subtitles** (feature `subtitles`): the application publishes an ASS script;
  the player thread renders it with libass for the exact timestamp of the frame
  being presented and draws the bitmap over the video processor output before
  the same `Present(1)`. Font enumeration happens on a warm-up thread, so the
  video is not stalled while libass initializes.
- **Threading**: one thread owns the decoder and the D3D11 immediate context.
  GPUI's thread only creates the surface, sets its bounds and sends the target
  size, so it never waits on a vertical blank.
- **Layering**: the surface sits above GPUI's base content and below deferred
  elements. See `examples/player.rs`.

## Building

`ffmpeg-next` needs FFmpeg development libraries (headers, import libs, DLLs)
and LLVM's `libclang` (for bindgen). One way:

```text
vcpkg install ffmpeg:x64-windows
set VCPKG_ROOT=C:\path\to\vcpkg
set LIBCLANG_PATH=C:\Program Files\LLVM\bin
```

or point `FFMPEG_DIR` at a shared FFmpeg build. The FFmpeg DLLs must be on `PATH`
(or next to the executable) when running. If your FFmpeg is not 9.x, change the
`ffmpeg-next` version in `Cargo.toml` to match.

The `subtitles` feature also links libass; `libass_render` finds it through
`LIBASS_DIR` (a folder containing `lib/ass.lib`) or vcpkg.

This crate must use the same `windows` crate version as `gpui_windows` (it uses
the workspace's), because the visual GPUI hands out is that version's `IUnknown`.

## Status

This builds and runs against `windows` 0.62 and FFmpeg 9.x. Things to check
first when it runs:

1. **The first frame appears.** `SetContent` is called on the visual at open; it
   is committed by the first `set_bounds` from the element's prepaint. If the
   surface stays black, that commit is the first suspect.
2. **Hardware path actually taken.** The example's status line says whether
   frames are D3D11VA ("zero-copy") or software. Run with `RUST_LOG=info` to see
   the fallback message.
3. **NV12 upload layout** (software path): the chroma plane is written at
   `RowPitch * height` in the staging texture. Some drivers pad differently.
4. **Colors**: matrix and range come from the stream; compare against another
   player on a known clip. HDR (PQ/HLG) is not handled.

## Not done yet

- Audio, and with it audio-clock sync. Frames are paced by their timestamps
  against the wall clock, presented up to 8 ms early so `Present(1)` lands them
  on the right vertical blank.
- Seeking, a progress bar, and end-of-file behavior other than looping.
- Device removal / driver reset (`Present` returns an error today). GPUI
  re-creating its compositor is handled (the visual gets the swap chain again).
- Choosing the same GPU adapter GPUI renders on (hybrid-GPU laptops): the device
  here is created on the default adapter.
- Direct NV12/YUY2 composition swap chains, which let DWM use hardware overlays
  and skip the video processor's RGB write on supported GPUs.
- Hiding the surface when the element is not painted (no `set_visible` yet).
- `close(window)` removes the surface; dropping the last `VideoSurface` clone
  only stops the thread.

## Why a separate crate is enough

Everything here uses gpui-fast's public composition API (`Window::enable_window_composition`,
`WindowComposition::create_native_surface`, `PlatformSurfaceAttachment`), the same
mechanism `gpui_perf`'s `native_webview` example uses for WebView2. No file under
an upstream directory changed; the workspace `Cargo.toml` only gained the member
line.
