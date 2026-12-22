# Private Smithay experiments

Build the optional development executable and test clients from the repository root.

```sh
cargo build --release --features nested --locked --bin wadi-nested
cargo build --release --locked --examples
python3 -B scripts/nested.py
```

The Linux fixture starts headless Sway with pixman and runs winit with software
EGL/GLES inside it. Install Sway, grim, libxkbcommon and Mesa with software
rendering. Sway may warn about an absent swaybg. The fixture needs no wallpaper.
It starts the host twice. Each time the shared-memory client acknowledges an
xdg configure, commits a blue buffer and receives a frame callback. Grim sees
exactly 320 × 240 blue pixels and then none after disconnect. The fixture
samples host CPU ticks after disconnect and checks shutdown and socket removal.

For a manual experiment run `target/release/wadi-nested --wm-mode=embedded` in a graphical session.
The host prints an absolute WAYLAND_DISPLAY assignment in a fresh mode-0700
directory. In another terminal substitute that exact address below. Keep
the assignment local to each command so other clients stay on their display.

```sh
env -u WAYLAND_SOCKET WAYLAND_DISPLAY=/tmp/wadi-REPLACE/wayland-0 foot
```

Close the client first. Close the host window or send it SIGINT or SIGTERM
to end **only** the nested session. This disconnects any remaining nested
clients and drops the temporary directory. SIGKILL bypasses cleanup.
Use disposable clients. This is one scale-one output, shared memory, full
redraw on commits and no presentation clock. The embedded mode runs
native scrolling with built-in defaults. Popups, clipboard transfer, GPU client buffers
and desktop protocols are outside this experiment.

## Dependency and protocol review

The locked Smithay 0.7.1 MIT source at 0d24b4a was checked against its
`examples/minimal.rs`, winit event source, renderer buffer handling and xdg
commit hooks. See the [example license](../src/nested/LICENSE.smithay).
The host waits for the initial bufferless commit, checks configured state
on map and sends frame callbacks after submission. Compare the installed
`wayland.xml` wl_surface commit, frame and wl_buffer release rules with
`stable/xdg-shell/xdg-shell.xml` initial configuration, ack and unmap rules.
Smithay retains attached buffers and handles release. Calloop blocks on winit,
the socket, display and shutdown signals. No environment mutation is needed.

Default features of Smithay are disabled. backend_winit supplies EGL and GLES,
wayland_frontend supplies server dispatch and desktop supplies surface tree
helpers. tempfile owns cleanup and private directory creation. This avoids a
second implementation of socket directory lifetime or a hardware backend.
On x86-64 Linux the following counted 33 unique normal packages including
Wadi by default and 108 with nested. S01 release binaries measured 2,642,024
bytes for River and 7,556,672 bytes for the separate host.

```sh
cargo tree --locked -e normal --prefix none | sed 's/ (\*)//' | sort -u | wc -l
cargo tree --locked --features nested -e normal --prefix none | sed 's/ (\*)//' | sort -u | wc -l
```

Linux normal dependencies list permissive license options. A manual RustSec
database comparison found Smithay depends on unmaintained cgmath 0.18
(RUSTSEC-2026-0196, RUSTSEC-2026-0197). No use of the affected swap_columns
operation was found in Smithay or Wadi. Revisit before wider use. This review
does not certify the whole graph or other platforms.

## Embedded scrolling

The required `--wm-mode=embedded` selects direct calls to the same
`Engine<Scrolling>` used by the [replay](../tests/scrolling_replay.rs).
One mapped root gets one logical ID. The host reads committed xdg min/max
hints, resolves parents and translates output resizes. It applies validated
stack and focus, sends changed pending configures through Smithay and renders
the committed window geometry inside the accepted slot. Hidden or fully
clipped roots get no frame callbacks. There is no WM worker or WM IPC.
Surface commits with unchanged facts and redraws do not run policy.

Open three Foot windows with the private address. With the host focused,
try Super+H/L to scroll and Super+Minus/Equal to change width by 64.
Super+J/K navigate vertically. Shift changes direction keys to moves and
resize keys to vertical sizing. Super+0 resets size, Super+1…9 selects a
workspace and adding Shift carries the focused window. Super+Space switches
layers and Super+Shift+Space toggles floating. Super+Q requests close.
Super+Shift+Escape **stops management** and clears keyboard focus. The host
keeps the last placements and connections alive. End the nested session
explicitly to start again. The parent can intercept shortcuts. This host
does not load configuration, spawn terminals or support management restart.

To exercise input, install Foot and use the fixture build only in the
private harness. The extra feature consumes test records on stdin in the
headless environment. It enters the same seat handlers after backend event
translation and sends nothing to the parent. Rebuild the ordinary binary
afterward since Cargo uses the same target path.

```sh
cargo test --locked --test scrolling_replay
cargo test --locked --features nested --bin wadi-nested
cargo build --release --locked --features nested-fixture --bin wadi-nested
python3 -B scripts/nested.py --input
cargo build --release --locked --features nested --bin wadi-nested
```

On a private 1280 × 720 display the test checks three colored terminals,
reversal, clipped neighbors after widening, recorded keystrokes in each
terminal, targeted close, independent exit, continued typing and management
stop. It checks for child processes during use. A second client holds a
320 × 240 buffer while two configures arrive, acknowledges the latest,
then retains 621 × 696 pixels while the visible content shrinks to 557 × 696.
This tests negotiation separately from the pure geometry replay.
