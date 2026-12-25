# Wadi

Wadi is a scrolling window manager for modern [River](https://codeberg.org/river/river),
written in Rust and configured in Lua. With the default half-width columns,
opening a third window moves the first out of view. Move focus left to
bring it back. Stack windows vertically, float a dialog or move a whole
workspace to another output.

![Four Foot terminals on River with the left column focused and two terminals stacked in the middle](docs/images/scroll-left.png)

Press Super+L twice to [reveal the right column](docs/images/scroll-right.png).
Both captures come from the [same headless River session](docs/layout.md#try-the-layout-in-the-screenshots).

**Where this is going.** Wadi is becoming [its own compositor](docs/decisions/0006-own-compositor.md)
with [window managers as plugins](docs/decisions/0007-wm-factory.md). The default
build still runs on River.

**Development build.** Wadi has managed real Wayland applications in private
River 0.5.2 sessions. Use a disposable session while hardware, suspend and
long-running application tests remain open. See [current priorities](docs/status.md),
[known issues](docs/roadmap.md#known-issues-and-next-trials)
and [stress results](docs/testing.md).

Use reload for configuration changes and keep the manager running while
locked. River 0.5.2 can omit an initial lock notification during
[manager replacement](docs/protocols.md#replacing-the-manager).

An optional [nested Smithay host](docs/nested.md) runs the same policies
in a private window. It uses a separate WM process by default and supports
direct calls with `--wm-mode=embedded`. River remains the default build.

## Build and check

Use stable Rust, a C compiler and the libxkbcommon development files on
Linux. Cargo builds Lua from source. The River XML is bundled in this tree.
These commands need no running compositor.

```sh
cargo build --release --locked
target/release/wadi --check-config examples/init.lua
cargo test --doc --locked
```

To install the executable into Cargo's binary directory, use
`cargo install --locked --path .`. This leaves River's startup configuration
untouched. No user configuration is required. Wadi reads
`$XDG_CONFIG_HOME/wadi/init.lua`, defaulting to `~/.config/wadi/init.lua`.
See the [example](examples/init.lua) and [Lua reference](docs/configuration.md).
For centered columns and vertical navigation with Super+Ctrl+arrows, try
the [alternate configuration](examples/arrows.lua). It uses Super+R and
Super+Shift+R to cycle column widths and Super+Ctrl+R to reload.

Scrolling remains the default and recovery policy. The [local floating
examples](docs/floating.md) use the same settings in Rust and Lua.
See the [River review](docs/roadmap.md#river-milestone-review) and
[measured costs](docs/performance.md#r17-river-evaluation) before trying them.

## Try it

[Running Wadi](docs/running.md) covers River in a window or from a TTY,
both nested Smithay modes, policy selection and the direct VM tests.

With River, Python 3, Foot, wtype and grim, run
`python3 -B scripts/headless.py`. It creates its own temporary desktop,
launches clients and verifies key actions against the pixels River outputs.
[Testing](docs/testing.md) describes the extended suite and prerequisites.

From a Wayland desktop with Foot installed, try a nested River. This
overrides the init command only for the nested session. Save any work in
that session before closing the nested compositor.

```sh
export WADI_BIN="$PWD/target/release/wadi"
WLR_BACKENDS=wayland river -no-xwayland -c '"$WADI_BIN" & foot & foot & foot'
```

Click the nested window, then press Super+H twice to reveal the first column.
Try Super+L, then Super+Comma to stack two terminals. Super+Period splits
them again. The outer desktop may intercept some shortcuts.

To try the arrow bindings without changing the user config, run this from
the repository root. Super+Ctrl+Left and Right change the focused column.
Super+Ctrl+Down opens an empty workspace. Add Shift to carry a terminal.

```sh
export WADI_BIN="$PWD/target/release/wadi" WADI_EXAMPLE="$PWD/examples/arrows.lua"
WLR_BACKENDS=wayland river -no-xwayland -c '"$WADI_BIN" --config "$WADI_EXAMPLE" & foot & foot & foot'
```

Inside a River session, `wadi --probe` reads the registry without taking
control. Wadi requires `river_window_manager_v1` v3 or newer. Only one manager
can be active. A successful probe reports capability even when another
manager is running. The older [river-classic](https://codeberg.org/river/river-classic)
uses a different [protocol model](docs/protocols.md).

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
| Super+Shift+Escape | Stop Wadi, leaving River and its applications running |

Click to focus. Outputs have independent [numbered workspaces](docs/decisions/0002-workspaces.md).
Seats currently share focus. Position animation and
[key repeat](docs/configuration.md#repeating-held-keys) are opt-in. Sending SIGHUP
reloads configuration. A failed reload keeps the previous settings. SIGTERM
or Super+Shift+Escape releases the manager role and leaves applications
running. In a nested session, closing River itself ends that session.

Set `WADI_TRACE=1` for transaction diagnostics or `WADI_TRACE=timing` for
[bound key timings](docs/performance.md). Other values leave tracing off.
Wadi omits launch arguments from action traces. Lua errors and child
processes can still print private data.

## Read the code

Start with the [layout walkthrough](docs/layout.md), then follow a key press
through the [architecture](docs/architecture.md). The [development guide](CONTRIBUTING.md)
lists local checks and the [roadmap](docs/roadmap.md) tracks readiness.
