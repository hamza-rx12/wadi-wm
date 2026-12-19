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

Super+Return launches Foot. Super+H/L moves focus between columns. Super+K/J selects a row. Add Shift
to move the selected column or reorder a row. Super+Comma stacks left and
Super+Period splits right. Click to focus. Super+Q requests close. Super+F toggles fullscreen on the focused output. Changing focus exits fullscreen.
Super+Shift+Escape stops **only Wadi**. Your outer WM may intercept shortcuts.
Use Super+Shift+R to reload [Lua configuration](docs/configuration.md). Use WADI_TRACE=1 for transaction diagnostics.

This is a development build. It places windows on the first logical output
and shares focus between seats. Use it in a disposable session.
