# gpui-automation

A debug-only stdin/stdout automation bridge for [GPUI Fast](https://crates.io/crates/gpui-fast)
applications.

It lets a parent process drive a live GPUI window without `SendInput`: commands
are dispatched through the same `Window::dispatch_event` / `dispatch_keystroke`
path as real input, so the mouse does not move and the window does not need to
be focused. It also captures GPUI scenes through `Window::render_to_image()`.

This is intended for local debugging and UI tests, not release builds.

## Integrating

Add the crate as an optional dependency and put it behind a feature:

```toml
[features]
automation = ["dep:gpui-automation"]

[dependencies]
gpui-automation = { path = "../gpui-automation", optional = true }
```

Implement `Hooks` for the app-specific bits:

```rust
struct MyHooks;

impl gpui_automation::Hooks for MyHooks {
    fn state(&self, root: &AnyView, window: &Window, cx: &App) -> serde_json::Value {
        serde_json::json!({ "title": "hello" })
    }

    fn action(&mut self, name: &str, root: &AnyView, window: &mut Window, cx: &mut App) -> bool {
        // Map "save" -> my_save_action, etc.
        false
    }

    fn custom(
        &mut self,
        name: &str,
        args: &serde_json::Value,
        root: &AnyView,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<serde_json::Value, String> {
        Err(format!("unknown command {name}"))
    }
}
```

Start it after the window exists:

```rust
if gpui_automation::enabled() {
    gpui_automation::start(window.into(), MyHooks, cx);
}
```

`enabled()` reads `GPUI_AUTOMATION` (`0` disables it). A host can use its own CLI
flag instead and call `start` directly.

Keep `start` behind `#[cfg(debug_assertions)]` and behind the optional feature.

## Protocol

One JSON command per stdin line, one JSON response per stdout line.

| Command | Description |
| --- | --- |
| `ping` | Returns `"pong"`. |
| `bounds` | Window viewport size and scale factor. |
| `state` | Calls `Hooks::state`. |
| `tree` | Element snapshots with paths, labels, and bounds. |
| `screenshot {path}` | Draws a frame and saves it as an image. |
| `move {x,y,modifiers}` | Mouse move. |
| `click {x,y,button,modifiers,count}` | Mouse click. |
| `drag {from,to,button,modifiers,steps}` | Mouse drag. |
| `scroll {x,y,dx,dy,modifiers}` | Mouse wheel. |
| `key {key}` | One keystroke, such as `"ctrl-s"`. |
| `type {text}` | Types text through the input handler. |
| `action {name}` | Calls `Hooks::action`. |
| `custom {name,args}` | Calls `Hooks::custom`. |
| `quit` | Writes the response and exits the process. |

Example:

```json
{"cmd":"click","x":400,"y":300}
{"cmd":"state"}
{"cmd":"screenshot","path":"target/automation/shot.png"}
```

## Features

- `screenshot` (default) — enables `gpui-kit/test-support` for
  `render_to_image` and element snapshots. Without it, `screenshot` and `tree`
  return an error.
- `stdin` is implicit; the transport is stdin/stdout.

The host must keep stdout free while the bridge is running.

## Constraints

- **Same engine and version.** This crate must resolve to the same `gpui-fast`
  and `gpui-kit` build as the host. Two copies produce incompatible `Window`
  and `AnyView` types.
- **GPUI Fast only.** Upstream GPUI is not supported by this version.
- **Scene screenshots.** `render_to_image` does not include native surfaces such
  as video or webviews.
- **One window.** Start multiple bridges if you need multiple windows.
- **Native dialogs are outside the bridge.** Only GPUI windows can be driven.
- **`quit` and stdin EOF exit the process.** That is deliberate for automation
  runs; don't use it in a long-lived release app.

## Script

`scripts/automation.ps1` is a generic PowerShell wrapper with
`Start-GpuiAutomation`, `Send-GpuiCommand`, `Save-GpuiScreenshot`, and
`Stop-GpuiAutomation`. Pass the host executable and any host-specific
environment variables explicitly.
