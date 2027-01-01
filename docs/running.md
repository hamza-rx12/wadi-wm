# Running Wadi

To try Wadi, start with [a window on your desktop](#in-a-window). To log in to it on a
console, install it as in [Wadi in a real console](tty.md).

| What you want | What to run |
|---|---|
| Try Wadi | [`wadi-nested`](#in-a-window) in a window |
| A session of its own | [`wadi-session`](tty.md#start-a-session) after installing the package |
| Check a configuration | `wadi --check-config FILE` |
| All automated checks | [Private sessions](#private-tests) without a display |
| Displays, input and sleep without real hardware | [The virtual machine](#tests-in-the-virtual-machine) |

## Build once

Run commands from the checkout in Bash as your regular user. Adjust the
path if needed. Use Linux, stable Rust, a C compiler and libxkbcommon
development files. Cargo builds Lua. Install Foot for the interactive
examples. Save your work before closing any compositor.

```bash
cargo build --release --locked
target/release/wadi --check-config examples/init.lua
```

A successful check prints `configuration valid` and a binding count.
It works without a display. The default build contains only this program. Each section
below includes any additional build commands.

## In a window

Use a terminal on your graphical desktop with working EGL/GLES and
Wayland support. Wadi creates its own Wayland server. Your existing
desktop displays the server's window.

**Terminal 1** — Build and start the default IPC mode. Leave it running.

```bash
cargo build --release --locked --features nested --bin wadi-nested
target/release/wadi-nested --wm-mode=ipc --config examples/init.lua
```

Click the window and press Super+Return to open Foot inside it. A program started in
another terminal needs the address of Wadi. Copy the complete
`WAYLAND_DISPLAY=/tmp/wadi-…/wayland-0` assignment printed by the host.

**Terminal 2** — Replace the sample assignment below with the one you
copied.

```bash
env -u WAYLAND_SOCKET WAYLAND_DISPLAY=/tmp/wadi-REPLACE/wayland-0 foot
```

The terminal should appear inside Wadi. Keep that display assignment
local to each command. If Foot appears on your usual desktop, check the
socket path. A new launch gets a new directory.

**To compare embedded mode**, close the clients, press Ctrl+C in
terminal 1, then restart there and copy the new socket address.

```bash
target/release/wadi-nested --wm-mode=embedded --config examples/init.lua
```

IPC runs the policy in a separate worker process. Embedded calls the
same policy inside the host. Both use the same compositor. Close clients
first, then close the host window or press Ctrl+C in terminal 1.
The host removes its private socket. See [nested limitations](nested.md).

## Choose a policy

Change the path passed to `--config`. Keep the example module directory alongside
the scripts.

| Configuration | What to try |
|---|---|
| [init.lua](../examples/init.lua) | Native scrolling with Super+H/L |
| [arrows.lua](../examples/arrows.lua) | Scrolling with Super+Ctrl+Left/Right |
| [floating-rust.lua](../examples/floating-rust.lua) | Rust floating with Super+Shift+H/L to move |
| [floating.lua](../examples/floating.lua) | Lua floating with the same movement keys |

For example, after building the nested host, run Lua floating in IPC mode.

```bash
target/release/wadi --check-config examples/floating.lua &&
  target/release/wadi-nested --wm-mode=ipc --config examples/floating.lua
```

Omit `--config FILE` to use `$XDG_CONFIG_HOME/wadi/init.lua` or
`~/.config/wadi/init.lua`. A missing user configuration selects built-in
defaults. See [configuration](configuration.md) and [floating](floating.md).

## Private tests

[Testing](testing.md#every-check-at-once) describes the container images and runs every check
with one command. For a single one on a computer with Sway, grim, Foot and Mesa software
rendering, build the instrumented compositor and its example clients. Each run creates a private
display, checks the results and ends by itself.

```bash
cargo build --release --locked --examples
cargo build --release --locked --features nested-fixture --bin wadi-nested
python3 -B scripts/nested.py --mode ipc --input
python3 -B scripts/nested.py --mode embedded --scripts
```

The private lock observer is for tests only. Ordinary nested builds
withhold the lock protocol. Rebuild with `--features nested` before
returning to manual use.

## Tests in the virtual machine

These runs are automated, with screenshots and logs instead of an interactive desktop.
`--virtual-input` runs only in the private QEMU lab: a [guard](../src/direct/kms.rs) requires its
virtio GPU, and the [input adapter](../src/direct/lab.rs) its virtual keyboard and tablet.

Follow the [VM prerequisites](virtual-lab.md#repeat-the-test) and
[H02 image instructions](virtual-input.md#reproduce) first. The H02 base
works for all the following runs. Build it once if missing. For H03
and H04 also follow the [QEMU D-Bus setup](virtual-outputs.md#repeat-the-test).
Use the same shell for the setup and the selected run.

```bash
base="$HOME/.cache/wadi-lab/arch-7.3.6-h02"
logs=$(mktemp -d)
echo "$logs"
cargo build --release --locked
cargo build --release --locked --example test-xdg
python3 -B scripts/lab/test_lab.py
```

**H00 and H01** — The first command checks the guest and its graphics
pattern. The single-client Wadi compositor runs in the second test.

```bash
timeout -k 15s 180s python3 -B scripts/lab/run.py "$base" "$logs/lab"
cargo build --release --locked --features direct --bin wadi-direct
timeout -k 15s 200s python3 -B scripts/lab/run.py --direct "$base" "$logs/direct"
```

**H02 through H04** — Build the multi-client guest host, then choose a
test. The guest service selects the direct backend with `--virtual-input`.
The executable shares its name and output path with nested Smithay.

```bash
cargo build --release --locked --features direct-input --bin wadi-nested
timeout -k 10s 160s python3 -B scripts/lab/run.py --input "$base" "$logs/input"
timeout -k 10s 155s python3 -B scripts/lab/run.py --outputs "$base" "$logs/outputs"
timeout -k 10s 155s python3 -B scripts/lab/run.py --resume "$base" "$logs/resume"
```

| Test | Evidence to look for |
|---|---|
| [H00](virtual-lab.md) | Pattern, blank image and serial recovery |
| [H01](direct-output.md) | Client pixels and page flips on one virtual output |
| [H02](virtual-input.md) | Keyboard focus, resize interruption and device recovery |
| [H03](virtual-outputs.md) | Output unplug, zero outputs and reconnection |
| [H04](virtual-resume.md) | Paused blue client, purple repaint after resume and idle samples |

Each run completes two cold boots and checks that the base stayed intact.
Look under the printed log directory in the selected test's `1/` and
`2/` directories for `serial.log`, `qemu.log` and PPM captures.
Use a fresh `logs=$(mktemp -d)` for retries. The runner handles normal
shutdown and overlay cleanup. Rebuild the ordinary nested binary before
switching back to the interactive window.
