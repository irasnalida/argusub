//! Debug-only automation channel.
//!
//! `argusub --automation` reads one JSON command per line from stdin and writes
//! one JSON response per line to stdout. Commands run on the GPUI thread and
//! dispatch the same input events the platform would, so a parent process can
//! drive the UI without `SendInput`, cursor movement or focus changes.
//!
//! This module is only compiled with the `automation` Cargo feature.

use std::{
    io::{BufRead, Write},
    path::PathBuf,
    sync::mpsc::{self, SyncSender, TryRecvError},
    time::Duration,
};

use gpui_kit::{
    AnyWindowHandle, App, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, PlatformInput, Point, ScrollDelta, ScrollEvent, Window, px,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::Editor;

/// Start the stdin reader and the GPUI-side command task.
pub(crate) fn start(window: AnyWindowHandle, cx: &mut App) {
    let (sender, receiver) = mpsc::channel::<Job>();
    std::thread::spawn(move || reader_loop(sender));
    cx.spawn(async move |cx| {
        loop {
            match receiver.try_recv() {
                Ok(job) => {
                    let Job { command, reply } = job;
                    // Input must be dispatched without holding an Editor
                    // lease: this app's click listeners update the Editor
                    // through weak handles, which cannot re-enter an active
                    // entity update.
                    let response = match command {
                        Command::State => {
                            match window.update(
                                cx,
                                |root, window, cx| -> Result<Response, String> {
                                    let editor = root
                                        .downcast::<Editor>()
                                        .map_err(|_| "root view is not the editor".to_string())?;
                                    let editor = editor.read(cx);
                                    Ok(Response::ok(editor.state_json(window, cx)))
                                },
                            ) {
                                Ok(Ok(response)) => response,
                                Ok(Err(error)) => Response::error(error),
                                Err(error) => Response::error(error.to_string()),
                            }
                        }
                        other => window
                            .update(cx, |_root, window, cx| run_command(other, window, cx))
                            .unwrap_or_else(|error| Response::error(error.to_string())),
                    };
                    let _ = reply.send(response);
                }
                Err(TryRecvError::Empty) => {
                    cx.background_executor()
                        .timer(Duration::from_millis(8))
                        .await;
                }
                Err(TryRecvError::Disconnected) => break,
            }
        }
    })
    .detach();
}

struct Job {
    command: Command,
    reply: SyncSender<Response>,
}

fn reader_loop(sender: mpsc::Sender<Job>) {
    let stdin = std::io::stdin();
    let mut input = stdin.lock();
    let mut stdout = std::io::stdout().lock();
    let mut line = String::new();

    loop {
        line.clear();
        match input.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {}
            Err(_) => break,
        }

        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let command: Command = match serde_json::from_str(trimmed) {
            Ok(command) => command,
            Err(error) => {
                write_response(&mut stdout, &Response::error(format!("parse: {error}")));
                continue;
            }
        };
        let quit = matches!(command, Command::Quit);

        let (reply_sender, reply_receiver) = mpsc::sync_channel(1);
        if sender
            .send(Job {
                command,
                reply: reply_sender,
            })
            .is_err()
        {
            break;
        }

        match reply_receiver.recv() {
            Ok(response) => write_response(&mut stdout, &response),
            Err(_) => break,
        }

        if quit {
            break;
        }
    }

    // Leaving automation mode means the driving process is gone; don't leave a
    // headless editor running.
    std::process::exit(0);
}

fn write_response(stdout: &mut impl Write, response: &Response) {
    if serde_json::to_writer(&mut *stdout, response).is_ok() {
        let _ = stdout.write_all(b"\n");
        let _ = stdout.flush();
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "cmd", rename_all = "kebab-case")]
enum Command {
    Ping,
    Bounds,
    State,
    Tree,
    Screenshot {
        path: PathBuf,
    },
    Move {
        x: f32,
        y: f32,
        #[serde(default)]
        modifiers: Vec<Modifier>,
    },
    Click {
        x: f32,
        y: f32,
        #[serde(default)]
        button: Button,
        #[serde(default)]
        modifiers: Vec<Modifier>,
        #[serde(default = "default_click_count")]
        count: usize,
    },
    Drag {
        from: [f32; 2],
        to: [f32; 2],
        #[serde(default)]
        button: Button,
        #[serde(default)]
        modifiers: Vec<Modifier>,
        #[serde(default = "default_drag_steps")]
        steps: u32,
    },
    Scroll {
        x: f32,
        y: f32,
        #[serde(default)]
        dx: f32,
        #[serde(default)]
        dy: f32,
        #[serde(default)]
        modifiers: Vec<Modifier>,
    },
    Key {
        key: String,
    },
    Type {
        text: String,
    },
    Action {
        name: String,
    },
    Quit,
}

fn default_click_count() -> usize {
    1
}

fn default_drag_steps() -> u32 {
    12
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Modifier {
    Ctrl,
    Control,
    Alt,
    Shift,
    Win,
    Cmd,
    Super,
    Meta,
}

impl Modifier {
    fn apply(self, modifiers: &mut Modifiers) {
        match self {
            Self::Ctrl | Self::Control => modifiers.control = true,
            Self::Alt => modifiers.alt = true,
            Self::Shift => modifiers.shift = true,
            Self::Win | Self::Cmd | Self::Super | Self::Meta => modifiers.platform = true,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Button {
    #[default]
    Left,
    Right,
    Middle,
}

impl From<Button> for MouseButton {
    fn from(button: Button) -> Self {
        match button {
            Button::Left => MouseButton::Left,
            Button::Right => MouseButton::Right,
            Button::Middle => MouseButton::Middle,
        }
    }
}

#[derive(Debug, Serialize)]
struct Response {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
}

impl Response {
    fn ok(result: Value) -> Self {
        Self {
            ok: true,
            error: None,
            result: Some(result),
        }
    }

    fn empty() -> Self {
        Self {
            ok: true,
            error: None,
            result: None,
        }
    }

    fn error(error: impl Into<String>) -> Self {
        Self {
            ok: false,
            error: Some(error.into()),
            result: None,
        }
    }
}

fn run_command(command: Command, window: &mut Window, cx: &mut App) -> Response {
    match command {
        Command::Ping => Response::ok(json!("pong")),
        Command::Bounds => Response::ok(bounds_json(window)),
        Command::State => Response::error("state is handled in the editor scope"),
        Command::Tree => Response::ok(tree_json(window)),
        Command::Screenshot { path } => screenshot(path, window, cx),
        Command::Move { x, y, modifiers } => {
            window.dispatch_event(mouse_move(x, y, None, &modifiers), cx);
            Response::empty()
        }
        Command::Click {
            x,
            y,
            button,
            modifiers,
            count,
        } => {
            let position = mouse_position(x, y);
            let modifiers = modifiers_from(&modifiers);
            let button = button.into();
            let click_count = count.max(1);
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
                    click_count,
                    first_mouse: false,
                }),
                cx,
            );
            window.dispatch_event(
                PlatformInput::MouseUp(MouseUpEvent {
                    button,
                    position,
                    modifiers,
                    click_count,
                }),
                cx,
            );
            Response::empty()
        }
        Command::Drag {
            from,
            to,
            button,
            modifiers,
            steps,
        } => {
            let from = mouse_position(from[0], from[1]);
            let to = mouse_position(to[0], to[1]);
            let modifiers = modifiers_from(&modifiers);
            let button = button.into();
            let steps = steps.clamp(1, 200);

            window.dispatch_event(
                PlatformInput::MouseMove(MouseMoveEvent {
                    position: from,
                    pressed_button: None,
                    modifiers,
                }),
                cx,
            );
            window.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    button,
                    position: from,
                    modifiers,
                    click_count: 1,
                    first_mouse: false,
                }),
                cx,
            );
            for step in 1..=steps {
                let t = step as f32 / steps as f32;
                let position = mouse_position(
                    f32::from(from.x) + (f32::from(to.x) - f32::from(from.x)) * t,
                    f32::from(from.y) + (f32::from(to.y) - f32::from(from.y)) * t,
                );
                window.dispatch_event(
                    PlatformInput::MouseMove(MouseMoveEvent {
                        position,
                        pressed_button: Some(button),
                        modifiers,
                    }),
                    cx,
                );
            }
            window.dispatch_event(
                PlatformInput::MouseUp(MouseUpEvent {
                    button,
                    position: to,
                    modifiers,
                    click_count: 1,
                }),
                cx,
            );
            Response::empty()
        }
        Command::Scroll {
            x,
            y,
            dx,
            dy,
            modifiers,
        } => {
            window.dispatch_event(
                PlatformInput::Scroll(ScrollEvent {
                    position: mouse_position(x, y),
                    delta: ScrollDelta::Lines(Point { x: dx, y: dy }),
                    modifiers: modifiers_from(&modifiers),
                    ..Default::default()
                }),
                cx,
            );
            Response::empty()
        }
        Command::Key { key } => match Keystroke::parse_with_os(&key, cx.platform_info().os) {
            Ok(keystroke) => {
                window.dispatch_keystroke(keystroke, cx);
                Response::empty()
            }
            Err(error) => Response::error(format!("key {key:?}: {error}")),
        },
        Command::Type { text } => type_text(&text, window, cx),
        Command::Action { name } => dispatch_named_action(&name, window, cx),
        Command::Quit => Response::empty(),
    }
}

fn screenshot(path: PathBuf, window: &mut Window, cx: &mut App) -> Response {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = window.draw(cx);
    match window.render_to_image() {
        Ok(image) => match image.save(&path) {
            Ok(()) => Response::ok(json!({
                "path": path.display().to_string(),
                "width": image.width(),
                "height": image.height(),
            })),
            Err(error) => Response::error(format!("save screenshot: {error}")),
        },
        Err(error) => Response::error(format!("render screenshot: {error}")),
    }
}

fn type_text(text: &str, window: &mut Window, cx: &mut App) -> Response {
    let os = cx.platform_info().os;
    for ch in text.chars() {
        let source = match ch {
            ' ' => "space".to_string(),
            '\n' => "enter".to_string(),
            '\t' => "tab".to_string(),
            ch => ch.to_string(),
        };
        match Keystroke::parse_with_os(&source, os) {
            Ok(keystroke) => {
                window.dispatch_keystroke(keystroke, cx);
            }
            Err(error) => return Response::error(format!("type {ch:?}: {error}")),
        }
    }
    Response::empty()
}

impl Editor {
    fn state_json(&self, window: &Window, cx: &App) -> Value {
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
        })
    }
}

fn mouse_position(x: f32, y: f32) -> Point<Pixels> {
    Point { x: px(x), y: px(y) }
}

fn mouse_move(
    x: f32,
    y: f32,
    pressed_button: Option<MouseButton>,
    modifiers: &[Modifier],
) -> PlatformInput {
    PlatformInput::MouseMove(MouseMoveEvent {
        position: mouse_position(x, y),
        pressed_button,
        modifiers: modifiers_from(modifiers),
    })
}

fn modifiers_from(modifiers: &[Modifier]) -> Modifiers {
    let mut result = Modifiers::default();
    for modifier in modifiers {
        modifier.apply(&mut result);
    }
    result
}

fn bounds_json(window: &Window) -> Value {
    let viewport = window.viewport_size();
    json!({
        "width": f32::from(viewport.width),
        "height": f32::from(viewport.height),
        "scale": window.scale_factor(),
    })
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

fn dispatch_named_action(name: &str, window: &mut Window, cx: &mut App) -> Response {
    use crate::actions::*;

    let action: Option<Box<dyn gpui_kit::Action>> =
        match name.to_ascii_lowercase().replace('_', "-").as_str() {
            "step-forward" => Some(Box::new(StepForward)),
            "step-back" => Some(Box::new(StepBack)),
            "step-forward10" | "step-forward-10" => Some(Box::new(StepForward10)),
            "step-back10" | "step-back-10" => Some(Box::new(StepBack10)),
            "toggle-play" => Some(Box::new(TogglePlay)),
            "play-current-line" => Some(Box::new(PlayCurrentLine)),
            "open-file" => Some(Box::new(OpenFile)),
            "open-subtitles" => Some(Box::new(OpenSubtitles)),
            "open-settings" => Some(Box::new(OpenSettings)),
            "save" | "save-subtitles" => Some(Box::new(SaveSubtitles)),
            "save-as" | "save-subtitles-as" => Some(Box::new(SaveSubtitlesAs)),
            "export" | "export-subtitles" => Some(Box::new(ExportSubtitles)),
            "insert-line-before" => Some(Box::new(InsertLineBefore)),
            "insert-line-after" => Some(Box::new(InsertLineAfter)),
            "delete" | "delete-lines" => Some(Box::new(DeleteLines)),
            "move-lines-up" => Some(Box::new(MoveLinesUp)),
            "move-lines-down" => Some(Box::new(MoveLinesDown)),
            "copy" | "copy-lines" => Some(Box::new(CopyLines)),
            "cut" | "cut-lines" => Some(Box::new(CutLines)),
            "paste" | "paste-lines" => Some(Box::new(PasteLines)),
            "select-all" | "select-all-cues" => Some(Box::new(SelectAllCues)),
            "select-previous-row" => Some(Box::new(SelectPreviousRow)),
            "select-next-row" => Some(Box::new(SelectNextRow)),
            "dismiss-row-menu" => Some(Box::new(DismissRowMenu)),
            _ => None,
        };

    match action {
        Some(action) => {
            window.dispatch_action(action, cx);
            Response::empty()
        }
        None => Response::error(format!("unknown action {name:?}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_click_with_modifiers() {
        let command: Command = serde_json::from_str(
            r#"{"cmd":"click","x":10,"y":20,"button":"right","modifiers":["ctrl","shift"],"count":2}"#,
        )
        .unwrap();

        match command {
            Command::Click {
                x,
                y,
                button,
                modifiers,
                count,
            } => {
                assert_eq!((x, y), (10.0, 20.0));
                assert!(matches!(button, Button::Right));
                assert_eq!(modifiers.len(), 2);
                assert_eq!(count, 2);
            }
            _ => panic!("wrong variant"),
        }
    }

    #[test]
    fn parses_typing_and_screenshot() {
        let command: Command = serde_json::from_str(r#"{"cmd":"type","text":"Hola"}"#).unwrap();
        assert!(matches!(command, Command::Type { text } if text == "Hola"));

        let command: Command =
            serde_json::from_str(r#"{"cmd":"screenshot","path":"target/a.png"}"#).unwrap();
        assert!(
            matches!(command, Command::Screenshot { path } if path.as_path() == std::path::Path::new("target/a.png"))
        );
    }

    #[test]
    fn rejects_unknown_commands() {
        assert!(serde_json::from_str::<Command>(r#"{"cmd":"nope"}"#).is_err());
    }

    #[test]
    fn accumulates_modifiers() {
        let modifiers = modifiers_from(&[Modifier::Ctrl, Modifier::Shift, Modifier::Alt]);
        assert!(modifiers.control);
        assert!(modifiers.shift);
        assert!(modifiers.alt);
    }
}
