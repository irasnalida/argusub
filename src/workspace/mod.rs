//! The window's layout shell.
//!
//! The editor body still owns most of the UI, but the playback controls and the
//! status bar are siblings of it here. That keeps `Editor` out of their
//! dependency path: a playhead update rebuilds this shell and the two clock
//! views, while the editor body is reused from the previous frame.

use gpui_kit::{Context, Entity, IntoElement, Render, Window, div, prelude::*, px};

use crate::{
    editor::{Editor, PlaybackControlsView, StatusView, VisualOverlayView, WorkspaceLayout},
    theme::{TITLEBAR_H, TOOLBAR_H, TOOLBAR_W},
};

pub struct WorkspaceView {
    editor: Entity<Editor>,
    layout: Entity<WorkspaceLayout>,
    controls: Entity<PlaybackControlsView>,
    status: Entity<StatusView>,
    visual_overlay: Entity<VisualOverlayView>,
}

impl WorkspaceView {
    pub fn new(editor: Entity<Editor>, cx: &mut Context<Self>) -> Self {
        let (layout, controls, status, visual_overlay) = editor.read(cx).playback_views();
        Self {
            editor,
            layout,
            controls,
            status,
            visual_overlay,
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
        let layout_state = self.layout.read(cx).state();
        let slots = Editor::playback_slots_for(layout_state, viewport, window.scale_factor());
        let controls = div()
            .absolute()
            .left(px(0.))
            .top(px(slots.controls_y))
            .w(px(slots.pane_w))
            .h(px(slots.controls_h))
            .child(self.controls.clone());

        let mut main_area = div()
            .w_full()
            .flex_1()
            .min_h(px(0.))
            .relative()
            .child(self.editor.clone())
            .child(controls);

        if slots.has_video {
            let clip_w = (slots.pane_w - TOOLBAR_W).max(0.);
            main_area = main_area.child(
                div()
                    .absolute()
                    .left(px(TOOLBAR_W))
                    .top(px(TITLEBAR_H + TOOLBAR_H))
                    .w(px(clip_w))
                    .h(px(slots.visible_video_h))
                    .overflow_hidden()
                    .child(
                        div()
                            .w(px(slots.video.0))
                            .h(px(slots.video.1))
                            .flex_none()
                            .child(self.visual_overlay.clone()),
                    ),
            );
        }

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(main_area)
            .child(self.status.clone())
    }
}
