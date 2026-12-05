//! The cue editor's right-click tag menu.
//!
//! Insertion is caret-based: the tag joins the override block under the caret,
//! or a new block is created there. Parameter defaults are selected after
//! insertion so typing replaces them.

use std::{ops::Range, rc::Rc};

use gpui_kit::base::input::EditorState;
use gpui_kit::{
    AnyElement, App, Context, Div, IntoElement, KeyDownEvent, MouseButton, Pixels, Point,
    WeakEntity, Window, anchored, div, prelude::*, px, rgb,
};

use crate::{
    subtitles::CueField,
    theme::{ACCENT, BG, BORDER, PANEL, PANEL_HI, TEXT, TEXT_DIM},
    trace::trace,
    ui::{context_heading, context_item, context_separator},
};

use super::Editor;
use super::toolbar::CueEditorApply;
use crate::editor::tools::cue_tags::{self, TagTemplate};

/// Menu width, also used to place its right edge against the cue editor.
const MENU_W: f32 = 344.;
/// Gap between the menu and the cue editor.
const MENU_GAP: f32 = 4.;

/// The open tag menu and what the right-click selected.
pub(in crate::editor) struct CueEditorMenu {
    field: CueField,
    position: Point<Pixels>,
    range: Range<usize>,
}

/// Installs the right-click handler on one cue editor.
pub(in crate::editor) fn install(
    state: &mut EditorState,
    editor: WeakEntity<Editor>,
    field: CueField,
) {
    state.on_context_menu(Rc::new(
        move |_menu, _capabilities, position, window, cx| {
            let Some(editor) = editor.upgrade() else {
                return;
            };
            editor.update(cx, |this, cx| {
                this.open_cue_menu(field, position, window, cx);
            });
        },
    ));
}

impl Editor {
    fn open_cue_menu(
        &mut self,
        field: CueField,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.anchor_id.is_none() {
            return;
        }
        if let Some(previous) = self.cue_menu.take() {
            let editor = self.cue_editor(previous.field).clone();
            editor.update(cx, |state, cx| state.set_selection_focus(None, cx));
        }
        let range = self.cue_editor(field).read(cx).selected_range();
        self.row_menu = None;
        self.open_menu = None;
        self.cue_menu = Some(CueEditorMenu {
            field,
            position,
            range,
        });
        window.focus(&self.cue_menu_focus, cx);
        let menu_focus = self.cue_menu_focus.clone();
        self.cue_editor(field).update(cx, |state, cx| {
            state.set_selection_focus(Some(menu_focus), cx)
        });
        cx.notify();
    }

    /// Clears the menu without moving keyboard focus.
    pub(in crate::editor) fn dismiss_cue_menu(&mut self, cx: &mut Context<Self>) {
        let Some(menu) = self.cue_menu.take() else {
            return;
        };
        let editor = self.cue_editor(menu.field).clone();
        editor.update(cx, |state, cx| state.set_selection_focus(None, cx));
        cx.notify();
    }

    /// Closes the menu and puts the caret back in its editor.
    fn close_cue_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let field = self.cue_menu.as_ref().map(|menu| menu.field);
        self.dismiss_cue_menu(cx);
        if let Some(field) = field {
            self.refocus_cue_editor(field, window, cx);
        }
    }

    /// Focuses a cue editor after the current input event finishes.
    ///
    /// The menu is focusable, and a click on one of its rows can focus it again
    /// after the row handler returns. Deferring the hand-back leaves the editor
    /// focused once the menu is gone.
    fn refocus_cue_editor(&self, field: CueField, window: &mut Window, cx: &mut Context<Self>) {
        let editor = self.cue_editor(field).clone();
        window.defer(cx, move |window, cx| {
            editor.update(cx, |state, cx| state.focus(window, cx));
        });
    }

    fn apply_menu_tag(
        &mut self,
        template: TagTemplate,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(menu) = self.cue_menu.take() else {
            return;
        };
        let Some(cue_id) = self.anchor_id else {
            return;
        };
        let editor = self.cue_editor(menu.field).clone();
        let text = editor.read(cx).value().to_string();
        let (new_text, range) = cue_tags::apply_at_caret(&text, menu.range.start, &template);

        editor.update(cx, |state, cx| state.set_selection_focus(None, cx));
        // Commit the model now and let render replace the editor text through
        // `replace_all`, so this insertion is one undo entry instead of clearing
        // the history.
        self.commit_cue_field(menu.field, new_text.clone(), cx);
        self.pending_editor_apply = Some(CueEditorApply::text(
            editor, cue_id, menu.field, new_text, range,
        ));
        self.refocus_cue_editor(menu.field, window, cx);

        trace!(
            "tag: cue {} {} \"{}\"",
            self.anchor_id.unwrap_or_default(),
            menu.field.label(),
            template.text
        );
        cx.notify();
    }

    fn menu_alignment(&self, field: CueField, cx: &App) -> i32 {
        let text = self.cue_editor(field).read(cx).value();
        cue_tags::last_alignment(&text)
            .or_else(|| self.anchor_style().map(|style| style.alignment()))
            .filter(|value| (1..=9).contains(value))
            .unwrap_or(2)
    }

    /// The tag menu, positioned at the last right-click.
    pub(in crate::editor) fn cue_context_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(menu) = &self.cue_menu else {
            return div().into_any_element();
        };
        let field = menu.field;
        let click_position = menu.position;
        let alignment = self.menu_alignment(field, cx);
        let (width, height) = self
            .ass_builder
            .as_ref()
            .map_or(self.ass_play_res, |builder| builder.play_res());
        let (width, height) = if width == 0 || height == 0 {
            (384, 288)
        } else {
            (width, height)
        };
        let center_x = width / 2;
        let center_y = height / 2;

        // Open to the left of the cue editor so it does not cover the text.
        let editor_bounds = *self.cue_editor_bounds.lock();
        let position = if editor_bounds.size.width > px(0.) {
            Point {
                x: (editor_bounds.origin.x - px(MENU_W) - px(MENU_GAP)).max(px(MENU_GAP)),
                y: click_position.y,
            }
        } else {
            click_position
        };

        let menu_box = div()
            .id("cue-tag-menu")
            .track_focus(&self.cue_menu_focus)
            .key_context("CueMenu")
            .w(px(MENU_W))
            .py(px(3.))
            .flex()
            .flex_col()
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(BORDER))
            .rounded_md()
            .shadow_md()
            .text_xs()
            .text_color(rgb(TEXT))
            .occlude()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.dismiss_cue_menu(cx)))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close_cue_menu(window, cx);
                }
            }))
            .child(context_heading(format!(
                "Override tags â€” {}",
                field.label()
            )))
            .child(context_heading("Alignment"))
            .child(alignment_grid(alignment, cx))
            .child(context_separator())
            .child(context_heading("Position"))
            .child(tag_item(
                "position",
                "Position",
                TagTemplate::new(format!(r"\pos({center_x},{center_y})")),
                cx,
            ))
            .child(tag_item(
                "move",
                "Move",
                TagTemplate::new(format!(
                    r"\move({center_x},{center_y},{center_x},{center_y})"
                )),
                cx,
            ))
            .child(tag_item(
                "origin",
                "Origin",
                TagTemplate::new(format!(r"\org({center_x},{center_y})")),
                cx,
            ))
            .child(tag_item(
                "clip",
                "Clip rectangle",
                TagTemplate::new(format!(r"\clip(0,0,{width},{height})")),
                cx,
            ))
            .child(context_separator())
            .child(context_heading("Fades"))
            .child(tag_item(
                "fad",
                "Fade in/out",
                TagTemplate::new(r"\fad(500,500)"),
                cx,
            ))
            .child(tag_item(
                "fade",
                "Fade (complex)",
                TagTemplate::new(r"\fade(255,0,255,0,500,500,1000)"),
                cx,
            ))
            .child(context_separator())
            .child(context_heading("Text"))
            .child(tag_item(
                "transform",
                "Transform",
                TagTemplate::new(r"\t(0,500,\fscx100\fscy100)"),
                cx,
            ))
            .child(tag_item(
                "reset",
                "Reset style",
                TagTemplate::caret(r"\r"),
                cx,
            ))
            .child(tag_item(
                "font-size",
                "Font size",
                TagTemplate::new(r"\fs48"),
                cx,
            ))
            .child(tag_item(
                "border",
                "Border",
                TagTemplate::new(r"\bord2"),
                cx,
            ))
            .child(tag_item(
                "shadow",
                "Shadow",
                TagTemplate::new(r"\shad1"),
                cx,
            ))
            .child(tag_item("blur", "Blur", TagTemplate::new(r"\blur1"), cx));

        anchored()
            .position(position)
            .snap_to_window_with_margin(px(4.))
            .child(menu_box)
            .into_any_element()
    }
}

fn alignment_grid(current: i32, cx: &mut Context<Editor>) -> Div {
    let mut grid = div().flex().flex_col().gap_1().px_1();
    for row in [[7, 8, 9], [4, 5, 6], [1, 2, 3]] {
        let mut line = div().flex().gap_1();
        for value in row {
            let selected = current == value;
            line = line.child(
                div()
                    .id(("cue-tag-align", value as usize))
                    .w(px(34.))
                    .h(px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(if selected { ACCENT } else { BORDER }))
                    .bg(rgb(if selected { PANEL_HI } else { BG }))
                    .text_xs()
                    .text_color(rgb(if selected { TEXT } else { TEXT_DIM }))
                    .cursor_pointer()
                    .hover(|style| style.border_color(rgb(ACCENT)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            this.apply_menu_tag(
                                TagTemplate::caret(format!("\\an{value}")),
                                window,
                                cx,
                            );
                        }),
                    )
                    .child(value.to_string()),
            );
        }
        grid = grid.child(line);
    }
    grid
}

fn tag_item(
    id: &'static str,
    label: &'static str,
    template: TagTemplate,
    cx: &mut Context<Editor>,
) -> impl IntoElement {
    let preview = template.text.clone();
    context_item(
        (id, 0),
        label,
        preview,
        true,
        cx.listener(move |this, _, window, cx| this.apply_menu_tag(template.clone(), window, cx)),
    )
}
