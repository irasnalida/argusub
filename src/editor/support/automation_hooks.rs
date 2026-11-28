//! App-specific half of the debug automation bridge.
//!
//! The protocol, transport and input dispatch live in `gpui-automation`. This
//! module supplies Argusub's state and action names, plus custom commands that
//! target other GPUI windows (Settings, Style Manager, dialogs) rather than the
//! editor window the bridge is bound to.

use gpui_kit::{
    AnyView, AnyWindowHandle, App, Keystroke, Modifiers, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, PlatformInput, Point, ScrollDelta, ScrollEvent, Window, px,
};
use image::imageops::FilterType;
use image::{RgbaImage, imageops};
use serde_json::{Value, json};

use crate::editor::Editor;
use crate::workspace::WorkspaceView;

pub(crate) fn start(window: AnyWindowHandle, cx: &mut App) {
    gpui_automation::start(window, Hooks, cx);
}

struct Hooks;

impl gpui_automation::Hooks for Hooks {
    fn state(&self, root: &AnyView, window: &Window, cx: &App) -> Value {
        let Ok(root) = root.clone().downcast::<WorkspaceView>() else {
            return Value::Null;
        };
        root.read(cx).editor().read(cx).automation_state(window, cx)
    }

    fn action(&mut self, name: &str, _root: &AnyView, window: &mut Window, cx: &mut App) -> bool {
        dispatch_named_action(name, window, cx)
    }

    fn custom(
        &mut self,
        name: &str,
        args: &Value,
        root: &AnyView,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<Value, String> {
        let target = args.get("target").and_then(Value::as_str).unwrap_or("main");

        match name {
            "screenshot-combined" | "combined-screenshot" => {
                let path = required_str(args, "path")?;
                if !is_main(target) {
                    return Err(format!("{name} only supports the main window"));
                }
                let time_ms = args.get("time_ms").and_then(Value::as_u64);
                save_combined_screenshot(root, path, time_ms, window, cx)
            }
            "window-screenshot" => {
                let path = required_str(args, "path")?;
                if is_main(target) {
                    save_screenshot(path, window, cx)
                } else {
                    let handle = resolve_window(target, cx)?;
                    handle
                        .update(cx, |_, window, cx| save_screenshot(path, window, cx))
                        .map_err(|error| format!("window {target:?}: {error}"))?
                }
            }
            "window-click" => {
                let x = required_f32(args, "x")?;
                let y = required_f32(args, "y")?;
                if is_main(target) {
                    dispatch_click(window, cx, x, y);
                } else {
                    let handle = resolve_window(target, cx)?;
                    handle
                        .update(cx, |_, window, cx| dispatch_click(window, cx, x, y))
                        .map_err(|error| format!("window {target:?}: {error}"))?;
                }
                Ok(json!({ "x": x, "y": y }))
            }
            "window-key" => {
                let key = required_str(args, "key")?;
                if is_main(target) {
                    dispatch_key(window, cx, key)?;
                } else {
                    let handle = resolve_window(target, cx)?;
                    handle
                        .update(cx, |_, window, cx| dispatch_key(window, cx, key))
                        .map_err(|error| format!("window {target:?}: {error}"))??;
                }
                Ok(json!({ "key": key }))
            }
            "window-scroll" => {
                let x = required_f32(args, "x")?;
                let y = required_f32(args, "y")?;
                let dy = args.get("dy").and_then(Value::as_f64).unwrap_or(0.0) as f32;
                if is_main(target) {
                    dispatch_scroll(window, cx, x, y, dy);
                } else {
                    let handle = resolve_window(target, cx)?;
                    handle
                        .update(cx, |_, window, cx| dispatch_scroll(window, cx, x, y, dy))
                        .map_err(|error| format!("window {target:?}: {error}"))?;
                }
                Ok(json!({ "x": x, "y": y, "dy": dy }))
            }
            "window-tree" => {
                if is_main(target) {
                    Ok(tree_json(window))
                } else {
                    let handle = resolve_window(target, cx)?;
                    handle
                        .update(cx, |_, window, _| tree_json(window))
                        .map_err(|error| format!("window {target:?}: {error}"))
                }
            }
            _ => Err(format!("unknown custom command {name:?}")),
        }
    }
}

impl Editor {
    fn automation_state(&self, window: &Window, cx: &App) -> Value {
        let viewport = window.viewport_size();
        let bounds = window.bounds();
        let source = self.cue_source_editor.read(cx).value().to_string();
        let translation = self.cue_translation_editor.read(cx).value().to_string();
        let selected: Vec<u64> = self.selected_ids.iter().copied().collect();

        json!({
            "window": {
                "width": f32::from(viewport.width),
                "height": f32::from(viewport.height),
                "scale": window.scale_factor(),
                "active": window.is_window_active(),
                "x": f32::from(bounds.origin.x),
                "y": f32::from(bounds.origin.y),
            },
            "dictionary": if self.dictionary.is_some() {
                "ready"
            } else if self.dictionary_error.is_some() {
                "error"
            } else {
                "loading"
            },
            "cue_count": self.cues.len(),
            "selected": selected,
            "source": source,
            "translation": translation,
            "video": self.video_path.as_deref().map(|path| path.display().to_string()),
            "subtitle": self.subtitle_path.as_deref().map(|path| path.display().to_string()),
            "status": self.status.to_string(),
            "modified": self.modified,
        })
    }
}

/// Window targets that map to the editor window the bridge owns.
fn is_main(target: &str) -> bool {
    matches!(target, "main" | "editor" | "argusub")
}

/// Resolves a window by alias or by a suffix of its root view type name.
fn resolve_window(target: &str, cx: &App) -> Result<AnyWindowHandle, String> {
    let wanted = match target {
        "settings" => "SettingsWindow",
        "style-manager" | "style_manager" => "StyleManagerWindow",
        "style-editor" | "style_editor" => "StyleEditorWindow",
        "export" => "ExportWindow",
        "shift-times" | "shift_times" => "ShiftTimesWindow",
        "paste-over" | "paste_over" => "PasteOverWindow",
        "properties" | "resample" => "PropertiesWindow",
        "unsaved" => "UnsavedWindow",
        other => other,
    };

    cx.windows()
        .into_iter()
        .find(|handle| {
            let name = handle.root_entity_type_name();
            name == wanted || name.ends_with(wanted)
        })
        .ok_or_else(|| format!("window {target:?} is not open"))
}

fn required_str<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("missing string argument {key:?}"))
}

fn required_f32(args: &Value, key: &str) -> Result<f32, String> {
    args.get(key)
        .and_then(Value::as_f64)
        .map(|value| value as f32)
        .ok_or_else(|| format!("missing number argument {key:?}"))
}

fn save_screenshot(path: &str, window: &mut Window, cx: &mut App) -> Result<Value, String> {
    let _ = window.draw(cx);
    let image = window
        .render_to_image()
        .map_err(|error| format!("render screenshot: {error}"))?;
    write_image(path, &image)?;
    Ok(json!({
        "path": path,
        "width": image.width(),
        "height": image.height(),
    }))
}

fn write_image(path: &str, image: &RgbaImage) -> Result<(), String> {
    if let Some(parent) = std::path::Path::new(path).parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    image
        .save(path)
        .map_err(|error| format!("save screenshot: {error}"))
}

/// Renders the GPUI scene and pastes the current video frame into the video
/// box, since `render_to_image` cannot see the native composition surface.
///
/// Only background pixels inside the box are replaced, so GPUI overlays drawn
/// above the video (visual-tool handles, OCR crop, readout) stay visible.
fn save_combined_screenshot(
    root: &AnyView,
    output: &str,
    time_ms: Option<u64>,
    window: &mut Window,
    cx: &mut App,
) -> Result<Value, String> {
    let _ = window.draw(cx);
    let viewport = window.viewport_size();
    let mut image = window
        .render_to_image()
        .map_err(|error| format!("render screenshot: {error}"))?;

    let editor = root
        .clone()
        .downcast::<WorkspaceView>()
        .map_err(|_| "the main window is not an Editor".to_string())?;
    let editor = editor.read(cx).editor();
    let (video_path, position_ms, bounds) = {
        let editor = editor.read(cx);
        let video_path = editor
            .video_path
            .clone()
            .filter(|_| editor.player.is_some());
        (
            video_path,
            editor.current_ms(),
            *editor.visual_bounds.lock(),
        )
    };

    let Some(video_path) = video_path else {
        write_image(output, &image)?;
        return Ok(json!({
            "path": output,
            "width": image.width(),
            "height": image.height(),
            "video": false,
        }));
    };

    // The screenshot is in physical pixels; the recorded video bounds are in
    // logical pixels. Derive the factors from the image itself so rounding in
    // the render target does not shift the paste rect.
    let viewport_width = f32::from(viewport.width).max(1.0);
    let viewport_height = f32::from(viewport.height).max(1.0);
    let scale_x = image.width() as f32 / viewport_width;
    let scale_y = image.height() as f32 / viewport_height;

    // Keep the full box size even when the window clips it: the native surface
    // is clipped, not scaled, so the frame must be fitted to the full box and
    // only its visible part blitted.
    let left = (f32::from(bounds.origin.x) * scale_x).round().max(0.0) as i64;
    let top = (f32::from(bounds.origin.y) * scale_y).round().max(0.0) as i64;
    let target_width = (f32::from(bounds.size.width) * scale_x).round().max(0.0) as u32;
    let target_height = (f32::from(bounds.size.height) * scale_y).round().max(0.0) as u32;
    if target_width == 0
        || target_height == 0
        || left >= i64::from(image.width())
        || top >= i64::from(image.height())
    {
        write_image(output, &image)?;
        return Ok(json!({
            "path": output,
            "width": image.width(),
            "height": image.height(),
            "video": false,
            "video_error": "the video bounds are empty",
        }));
    }
    let target = (target_width, target_height);

    let at_ms = time_ms.unwrap_or(position_ms);
    let frame = match gpui_video::capture_frame(&video_path, at_ms) {
        Ok(frame) => frame,
        Err(error) => {
            write_image(output, &image)?;
            return Ok(json!({
                "path": output,
                "width": image.width(),
                "height": image.height(),
                "video": false,
                "video_error": format!("{error:#}"),
            }));
        }
    };

    let Some(frame_image) = RgbaImage::from_raw(frame.width, frame.height, frame.to_rgba()) else {
        return Err("building the video frame image".to_string());
    };
    let (offset_x, offset_y, frame_width, frame_height) =
        fit_inside((frame.width, frame.height), target);
    let scaled = imageops::resize(
        &frame_image,
        frame_width,
        frame_height,
        FilterType::Triangle,
    );

    for (x, y, pixel) in scaled.enumerate_pixels() {
        let target_x = left + i64::from(offset_x) + i64::from(x);
        let target_y = top + i64::from(offset_y) + i64::from(y);
        if target_x < 0
            || target_y < 0
            || target_x >= i64::from(image.width())
            || target_y >= i64::from(image.height())
        {
            continue;
        }
        let destination = image.get_pixel_mut(target_x as u32, target_y as u32);
        if is_background(destination) {
            *destination = *pixel;
        }
    }

    write_image(output, &image)?;
    Ok(json!({
        "path": output,
        "width": image.width(),
        "height": image.height(),
        "video": {
            "path": video_path.display().to_string(),
            "time_ms": at_ms,
            "x": left + i64::from(offset_x),
            "y": top + i64::from(offset_y),
            "w": frame_width,
            "h": frame_height,
        },
    }))
}

/// The largest centered rectangle of `source`'s aspect ratio that fits in
/// `target`, matching the video processor's letterboxing.
fn fit_inside(source: (u32, u32), target: (u32, u32)) -> (u32, u32, u32, u32) {
    let (source_width, source_height) = (u64::from(source.0.max(1)), u64::from(source.1.max(1)));
    let (target_width, target_height) = (u64::from(target.0), u64::from(target.1));
    let (width, height) = if target_width * source_height <= target_height * source_width {
        (
            target_width,
            (target_width * source_height / source_width).max(1),
        )
    } else {
        (
            (target_height * source_width / source_height).max(1),
            target_height,
        )
    };
    (
        ((target_width - width) / 2) as u32,
        ((target_height - height) / 2) as u32,
        width as u32,
        height as u32,
    )
}

/// Whether a screenshot pixel is the video box's plain background, as opposed
/// to a GPUI overlay painted over it.
fn is_background(pixel: &image::Rgba<u8>) -> bool {
    const TOLERANCE: u8 = 2;
    let [red, green, blue, _] = pixel.0;
    red <= TOLERANCE && green <= TOLERANCE && blue <= TOLERANCE
}

fn dispatch_click(window: &mut Window, cx: &mut App, x: f32, y: f32) {
    let position = Point { x: px(x), y: px(y) };
    let modifiers = Modifiers::default();
    let button = MouseButton::Left;

    window.dispatch_event(
        PlatformInput::MouseMove(MouseMoveEvent {
            position,
            pressed_button: None,
            modifiers,
        }),
        cx,
    );
    window.dispatch_event(
        PlatformInput::MouseDown(MouseDownEvent {
            button,
            position,
            modifiers,
            click_count: 1,
            first_mouse: false,
        }),
        cx,
    );
    window.dispatch_event(
        PlatformInput::MouseUp(MouseUpEvent {
            button,
            position,
            modifiers,
            click_count: 1,
        }),
        cx,
    );
}

fn dispatch_key(window: &mut Window, cx: &mut App, key: &str) -> Result<(), String> {
    let keystroke = Keystroke::parse_with_os(key, cx.platform_info().os)
        .map_err(|error| format!("key {key:?}: {error}"))?;
    window.dispatch_keystroke(keystroke, cx);
    Ok(())
}

fn dispatch_scroll(window: &mut Window, cx: &mut App, x: f32, y: f32, dy: f32) {
    window.dispatch_event(
        PlatformInput::Scroll(ScrollEvent {
            position: Point { x: px(x), y: px(y) },
            delta: ScrollDelta::Lines(Point { x: 0.0, y: dy }),
            modifiers: Modifiers::default(),
            ..Default::default()
        }),
        cx,
    );
}

fn tree_json(window: &Window) -> Value {
    let elements: Vec<Value> = gpui_kit::base::test_support::snapshots(window)
        .into_iter()
        .take(2000)
        .map(|element| {
            let bounds = element.bounds();
            json!({
                "path": element.path().iter().map(|id| format!("{id:?}")).collect::<Vec<_>>(),
                "label": element.label(),
                "value": element.value(),
                "x": f32::from(bounds.origin.x),
                "y": f32::from(bounds.origin.y),
                "w": f32::from(bounds.size.width),
                "h": f32::from(bounds.size.height),
                "visible": element.visible(),
                "selected": element.selected(),
            })
        })
        .collect();
    json!({ "elements": elements })
}

fn dispatch_named_action(name: &str, window: &mut Window, cx: &mut App) -> bool {
    use crate::actions::*;

    let action: Option<Box<dyn gpui_kit::Action>> =
        match name.to_ascii_lowercase().replace('_', "-").as_str() {
            "step-forward" => Some(Box::new(StepForward)),
            "step-back" => Some(Box::new(StepBack)),
            "step-forward10" | "step-forward-10" => Some(Box::new(StepForward10)),
            "step-back10" | "step-back-10" => Some(Box::new(StepBack10)),
            "toggle-play" => Some(Box::new(TogglePlay)),
            "play-current-line" => Some(Box::new(PlayCurrentLine)),
            "set-start-time" | "set-start" => Some(Box::new(SetStartTime)),
            "set-end-time" | "set-end" => Some(Box::new(SetEndTime)),
            "open-file" => Some(Box::new(OpenFile)),
            "open-subtitles" => Some(Box::new(OpenSubtitles)),
            "new" | "new-subtitles" => Some(Box::new(NewSubtitles)),
            "open-settings" => Some(Box::new(OpenSettings)),
            "save" | "save-subtitles" => Some(Box::new(SaveSubtitles)),
            "save-as" | "save-subtitles-as" => Some(Box::new(SaveSubtitlesAs)),
            "export" | "export-subtitles" => Some(Box::new(ExportSubtitles)),
            "shift-times" | "shift-times..." => Some(Box::new(ShiftTimes)),
            "insert-line-before" => Some(Box::new(InsertLineBefore)),
            "insert-line-after" => Some(Box::new(InsertLineAfter)),
            "delete" | "delete-lines" => Some(Box::new(DeleteLines)),
            "move-lines-up" => Some(Box::new(MoveLinesUp)),
            "move-lines-down" => Some(Box::new(MoveLinesDown)),
            "copy" | "copy-lines" => Some(Box::new(CopyLines)),
            "cut" | "cut-lines" => Some(Box::new(CutLines)),
            "paste" | "paste-lines" => Some(Box::new(PasteLines)),
            "paste-over" | "paste-lines-over" => Some(Box::new(PasteOver)),
            "select-all" | "select-all-cues" => Some(Box::new(SelectAllCues)),
            "select-previous-row" => Some(Box::new(SelectPreviousRow)),
            "select-next-row" => Some(Box::new(SelectNextRow)),
            "dismiss-row-menu" => Some(Box::new(DismissRowMenu)),
            _ => None,
        };

    if let Some(action) = action {
        window.dispatch_action(action, cx);
        true
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn fits_and_centers_a_wide_frame() {
        assert_eq!(fit_inside((1920, 1080), (800, 800)), (0, 175, 800, 450));
    }

    #[test]
    fn fits_and_centers_a_tall_frame() {
        assert_eq!(fit_inside((1080, 1920), (800, 800)), (175, 0, 450, 800));
    }

    #[test]
    fn background_detection_keeps_overlay_pixels() {
        assert!(is_background(&Rgba([0, 0, 0, 255])));
        assert!(is_background(&Rgba([2, 1, 0, 255])));
        assert!(!is_background(&Rgba([255, 255, 255, 255])));
        assert!(!is_background(&Rgba([0xbb, 0, 0, 255])));
    }
}
