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

For a manual experiment run `target/release/wadi-nested` in a graphical
session. This defaults to `--wm-mode=ipc`. Use `--wm-mode=embedded` for direct
calls. Both accept `--config FILE`, for example `--config examples/floating.lua`
or `--config examples/floating-rust.lua`. Without a path they use the normal
[configuration lookup](configuration.md).
The host prints an absolute WAYLAND_DISPLAY assignment in a fresh mode-0700
directory. In another terminal substitute that exact address below. Keep
the assignment local to each command so other clients stay on their display.

```sh
env -u WAYLAND_SOCKET WAYLAND_DISPLAY=/tmp/wadi-REPLACE/wayland-0 foot
```

Close the client first. Close the host window or send it SIGINT or SIGTERM
to end **only** the nested session. This disconnects any remaining nested
clients and drops the temporary directory. SIGKILL bypasses cleanup.
Use disposable clients. The default is one scale-one output, shared memory and
[on-demand rendering](#frame-pacing). With no configuration both modes use
native scrolling. See [dialogs and menus](#dialogs-and-menus) for xdg support.
GPU client buffers remain outside this experiment.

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

The optional `--wm-mode=embedded` selects direct calls to the same
`Engine<Scrolling>` used by the [replay](../tests/scrolling_replay.rs).
One mapped root gets one logical ID. The host reads committed xdg min/max
hints, resolves parents and translates output resizes. It applies validated
stack and focus, sends changed pending configures through Smithay and renders
the committed window geometry inside the accepted slot. Hidden or fully
clipped roots get no frame callbacks. Embedded mode creates no WM worker or WM IPC.
Surface commits with unchanged facts and redraws do not run policy.

Open three Foot windows with the private address. With the host focused,
try Super+H/L to scroll and Super+Minus/Equal to change width by 64.
Super+J/K navigate vertically. Shift changes direction keys to moves and
resize keys to vertical sizing. Super+0 resets size, Super+1…9 selects a
workspace and adding Shift carries the focused window. Super+Space switches
layers and Super+Shift+Space toggles floating. Super+Q requests close.
Super+Shift+Escape **stops management** and clears keyboard focus. The host
keeps the last placements and connections alive. **Super+Ctrl+Shift+Escape**
is reserved by the host. It rebuilds native scrolling with built-in defaults
in the same mode. This loses private placement history. The parent can
intercept shortcuts. Nested configuration currently covers policy selection,
policy settings, layout, semantic key bindings, move/resize buttons,
[keyboard layout and typing repeat](configuration.md#keyboard-layout-and-typing)
and `spawn`.

## Fullscreen and title bars

Super+F, `wadi.toggle_fullscreen()` or the app itself makes a window
fullscreen. It is a property the host gives to a window. The WM is not told
and keeps its own target, so every WM supports it and leaving restores the
old place. The [implementation](../src/nested/fullscreen.rs) follows these
rules:

- The window covers its whole output, without a border. An app that draws a
  smaller image is centered on black.
- Dialogs of the window show above it. Bars hide. Overlay panels stay, and so
  does a panel that is receiving the keyboard, such as a launcher.
- It ends when another window on the same output gets the focus, which
  includes a new window that the WM focuses. Focus on another output, a
  workspace switch, a lock, unplugging and a WM crash do not end it.
- A request before the first frame is honored in the first configure. The
  output that an app prefers is ignored, because the WM owns placement.

Apps show no title bar by default. Wadi offers xdg-decoration and the older KDE
protocol that GTK reads, and answers that the compositor decorates. It draws
only its border, never a title bar. Some keep their own anyway:

- An app that asks for its own, such as a browser with tabs in it.
- An app that supports neither protocol or builds its buttons into its header,
  such as most GNOME apps.

`title_bars = true` asks every app to draw one. The setting changes only the answer.
Withdrawing a global would crash xwayland-satellite 0.8.3. A reload changes open windows,
except those of GTK apps, which read the setting once at their start.
`scripts/nested.py --titles` checks this in both engine modes, also with foot.

An app can also start a move or resize, for example when its title bar is
dragged. The host accepts this only while the app holds a single press on
that window, and never for a fullscreen window. From there it is the same as
Super+drag, so the WM decides. Scrolling floats a dragged tile. The app loses
the pointer until the button is released.

`scripts/nested.py --fullscreen` checks all of this in both engine modes.

### Maximize and minimize

Unlike fullscreen, these belong to the window manager. A plugin declares which it
[can do](configuration.md#lua-authored-policies). `floating` does
[both](floating.md#maximized-and-minimized-windows), scrolling neither. Wadi tells apps, which
should then show, hide or disable their buttons, also after a reload. GTK 4.24 greys them out.

- Apps, bars and keys all reach the plugin, which decides. An app that asked to maximize
  always gets an answer, also when nothing changes, as the protocol demands.
- An app can ask before its first frame and then opens in the full size.
- Bars hear of a change to a window on a hidden workspace once it is visible.
- Requests wait while the worker is busy. Of several for one window, the last counts.
- Fullscreen lies on top. Leaving it returns to the maximized window.
- Both survive a crash of the worker. Another plugin starts without them.
- Wadi has no window menu and says so.

`scripts/nested.py --maximize` checks this with both versions of `floating`. A GTK 4
window, by double click, buttons and dragging, and the taskbar of Waybar 0.16.0 worked in both
engine modes.

## X11 apps

Install `xwayland-satellite`, version 0.7 or newer, to open X11 apps. It shows
their windows as normal Wayland windows, so every WM manages them like any
other. Wadi has no X11 code beyond the address of the display.

- At the start Wadi takes the first free display number and gives `DISPLAY` to
  the programs it starts. Nothing else runs until the first X11 app connects.
  The program and Xwayland then stay until Wadi ends or a reload turns X11 off.
- Without the program Wadi says so in its log, and programs get no `DISPLAY`.
- If it ends, the open X11 apps end with it. Wadi and other windows stay. The
  next X11 app starts it again. After three times within a minute Wadi waits
  for a reload.
- X11 apps can read each other's keys and windows. That is how X11 works.
  Other Wayland apps are out of their reach. Other users cannot connect.

Text is sharp at fractional scales for apps that follow `Xft.dpi`. With
displays of different scales, X11 apps use the smallest one. Dragging between
X11 and Wayland apps does not work.

Version 0.8.3 can miss the window of an app that starts the X server and opens
its window within milliseconds. It appears with the next event, for example a
display change. In the same way, a paste can wait until the pointer moves over an
X11 window. Upstream has fixed both after that release.

It can also forget what you copied. When an X11 app ends that had marked text or owned
the clipboard, other X11 apps can no longer paste what a Wayland app copied meanwhile.
Wayland apps still can, and copying it again helps. On 1 January 2027 the newest source
still did this.

`scripts/nested.py --x11` runs xterm, xclip and the real program in both engine
modes: typing, mouse, resize, clipboard in both directions, a menu, changing
displays down to none, crashes, a killed Wadi, a missing program, and turning
it off and on. In a private
software session with 0.8.3 the first window took 0.28 seconds. Both programs
together used about 40 MiB, and in ten idle seconds neither woke up.

## Idle time

The host offers `ext-idle-notify-v1` version 2 and
`idle-inhibit-unstable-v1`. Acting on
idle time itself needs a host that owns the displays, see
[locking when idle](configuration.md#locking-when-idle).

- Every key, button, pointer movement, scroll and gesture is activity, also
  under a lock. So is returning to this console. Input on another console is
  not. The host marks activity once per turn of its event loop.
- An inhibitor counts only while its surface was part of the last frame, on
  this console. A lock hides every window, so theirs stop counting. The host
  checks this after drawing. Input-only timers ignore inhibitors.
- Each timer is one deadline in the event loop. Without a client or setting
  that asks for one there is none, and a timer that fired leaves nothing behind.

`scripts/nested.py --idle` covers this in both engine modes. The guest
`--seat` profile repeats activity with real input events and console switches.

In one private software-rendered session, 6,000 pointer moves cost the host
10–14 µs of CPU each without idle timers. One client with two timers raised
that to 14–16 µs, and ten such clients with their ten windows to 23–25 µs.

## Launching programs

The host starts programs, never the WM worker. They keep running when the
worker crashes or restarts. The host collects each exit on SIGCHLD.

A program bound as a list arrives with the configuration and starts at once,
without the worker. A Lua function that calls `wadi.spawn` runs in the worker,
which only returns the arguments with its reply.

Programs get this host's `WAYLAND_DISPLAY`. The host removes `DISPLAY` and
`WAYLAND_SOCKET` so nothing opens on the outer desktop. They inherit
standard output, standard error and no other host descriptor. Nothing starts
while the screen is locked, including a launch requested just before the lock.
The exceptions come straight from the configuration: a
[binding marked `locked`](configuration.md#media-keys), an `on_idle` program
and the lock program.

One held shortcut can repeat, with one deadline in the event loop while its
key is down. It waits for the previous program or the worker instead of
queueing. `scripts/nested.py --media` covers rates, slow programs, a stuck
worker, locks and everything that ends a hold. The guest `--lock` profile
repeats it through libinput.

`scripts/nested.py --launch` and `--keyboard` check this with real programs
in either engine mode. The keyboard check reads the text Foot receives before
and after a reload.

`scripts/nested.py --gestures` feeds swipes to the host. The guest
`--touchpad` profile moves fingers on a virtual touchpad through the kernel
and libinput. The host turns a [bound swipe](configuration.md#touchpad-and-swipes)
into a shortcut, so the engine and plugins see only its action.

To exercise input, install Foot and use the fixture build only in the
private harness. The extra feature consumes stdin records only when
the harness sets WADI_NESTED_FIXTURE=1 in a headless environment. It enters the same seat handlers after backend event
translation and sends nothing to the parent. Rebuild the ordinary binary
afterward since Cargo uses the same target path.

```sh
cargo test --locked --test scrolling_replay
cargo test --locked --features nested --bin wadi-nested
cargo build --release --locked --features nested-fixture --bin wadi-nested
python3 -B scripts/nested.py --input
python3 -B scripts/nested.py --input --mode embedded
cargo build --release --locked --features nested --bin wadi-nested
```

On a private 1280 × 720 display the test checks three colored terminals,
reversal, clipped neighbors after widening, recorded keystrokes in each
terminal, targeted close, independent exit, continued typing and management
stop. It checks for child processes during use. A second client holds a
320 × 240 buffer while two configures arrive, acknowledges the latest,
then retains 621 × 696 pixels while the visible content shrinks to 557 × 696.
This tests negotiation separately from the pure geometry replay.


## Pointer input

Click to focus. Super+left drag detaches a tile and moves it. Super+right
drag resizes from the bottom right. Test the distinction between crossing
and clicking by moving across two terminals while typing. The keyboard
recipient should change only on click. Crossing a boundary with a regular
button held keeps the press recipient through release.

The host publishes the visible stack, origins, clips and drag samples after
a successful swap. Hit testing walks that stack from top to bottom. The
outer clip includes the host border, which can take focus. The inner clip
limits client input. Smithay checks the surface tree input regions and
subtracts the surface origin for local coordinates. Its pointer handle
owns ordinary implicit grabs and frame grouping. Compositor drags use the
submitted slot and cumulative deltas. Losing outer focus, changing workspace,
removing the grabbed client or resizing the output ends the operation.
This follows wl_pointer enter, motion, button and frame in wayland.xml and
Smithay 0.7.1's winit input translation, desktop surface-tree helpers and
`input/pointer/grab.rs` ClickGrab implementation.

The `--input` run above also starts three Foot terminals with SGR mouse
reporting. It checks a press crossing between clients, a clipped tile,
a 300-pixel move, occlusion after raising a tile, border focus without
a client click, resizing, focus loss, workspace interruption and exit during
resize. The fixture counted zero engine dispatches across 256 ordinary
motions. After cleanup the dispatch and submission counters held steady
across a 300 ms sample. These short samples cannot establish long-term
idle cost. The S03 ordinary release host measured 7,944,216 bytes here.

The outer window draws named [cursor shapes](cursor.md). Wadi draws images
supplied by clients. Client-initiated move and resize, gestures and animated
transitions remain unsupported.
The fixture exercises software rendering and simulated seat events. Physical
device delivery, parent bindings and hardware rendering remain untested.

### Games that capture the mouse

Games and 3D tools can lock the pointer in place or confine it to their window,
and read raw movement without acceleration. Wadi offers pointer-constraints and
relative-pointer version 1 for that. X11 games get the same through
xwayland-satellite, also those that put the pointer back in the middle after
every movement.

A capture holds only while the window has both the keyboard and the pointer.
Shortcuts always reach Wadi first, so any that moves the focus frees the mouse,
such as a workspace switch. The session lock, a console switch and the end of
the app free it too. When the window is used again the capture returns, unless
the app asked for it once.

A panel or notification that opens over the pointer also ends a lock. And if an
app replaces a capture that it asked for once before deleting the old one,
Smithay 0.7.1 forgets the new one.

After a lock the pointer continues where the game drew its own, if it said so.
When Wadi runs inside another desktop it gets positions but no raw movement, so
such games work only on a real display.

`scripts/nested.py --mouse` checks this in both engine modes with a Wayland
client and an X11 client, and simulated movement.

## Asynchronous worker

The host starts one child of the same binary with one end of an anonymous
Unix sequenced-packet socket as stdin. There is no listening WM address.
Each side checks the worker PID on this fresh socket and the next transaction
number. Each session starts at sequence 1. The worker loads configuration
at startup and on explicit reload. It returns the supported bindings with its first decision. In both
modes [the same runner](../src/nested/wm/mod.rs) translates action indices
and calls the existing Active adapter. The engine has no wire dependencies.
The worker receives semantic events. The host keeps Wayland handles, raw
input, presentation and the recovery shortcut.

The host socket is nonblocking and registered with calloop. One request
can be outstanding and 128 events can wait. Each ordinary event gets a
decision boundary. [Recovery](#failure-handling) supplies the saved outputs,
windows and state, then later changes as one batch. During a drag only adjacent cumulative deltas for the same window
replace one another. The host retains up to 128 deferred input deliveries
so that typing or closing immediately after focus selection uses the
corresponding decision. An obsolete decision discards its queued input.
Already forwarded presses can be released while the worker is stalled.

Each packet is capped at 64 KiB. The host checks complete targets and
stacking through Inventory before publication. It retires closed clients
immediately and skips results superseded by lifecycle changes. Until a
usable result arrives it can redraw committed buffers at the previous
placements. See [failure handling](#failure-handling) for the reply deadline and retry limit.
Embedded startup reports configuration errors directly.

### Reproduce the ordering check

Run both `--input` commands above with the fixture build. The Linux harness
uses pidfds only for the child of its own test host. It checks one worker
in IPC mode and zero in embedded mode. Both floating examples moved a
terminal from x=44 to 76 and back on the private software display. Child
replays compare every accepted scrolling and floating decision with direct
calls, including final inventory, and check an invalid Lua proposal.

In the paused-worker run sequence 4 was outstanding. A press, 256 motions
and a release occupied three queue entries. A client repainted purple,
received a frame callback and exited before the worker resumed. Its close
became the fourth queued event. The host showed no purple pixels before
resuming or after sequence 8 completed. The harness also kills a test
worker and exercises manual recovery after both disconnect and suspension.
An end-of-file diagnostic is expected during the deliberate disconnect.

### Dependency cost

Postcard 1.1.3 with default features disabled encodes into a fixed slice.
Serde derives keep field encoding out of the engine and avoid a hand-written
byte parser. Postcard and cobs are the only new lockfile packages. Together
with Serde, serde_core and serde_derive they bring the Linux normal count
from 108 to 113 for nested and leave the default at 33. All five list
MIT or Apache-2.0. A manual check of the available RustSec advisory snapshot
found no entries for these five crates. The private schema assumes the
same build at both ends. Recheck compatibility and advisories on upgrades.

On this x86-64 Linux checkout the ordinary nested release executable grew
from 7,944,216 bytes at S03 to 9,206,728 bytes. The River release measured
2,641,888 bytes. These are file sizes. Worker memory, scheduling latency
and sustained throughput remain unmeasured.

## Failure handling

When the WM fails, the host replaces it and continues where it stopped. A
failure is a disconnect, an invalid decision, an exhausted queue or two
seconds without a reply. In embedded mode it is an error from the WM.

1. The host clears seat focus, deferred keys and grabs. It retires the old
   socket, then kills and reaps its own child. Drawing and closing continue.
2. It starts the same configuration again in the same mode, read afresh from
   disk, and hands it the last accepted state. Workspaces, sizes, positions,
   stacking, focus and scrolling return.
3. A second failure within 60 seconds starts default scrolling with default
   settings instead. `wadi-panel` then shows the error in the plugin, or the
   failure itself if no line is to blame. Your configuration returns when you
   save one of its files or reload. If the worker never answered since the login,
   Wadi knows no files yet, so only Super+Shift+R helps. A failure of these
   defaults within 60 seconds stops management. No timer runs meanwhile. After
   60 healthy seconds the next failure starts at step 2 again.

Windows and outputs that changed during the outage are replayed in order, so
rules apply once to a new window. Commands and key presses sent to the failed
WM are lost, and programs are never started twice.
Lua variables in `init.lua` start over. Keyboard and scale settings stay.

State that does not fit, for example after choosing another WM in the file,
costs only the arrangement. The chosen WM then starts fresh with the previous
focus. [Decision 9](decisions/0009-restoring-a-wm.md) explains the design.

Super+Shift+Escape and a binding calling `wadi.stop()` stop management without
ending the compositor. Existing surfaces can still paint. New windows remain
parked. Super+Ctrl+Shift+Escape always starts default scrolling afresh, even
while the worker is stuck. Only the active outer window can use nested input.
Ordinary builds withhold the session-lock protocol. See
[private session lock](#private-session-lock).

Embedded mode shares the host thread and address space. A fatal failure can
end the session and a stuck handler can prevent both dispatch and recovery.
Use only disposable clients for experiments. The IPC fixture controls its
own child with pidfds, fills 128 queue entries, closes a terminal around
replacement, observes a disconnect and times out the last restart. It checks
no retry storm, survivor typing and explicit recovery. The embedded fixture
also checks policy stop and recovery. The packet tests supply a stale
session stamp and an old sequence and check both are rejected.

## Live reload

Super+Shift+R reads the same file again in either mode, and so does
[saving one](configuration.md#saving-applies). The engine reports the files that a
load tried, also after a failure, and the host watches their folders with inotify.
Folders are needed because most editors replace a file. For a symbolic link it
watches both ends, and for a missing file the nearest folder that exists. The host
acts on a save after 75 ms without another event, or 500 ms after the first one.
After a load that used other files than the one before, it also looks once, since one
can have changed meanwhile, unless the defaults had to take over. While the WM is busy
or being replaced, a save waits. A WM that starts again reads the files anyway, which
settles what was saved before. The engine compares the content before it loads
anything. No timer runs otherwise.

`wadi-panel` shows a mistake. It is a separate program with an overlay layer surface,
so no font code enters the compositor. The host starts it for a mistake, writes each
new one to its standard input and closes that after a fix. It needs `fc-match` and a
monospace font. Without them the mistake is only in the log.

```sh
cargo build --release --locked --features nested-fixture,panel --bins
python3 -B scripts/nested.py --mode ipc --autoreload
python3 -B scripts/nested.py --mode ipc --panel
```

The shared runner
uses the regular Lua factories and validates a candidate against live windows
before replacing the policy. Settings and unrelated edits retain compatible
history. Changing implementation or replacing Lua policy source can reset
private positions. A parse, option or first decision failure reports a
diagnostic and keeps the old bindings and policy. Host recovery remains
independent of the configured keys.

The host publishes keys, pointer bindings and border colors with the next
current decision. If a window closes during reload, it retires immediately
and publication waits for the updated inventory. Matching native commands
retain their IDs. Queued callbacks and Lua actions from a replaced binding
table expire so their indices cannot select different code. Rules and
observers use title and app ID snapshots taken at map or recovery.

With the fixture build, run `python3 -B scripts/nested.py --reload` and
repeat with `--mode embedded`. Both use temporary config roots and three
Foot clients. Check overlap, visible edges, focus after rollback, source
replacement and closing a client during reload. The paired Rust replay
also compares decisions and bindings through rejected trials.

## Frame pacing

The host requests one winit redraw for pending changes. On a Wayland
parent, Smithay 0.7.1 calls `pre_present_notify` during submit. winit
waits for the parent wl_surface frame callback before the next requested
redraw. This gives a drawing opportunity without physical presentation
timestamps. The loop can service input, commits, disconnects and worker
replies independently. Its only timed wait on Wayland is the outstanding
worker deadline. For an X11 parent the host limits requested redraws to
the reported monitor refresh rate or 30 Hz if unknown. That fallback is
untested. No idle animation timer runs in either case.

Translations use the existing optional `wadi.animation` settings, disabled
by default. Interruption uses the last submitted placement. Size and output
changes snap. A sample that rounds to the previous position still needs
a swap to arm another callback while moving. Effects remain off.

A commit invalidates its visible window tree. The host combines changed
bounds, including previous positions and stack changes, into one rectangle.
It repaints intersecting layers back to front. For reused EGL buffers it
includes up to three previous damage rectangles. Unknown or older buffers,
resizes and exposure fall back to a full repaint. The host sends callbacks
for visible trees after successful submission. These bounds are conservative
and can include covered pixels.

See [nested measurements](performance.md#nested-frame-pacing) for the
fixture commands, workload and limits.


## Dialogs and menus

A transient toplevel has a normal window ID. The policy chooses its target
and focus. The host keeps visible children above their ancestors, including
when a floating policy raises the parent. Unmapping removes the old ID,
retires its menus and passes its parent to surviving children. A remap
starts again with an empty commit, configure, acknowledgment and buffer.
Only changed logical facts such as min/max hints go back to the WM.

Popups stay in the host. Each menu starts at the parent window geometry
origin. Smithay applies the positioner's permitted adjustments against the
output. A menu can extend beyond its owner's tile. Its drawing and pointer
hit tests share the same output clip and submitted origin. The host uses
the committed popup geometry while a reposition is outstanding. It reads
Smithay 0.7.1's xdg role state after its post-commit hook. See the installed
stable xdg-shell XML for set_parent, set_window_geometry, ack_configure,
xdg_popup.grab and reposition (version 3 and later).

An explicit grab requires the nested seat and the most recent forwarded
key or button press for that owner. It stays valid until Wadi closes the
menu or another press, so an app can change from one menu to the next.
The top mapped grabbing menu receives keyboard focus while its owner is
focused. Pointer events stay within the owning client. Clicking empty
space or another client dismisses the chain youngest first and consumes
that press. Clicking another surface of the same client is delivered to
that client. An ungrabbed tooltip leaves keyboard focus alone.
Deactivating the host clears the grab.

### Reproduce the xdg checks

Use the private harness and dependencies above. The IPC case pauses only
the verified test worker during parent destruction.

```sh
cargo build --release --locked --examples
cargo build --release --locked --features nested-fixture --bin wadi-nested
timeout 80s python3 -B scripts/nested.py --xdg
timeout 80s python3 -B scripts/nested.py --xdg --mode embedded
cargo build --release --locked --features nested --bin wadi-nested
```

Both modes exercise scrolling, Rust floating and Lua floating. The client
remaps three times, tries an invalid grab, opens nested menus at the output
edge, holds a reposition and checks dismissal order. One useful check is
the pointer enter at (12, 11). The click is eight pixels inside a menu
whose window geometry starts at (4, 3) in its buffer. Using the drawing
anchor directly for input would report (8, 8). The client records actual
key and button recipients and disconnects with both menus still open.

The same [River fixture](testing.md) and nested scrolling clip a 1000 × 600
dialog to 764 × 428, display its 380 × 180 buffer, apply hints at 520 × 470
and restore 764 × 428. Both floating examples instead allocate 316 × 196
content, show 316 × 180 after shrinking, grow to 460 × 470 and restore
316 × 196. The harness checks that activity settles, closes the parent
and types into the survivor. It also holds two successive toplevel sizes
and acknowledges the newest one.

River handles its own popup grabs. These
menu checks use the nested host only. This host defaults to one seat and one
scale-one output. It lacks touch grabs and modal dialog enforcement.
It clips away drawing outside the window geometry of a window's popup,
including shadows. [Popups of panels](#popups-of-panels) keep theirs. The fixture covers explicit
repositioning. Reactive repositioning during interactive parent resizing
and application toolkit behavior still need broader testing.

## Private clipboard

The single nested seat advertises core wl_data_device_manager v3. The
[host](../src/nested/clipboard.rs) sends offers before keyboard enter.
It accepts selection changes from that client using one of the last 32
forwarded input or focus serials in this focus interval. Replacement,
source destruction and client focus changes invalidate previous offers.
Smithay 0.7.1's default selection dispatch checks client focus but ignores
the request serial and retains the source in each offer. Wadi instead
checks the generation and MIME type before forwarding a receive descriptor.
The clients stream bytes directly. Wadi keeps no payload or history.
There is no bridge to the parent compositor.

Tools such as `wl-copy`, `wl-paste` and clipboard managers use
ext-data-control-v1 and never open a window. They can read and replace the
selection without focus. While the screen is locked they see an empty
clipboard and cannot read an older offer. It returns on unlock.

With the fixture build run `python3 -B scripts/nested.py --clipboard`
and repeat with `--mode embedded`. Two private Foot processes use synthetic
OSC 52 writes and Ctrl+Shift+V. The probe checks replacement, loss of
focus, 16 repeats, a 512 KiB paste to a delayed PTY reader, a concurrent
resize and the host FD count returning to baseline. After source exit the
next paste produces no data and the recipient still accepts a key.

### Middle click paste

A middle click pastes the text that was selected last, also between X11 and
Wayland apps. It is separate from the clipboard and follows the same rules: the
focused app sets it with recent input, and clipboard tools can read and set
both, for example `wl-paste --primary`. A lock closes both off.

A click also counts for an app that does not have the focus yet, because the
answer of the WM can come later. Selecting and pasting therefore work on the
first click into another window, in both engine modes. This ends with the next
input elsewhere.
`scripts/nested.py --clipboard` covers it.

## Drag and drop

Apps can drag files, text and other data into each other or into themselves. The
app below the pointer decides whether it takes the data, and prefers to copy or
to move. Hold Ctrl to copy or Shift to move, if both apps can do that. The cursor
shows a copy, or that a place refuses the data. Escape ends the drag without a
drop.

A drag also ends without a drop when the screen locks, the console or the display
layout changes, or the app that started it goes away. If the app that takes the
data crashes before it is done, the other one hears that the drag failed, so it
does not delete what it wanted to move.

Limits:

- Dragging between X11 and Wayland apps does not work, because xwayland-satellite
  does not support it. X11 apps can drag among themselves in theory. That is
  untested.
- A browser tab that is dragged out opens a new window, which appears after the
  drop. Moving that window along with the pointer needs another protocol,
  xdg-toplevel-drag, which Wadi does not have.
- An app that starts a drag keeps the keyboard. The window manager plugin does not
  hear of a drag, and windows do not come forward below it.
- Some of the result is up to the apps. Firefox asks for a move wherever a page
  takes a drop, also if the page wants a copy.

The [drag code](../src/nested/clipboard/drag.rs) belongs to the clipboard and
not to Smithay's grab. In 0.7.1 that grab drops the data also when a drag is
cancelled, and keeps going after its source died. A drag starts only from a single
button that the app still holds. GTK 3 and Firefox name their latest event as the
reason, not the press, so a recent event of that app is enough. Types can still be
added after the start, which GTK and Firefox do.

`--drag` of the nested suite covers the order of all events, refusals, both
versions of the protocol, mistakes of apps and each early end. The VM test
`--mouse` moves a picture over two displays at different scales, compares the
screen with a full repaint, and ends a drag by a console switch and an unplug.
GTK 3.24.52, GTK 4.24.2, Qt 6.12.1 and Firefox 162.0.2 dragged text into each other
once in private sessions. That was a manual run, in these pairs: GTK 4 with itself,
GTK 3 and Firefox, and Qt with GTK 3 and Firefox.

## Bringing windows forward

An app can ask to show one of its windows through `xdg_activation_v1`, for
example a browser that opened a link. The WM decides what that means, and scrolling also
switches to the workspace of the window. It needs a token that is at most ten
seconds old, works once, and comes from one of these:

- a key or click in the last ten seconds, in the app that asks for the token
- a program that a shortcut or function just started, which gets one in
  `XDG_ACTIVATION_TOKEN`

Getting the focus is no input. Without input, the focused app can only choose
among its own windows. All X11 apps together count as one app here. Everything
else is ignored, and so is every request during a lock. A new window still
follows the rules of the WM. `scripts/nested.py --activation` checks this in
both engine modes.

## Window list

Bars and window switchers can list the open windows, see which one is active, and switch
to, close or fullscreen one. Wadi offers `zwlr_foreign_toplevel_manager_v1` version 3 for
that. `ext_foreign_toplevel_list_v1` gives titles, app names and a lasting identifier only.

**Every program may use both**, as the owner decided on 30 December 2026. So any app can
read the titles of all windows.

- A window is listed from its first frame until it unmaps. If it returns, it is a new one.
- The list names the display that shows a window, or that showed it last. A bar would
  otherwise lose the windows of hidden workspaces.
- Only the window with the keyboard is active. None is while a panel or menu has the
  keyboard, or behind the lock.
- Switching works like [bringing a window forward](#bringing-windows-forward), also from
  another workspace. A window that gets fullscreen gets the focus as well, since fullscreen
  ends when another window has it.
- [Maximize and minimize](#maximize-and-minimize) show up in the list and work from it if
  the window manager has them. Otherwise the requests do nothing. A minimized window
  returns when it is chosen.
- Requests during a lock are dropped. Changes still arrive.

Wadi compares and sends at most once per wake, so a thousand new titles in a burst are a few
updates. Nothing runs while nothing changes. A program that stops reading is disconnected
once its buffers are full. Titles and app names end after 4000 bytes, because a longer
message would disconnect everyone who listens.

While a worker still thinks about a changed display, no window has the focus. The list waits
for its answer then, so bars see the same changes in both engine modes.

`--windows` checks all of this in private sessions, the guest profile `bars` checks the heads,
and `--x11` an X11 app. The taskbar of Waybar 0.16.0 and a small one in Quickshell 0.3.2 listed,
switched and closed windows in both engine modes.

## Workspaces for bars

Bars can show the workspaces of each display and switch between them with
`ext_workspace_manager_v1`. **Every program may use it**, like the window list.

- Wadi knows no workspaces itself. It passes on what the window manager
  [reports](configuration.md#workspaces-of-a-plugin), and the click as a `workspace` event. Without a
  report the list is empty, as with `main_stack`.
- Each display is a group. A workspace has a name, its number as the only coordinate, and is
  active while its display shows it. Several can be active for a plugin with tags.
- Only existing workspaces are listed: those with windows and the ones shown.
- `activate` is the only request offered. Creating, removing and moving are ignored.
- Requests count at `commit`. The last one gets the focus. During a lock they are dropped.
  With the worker, several in one commit follow each other, each after the answer to the last.

Wadi compares and sends at most once per wake, and nothing runs while nothing changes.
Choosing a workspace takes the keyboard back from a panel.

`--workspaces` checks this in private sessions, with a plugin that has tags, a crash of the
worker and both versions of `floating`. Workspace buttons in Quickshell 0.3.2 worked
with scrolling and floating in both engine modes. Those of Waybar 0.16.0 worked with scrolling
in a worker and with floating embedded. One limit is known: Quickshell misses the
workspaces of a display that was just plugged in until the next change, if they arrive before
it knows the display. That happened in the embedded mode.

## Screenshots

[capture.rs](../src/nested/capture.rs) serves ext-image-copy-capture-v1 with
outputs as its only source, for `grim`, `slurp` and `hyprpicker`. For a
capture, Wadi repaints the last presented scene off screen with the same
painter as the display, then copies it into the client's shared memory.

- The painter also enforces the lock. While locked, a capture holds the lock
  surface or black, never a window.
- The first capture of a session completes at once. Later ones wait until
  that output shows something new. Waiting draws nothing.
- The cursor appears only when the client asks. In a nested window the parent
  draws named cursors, so only cursor images from apps can appear there.
- A wrong buffer, a vanished output or a protocol error ends that capture or
  that client only.
- Smithay offers client memory only as a raw pointer. `write` in capture.rs
  holds the only `unsafe` block, with its invariants. The compiler rejects
  any other in `wadi-nested`, and forbids them in the other binaries.

`python3 -B scripts/nested.py --capture`, also with `--mode embedded`,
compares `grim` with the parent's picture at scale 1 and 1.6, for a region and
on a rotated output. It copies a screenshot and pastes it byte for byte, then
covers waiting, locks, output changes and misuse. The guest `--mouse` and
`--scale` profiles require a screenshot to equal the bytes of each virtual
panel, with Pixman and GLES.

One 1280 × 720 `grim` run cost the host about 22 ms of CPU with software GLES,
over 100 runs. Host memory was flat from the 100th to the 500th. Neither was
measured on a real GPU. `slurp` and `hyprpicker` were tried by hand.

There is no capture of single windows, GPU buffers or cursor sessions. Every
capture reports its whole image as changed, so this does not suit video
recording yet. Omarchy's `omasnap` also calls `hyprctl`, which Wadi does not
have.

## Layer panels

Smithay 0.7.1 advertises zwlr_layer_shell_v1 v4. Wadi reads committed
anchors, margins, interactivity and zones. An empty commit requests
configuration. Only mapped surfaces reserve space. Positive single-edge
and three-edge zones include the anchored margin. Neutral surfaces use
the remainder and zone −1 uses the full output. The host arranges overlay
through background in that order and reports only changed usable bounds.
Top and overlay exclusive keyboard requests take precedence. On-demand
surfaces can take focus on click. No shell is required.

Run the fixture build with `python3 -B scripts/nested.py --panels` and
again with `--mode embedded`. The shared test-shell example maps a 48 px
panel, then requests 64 px plus 4 px margin. The probe checks application
pixels, unchanged policy counters, exclusive and click focus, orderly
removal and abrupt exit for all three policies. The explicit edges of v5
are absent.

A commit that changes only what a panel shows repaints that panel's rectangle,
on its own display. It arranges nothing and the engine hears nothing. A new size,
anchor, margin, zone, layer or keyboard use still arranges all panels. Every frame
remembers which panels it showed, where and with which content. The next one compares
its own list with that and repaints the old and new place of each difference, so a
panel that moves, closes or crashes leaves nothing behind. On direct displays a head
that waits for its flip keeps the list of its last frame.

- Blurred tiles show the panels below windows. A change of one repaints all blurred
  tiles of that display and makes one new picture. Panels above windows do not.
- A panel hidden behind a fullscreen window or a lock repaints nothing when its
  content changes, and gets no frame callback until it shows again.
- A panel that hides beyond the edge of the screen still gets its frame callbacks.
- Wadi repaints the whole panel, however small the part that the client reports as
  changed. A launcher over the whole screen therefore still repaints all of it.
- Everything is repainted when the surface of any subsurface is destroyed, because
  its window or panel is no longer known then. Smithay 0.7.1 does not tell Wadi when
  an app destroys only the `wl_subsurface` object. Its pixels then stay until that
  window or panel changes again.

A program may destroy its panel first and empty the surface afterwards, as Qt does when a
display is unplugged. Smithay 0.7.1 takes that commit for a panel without a size and
disconnects the program. Wadi leaves a valid size behind, so bars live on.

`--bars`, `--bars-scaled` and `--bars-below` count the repainted pixels of each kind of change and
compare every picture with a complete repaint. The guest profile `--bars` does this
on two heads, one rotated. See the [measured cost](performance.md#panel-updates).

### Popups of panels

Menus, calendars and tooltips of a bar are popups with a panel as their parent. A
client creates the popup without one and names the panel in a second request,
`zwlr_layer_surface_v1.get_popup`. Qt asks for the grab before that, so Wadi keeps such
requests until the parent is known. One that never gets a parent is dismissed with its
first commit. The engine hears nothing about popups.

- They show above all windows and panels, also when their panel is below the windows,
  and stay on its display. They can lie over the panel. Shadows around them show, and
  clicks there go to what is below if the client says so with its input region.
- They follow a panel or a menu that moves. A reactive one is placed again.
- A tooltip leaves the keyboard alone. A menu with a grab gets it, also from a panel
  that never takes it, and no window is active meanwhile. The grab needs the last press
  of a button or key on that panel or its popups.
- A click on another program or on nothing closes the whole menu and is not delivered.
  One on the same program is, as the protocol says, so it closes its menu itself. It can
  open another with the same click, or without one while nothing else was pressed.
- They close with their panel, behind a fullscreen window, on a lock, when their display
  goes, when Wadi loses the focus, and while the window manager is replaced. A grab also
  ends when another panel takes the keyboard exclusively.
- A popup that changes repaints itself only. Blurred windows do not notice it.

`--bar-popups` checks places, edges and shadows at scale 1 and 1.6, and `--bar-menus`
grabs, submenus, clicks and every way to end. `--bars` and the guest profile of the same
name count the repainted pixels. In private sessions in both engine modes, the menus,
entries and tooltips of `gtk4-layer-demo` 1.3 worked by mouse and keyboard, and so did two
grabbing popups of a small Quickshell 0.3.2 bar.

## Private session lock

**Never use this development host to secure a personal session.** The
parent compositor and its own shortcuts, captures and stored images remain
outside the lock boundary. A lost locker leaves this disposable session
locked. Closing the nested host disconnects its clients.

On a direct display, [completed frames](locking.md) confirm a lock instead.

Ordinary builds do not advertise ext-session-lock-v1. Winit does not
expose a safe way to obtain presentation feedback for the submitted
surface. See the [protocol assessment](protocols.md#nested-lock-confirmation).
A locker that requires the global cannot lock this host. Keep using the
parent session's own lock.

Only the headless test fixture with an explicit observer enables Smithay
0.7.1 session locking. It gates the
accepted lock object before Smithay dispatch, clears deferred keys, grabs
and clipboard focus on entry, and routes keys exclusively to a mapped
locker. Ordinary decisions and worker replacement cannot select the
unlocked rendering path. That path resumes only on the granted object's
unlock request. Lock rendering always starts with opaque black. It never
reuses normal scene layers. Missing lock content stays black.

Before confirmation, all cover buffers are withheld and a successful
black submission with at least one head gets a ticket from the host swap
counter. The private harness waits for an all-black parent capture,
checks the ticket again and returns it over the fixture pipe. A newer
submission, topology change, discard or owner loss invalidates the old
ticket. Exhaustion of the 32-bit fixture namespace stops confirmations.
A discard requests one replacement. Silence causes no redraws or retries.
The capture checks all pixels of one private framebuffer. It cannot prove
physical presentation or identify which of two black frames was displayed.

With the `nested-fixture` release build, run
`python3 -B scripts/nested.py --mode ipc --locking` and repeat with
`--mode embedded`. The harness sets `WADI_NESTED_LOCK_PROBE=1` only
inside the private lock and output cases. It checks a missing observer,
owner exit before confirmation, stale and discarded tickets, a second
redraw, topology changes including zero heads, and delayed confirmation.
It then checks black and purple pixels, exclusive input, worker recovery,
authorized unlock and abrupt locker loss. Use `--lock-unavailable` with
the ordinary build to verify the missing global. Both checks need
wayland-info. Never enable the fixture on a personal desktop.

P10 verification on the P09 machine passed the ordinary registry checks
and fixture locking, outputs, pacing and input scenarios in both modes.
Idle and settled intervals produced no redraws. An initial IPC unplug
test observed the tiled size before it established that the drag had
moved the client. It passed on retry. The test now waits for visible
movement before unplug and retains the final size and input assertions.


### Independent cover lifetime

Run `python3 -B scripts/nested.py --mode ipc --covers` and repeat with
`--mode embedded` on the fixture build. Two solid colors span separate
halves of the parent, with the right head at scale two. Destroying the
first role leaves only that half black. Keyboard focus follows the live
cover. The first output binding can be reused immediately and destroying
the previous root later must leave the replacement intact. IPC pauses
the real worker during this sequence. The test compares every RGB pixel,
disconnects and reconnects a head, retires both surfaces and checks idle
and authorized unlock. Separate sessions check the exact errors for
duplicate output bindings, null buffers, wrong sizes and invalid serials.
A protocol error disconnects the locker and leaves the session black.
Both modes passed these cases, the locking, output, panel, XDG, input
and pacing suites. The shared River shell fixture passed after keeping
cover diagnostics exclusive to the interactive probe.

The output test also holds a resized cover black until the locker pumps
the new configure and commits a matching buffer. A shared framebuffer
still cannot establish independent physical presentation.

## Virtual outputs

The ordinary host follows its single parent window. Only the fixture build
accepts topology changes. Run `python3 -B scripts/nested.py --outputs` and
repeat with `--mode embedded`. This also needs wayland-info.

The test splits a private 1280 × 720 framebuffer. The left head starts at
logical x = −640. The right advertises a rotated 720 × 640 mode at scale
two. Its upright viewport is 640 × 720 pixels for 320 × 360 logical units.
A click 20 pixels inside a client must arrive at (10, 10). Rotation changes
the raw mode and transform together, keeping the upright viewport and
registry name stable. Each new connection gets a fresh engine ID.

Both modes passed with scrolling, Rust floating and Lua floating. The probe
maps with no outputs, checks panel reservations and rotation, unplugs
during a drag, counts surviving pixels on one head only, types into the
survivor and reconnects after total output loss. IPC also loses the final
head while its worker is paused. A locked hotplug shows black wherever
the locker has supplied no cover. Destroying one lock role now
retires only its cover. The River suite separately exercises transfer, rotation, scale
and zero outputs. River owns its own rendering and input mapping.

These are synthetic integer scales and already oriented viewports.
[Fractional scales](scale.md) have their own test.
They do not test scanout rotation, monitor identity,
physical hotplug or a parent spanning monitors. No new workspace rules
are involved.
