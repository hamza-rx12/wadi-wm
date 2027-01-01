# Wadi

Wadi is a Wayland compositor for Linux, written in Rust on
[Smithay](https://github.com/Smithay/smithay) and configured in Lua. Window managers are
plugins in Rust or Lua. Scrolling is the default: with half-width columns,
opening a third window moves the first out of view, and moving the focus left
brings it back. Stack windows vertically, float a dialog or move a whole
workspace to another output.

![Four Foot terminals with the left column focused and two terminals stacked in the middle](docs/images/scroll-left.png)

Press Super+L twice to [reveal the right column](docs/images/scroll-right.png).
Both pictures show the [same session](docs/layout.md#try-the-layout-in-the-screenshots).
They are from the time when Wadi ran on River.

**Development build.** Wadi runs in a window of your desktop, and for short sessions in a
[real console](docs/tty.md). Long daily use, suspend and external displays on real hardware
are still open. See [current priorities](docs/status.md),
[known issues](docs/roadmap.md#known-issues-and-next-trials) and [how it is tested](docs/testing.md).
The design is in [Wadi's own compositor](docs/decisions/0006-own-compositor.md) and
[window managers as plugins](docs/decisions/0007-wm-factory.md).

## Build and check

Use stable Rust, a C compiler and the libxkbcommon development files on
Linux. Cargo builds Lua from source. These commands need no running compositor.

```sh
cargo build --release --locked
target/release/wadi --check-config examples/init.lua
cargo test --doc --locked
```

`wadi` checks and copies configurations. The compositor is a second program, `wadi-nested`.
Neither needs a configuration. Wadi reads
`$XDG_CONFIG_HOME/wadi/init.lua`, defaulting to `~/.config/wadi/init.lua`.
See the [example](examples/init.lua) and [Lua reference](docs/configuration.md).
For centered columns and vertical navigation with Super+Ctrl+arrows, try
the [alternate configuration](examples/arrows.lua). It uses Super+R and
Super+Shift+R to cycle column widths and Super+Ctrl+R to reload.

Scrolling remains the default and recovery policy. The [local floating
examples](docs/floating.md) use the same settings in Rust and Lua.
## Try it

From a Wayland desktop with Foot installed, open Wadi in a window.

```sh
cargo build --release --locked --features nested --bin wadi-nested
target/release/wadi-nested --config examples/init.lua
```

Click the window and press Super+Return three times to open terminals. Press Super+H twice to
reveal the first column, then Super+L and Super+Comma to stack two terminals. Super+Period
splits them again. The outer desktop may intercept some shortcuts. Close the window to end it.

The window manager runs in a process of its own, so Wadi can restart it without losing apps.
`--wm-mode=embedded` puts it into the compositor instead. Try the
[arrow bindings](examples/arrows.lua) with `--config examples/arrows.lua`.

[Running Wadi](docs/running.md) covers other configurations and the tests in a virtual machine,
and [the console guide](docs/tty.md) how to install it and start it from a login.

## Defaults

| Default shortcut | Action |
|---|---|
| Super+Return | Launch Foot |
| Super+H / L | Focus left / right |
| Super+K / J | Focus up / down in a stack |
| Super+Shift+H / L / K / J | Move column or reorder row |
| Super+Comma / Period | Stack left / split right |
| Super+Minus / Equal | Shrink / grow column by 64 px, add Shift for row height |
| Super+0 | Reset the focused column width and row height |
| Super+left / right drag | Move as a float / resize |
| Super+Shift+Space | Toggle floating, then use Shift with movement keys to nudge by 32 px |
| Super+Space | Switch focus between tiles and floating windows |
| Super+F | Toggle fullscreen until focus changes |
| Super+1–9 | Select an output-local workspace, add Shift to carry the window |
| Super+Page Up / Page Down | Cycle occupied workspaces |
| Super+O | Focus the next output, add Shift to carry a window or Ctrl to carry a workspace |
| Super+Q | Request close |
| Super+Shift+R | Reload [Lua configuration](docs/configuration.md) |
| Super+Ctrl+Shift+Escape | Rebuild native scrolling from all open windows |
| Super+Shift+Escape | In a window, stop managing windows. In a console, end the session |

Click to focus. Outputs have independent [numbered workspaces](docs/decisions/0002-workspaces.md).
Position animation and
[key repeat](docs/configuration.md#repeating-held-keys) are opt-in. Saving the configuration
applies it, and a mistake keeps the previous settings. Lua errors and programs that Wadi starts
can print private data into its log.

## Read the code

Start with the [layout walkthrough](docs/layout.md), then follow a key press
through the [architecture](docs/architecture.md). The [development guide](CONTRIBUTING.md)
lists local checks and the [roadmap](docs/roadmap.md) tracks readiness.
