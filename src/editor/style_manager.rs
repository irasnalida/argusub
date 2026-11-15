//! Modeless Style Manager popup: current script styles and persistent `.sty` catalogs.

use std::sync::Arc;

use gpui_kit::{
    App, Bounds, Context, Entity, FontWeight, MouseButton, MouseDownEvent, Point, Render,
    SharedString, Size, TitlebarOptions, WeakEntity, Window, WindowBounds, WindowHandle,
    WindowKind, WindowOptions, div, prelude::*, px, rgb, rgba,
};

use super::{Editor, style_editor::StyleEditorWindow};
use crate::{
    ass::{
        AssStyle, AssStyleSet, StyleCatalog, StyleMove, catalog_dir, list_catalogs,
        sanitize_catalog_name,
    },
    theme::{ACCENT, BG, BORDER, PANEL, PANEL_HI, ROW_SELECTED, TEXT, TEXT_DIM, UI_FONT},
    ui::{
        CaptionButtons, Dropdown, DropdownChanged, TextInput, TitleAlignment, WindowTitleBar,
        dialog_button,
    },
};

const WINDOW_W: f32 = 880.;
const WINDOW_H: f32 = 640.;

/// Which style set (and which entry in it) the editor is working on.
#[derive(Clone, Debug)]
pub(super) enum StyleTarget {
    NewCurrent,
    Current(String),
    NewStorage,
    Storage(String),
}

impl StyleTarget {
    pub(super) fn is_storage(&self) -> bool {
        matches!(self, Self::NewStorage | Self::Storage(_))
    }

    pub(super) fn original(&self) -> Option<&String> {
        match self {
            Self::Current(name) | Self::Storage(name) => Some(name),
            _ => None,
        }
    }
}

#[derive(Clone)]
enum ConfirmAction {
    DeleteCurrent(String),
    DeleteStorage(String),
    DeleteCatalog(String),
    SortStorage,
    OverwriteToCurrent(String),
    OverwriteToStorage(String),
}

struct ConfirmState {
    message: SharedString,
    yes: ConfirmAction,
    /// `None` makes the negative button a plain cancel.
    no: Option<ConfirmAction>,
}

struct PromptState {
    input: Entity<TextInput>,
}

enum Overlay {
    Confirm(ConfirmState),
    Prompt(PromptState),
}

pub(super) struct StyleManagerWindow {
    editor: WeakEntity<Editor>,
    catalog_names: Vec<String>,
    catalog: String,
    catalog_dropdown: Entity<Dropdown>,
    storage: AssStyleSet,
    storage_sel: Option<String>,
    /// Cached copy of the script's styles; the editor pushes updates.
    current: AssStyleSet,
    current_sel: Option<String>,
    /// No script is loaded, so nothing in this dialog may change on disk or in
    /// the editor.
    read_only: bool,
    editor_window: Option<WindowHandle<StyleEditorWindow>>,
    overlay: Option<Overlay>,
    error: Option<SharedString>,
}

impl StyleManagerWindow {
    pub(super) fn new(
        editor: WeakEntity<Editor>,
        preferred_catalog: String,
        current: AssStyleSet,
        read_only: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut catalog_names = list_catalogs();
        if catalog_names.is_empty() {
            catalog_names.push(preferred_catalog.clone());
        }
        let catalog = catalog_names
            .iter()
            .find(|name| name.eq_ignore_ascii_case(&preferred_catalog))
            .cloned()
            .unwrap_or_else(|| catalog_names[0].clone());

        let options = Arc::new(
            catalog_names
                .iter()
                .map(|name| SharedString::from(name.clone()))
                .collect::<Vec<_>>(),
        );
        let selected = catalog_names.iter().position(|name| name == &catalog);
        let catalog_dropdown = cx.new(|cx| Dropdown::new(options, selected, cx));
        cx.subscribe(
            &catalog_dropdown,
            |this, _, change: &DropdownChanged, cx| {
                this.on_catalog_selected(change.selected, cx);
            },
        )
        .detach();

        let storage = StyleCatalog::load(&catalog).styles;

        Self {
            editor,
            catalog_names,
            catalog,
            catalog_dropdown,
            storage,
            storage_sel: None,
            current,
            current_sel: None,
            read_only,
            editor_window: None,
            overlay: None,
            error: None,
        }
    }

    /// Replaces the cached script styles after the editor changed them itself.
    pub(super) fn set_current_styles(&mut self, styles: AssStyleSet, cx: &mut Context<Self>) {
        if styles == self.current {
            return;
        }
        if self
            .current_sel
            .as_ref()
            .is_some_and(|selected| styles.find(selected).is_none())
        {
            self.current_sel = None;
        }
        // A script arrived after the dialog opened in its placeholder state.
        self.read_only = false;
        self.current = styles;
        cx.notify();
    }

    // -----------------------------------------------------------------------
    // Catalog handling
    // -----------------------------------------------------------------------

    fn on_catalog_selected(&mut self, selected: Option<usize>, cx: &mut Context<Self>) {
        let Some(name) = selected
            .and_then(|index| self.catalog_names.get(index))
            .cloned()
        else {
            return;
        };
        if name == self.catalog {
            return;
        }
        self.load_catalog(name, cx);
    }

    fn load_catalog(&mut self, name: String, cx: &mut Context<Self>) {
        self.storage = StyleCatalog::load(&name).styles;
        self.catalog = name.clone();
        self.storage_sel = None;
        self.error = None;
        let _ = self
            .editor
            .update(cx, |editor, _| editor.style_catalog = name);
        cx.notify();
    }

    fn save_storage(&mut self) {
        let catalog = StyleCatalog {
            name: self.catalog.clone(),
            path: StyleCatalog::path_for(&self.catalog),
            styles: self.storage.clone(),
        };
        if let Err(error) = catalog.save() {
            self.error = Some(format!("Could not save catalog: {error}").into());
        }
    }

    fn sync_catalog_dropdown(&self, cx: &mut Context<Self>) {
        let options = Arc::new(
            self.catalog_names
                .iter()
                .map(|name| SharedString::from(name.clone()))
                .collect::<Vec<_>>(),
        );
        let selected = self
            .catalog_names
            .iter()
            .position(|name| name == &self.catalog);
        self.catalog_dropdown.update(cx, |dropdown, cx| {
            dropdown.set_options(options, selected, cx)
        });
    }

    fn begin_new_catalog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let input = cx.new(|cx| {
            TextInput::with_placeholder("New Catalog", "Catalog name", window, cx).framed(false)
        });
        self.overlay = Some(Overlay::Prompt(PromptState { input }));
        cx.notify();
    }

    fn finish_new_catalog(&mut self, cx: &mut Context<Self>) {
        if self.read_only {
            self.overlay = None;
            return;
        }
        let name = match &self.overlay {
            Some(Overlay::Prompt(prompt)) => prompt.input.read(cx).value().trim().to_string(),
            _ => return,
        };
        self.overlay = None;
        let name = sanitize_catalog_name(&name);
        if name.is_empty() {
            self.error = Some("Enter a catalog name".into());
            cx.notify();
            return;
        }
        if self
            .catalog_names
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(&name))
        {
            self.error = Some(format!("A catalog named \"{name}\" already exists").into());
            cx.notify();
            return;
        }

        let catalog = StyleCatalog {
            name: name.clone(),
            path: StyleCatalog::path_for(&name),
            styles: AssStyleSet::standard(),
        };
        if let Err(error) = catalog.save() {
            self.error = Some(format!("Could not create catalog: {error}").into());
            cx.notify();
            return;
        }

        self.catalog_names.push(name.clone());
        self.catalog_names.sort_by(|left, right| {
            left.to_lowercase()
                .cmp(&right.to_lowercase())
                .then_with(|| left.cmp(right))
        });
        self.storage = catalog.styles;
        self.catalog = name.clone();
        self.storage_sel = None;
        self.error = None;
        self.sync_catalog_dropdown(cx);
        let _ = self
            .editor
            .update(cx, |editor, _| editor.style_catalog = name);
        cx.notify();
    }

    fn confirm_delete_catalog(&mut self, cx: &mut Context<Self>) {
        if self.read_only || self.catalog_names.len() <= 1 {
            return;
        }
        self.overlay = Some(Overlay::Confirm(ConfirmState {
            message: format!("Delete the catalog \"{}\" and its file?", self.catalog).into(),
            yes: ConfirmAction::DeleteCatalog(self.catalog.clone()),
            no: None,
        }));
        cx.notify();
    }

    fn delete_catalog(&mut self, name: String, cx: &mut Context<Self>) {
        let _ = std::fs::remove_file(StyleCatalog::path_for(&name));
        self.catalog_names
            .retain(|existing| !existing.eq_ignore_ascii_case(&name));
        let next = self
            .catalog_names
            .first()
            .cloned()
            .unwrap_or_else(|| "Default".to_string());
        self.load_catalog(next, cx);
        self.sync_catalog_dropdown(cx);
        cx.notify();
    }

    // -----------------------------------------------------------------------
    // List actions
    // -----------------------------------------------------------------------

    fn select(
        &mut self,
        storage: bool,
        index: usize,
        open_editor: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = if storage {
            self.storage
                .styles
                .get(index)
                .map(|style| style.name().to_string())
        } else {
            self.current
                .styles
                .get(index)
                .map(|style| style.name().to_string())
        };
        let Some(name) = name else {
            return;
        };
        if storage {
            self.storage_sel = Some(name);
        } else {
            self.current_sel = Some(name);
        }
        if open_editor {
            self.edit_selected(storage, window, cx);
        } else {
            cx.notify();
        }
    }

    fn edit_selected(&mut self, storage: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let (target, style, format) = if storage {
            let Some(index) = self
                .storage_sel
                .as_ref()
                .and_then(|name| self.storage.find(name))
            else {
                return;
            };
            let style = self.storage.styles[index].clone();
            (
                StyleTarget::Storage(style.name().to_string()),
                style,
                self.storage.format.clone(),
            )
        } else {
            let set = self.current.clone();
            let Some(index) = self.current_sel.as_ref().and_then(|name| set.find(name)) else {
                return;
            };
            let style = set.styles[index].clone();
            (
                StyleTarget::Current(style.name().to_string()),
                style,
                set.format.clone(),
            )
        };
        self.open_editor(target, style, format, window, cx);
    }

    fn new_style(&mut self, storage: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let (target, format, name) = if storage {
            let name = if self.storage.find("Default").is_none() {
                "Default".to_string()
            } else {
                self.storage.unique_name("Default")
            };
            (StyleTarget::NewStorage, self.storage.format.clone(), name)
        } else {
            let set = self.current.clone();
            let name = if set.find("Default").is_none() {
                "Default".to_string()
            } else {
                set.unique_name("Default")
            };
            (StyleTarget::NewCurrent, set.format, name)
        };
        let mut style = AssStyle::new_default(&format);
        style.set_name(&name);
        self.open_editor(target, style, format, window, cx);
    }

    fn copy_style(&mut self, storage: bool, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        if storage {
            let Some(index) = self
                .storage_sel
                .as_ref()
                .and_then(|name| self.storage.find(name))
            else {
                return;
            };
            let name = self.storage.unique_name(self.storage.styles[index].name());
            let mut style = self.storage.styles[index].clone();
            style.set_name(&name);
            self.storage.styles.insert(index + 1, style);
            self.save_storage();
            self.storage_sel = Some(name);
        } else {
            let mut set = self.current.clone();
            let Some(index) = self.current_sel.as_ref().and_then(|name| set.find(name)) else {
                return;
            };
            let name = set.unique_name(set.styles[index].name());
            let mut style = set.styles[index].clone();
            style.set_name(&name);
            set.styles.insert(index + 1, style);
            self.apply_current(&set, None, cx);
            self.current_sel = Some(name);
        }
        cx.notify();
    }

    fn delete_style(&mut self, storage: bool, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        if storage {
            let Some(index) = self
                .storage_sel
                .as_ref()
                .and_then(|name| self.storage.find(name))
            else {
                return;
            };
            let name = self.storage.styles[index].name().to_string();
            self.overlay = Some(Overlay::Confirm(ConfirmState {
                message: format!("Delete the style \"{name}\" from storage?").into(),
                yes: ConfirmAction::DeleteStorage(name),
                no: None,
            }));
        } else {
            let set = self.current.clone();
            let Some(index) = self.current_sel.as_ref().and_then(|name| set.find(name)) else {
                return;
            };
            let name = set.styles[index].name().to_string();
            let uses = self.style_usage(&name, cx);
            let message = if uses == 0 {
                format!("Delete the style \"{name}\"?")
            } else {
                format!(
                    "Delete the style \"{name}\"?\n{uses} dialogue line(s) use it and will lose their style."
                )
            };
            self.overlay = Some(Overlay::Confirm(ConfirmState {
                message: message.into(),
                yes: ConfirmAction::DeleteCurrent(name),
                no: None,
            }));
        }
        cx.notify();
    }

    fn move_selected(&mut self, storage: bool, movement: StyleMove, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        if movement == StyleMove::Sort {
            if storage {
                self.overlay = Some(Overlay::Confirm(ConfirmState {
                    message: "Sort the storage alphabetically? This cannot be undone.".into(),
                    yes: ConfirmAction::SortStorage,
                    no: None,
                }));
                cx.notify();
            } else {
                let mut set = self.current.clone();
                set.move_style(0, StyleMove::Sort);
                self.apply_current(&set, None, cx);
                cx.notify();
            }
            return;
        }

        if storage {
            let Some(index) = self
                .storage_sel
                .as_ref()
                .and_then(|name| self.storage.find(name))
                .or_else(|| {
                    self.storage_sel
                        .as_ref()
                        .and_then(|name| self.storage.find(name))
                })
            else {
                return;
            };
            self.storage.move_style(index, movement);
            self.save_storage();
        } else {
            let mut set = self.current.clone();
            let Some(index) = self.current_sel.as_ref().and_then(|name| set.find(name)) else {
                return;
            };
            set.move_style(index, movement);
            self.apply_current(&set, None, cx);
        }
        cx.notify();
    }

    fn apply_current(
        &mut self,
        styles: &AssStyleSet,
        rename: Option<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        match self.editor.update(cx, |editor, cx| {
            editor.apply_style_change(styles, rename, cx)
        }) {
            Ok(()) => {
                self.current = styles.clone();
                self.error = None;
            }
            Err(_) => self.error = Some("The subtitle editor is closed".into()),
        }
    }

    pub(super) fn style_usage(&self, name: &str, cx: &App) -> usize {
        self.editor
            .read_with(cx, |editor, _| {
                editor
                    .cues
                    .iter()
                    .filter(|cue| {
                        cue.style.eq_ignore_ascii_case(name)
                            || crate::ass::text_uses_style(cue.render_text(), name)
                            || crate::ass::text_uses_style(&cue.text, name)
                    })
                    .count()
            })
            .unwrap_or(0)
    }

    // -----------------------------------------------------------------------
    // Cross-copying
    // -----------------------------------------------------------------------

    fn copy_to_current(&mut self, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let Some(index) = self
            .storage_sel
            .as_ref()
            .and_then(|name| self.storage.find(name))
        else {
            return;
        };
        let name = self.storage.styles[index].name().to_string();
        let set = self.current.clone();
        if set.find(&name).is_some() {
            self.overlay = Some(Overlay::Confirm(ConfirmState {
                message: format!(
                    "A style named \"{name}\" already exists in the current script. Overwrite it?"
                )
                .into(),
                yes: ConfirmAction::OverwriteToCurrent(name),
                no: None,
            }));
            cx.notify();
            return;
        }
        self.copy_storage_style_into_current(&name, false, cx);
    }

    fn copy_to_storage(&mut self, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let set = self.current.clone();
        let Some(index) = self.current_sel.as_ref().and_then(|name| set.find(name)) else {
            return;
        };
        let name = set.styles[index].name().to_string();
        if self.storage.find(&name).is_some() {
            self.overlay = Some(Overlay::Confirm(ConfirmState {
                message: format!(
                    "A style named \"{name}\" already exists in storage. Overwrite it?"
                )
                .into(),
                yes: ConfirmAction::OverwriteToStorage(name),
                no: None,
            }));
            cx.notify();
            return;
        }
        self.copy_current_style_into_storage(&name, false, cx);
    }

    fn copy_storage_style_into_current(
        &mut self,
        name: &str,
        overwrite: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.storage.find(name) else {
            return;
        };
        let mut set = self.current.clone();
        let style = self.storage.styles[index].rebased(&set.format);
        match set.find(name) {
            Some(existing) => {
                if !overwrite {
                    return;
                }
                set.styles[existing] = style;
            }
            None => set.styles.push(style),
        }
        self.apply_current(&set, None, cx);
        self.current_sel = Some(name.to_string());
        cx.notify();
    }

    fn copy_current_style_into_storage(
        &mut self,
        name: &str,
        overwrite: bool,
        cx: &mut Context<Self>,
    ) {
        let set = self.current.clone();
        let Some(index) = set.find(name) else {
            return;
        };
        let style = set.styles[index].rebased(&self.storage.format);
        match self.storage.find(name) {
            Some(existing) => {
                if !overwrite {
                    return;
                }
                self.storage.styles[existing] = style;
            }
            None => self.storage.styles.push(style),
        }
        self.save_storage();
        self.storage_sel = Some(name.to_string());
        cx.notify();
    }

    // -----------------------------------------------------------------------
    // Confirmations
    // -----------------------------------------------------------------------

    fn run_confirm(&mut self, action: ConfirmAction, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        match action {
            ConfirmAction::DeleteCurrent(name) => {
                let mut set = self.current.clone();
                if let Some(index) = set.find(&name) {
                    set.styles.remove(index);
                }
                self.apply_current(&set, None, cx);
                if self
                    .current_sel
                    .as_deref()
                    .is_some_and(|selected| selected.eq_ignore_ascii_case(&name))
                {
                    self.current_sel = None;
                }
            }
            ConfirmAction::DeleteStorage(name) => {
                if let Some(index) = self.storage.find(&name) {
                    self.storage.styles.remove(index);
                }
                self.save_storage();
                if self
                    .storage_sel
                    .as_deref()
                    .is_some_and(|selected| selected.eq_ignore_ascii_case(&name))
                {
                    self.storage_sel = None;
                }
            }
            ConfirmAction::DeleteCatalog(name) => self.delete_catalog(name, cx),
            ConfirmAction::SortStorage => {
                self.storage.move_style(0, StyleMove::Sort);
                self.save_storage();
            }
            ConfirmAction::OverwriteToCurrent(name) => {
                self.copy_storage_style_into_current(&name, true, cx)
            }
            ConfirmAction::OverwriteToStorage(name) => {
                self.copy_current_style_into_storage(&name, true, cx)
            }
        }
        cx.notify();
    }

    // -----------------------------------------------------------------------
    // Editor callbacks
    // -----------------------------------------------------------------------

    pub(super) fn commit_style(
        &mut self,
        target: StyleTarget,
        style: AssStyle,
        retarget: bool,
        cx: &mut Context<Self>,
    ) -> Result<(), SharedString> {
        let name = style.name().trim().to_string();
        if name.is_empty() {
            return Err("The style name cannot be empty".into());
        }
        if self.read_only {
            return Err("No subtitles are loaded.".into());
        }
        let mut style = style;
        style.set_name(&name);
        let original = target.original().cloned();

        if target.is_storage() {
            let mut set = self.storage.clone();
            let index = original.as_ref().and_then(|old| set.find(old));
            if set.styles.iter().enumerate().any(|(existing, style)| {
                existing != index.unwrap_or(usize::MAX) && style.name().eq_ignore_ascii_case(&name)
            }) {
                return Err(
                    "There is already a style with this name. Please choose another name.".into(),
                );
            }
            let style = style.rebased(&set.format);
            match index {
                Some(index) => set.styles[index] = style,
                None => set.styles.push(style),
            }
            self.storage = set;
            self.save_storage();
            self.storage_sel = Some(name);
            cx.notify();
            return Ok(());
        }

        let mut set = self.current.clone();
        let index = original.as_ref().and_then(|old| set.find(old));
        if set.styles.iter().enumerate().any(|(existing, style)| {
            existing != index.unwrap_or(usize::MAX) && style.name().eq_ignore_ascii_case(&name)
        }) {
            return Err(
                "There is already a style with this name. Please choose another name.".into(),
            );
        }

        let style = style.rebased(&set.format);
        match index {
            Some(index) => set.styles[index] = style,
            None => set.styles.push(style),
        }

        let rename = retarget
            .then(|| {
                original
                    .as_deref()
                    .filter(|old| !old.eq_ignore_ascii_case(&name))
                    .map(|old| (old.to_string(), name.clone()))
            })
            .flatten();

        self.apply_current(&set, rename, cx);
        self.current_sel = Some(name);
        cx.notify();
        Ok(())
    }

    fn open_editor(
        &mut self,
        target: StyleTarget,
        working: AssStyle,
        format: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(handle) = self.editor_window {
            if handle
                .update(cx, |_, window, _| window.activate_window())
                .is_ok()
            {
                return;
            }
            self.editor_window = None;
        }
        const EDITOR_W: f32 = 760.;
        const EDITOR_H: f32 = 760.;
        let parent = window.bounds();
        let x = f32::from(parent.origin.x) + (f32::from(parent.size.width) - EDITOR_W) / 2.0;
        let y = f32::from(parent.origin.y) + (f32::from(parent.size.height) - EDITOR_H) / 2.0;
        let bounds = Bounds {
            origin: Point {
                x: px(x.max(0.0)),
                y: px(y.max(0.0)),
            },
            size: Size {
                width: px(EDITOR_W),
                height: px(EDITOR_H),
            },
        };
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("Style Editor".into()),
                appears_transparent: true,
                ..Default::default()
            }),
            focus: true,
            show: true,
            kind: WindowKind::Dialog,
            is_resizable: false,
            is_minimizable: false,
            ..Default::default()
        };
        let manager = cx.weak_entity();
        let fonts = cx.text_system().all_font_names();
        let result = cx.open_window(options, move |window, cx| {
            cx.new(|cx| StyleEditorWindow::new(manager, target, working, format, fonts, window, cx))
        });
        match result {
            Ok(handle) => self.editor_window = Some(handle),
            Err(error) => {
                self.error = Some(format!("Could not open the style editor: {error:#}").into());
            }
        }
        cx.notify();
    }

    // -----------------------------------------------------------------------
    // Rendering
    // -----------------------------------------------------------------------

    fn pane(
        &self,
        storage: bool,
        set: &AssStyleSet,
        selected: Option<usize>,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Div {
        let side = if storage { 0usize } else { 1usize };
        let names = set.names();
        let read_only = self.read_only;
        let has_selection = !read_only && selected.is_some();
        let can_up = has_selection && selected.is_some_and(|index| index > 0);
        let can_down = has_selection && selected.is_some_and(|index| index + 1 < names.len());
        let can_sort = !read_only && names.len() > 1;

        let mut list = div()
            .id(("style-list", side))
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .rounded_sm()
            .border_1()
            .border_color(rgb(BORDER))
            .bg(rgb(BG))
            .py(px(2.));

        if names.is_empty() {
            list = list.child(
                div()
                    .px_2()
                    .py_1()
                    .text_xs()
                    .text_color(rgb(TEXT_DIM))
                    .child(if storage {
                        "This catalog is empty."
                    } else {
                        "This script has no styles."
                    }),
            );
        }

        for (index, name) in names.iter().enumerate() {
            let is_selected = selected == Some(index);
            list = list.child(
                div()
                    .id(("style-row", side * 100_000 + index))
                    .mx(px(2.))
                    .px_2()
                    .h(px(24.))
                    .flex()
                    .items_center()
                    .rounded_sm()
                    .text_sm()
                    .cursor_pointer()
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_color(rgb(TEXT))
                    .when(is_selected, |this| this.bg(rgb(ROW_SELECTED)))
                    .hover(|this| this.bg(rgb(PANEL_HI)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            this.select(storage, index, event.click_count >= 2, window, cx);
                        }),
                    )
                    .child(name.to_string()),
            );
        }

        let move_strip = div()
            .flex()
            .items_center()
            .gap_1()
            .child(tool_button(
                ("move-up", side),
                "↑",
                can_up,
                cx.listener(move |this, _, _, cx| this.move_selected(storage, StyleMove::Up, cx)),
            ))
            .child(tool_button(
                ("move-top", side),
                "⤒",
                can_up,
                cx.listener(move |this, _, _, cx| this.move_selected(storage, StyleMove::Top, cx)),
            ))
            .child(tool_button(
                ("move-down", side),
                "↓",
                can_down,
                cx.listener(move |this, _, _, cx| this.move_selected(storage, StyleMove::Down, cx)),
            ))
            .child(tool_button(
                ("move-bottom", side),
                "⤓",
                can_down,
                cx.listener(move |this, _, _, cx| {
                    this.move_selected(storage, StyleMove::Bottom, cx)
                }),
            ))
            .child(tool_button(
                ("move-sort", side),
                "A-Z",
                can_sort,
                cx.listener(move |this, _, _, cx| this.move_selected(storage, StyleMove::Sort, cx)),
            ));

        let actions = div()
            .flex()
            .items_center()
            .gap_1()
            .child(tool_button(
                ("style-new", side),
                "New",
                !read_only,
                cx.listener(move |this, _, window, cx| this.new_style(storage, window, cx)),
            ))
            .child(tool_button(
                ("style-edit", side),
                "Edit",
                has_selection,
                cx.listener(move |this, _, window, cx| this.edit_selected(storage, window, cx)),
            ))
            .child(tool_button(
                ("style-copy", side),
                "Copy",
                has_selection,
                cx.listener(move |this, _, _, cx| this.copy_style(storage, cx)),
            ))
            .child(tool_button(
                ("style-delete", side),
                "Delete",
                has_selection,
                cx.listener(move |this, _, _, cx| this.delete_style(storage, cx)),
            ));

        // Cross-namespace copy lives with the list it copies *from*, like Aegisub.
        let cross: gpui_kit::AnyElement = if storage {
            dialog_button(
                "copy-to-current",
                "Copy to current script →".into(),
                false,
                !has_selection,
                cx.listener(|this, _, _, cx| this.copy_to_current(cx)),
            )
            .into_any_element()
        } else {
            dialog_button(
                "copy-to-storage",
                "← Copy to storage".into(),
                false,
                !has_selection,
                cx.listener(|this, _, _, cx| this.copy_to_storage(cx)),
            )
            .into_any_element()
        };

        div()
            .flex()
            .flex_1()
            .min_w(px(0.))
            .flex_col()
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(TEXT_DIM))
                    .child(if storage { "Storage" } else { "Current script" }),
            )
            .child(list)
            .child(move_strip)
            .child(cross)
            .child(actions)
    }

    fn overlay_element(&self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let Some(overlay) = &self.overlay else {
            return div().into_any_element();
        };

        let panel = match overlay {
            Overlay::Confirm(confirm) => {
                let message = confirm.message.clone();
                let yes = confirm.yes.clone();
                let no = confirm.no.clone();
                let no_label = if no.is_some() { "No" } else { "Cancel" };
                div()
                    .id("style-confirm")
                    .w(px(440.))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .p_4()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(BORDER))
                    .bg(rgb(PANEL))
                    .shadow_md()
                    .child(div().text_sm().whitespace_normal().child(message))
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child(dialog_button(
                                "confirm-no",
                                no_label.into(),
                                false,
                                false,
                                cx.listener(move |this, _, _, cx| {
                                    this.overlay = None;
                                    if let Some(action) = no.clone() {
                                        this.run_confirm(action, cx);
                                    }
                                    cx.notify();
                                }),
                            ))
                            .child(dialog_button(
                                "confirm-yes",
                                "Yes".into(),
                                true,
                                false,
                                cx.listener(move |this, _, _, cx| {
                                    this.overlay = None;
                                    this.run_confirm(yes.clone(), cx);
                                    cx.notify();
                                }),
                            )),
                    )
                    .into_any_element()
            }
            Overlay::Prompt(prompt) => {
                let input = prompt.input.clone();
                div()
                    .id("style-prompt")
                    .w(px(440.))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .p_4()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(BORDER))
                    .bg(rgb(PANEL))
                    .shadow_md()
                    .child(div().text_sm().child("Catalog name"))
                    .child(
                        div()
                            .h(px(26.))
                            .w_full()
                            .rounded_sm()
                            .border_1()
                            .border_color(rgb(BORDER))
                            .bg(rgb(BG))
                            .child(input.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child(dialog_button(
                                "prompt-cancel",
                                "Cancel".into(),
                                false,
                                false,
                                cx.listener(|this, _, _, cx| {
                                    this.overlay = None;
                                    cx.notify();
                                }),
                            ))
                            .child(dialog_button(
                                "prompt-ok",
                                "OK".into(),
                                true,
                                false,
                                cx.listener(|this, _, _, cx| this.finish_new_catalog(cx)),
                            )),
                    )
                    .into_any_element()
            }
        };

        div()
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x00000099))
            .occlude()
            .child(panel)
            .into_any_element()
    }
}

impl Render for StyleManagerWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let current = self.current.clone();
        let storage_index = self
            .storage_sel
            .as_ref()
            .and_then(|name| self.storage.find(name));
        let current_index = self
            .current_sel
            .as_ref()
            .and_then(|name| current.find(name));

        let catalog_row = div()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(rgb(BORDER))
            .bg(rgb(PANEL))
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(TEXT_DIM))
                    .child("Catalog of available storages:"),
            )
            .child(div().w(px(220.)).child(self.catalog_dropdown.clone()))
            .child(tool_button(
                ("catalog-new", 9),
                "New…",
                !self.read_only,
                cx.listener(|this, _, window, cx| this.begin_new_catalog(window, cx)),
            ))
            .child(tool_button(
                ("catalog-delete", 9),
                "Delete",
                !self.read_only && self.catalog_names.len() > 1,
                cx.listener(|this, _, _, cx| this.confirm_delete_catalog(cx)),
            ));

        let panes = div()
            .flex()
            .flex_1()
            .min_h(px(0.))
            .gap_4()
            .p_3()
            .child(self.pane(true, &self.storage, storage_index, cx))
            .child(self.pane(false, &current, current_index, cx));

        let error = self.error.clone();
        let footer = div()
            .h(px(52.))
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .px_6()
            .border_t_1()
            .border_color(rgb(BORDER))
            .bg(rgb(PANEL))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .overflow_hidden()
                    .text_xs()
                    .text_color(rgb(if error.is_some() { 0xfca5a5 } else { TEXT_DIM }))
                    .child(error.unwrap_or_else(|| {
                        if self.read_only {
                            "No subtitles are loaded: the style list is read-only.".into()
                        } else {
                            format!("Style files: {}", catalog_dir().display()).into()
                        }
                    })),
            )
            .child(dialog_button(
                "style-manager-close",
                "Close".into(),
                false,
                false,
                cx.listener(|_, _, window, _| window.remove_window()),
            ));

        div()
            .id("style-manager")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .font_family(UI_FONT)
            .child(
                WindowTitleBar::new("Style Manager")
                    .caption_buttons(CaptionButtons::close_only())
                    .title_alignment(TitleAlignment::Start)
                    .render(window),
            )
            .child(catalog_row)
            .child(panes)
            .child(footer)
            .child(self.overlay_element(cx))
    }
}

fn tool_button(
    id: (&'static str, usize),
    label: impl Into<SharedString>,
    enabled: bool,
    handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    div()
        .id(id)
        .h(px(22.))
        .px(px(7.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_sm()
        .border_1()
        .border_color(rgb(BORDER))
        .bg(rgb(PANEL_HI))
        .text_xs()
        .text_color(rgb(if enabled { TEXT } else { TEXT_DIM }))
        .when(enabled, |this| {
            this.cursor_pointer()
                .hover(|style| style.border_color(rgb(ACCENT)).bg(rgb(0x2f333c)))
                .on_mouse_down(MouseButton::Left, handler)
        })
        .when(!enabled, |this| this.opacity(0.45))
        .child(label.into())
}

impl Editor {
    pub(super) fn open_style_manager(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(handle) = self.style_manager_window {
            if handle
                .update(cx, |_, window, _| window.activate_window())
                .is_ok()
            {
                self.open_menu = None;
                return;
            }
            self.style_manager_window = None;
        }

        let catalog = resolve_catalog(&self.style_catalog);
        let parent = window.bounds();
        let x = f32::from(parent.origin.x) + (f32::from(parent.size.width) - WINDOW_W) / 2.0;
        let y = f32::from(parent.origin.y) + (f32::from(parent.size.height) - WINDOW_H) / 2.0;
        let bounds = Bounds {
            origin: Point {
                x: px(x.max(0.0)),
                y: px(y.max(0.0)),
            },
            size: Size {
                width: px(WINDOW_W),
                height: px(WINDOW_H),
            },
        };
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("Style Manager".into()),
                appears_transparent: true,
                ..Default::default()
            }),
            focus: true,
            show: true,
            kind: WindowKind::PopUp,
            is_resizable: false,
            is_minimizable: false,
            ..Default::default()
        };

        let editor = cx.weak_entity();
        let manager_catalog = catalog.clone();
        // With no subtitles there is nothing to edit: show the default style so
        // the dialog still explains what the script would use, and lock it.
        let read_only = self.ass_builder.is_none();
        let initial_styles = match &self.ass_builder {
            Some(builder) => builder.styles(),
            None => readonly_styles(),
        };
        let result = cx.open_window(options, move |_window, cx| {
            cx.new(|cx| {
                StyleManagerWindow::new(editor, manager_catalog, initial_styles, read_only, cx)
            })
        });

        self.open_menu = None;
        match result {
            Ok(handle) => {
                self.style_manager_window = Some(handle);
                self.style_catalog = catalog;
            }
            Err(error) => {
                self.status = format!("Error opening style manager: {error:#}").into();
            }
        }
        cx.notify();
    }
}

/// Picks the catalog to open, creating the seeded `Default` catalog on first use.
fn resolve_catalog(preferred: &str) -> String {
    let names = list_catalogs();
    if names.is_empty() {
        let seed = StyleCatalog {
            name: "Default".to_string(),
            path: StyleCatalog::path_for("Default"),
            styles: AssStyleSet::with_default_style(),
        };
        let _ = seed.save();
        return "Default".to_string();
    }
    names
        .iter()
        .find(|name| name.eq_ignore_ascii_case(preferred))
        .cloned()
        .unwrap_or_else(|| names[0].clone())
}

/// The style list shown when no script is loaded: a single read-only `Arial`.
fn readonly_styles() -> AssStyleSet {
    let mut set = AssStyleSet::standard();
    let mut style = AssStyle::new_default(&set.format);
    style.set_name("Arial");
    style.set_font_name("Arial");
    set.styles.push(style);
    set
}
