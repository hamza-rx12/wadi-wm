# Running Wadi

**For an interactive Wadi compositor without River, start with [nested
Smithay](#nested-smithay).** It opens a window on your current desktop.
For a full-screen login from a TTY, [River](#river-from-a-tty) currently
owns the display and input devices. Wadi's own direct display backend
runs only in the [disposable VM](#direct-display-tests-in-the-vm).

| What you want | What to run | Where it runs |
|---|---|---|
| Wadi managing windows on River | [`wadi`](#river-in-a-window) | A River window on a Wayland desktop |
| A separate River session | [`wadi` from a TTY](#river-from-a-tty) | Local Linux virtual console |
| Add Wadi to a running River | [`wadi --probe`, then `wadi`](#existing-river-session) | A disposable River session without another manager |
| Wadi compositing its own clients | [`wadi-nested`](#nested-smithay) | A window, with IPC or embedded policy |
| Automated rendering and input checks | [River and Smithay fixtures](#headless-tests) | Private headless displays |
| One virtual KMS output | [`wadi-direct`](#direct-display-tests-in-the-vm) | H01 single-client guest test |
| Direct KMS with input and multiple clients | [`wadi-nested` with `direct-input`](#direct-display-tests-in-the-vm) | H02–H04 guest tests |

## Build once

Run commands from the checkout in Bash as your regular user. Adjust the
path if needed. Use Linux, stable Rust, a C compiler and libxkbcommon
development files. Cargo builds Lua. Install Foot for the interactive
examples. Save your work before closing any compositor.

```bash
cd ~/Git/wadi-2
cargo build --release --locked
target/release/wadi --check-config examples/init.lua
```

A successful check prints `configuration valid` and a binding count.
It works without a display. The default build produces the River
manager. Each section below includes any additional build commands.

## Nested Smithay

Use a terminal on your graphical desktop with working EGL/GLES and
Wayland support. Wadi creates its own Wayland server. Your existing
desktop displays the server's window. This manual launch needs neither
River nor Sway.

**Terminal 1** — Build and start the default IPC mode. Leave it running.

```bash
cargo build --release --locked --features nested --bin wadi-nested
target/release/wadi-nested --wm-mode=ipc --config examples/init.lua
```

A blank window is expected until a client connects. Copy the complete
`WAYLAND_DISPLAY=/tmp/wadi-…/wayland-0` assignment printed by the host.

**Terminal 2** — Replace the sample assignment below with the one you
copied. Run the command again in another terminal to add a second client.

```bash
env -u WAYLAND_SOCKET WAYLAND_DISPLAY=/tmp/wadi-REPLACE/wayland-0 foot
```

The terminal should appear inside Wadi. Keep that display assignment
local to each command. If Foot appears on your usual desktop, check the
socket path. A new launch gets a new directory. Use disposable Wayland
clients with shared-memory buffers. Launch them from outside the window
because this host does not implement the River application launcher.

**To compare embedded mode**, close the clients, press Ctrl+C in
terminal 1, then restart there and copy the new socket address.

```bash
target/release/wadi-nested --wm-mode=embedded --config examples/init.lua
```

IPC runs the policy in a separate worker process. Embedded calls the
same policy inside the host. Both use the same compositor. Close clients
first, then close the host window or press Ctrl+C in terminal 1.
The host removes its private socket. See [nested limitations](nested.md).

## River in a window

Use modern River (tested with 0.5.2) on an existing Wayland desktop.
River Classic uses a different protocol. This command selects the
Wayland backend only for the new River instance and leaves your River
init file untouched.

```bash
WADI_BIN="$PWD/target/release/wadi" WADI_CONFIG="$PWD/examples/init.lua" \
  WLR_BACKENDS=wayland river -no-xwayland \
  -c 'foot & foot & foot & exec "$WADI_BIN" --config "$WADI_CONFIG"'
```

Click inside the window. Press Super+H twice, then Super+L to scroll
through the three terminals. The outer desktop may intercept shortcuts.
Close the test applications and then the River window to finish.

## River from a TTY

Use a spare local virtual console with an active login and seat access.
Save work first, note the original desktop's VT number and make sure
you can return to it. For example, Ctrl+Alt+F3 selects VT3 if it is
available. Log in normally and run the following from that console.
You need River, Foot and `dbus-run-session`. Use a disposable session.
This recipe has no lock screen, panel, wallpaper service or Xwayland.

```bash
cd ~/Git/wadi-2
export WADI_BIN="$PWD/target/release/wadi"
export WADI_CONFIG="$PWD/examples/init.lua"
export WADI_INIT='foot & exec "$WADI_BIN" --config "$WADI_CONFIG"'
"$WADI_BIN" --check-config "$WADI_CONFIG" &&
  dbus-run-session -- sh -c '
    export WADI_RIVER_PID=$$
    exec river -no-xwayland -c "$WADI_INIT"
  '
```

The shell uses `exec` so River inherits the recorded PID. Its first
Foot terminal inherits that value. Expect one terminal. Try Super+Return
to open another, Super+H/L to focus left or right and Super+Q to close
the focused window.

**Return to the console.** Save and close your test applications except
the initial Foot terminal. In that terminal, check that the saved PID
still names this River instance, then end just that instance.

```bash
ps -p "${WADI_RIVER_PID:?}" -o pid,tty,comm,args
```

If the line identifies the River session you just started, run this
command in the same terminal.

```bash
kill -TERM "${WADI_RIVER_PID:?}"
```

All remaining clients on that display disconnect. Log out of the console
and switch back using Ctrl+Alt and the original VT’s function key.
If the terminal never opened, use another console and
`ps -u "$USER" -o pid,tty,comm,args` to identify the test River by its
TTY and command before sending SIGTERM to that PID. Avoid a system-wide
kill by process name.

**Super+Shift+Escape stops Wadi only.** River and applications keep
running. Keep Wadi running while locked. See the [manager replacement
caveat](protocols.md#replacing-the-manager).

## Existing River session

Only use a test session where you know the manager role is free. From
a terminal connected to that River display, run the probe first.

```bash
target/release/wadi --probe
```

The probe checks protocol support. It cannot tell whether another
manager is running. If the role is free, start Wadi in the foreground.

```bash
target/release/wadi --config examples/init.lua
```

Press Ctrl+C in the launching terminal to relinquish management.
The TTY recipe's PID variable applies only to sessions started that way.

## Choose a policy

Change the path passed to `--config` or the value of `WADI_CONFIG`
in the River examples. River and nested Smithay
support all four profiles. Keep the example module directory alongside
the scripts. The direct guest uses lab defaults.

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

## Headless tests

After the initial build, build the example clients. The following commands
create private displays, check the results and exit automatically.

```bash
cargo build --release --locked --examples
python3 -B scripts/headless.py
```

The [River smoke test](testing.md) needs Python 3, River, Foot, wtype and
grim. The [Smithay harness](nested.md) uses headless Sway as the parent
display, grim and Mesa software rendering. Run the ordinary smoke tests
or build the instrumented fixture for simulated input and lock checks.

```bash
cargo build --release --locked --features nested --bin wadi-nested
python3 -B scripts/nested.py --mode ipc
python3 -B scripts/nested.py --mode embedded
```

```bash
cargo build --release --locked --features nested-fixture --bin wadi-nested
python3 -B scripts/nested.py --mode ipc --input
python3 -B scripts/nested.py --mode embedded --locking
```

The private lock observer is for tests only. Ordinary nested builds
withhold the lock protocol. Rebuild with `--features nested` before
returning to manual use.

## Direct display tests in the VM

**There is no physical TTY launch command for standalone Wadi yet.**
The [device guard](../src/direct/kms.rs) requires the private QEMU lab
and virtio GPU. The [input adapter](../src/direct/lab.rs) expects its
virtual keyboard and tablet. These runs are automated, with screenshots
and logs instead of an interactive desktop. Direct locking is unavailable.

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
