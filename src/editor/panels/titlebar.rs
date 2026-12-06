use gpui_kit::{
    Context, IntoElement, MouseButton, MouseDownEvent, Window, deferred, div, prelude::*, px, rgb,
};

use super::{Editor, shortcuts_catalog::*};
use crate::{
    actions::*,
    theme::*,
    ui::{CaptionButtons, TitleAlignment, WindowTitleBar},
};

type Run = fn(&mut Editor, &mut Window, &mut Context<Editor>);

enum Entry {
    Item {
        label: &'static str,
        shortcut: &'static str,
        run: Run,
    },
    Sep,
}

fn menus() -> Vec<(&'static str, Vec<Entry>)> {
    use Entry::*;
    vec![
        (
            "File",
            vec![
                Item {
                    label: "New Subtitles",
                    shortcut: NEW_SUBTITLES,
                    run: |editor, window, cx| editor.on_new_subtitles(&NewSubtitles, window, cx),
                },
                Item {
                    label: "Open Video...",
                    shortcut: OPEN_VIDEO,
                    run: |editor, window, cx| editor.on_open_file(&OpenFile, window, cx),
                },
                Item {
                    label: "Open Subtitles...",
                    shortcut: OPEN_SUBTITLES,
                    run: |editor, window, cx| editor.on_open_subtitles(&OpenSubtitles, window, cx),
                },
                Item {
                    label: "Load Subtitle <tr>...",
                    shortcut: "",
                    run: |editor, window, cx| {
                        editor.on_load_bilingual_subtitles(&LoadBilingualSubtitles, window, cx)
                    },
                },
                Sep,
                Item {
                    label: "Save Subtitles",
                    shortcut: SAVE_SUBTITLES,
                    run: |editor, _, cx| editor.save_current(cx),
                },
                Item {
                    label: "Save Subtitles As...",
                    shortcut: SAVE_SUBTITLES_AS,
                    run: |editor, _, cx| editor.save_as(cx),
                },
                Item {
                    label: "Export Subtitles...",
                    shortcut: "",
                    run: |editor, window, cx| editor.open_export(window, cx),
                },
                Sep,
                Item {
                    label: "Settings...",
                    shortcut: OPEN_SETTINGS,
                    run: |editor, window, cx| editor.open_settings(window, cx),
                },
                Sep,
                Item {
                    label: "Exit",
                    shortcut: EXIT,
                    run: |editor, window, cx| {
                        editor.request_action(super::unsaved::PendingAction::Exit, window, cx)
                    },
                },
            ],
        ),
        (
            "Edit",
            vec![
                Item {
                    label: "Copy Lines",
                    shortcut: COPY,
                    run: |editor, window, cx| {
                        editor.copy_lines(window, cx);
                    },
                },
                Item {
                    label: "Cut Lines",
                    shortcut: CUT,
                    run: |editor, window, cx| editor.cut_lines(window, cx),
                },
                Item {
                    label: "Paste Lines",
                    shortcut: PASTE,
                    run: |editor, window, cx| editor.paste_lines(window, cx),
                },
                Item {
                    label: "Paste Lines Over...",
                    shortcut: PASTE_OVER,
                    run: |editor, window, cx| editor.open_paste_over(window, cx),
                },
                Sep,
                Item {
                    label: "Delete Lines",
                    shortcut: DELETE,
                    run: |editor, window, cx| editor.delete_lines(window, cx),
                },
                Sep,
                Item {
                    label: "Select All",
                    shortcut: SELECT_ALL,
                    run: |editor, window, cx| editor.select_all_cues(window, cx),
                },
            ],
        ),
        (
            "Subtitle",
            vec![
                Item {
                    label: "Insert Line Before",
                    shortcut: "",
                    run: |editor, window, cx| editor.insert_line(false, window, cx),
                },
                Item {
                    label: "Insert Line After",
                    shortcut: "",
                    run: |editor, window, cx| editor.insert_line(true, window, cx),
                },
                Sep,
                Item {
                    label: "Move Line Up",
                    shortcut: MOVE_UP,
                    run: |editor, window, cx| editor.move_lines(true, window, cx),
                },
                Item {
                    label: "Move Line Down",
                    shortcut: MOVE_DOWN,
                    run: |editor, window, cx| editor.move_lines(false, window, cx),
                },
                Sep,
                Item {
                    label: "Set Start Time",
                    shortcut: SET_START_TIME,
                    run: |editor, window, cx| editor.on_set_start_time(&SetStartTime, window, cx),
                },
                Item {
                    label: "Set End Time",
                    shortcut: SET_END_TIME,
                    run: |editor, window, cx| editor.on_set_end_time(&SetEndTime, window, cx),
                },
                Sep,
                Item {
                    label: "Shift Times...",
                    shortcut: SHIFT_TIMES,
                    run: |editor, window, cx| editor.open_shift_times(window, cx),
                },
                Sep,
                Item {
                    label: "Resample Resolution...",
                    shortcut: "",
                    run: |editor, window, cx| editor.open_properties(window, cx),
                },
                Item {
                    label: "Style Manager...",
                    shortcut: "",
                    run: |editor, window, cx| editor.open_style_manager(window, cx),
                },
            ],
        ),
        (
            "Playback",
            vec![
                Item {
                    label: "Play / Pause",
                    shortcut: PLAY_PAUSE,
                    run: |editor, window, cx| editor.on_toggle_play(&TogglePlay, window, cx),
                },
                Item {
                    label: "Play Current Line",
                    shortcut: "",
                    run: |editor, window, cx| {
                        editor.on_play_current_line(&PlayCurrentLine, window, cx)
                    },
                },
                Sep,
                Item {
                    label: "Step Back",
                    shortcut: STEP_BACK,
                    run: |editor, window, cx| editor.on_step_back(&StepBack, window, cx),
                },
                Item {
                    label: "Step Forward",
                    shortcut: STEP_FORWARD,
                    run: |editor, window, cx| editor.on_step_forward(&StepForward, window, cx),
                },
                Item {
                    label: "Back 10 Frames",
                    shortcut: STEP_BACK_10,
                    run: |editor, window, cx| editor.on_step_back10(&StepBack10, window, cx),
                },
                Item {
                    label: "Forward 10 Frames",
                    shortcut: STEP_FORWARD_10,
                    run: |editor, window, cx| editor.on_step_forward10(&StepForward10, window, cx),
                },
            ],
        ),
    ]
}

impl Editor {
    fn window_title(&self) -> String {
        let name = self.display_name();
        let modified = if self.modified { " *" } else { "" };
        format!("argusub — {name}{modified}")
    }

    pub(in crate::editor) fn titlebar(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let open = self.open_menu;

        let mut menu_row = div().flex().items_center().h_full();

        for (index, (name, entries)) in menus().into_iter().enumerate() {
            let is_open = open == Some(index);

            let mut group = div()
                .id(("menu", index))
                .relative()
                .h_full()
                // Close when clicking anywhere outside this button and its dropdown.
                .on_mouse_down_out(cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                    if this.open_menu == Some(index) {
                        this.open_menu = None;
                        cx.notify();
                    }
                }))
                .child(
                    div()
                        .id(("menu-btn", index))
                        .h_full()
                        .px(px(10.))
                        .flex()
                        .items_center()
                        .text_xs()
                        .cursor_pointer()
                        .when(is_open, |style| style.bg(rgb(PANEL_HI)))
                        .hover(|style| style.bg(rgb(PANEL_HI)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.open_menu = if this.open_menu == Some(index) {
                                    None
                                } else {
                                    Some(index)
                                };
                                cx.notify();
                            }),
                        )
                        // Once one menu is open, hovering a neighbour switches to it.
                        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                            if *hovered && this.open_menu.is_some() && this.open_menu != Some(index)
                            {
                                this.open_menu = Some(index);
                                cx.notify();
                            }
                        }))
                        .child(name),
                );

            if is_open {
                let mut list = div()
                    .id(("menu-list", index))
                    .absolute()
                    .top(px(TITLEBAR_H))
                    .left_0()
                    .min_w(px(210.))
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
                    .occlude();

                for (item, entry) in entries.into_iter().enumerate() {
                    list = list.child(match entry {
                        Entry::Sep => div()
                            .h(px(1.))
                            .mx(px(6.))
                            .my(px(3.))
                            .bg(rgb(BORDER))
                            .into_any_element(),
                        Entry::Item {
                            label,
                            shortcut,
                            run,
                        } => div()
                            .id(("menu-item", index * 100 + item))
                            .mx(px(3.))
                            .px_2()
                            .h(px(24.))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_6()
                            .rounded_sm()
                            .cursor_pointer()
                            .hover(|style| style.bg(rgb(PANEL_HI)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                                    this.open_menu = None;
                                    run(this, window, cx);
                                    cx.notify();
                                }),
                            )
                            .child(label)
                            .child(div().text_color(rgb(TEXT_DIM)).child(shortcut))
                            .into_any_element(),
                    });
                }
                group = group.child(deferred(list).priority(1));
            }

            menu_row = menu_row.child(group);
        }

        WindowTitleBar::new(self.window_title())
            .leading(
                div()
                    .w(px(12.))
                    .h(px(12.))
                    .mx(px(10.))
                    .rounded_sm()
                    .bg(rgb(ACCENT)),
            )
            .menus(menu_row)
            .caption_buttons(CaptionButtons::all())
            .title_alignment(TitleAlignment::Center)
            .render(window)
    }
}
