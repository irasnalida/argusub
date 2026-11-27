//! The keyboard shortcuts shown in Settings and in the menu bar.
//!
//! The bindings themselves live in `main.rs`; this module is the single place
//! to update when a chord changes so the Shortcuts page and the menus cannot
//! drift apart.

pub(super) const NEW_SUBTITLES: &str = "Ctrl+N";
pub(super) const OPEN_VIDEO: &str = "Ctrl+Shift+O";
pub(super) const OPEN_SUBTITLES: &str = "Ctrl+O";
pub(super) const SAVE_SUBTITLES: &str = "Ctrl+S";
pub(super) const SAVE_SUBTITLES_AS: &str = "Ctrl+Shift+S";
pub(super) const OPEN_SETTINGS: &str = "Ctrl+,";
pub(super) const EXIT: &str = "Alt+F4";

pub(super) const PLAY_PAUSE: &str = "Space";
pub(super) const STEP_BACK: &str = "Left";
pub(super) const STEP_FORWARD: &str = "Right";
pub(super) const STEP_BACK_10: &str = "Shift+Left";
pub(super) const STEP_FORWARD_10: &str = "Shift+Right";
pub(super) const SET_START_TIME: &str = "Ctrl+3";
pub(super) const SET_END_TIME: &str = "Ctrl+4";
pub(super) const SHIFT_TIMES: &str = "Ctrl+I";

pub(super) const SELECT_UP: &str = "Up";
pub(super) const SELECT_DOWN: &str = "Down";
pub(super) const SELECT_UP_EXTEND: &str = "Shift+Up";
pub(super) const SELECT_DOWN_EXTEND: &str = "Shift+Down";
pub(super) const DELETE: &str = "Del";
pub(super) const DELETE_ALT: &str = "Ctrl+Delete";
pub(super) const MOVE_UP: &str = "Alt+Up";
pub(super) const MOVE_DOWN: &str = "Alt+Down";
pub(super) const COPY: &str = "Ctrl+C";
pub(super) const CUT: &str = "Ctrl+X";
pub(super) const PASTE: &str = "Ctrl+V";
pub(super) const PASTE_OVER: &str = "Ctrl+Shift+V";
pub(super) const SELECT_ALL: &str = "Ctrl+A";
pub(super) const DISMISS_MENU: &str = "Esc";

pub(super) struct ShortcutGroup {
    pub title: &'static str,
    pub note: Option<&'static str>,
    pub items: &'static [Shortcut],
}

pub(super) struct Shortcut {
    pub action: &'static str,
    pub keys: &'static [&'static str],
}

pub(super) const GROUPS: &[ShortcutGroup] = &[
    ShortcutGroup {
        title: "FILE",
        note: None,
        items: &[
            Shortcut {
                action: "New Subtitles",
                keys: &[NEW_SUBTITLES],
            },
            Shortcut {
                action: "Open Video...",
                keys: &[OPEN_VIDEO],
            },
            Shortcut {
                action: "Open Subtitles...",
                keys: &[OPEN_SUBTITLES],
            },
            Shortcut {
                action: "Save Subtitles",
                keys: &[SAVE_SUBTITLES],
            },
            Shortcut {
                action: "Save Subtitles As...",
                keys: &[SAVE_SUBTITLES_AS],
            },
            Shortcut {
                action: "Settings...",
                keys: &[OPEN_SETTINGS],
            },
            Shortcut {
                action: "Exit",
                keys: &[EXIT],
            },
        ],
    },
    ShortcutGroup {
        title: "PLAYBACK",
        note: Some("Playback keys work while the video pane has focus."),
        items: &[
            Shortcut {
                action: "Play / Pause",
                keys: &[PLAY_PAUSE],
            },
            Shortcut {
                action: "Play Current Line",
                keys: &[],
            },
            Shortcut {
                action: "Step Back",
                keys: &[STEP_BACK],
            },
            Shortcut {
                action: "Step Forward",
                keys: &[STEP_FORWARD],
            },
            Shortcut {
                action: "Back 10 Frames",
                keys: &[STEP_BACK_10],
            },
            Shortcut {
                action: "Forward 10 Frames",
                keys: &[STEP_FORWARD_10],
            },
        ],
    },
    ShortcutGroup {
        title: "TIMING",
        note: Some("Uses the current playhead and applies to the selected line(s)."),
        items: &[
            Shortcut {
                action: "Set Start Time",
                keys: &[SET_START_TIME],
            },
            Shortcut {
                action: "Set End Time",
                keys: &[SET_END_TIME],
            },
            Shortcut {
                action: "Shift Times...",
                keys: &[SHIFT_TIMES],
            },
        ],
    },
    ShortcutGroup {
        title: "CUE TABLE",
        note: Some("Row shortcuts only fire while the cue table has focus."),
        items: &[
            Shortcut {
                action: "Select Previous Row",
                keys: &[SELECT_UP, SELECT_UP_EXTEND],
            },
            Shortcut {
                action: "Select Next Row",
                keys: &[SELECT_DOWN, SELECT_DOWN_EXTEND],
            },
            Shortcut {
                action: "Dismiss Row Menu",
                keys: &[DISMISS_MENU],
            },
            Shortcut {
                action: "Delete Lines",
                keys: &[DELETE, DELETE_ALT],
            },
            Shortcut {
                action: "Move Line Up",
                keys: &[MOVE_UP],
            },
            Shortcut {
                action: "Move Line Down",
                keys: &[MOVE_DOWN],
            },
            Shortcut {
                action: "Copy Lines",
                keys: &[COPY],
            },
            Shortcut {
                action: "Cut Lines",
                keys: &[CUT],
            },
            Shortcut {
                action: "Paste Lines",
                keys: &[PASTE],
            },
            Shortcut {
                action: "Paste Lines Over...",
                keys: &[PASTE_OVER],
            },
            Shortcut {
                action: "Select All",
                keys: &[SELECT_ALL],
            },
        ],
    },
    ShortcutGroup {
        title: "CUE EDITOR",
        note: Some("Shortcuts under the caret use the editor's own bindings."),
        items: &[
            Shortcut {
                action: "Save Subtitles",
                keys: &[SAVE_SUBTITLES],
            },
            Shortcut {
                action: "Save Subtitles As...",
                keys: &[SAVE_SUBTITLES_AS],
            },
            Shortcut {
                action: "Insert Space",
                keys: &[PLAY_PAUSE],
            },
        ],
    },
];
