//! A minimal video player: the video fills the window, and a GPUI control bar
//! is drawn above it as a deferred element (an overlay), which is the point of
//! hosting the video in a composition surface.
//!
//! ```text
//! cargo run -p gpui_video --release --example player -- C:\path\to\video.mp4
//! ```

#[cfg(not(target_os = "windows"))]
fn main() {
    eprintln!("The player example is only available on Windows.");
}

#[cfg(target_os = "windows")]
fn main() {
    player::run();
}

#[cfg(target_os = "windows")]
mod player {
    use gpui::{
        App, Bounds, Context, MouseButton, Render, SharedString, Window, WindowBounds,
        WindowOptions, deferred, div, prelude::*, px, rgb, size,
    };
    use gpui_platform::application;
    use gpui_video::{VideoSurface, video};

    struct Player {
        video: VideoSurface,
    }

    impl Render for Player {
        fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let paused = self.video.paused();
            let decoding = if self.video.hardware_decoding() {
                "D3D11VA, zero-copy"
            } else {
                "software"
            };
            let status: SharedString = match self.video.error() {
                Some(error) => format!("Error: {error}").into(),
                None => format!("Decoding: {decoding}").into(),
            };
            div()
                .relative()
                .size_full()
                .bg(rgb(0x000000))
                .child(video(&self.video))
                .child(
                    // Deferred elements draw on GPUI's overlay surface, above
                    // the video.
                    deferred(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .bottom_0()
                            .flex()
                            .items_center()
                            .gap_4()
                            .px_4()
                            .py_3()
                            .bg(rgb(0x14161a).opacity(0.85))
                            .text_color(rgb(0xe6e6e6))
                            .text_sm()
                            .child(
                                div()
                                    .id("play-pause")
                                    .px_4()
                                    .py_1()
                                    .rounded_md()
                                    .bg(rgb(0x2d2f34))
                                    .cursor_pointer()
                                    .hover(|style| style.bg(rgb(0x3b3e45)))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, cx| {
                                            this.video.toggle_pause();
                                            cx.notify();
                                        }),
                                    )
                                    .child(if paused { "Play" } else { "Pause" }),
                            )
                            .child(div().text_color(rgb(0x8a8986)).child(status)),
                    )
                    .priority(1),
                )
        }
    }

    pub fn run() {
        let Some(path) = std::env::args_os().nth(1) else {
            eprintln!("usage: player <video file>");
            return;
        };
        application().run(move |cx: &mut App| {
            let bounds = Bounds::centered(None, size(px(1280.), px(720.)), cx);
            let result = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..Default::default()
                },
                move |window: &mut Window, cx: &mut App| {
                    let video = VideoSurface::open(window, &path)
                        .expect("failed to open the video; is FFmpeg able to read the file?");
                    cx.new(|cx| {
                        // The decoding mode is only known once the first frame
                        // arrives, and nothing notifies the view about it, so
                        // refresh the status line now and then.
                        cx.spawn(async move |this, cx| {
                            loop {
                                cx.background_executor()
                                    .timer(std::time::Duration::from_millis(500))
                                    .await;
                                if this.update(cx, |_, cx| cx.notify()).is_err() {
                                    break;
                                }
                            }
                        })
                        .detach();
                        Player { video }
                    })
                },
            );
            if let Err(error) = result {
                eprintln!("failed to open the window: {error:#}");
                cx.quit();
                return;
            }
            cx.activate(true);
        });
    }
}
