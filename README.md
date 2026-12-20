# Wadi

An experimental scrolling window manager for modern [River](https://github.com/riverwm/river),
written in Rust. River owns composition. Wadi owns window policy. This
project targets river_window_manager_v1 v3 or newer. river-classic uses
a different architecture.

Build with stable Rust, a C toolchain and libxkbcommon development files. The protocol XML ships in this
repository. River is only needed for the graphical path.

```sh
cargo build --release --locked
target/release/wadi --probe
```

The probe only reads the registry. It can run alongside another manager.
A successful probe means the display advertises a compatible protocol.
It does not check whether the manager role is free.

With [test dependencies](docs/testing.md), run `python3 scripts/headless.py` after building to test with an isolated
two-output River, independent of the desktop. See the [protocol notes](docs/protocols.md),
[architecture](docs/architecture.md), [roadmap](docs/roadmap.md) and
[development checks](CONTRIBUTING.md).

## First session

For a manual experiment from a graphical session, use a nested River.
This overrides River's normal init in the nested session only.

```sh
export WADI_BIN="$PWD/target/release/wadi"
river -no-xwayland -c '"$WADI_BIN" & foot & foot & foot'
```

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
| Super+Shift+Escape | Stop Wadi, leaving River and its applications running |

Click to focus. Your outer WM may intercept shortcuts. Set `WADI_TRACE=1` for
transaction diagnostics or `WADI_TRACE=timing` for [bound key timings](docs/performance.md).
Other values leave tracing off. Wadi omits launch
arguments from action traces. Lua errors and child processes can still print
private data. This development build shares focus between seats.
Use it in a disposable session.

See [measurements](docs/performance.md) for timings and idle process counters.
