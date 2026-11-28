//! The window's layout shell.
//!
//! The editor body still owns most of the UI, but the playback controls and the
//! status bar are siblings of it here. That keeps `Editor` out of their
//! dependency path: a playhead tick rebuilds this shell and the two clock
//! views, while the editor body is reused from the previous frame.

use gpui_kit::{Context, Entity, IntoElement, Render, Window, deferred, div, prelude::*, px};

use crate::editor::{Editor, PlaybackControlsView, StatusView};

pub struct WorkspaceView {
    editor: Entity<Editor>,
    controls: Entity<PlaybackControlsView>,
    status: Entity<StatusView>,
}

impl WorkspaceView {
    pub fn new(editor: Entity<Editor>, cx: &mut Context<Self>) -> Self {
        let (controls, status) = editor.read(cx).playback_views();
        Self {
            editor,
            controls,
            status,
        }
    }

    #[allow(dead_code)]
    pub fn editor(&self) -> Entity<Editor> {
        self.editor.clone()
    }
}

impl Render for WorkspaceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _bench = crate::bench::timer(crate::bench::Stat::WorkspaceRenderTime);
        crate::bench::count(crate::bench::Stat::WorkspaceRender);

        let viewport = window.viewport_size();
        let slots = self.editor.read(cx).playback_slots(viewport);
        let controls = div()
            .absolute()
            .left(px(0.))
            .top(px(slots.controls_y))
            .w(px(slots.pane_w))
            .h(px(slots.controls_h))
            .child(self.controls.clone());
        let controls = if slots.pin_bar {
            deferred(controls).priority(1).into_any_element()
        } else {
            controls.into_any_element()
        };

        div()
            .size_full()
            .relative()
            .child(self.editor.clone())
            .child(controls)
            .child(
                div()
                    .absolute()
                    .left(px(0.))
                    .bottom(px(0.))
                    .w_full()
                    .child(self.status.clone()),
            )
    }
}
