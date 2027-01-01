# Testing Wadi

Run [the CI commands](../CONTRIBUTING.md) first. The pure layout suite
includes reproducible generated operation sequences. Its seed and failing
step can be used to shrink a failure. It covers 32 seeds of 1000 transitions,
changing dimensions and settings between steps.

## Production dispatch replay

`cargo test --release --locked --bin wadi dispatch_contract -- --nocapture`
checks queued navigation through River's action handler and all three
policies without a Wayland connection. It verifies geometry and focus
after each move, then reuses the targets for 256 redraws. The longer
`dispatch_benchmark` is ignored in routine tests and run explicitly in
the [release measurement procedure](performance.md#dispatch-through-the-river-adapter).

## Lua policy boundary

Run the following replay without a display.

```sh
cargo test --locked --bin wadi policy_entries_on_redraw_and_navigation -- --nocapture
```

The test wraps native scrolling and increments counters inside Lua handlers.
Each engine starts with one 800×600 output and two windows. Three ordered
updates produce one decision. The next 256 clean finishes compute frames
from accepted slots. Both engines recorded zero updates and zero decisions
during redraw, including no extra work for an identical output report.
Alternating 64 left and right focus requests in separate batches produced
64 updates and 64 decisions per engine. These are invocation counts.
They do not establish latency, memory or power costs. Lua creates fresh
snapshots proportional to inventory size on each relevant event.

Run `cargo test --locked --bin wadi active::tests` for ordered event
comparisons, malformed proposals and isolated faults. Each throwing,
looping or memory-exhausting child has a five-second timeout. The private
River suite also switches three clients to a tiny Lua policy, rejects a
failed replacement, exercises the old binding and checks native recovery
and navigation without losing a client.

### Floating parity and reload

```sh
cargo test --locked --bin wadi config::policy::tests::floating
cargo test --locked --bin wadi settings_trial_cannot_mutate_running_lua_state
cargo test --locked --test cli policy_selection_validates_evaluated_config
```

The [fixture](floating.md#three-window-fixture) runs through both engines
in one test so it can use the binary's Lua adapter. It compares live IDs,
focus, active output, stacking, visibility and slot fields at each step
and checks expected geometry. Both engines reuse their target buffers for
20 redraws. Arbitrary pixel moves in threshold and tie cases use the same
drag samples and deltas on both sides. The declared horizontal actions
also run in a deterministic 256-step sequence. The CLI matrix runs each
setting and action case against both IDs.

In the [private suite](#private-integration-session), `policy_selection`
uses three Foot clients. It changes snap distance in both directions,
edits a border color without another proposal, then rejects a misspelled
option. Editing only the Lua implementation changes movement from 32 to
48 pixels. Redirecting the local factory restores 32. After a syntax
error and a failing initializer, the previous key still moves the same
client from its last position and all three clients remain alive.

### Live floating clients

From the checkout, with River, Foot, grim, wtype, wlr-randr 0.5, US XKB
data and coreutils available, run the paired replay and the full suite.

```sh
cargo test --locked --bin wadi config::policy::tests::floating
cargo test --locked --test recovery
cargo test --locked --bin wadi active::tests
cargo build --release --locked
cargo build --release --locked --examples
python3 -B scripts/headless.py --outputs --keyboard --pointer --shell --xdg
```

Add `--clipboard` for a separate River session using two Foot clients,
a persistent test keyboard and synthetic OSC 52 transfers. See the
[nested comparison](nested-evaluation.md) for the complete replay.

With `--outputs`, each floating profile gets a separate disposable River
session. Three Foot clients record unmodified A and Return from the private
test keyboard into separate files with echo off. Each check compares all
three input histories. The terminals have a 60-second lifetime limit.
At y=160, samples at x=60, 100 and 200 initially show red, green and blue
on the occupied output. Focusing green raises it over blue at x=200.
Moving twice from x=80 reaches 16, including a move after an unknown
module rejection. Changing the threshold from 0 to 16 brings green to
x=10 in the screenshot. Closing green exposes blue and sends it input.

On River 0.5.2 both profiles kept red and blue visible and focusable on
the remaining output after unplug. Native recovery produced two separate
half-width tiles in order. Each received its own test input. Both survived
manager handoff on the same compositor. The separate selection scenario
above checks source edits, invalid options, initialization rollback and
an active exception followed by visible native tiles. The shell scenario
checks lock suppression including the reserved recovery shortcut and
manager restart under lock.

The fault ordering is deterministic in replay. `tests/recovery.rs` injects
duplicate and stale IDs, broken geometry and explicit failure, then opens
a client, closes another and disconnects the output during quarantine.
After reconnect the test checks each survivor exactly once in targets and
stack and focuses each in turn. `active::tests` covers Lua decision errors
and isolates loops, exceptions and memory exhaustion in timed children.
These replays do not establish how a physical unplug races a real client
exit. Screenshot probes sample parts of the composited image, not scanout.

### LuaLS settings

Run from the checkout with Python 3 and LuaLS available.

```sh
cargo test --locked --test luals
cargo test --locked --test cli policy_selection_validates_evaluated_config
cargo build --release --locked
python3 -B scripts/check-luals.py
```

If the server is installed through Mason outside PATH, pass
`--server "$HOME/.local/share/nvim/mason/bin/lua-language-server"`.
The [probe](../scripts/check-luals.py) generates all three example modules,
registers a temporary library and uses the language server directly over
stdio. Workspace, logs, server metadata and home are disposable.
No user editor configuration is required.

LuaLS **3.19.1** produced these results with the release binary.

| Annotated variable | Completion after `wm.` | `wm.snap_distance = 12` | `wm.columns = 3` |
|---|---|---|---|
| `Wadi.Settings.floating` | `snap_distance` | No diagnostics | `inject-field` on `columns` |
| `Wadi.Settings.floating_rust` | `snap_distance` | No diagnostics | `inject-field` on `columns` |

The probe checks the class named in each diagnostic and waits for the
warning to clear after removing the invalid line. The [generator tests](../tests/luals.rs)
compare repeated output byte for byte, edit nested metadata with throwing
handlers, check removal of old fields and reject invalid metadata before
writing any output. The CLI matrix retains runtime coverage for dynamically
constructed keys. See the [disposable example](configuration.md#neovim-completion-with-luals).

## Scrolling contract

R01 takes `ed82edb450c7d581bb0aeeec65f19e71db96b833` as the reference for
[policy extraction](decisions/0004-scrolling-contract.md). Run
`cargo test --workspace --locked` and the full [private River suite](#private-integration-session).
The last column names methods in [headless.py](../scripts/headless.py).

| Interaction | Observable result | River scenario |
|---|---|---|
| Super+H twice from tile 3 with defaults | Focus moves to 2 without scrolling. Focusing 1 reveals the left pair | `fullscreen` |
| Stack, split and cycle widths | Focus follows the row. Presets step from the current size and wrap | `stacks_and_floats`, `arrow_bindings` |
| Set width and widen twice in one callback | Only the final size reaches River | `lua_reload` |
| Switch layers or yield focus to a panel | Each layer remembers selection. An exclusive panel suppresses the focus border and close | `stacks_and_floats`, `panel_and_lock` |
| Drag a tile, release or change workspace | It floats, follows cumulative motion and stops on release or cancellation | `pointer` |
| Reverse motion or grab a moving window | Motion settles without resizing. Grabbing starts at the last submitted frame, including a clipped tile adjusting to fit | `motion`, `drag_during_motion` |
| Super+Q or focus left then close in one callback | An ordinary close removes the intended color. Changing focus first leaves both terminals alive | `handoff`, `lua_reload` |
| Move a window or workspace | Selection follows the transfer and sizing preferences survive | `workspaces`, `output_arrows` |
| Lose the active output or the last one | Fullscreen clears, displaced tiles return and a client opened without outputs appears on reconnect | `output_loss`, `disconnected` |
| Open and resize a dialog | Parent focus returns on close. Hints bound floats, smaller content centers and overflow clips | `negotiation` |
| Reload existing Lua or reject a bad edit | Direct bindings and rules work. Failed reload keeps the old callbacks usable | `arrow_bindings`, `window_rules`, `lua_reload`, `binding_reload` |

### Follow a change through the code

[Dispatch](../src/river/dispatch.rs) queues bound actions and records lifecycle
changes. At [manage](../src/river/mod.rs), Wadi sends new windows,
[actions](../src/river/actions.rs) and pointer operations to the engine.
Accepted decisions drive seat focus, slots and stacking.
[Window](../src/river/window.rs) proposes sizes.
At render it fits actual client dimensions into sampled slots, hides empty
intersections and submits changed frames. A client resize can need only this
last step.

- Super+H maps to `Navigate(Left)`. The selected layer interprets it.
  Try `cargo test --locked --test layout two_half_widths` and inspect the
  [positions](../tests/layout.rs) after each move. The first move changes
  selection while both columns already fit. Only the second shifts the view.
- In `lua_reload`, Super+M sets 400 px against a 500 px default. Each
  `widen` reads the geometry left by the previous edit. Two 64 px steps
  bring the width to 528 px. Subtracting both borders gives a single
  524 px content proposal.
- A [pointer grab](../src/river/pointer.rs) samples the previous render
  timestamp. A move detaches the tile. Deltas use its fitted rectangle as
  their origin, so the first motion still counts after clamping.
- Close checks the last keyboard target against the current selection.
  Only the later `closed` event removes the window and lets the desktop
  restore focus and rearrange survivors.
- Output removal calls `Desktop::disconnect` before management. Whole
  workspaces migrate or park. On active output loss the adapter clears
  fullscreen and restores proposals and positions for the surviving output.

The [desktop tests](../tests/desktop.rs) cover cases that pixels alone can
miss. See `floating_navigation_preserves_the_selected_stack`,
`carrying_a_tile_preserves_preferences_across_stacks_workspaces_and_scales`
and `unplug_preserves_colliding_numbers_and_parks_last_output`.
In [config tests](../src/config/mod.rs),
`bindings_override_defaults_and_resolve_without_a_vm` and
`placement_uses_exact_metadata_and_combines_only_matching_fields` check that
direct actions and rules can release Lua. The examples include callbacks,
so validating those files alone cannot establish VM release.

## Scrolling replay

Run `cargo test --locked --test scrolling_replay`. The [fixture](../tests/scrolling_replay.rs)
replays these inputs twice from fresh engines without opening a display or
starting Lua. One event per management batch, followed by one frame. The
final tick uses the cached slots without navigation or arrangement. Time is
logical, with 16 ms between ticks and animation disabled.

Output 1 has work area (100, 40) at 1000×720. Use centered 600 px columns,
10 px gaps and margins, and 2 px borders. Every outer target has local y=10
and size 600×700. Each client reports 596×696. Centering gives x=200,
with neighbors 610 px apart. Intersecting each target with [0, 1000)
leaves 190 visible pixels on either side. A fully clipped window still
has a target. An inactive workspace emits none.

| ms | Event | Live IDs | Focus | Targets in slot order (ID @ local x) | Visible widths (ID / px) | Expected stack, bottom first |
|---:|---|---|---|---|---|---|
| 0 | Open 1 | 1 | 1 | 1 @ 200 | 1 / 600 | 1 |
| 16 | Open 2 | 1 2 | 2 | 1 @ −410, 2 @ 200 | 1 / 190, 2 / 600 | 1 2 |
| 32 | Open 3 | 1 2 3 | 3 | 1 @ −1020, 2 @ −410, 3 @ 200 | 2 / 190, 3 / 600 | 1 2 3 |
| 48 | Left | 1 2 3 | 2 | 1 @ −410, 2 @ 200, 3 @ 810 | 1 / 190, 2 / 600, 3 / 190 | 1 3 2 |
| 64 | Workspace 2 | 1 2 3 | — | — | — | 1 3 2 (hidden) |
| 80 | Workspace 1 | 1 2 3 | 2 | 1 @ −410, 2 @ 200, 3 @ 810 | 1 / 190, 2 / 600, 3 / 190 | 1 3 2 |
| 96 | Close 2 | 1 3 | 3 | 1 @ −410, 3 @ 200 | 1 / 190, 3 / 600 | 1 3 |
| 112 | Redraw | 1 3 | 3 | 1 @ −410, 3 @ 200 | 1 / 190, 3 / 600 | 1 3 |

The engine replay checks targets by ID and calculated frame geometry, including global
origins and content-relative clips. For example, the left neighbor's
content begins at local x=−408, so its clip starts at 408. The last column
records expected bottom-to-top order, originally inferred from the
[adapter's raise requests](../src/river/scene.rs). The replay now checks
the accepted stack. At 48 ms, tile 2 rises above 3 even though target
IDs remain 1, 2, 3. Only River can confirm the actual node stack. The replay cannot verify physical
presentation or protocol request counts.

## River in CI

After the Rust checks, the [workflow](../.github/workflows/ci.yml) runs
`scripts/headless.py --outputs --keyboard --pointer --shell --xdg` with the same
release binaries. The [container](../.github/headless.Containerfile) supplies
River, Foot, a font, XKB data and test tools from Fedora 45. This adds a
package download to CI. The Fedora base is pinned by digest. Fedora and
updates packages can change, so check the versions in the build log when
investigating a failure. The image build and the test have separate
eight-minute limits so a download stall is distinguishable from a stalled
private session.

To reproduce this environment, build the release binary and examples,
then run the Docker commands from **Build headless River image** and
**Exercise Wadi on headless River** in the repository root. Only the
image build needs network access.
The test process runs as an unprivileged user with read-only mounts of
the scripts, examples and release directory. Its display sockets and
configurations live under a temporary `/tmp`. No host display is mounted.
The deliberate timeout, GTK, Xwayland, browser and stress tests below
remain separate local checks.

## Compositor in CI

The default build has no Smithay code, so two more jobs cover it.
**compositor** lints every feature combination people build and runs the
unit tests with `direct-input,nested-fixture`. **nested** runs
[nested-suite.sh](../scripts/nested-suite.sh) against Wadi's own compositor,
once with the engine embedded and once over IPC, each split over two
computers. A headless Sway is the
private parent and Mesa renders in software. The container has no network,
no capabilities and no host display.

CI does not run the VM tests, real hardware, a GPU or the ordinary nested
build that withholds locking. Software timings say nothing about speed.

To repeat a nested job with Docker or rootless Podman, run this from the
repository root. Add `1/2` or `2/2` for one half of the profiles.

```sh
cargo build --release --locked --features nested-fixture,panel --bin wadi-nested --bin wadi-panel
cargo build --release --locked --examples
podman build --target nested --tag wadi-nested:check - < .github/headless.Containerfile
podman run --rm --network=none --cap-drop=ALL --security-opt=no-new-privileges \
    --read-only --tmpfs /tmp:rw,nosuid,nodev \
    -v "$PWD/scripts:/wadi/scripts:ro" -v "$PWD/examples:/wadi/examples:ro" \
    -v "$PWD/target/release:/wadi/target/release:ro" \
    wadi-nested:check sh scripts/nested-suite.sh ipc
```

On Ubuntu 26.04 the direct features need `libpixman-1-dev`, `libgbm-dev`,
`libudev-dev`, `libinput-dev` and `libseat-dev` besides `libxkbcommon-dev`. One unit test also needs
`libwayland-client0` at run time.

## Every check at once

[check.py](../scripts/check.py) builds everything, then runs the unit tests, the
River suite, each nested profile in both engine modes and the VM tests. Each job
has its own container or virtual machine, so eight of each kind run together:

```sh
python3 -B scripts/check.py "$logs/all" --base "$base" --gpu /dev/dri/renderD128
python3 -B scripts/check.py "$logs/some" --only '^(scale|blur)-'
```

It needs the two container images above. Without `--base` it leaves out the VM
tests. While working, run only the affected jobs with `--only`, and everything
once at the end. Linting is separate.

A job that fails runs again alone. This tells a busy computer from a broken
test, but the result stays a failure. A job that hangs is stopped, together with
its container or virtual machine. A failed VM keeps its logs and pictures in
`NAME-failed.d`. Use fewer at once with `--desktops` and `--guests` on a smaller
or slower computer. A VM can take up to 4 GiB of memory.

On the owner's laptop, with 24 threads and 30 GiB, 100 jobs took 201 s instead of
2347 s one after another, with 11 GiB of memory left. Everything passed twice.
The longest VM test takes 130 to 150 s, so more at once gains little. In its quiet
profile with a ceiling of 2 GHz, 6 of 120 jobs failed once. Their checks are
[repaired](status.md#verified-progress) since. On 1 January 2027, with `--desktops 4 --guests 4` in that
profile, 121 of 122 jobs passed in 547 s, and [a key pressed too early](status.md#verified-progress) failed
the other once. Don't use this for measurements of CPU time, since the jobs disturb
each other.

### Waiting in a private session

A check must not guess how long something takes. On a busy computer a pause that was
long enough yesterday is too short today, and two equal pictures in a row can also mean
that an app is slow. So [nested.py](../scripts/nested.py) asks Wadi, which answers in
builds with `nested-fixture`:

- `calm` is true once the window manager has answered, no saved file waits to be
  looked at, every window in sight has drawn its new size and Wadi has shown that. Wait for
  it before a click, a measurement or a comparison of pictures. An app that holds back its
  size on purpose is never calm, so `check_repaint` has `held=True` for it.
- `rest` waits until Wadi has done nothing for 0.3 s. Use it before counting the work
  of an idle session, and for what an app draws by itself, such as a text cursor.
- `packet` returns once Wadi has read the input. What an app asks for afterwards comes
  after it.
- `sync` waits until `test-xdg` has read its commands and everything that Wadi sent it.
- `crash` ends the worker and waits until the next one has taken over.

A pause is right only for showing that something does *not* happen.

## The canvas

[The canvas](../crates/engine/tests/canvas/mod.rs) is a window manager for tests. Windows lie on an endless
plane, and Super+H, J, K and L move the view over it. It knows no workspaces, columns or layers, and uses
only `wadi-engine`. If a change of the engine breaks it, the engine learned something about desktops that
it should not know.

`cargo test -p wadi-engine --test canvas_replay` runs it without a display. To see what the engine
refuses, read the nine wrong decisions at the end of
[canvas_replay.rs](../crates/engine/tests/canvas_replay.rs), change one and run
`cargo test -p wadi-engine --test canvas_replay wrong`.

Builds with `nested-fixture` also run it with real windows, which `--canvas` of
[nested.py](../scripts/nested.py) checks. `WADI_NESTED_CANVAS=1` chooses it instead of what the configuration
says, except for the defaults after two failures. With `WADI_NESTED_CANVAS_TRAP=1`, Super+K makes it fail.

## Decision presentation

Run `cargo test --locked --bin wadi scene::tests` to follow an overlapping
pair with focus below the top node, a hidden window and a fully clipped
slot. Reapplying the same batch and closing a node require zero raises.

The full private suite below counts engine inputs and dirty proposals with
`WADI_TRACE=1`. Two navigation events interrupt motion and require exactly
two proposals across all samples. Three ordinary pointer moves inside one
window, a title update and a smaller client report require none. Each
pointer command includes a client round trip. An unchanged reload gives
River a management boundary even when movement alone leaves Wadi idle.
The restart wire trace checks one focus and raise on a move, zero at the
edge, one on return and zero dimension proposals throughout.

## Private integration session

After `cargo build --release --locked`, run `python3 scripts/headless.py`.
It requires River, Python 3, Foot with colors-dark support, wtype and grim.
Use a machine where creating private Unix sockets is permitted. The test
uses temporary HOME, XDG config and runtime directories, a minimal environment,
a headless wlroots backend, pixman and no Xwayland. It passes the private
display to every client. Never redirect synthetic input to a real session.

The test probes the registry, rejects a second WM, opens three distinct
terminal colors, changes focus using virtual keys and checks the visible
order in a scanline of the compositor's PPM output. Toggling fullscreen or changing focus must restore the neighbors. Closing a window must
remove the correct color. Stopping and replacing Wadi must leave both other
windows alive. A Super+Return launch must close and be reaped. SIGTERM must exit cleanly. Failures print the recent transaction trace. This exercises
live negotiation and sequencing. It does not cover DRM, a physical keyboard,
authentication, mixed-DPI hardware, Xwayland or power consumption.

The script loads [the arrow example](../examples/arrows.lua), checks width
presets in both directions and verifies that two Down presses stop at the
same empty workspace. It moves a terminal there and back, checks directional
focus and transfers across the two monitors, then tests the remapped reload
key. It also loads a temporary Lua module, checks an applied
width and verifies callback failure isolation. It replaces the module with
a named pipe and checks that the failed reload keeps the original shortcut
working. It then rejects an invalid SIGHUP reload. It matches a
terminal's app ID and title against two rules, verifies the composed size
and workspace and checks that reload preserves a manual move. Event observers
record focus and window IDs. A key can focus the live ID, a stale ID has no
effect and a close observer cannot issue a second close. Use
`cargo test config::tests` for path handling, validation and snapshots.
`cargo test --test cli` runs protected loops and memory errors in isolated
processes with a timeout. Other CLI cases check that a full output device
returns an error without panicking. The headless script also runs a missing
executable, checks that launch arguments stay out of action traces and
continues to use the previous bindings.

The binding reload scenario runs Wadi with protocol tracing and an explicit
config in a directory with spaces. It loads a sibling module, removes the
config and checks that the previous key still works after reload, despite a
conflicting shortcut in the default configuration. It verifies
that changing a Lua function with the same shortcuts preserves all River
binding objects. It then adds and removes shortcuts, counts outgoing
requests and checks that reordering callback registrations still selects
the correct functions.

With wlr-randr 0.5, pass `--outputs` to disable a fullscreen display.
The two remaining terminal colors must each cover about half the surviving
display. Reconnect the display with a quarter-turn, 1.5 scale and origin
(−600, −40). Move the previously fullscreen terminal back and check
its color occupies a tile within the new 480 logical pixels of width.
The scanline tolerances allow for terminal cells, borders and fractional
resampling. Checking Wadi's trace alone missed a stale fullscreen
assignment on both River 0.5.1 and 0.5.2. See the [protocol notes](protocols.md).
The pure desktop suite also generates 20,000 transitions including final
output removal and conflicting numbers.

For `--keyboard`, build `test-keyboard` with US XKB data installed.
Holding Super+H first verifies the default single step, then repeats
during an animation until the strip reaches its edge. Holding Super+Minus
must resize several times. Release it or press an unbound key and check
that no more actions arrive. Replacing the binding with a Lua callback
while it is held must cancel repeat and leave the new callback single-shot.
With `--shell`, locking and unlocking while Super+Minus remains down
must also stop the resize until a fresh press.

For pointer tests, build the `test-pointer` and `test-keyboard` examples
and pass `--pointer` to the script. The keyboard needs US XKB data.
River 0.5.2's [Seat.matchPointerBinding](https://github.com/riverwm/river/blob/v0.5.2/river/Seat.zig)
checks a live keyboard for modifiers. The test holds Super across pointer
events and waits for a Wayland round trip on each modifier change. It
checks cumulative motion, resize, release, cancellation on a workspace
change, a plain click after release and closing a client during resize.
With both `--pointer` and `--xdg`, grab a fixed-size client partway through
a scroll, then start a resize during a keyboard move. Compare the last
pre-press placement to pixels after the press. Detach the same window with
only 166 pixels of content visible and check that the first 40-pixel move
starts from its new position inside the output.

For the normal integration suite, build the test clients and run

```sh
cargo build --release --locked --examples
python3 -B scripts/headless.py --outputs --keyboard --pointer --shell --xdg
```

The shell fixture maps an exclusive panel on the default output. Check that
reserving 48 pixels reduces both tiles' available height and that the focus
border disappears while the panel owns the keyboard. After closing the panel
the previous size and border must return. The fixture then uses ext-session-lock
on both headless outputs. Close, launch and stop shortcuts must have no effect
during the lock, including across a reload. Focus and bindings must recover
after unlock. The client uses black buffers with a test-controlled unlock.
It cannot protect a desktop. All fixtures require an explicit private socket.

With `--shell`, the harness also hides one terminal on another workspace,
makes the other fullscreen, locks the private session and kills only the
Wadi process. It starts a replacement while still locked and checks the
Wayland trace across a reload. Binding creation must occur without enabling
bindings or requesting window focus. After unlock, both terminal colors
must fill a half-width tile and navigation must work in both directions.
A subsequent graceful handoff verifies unlock also cleared the
[restart marker](protocols.md#replacing-the-manager).

The xdg-shell fixture creates a 320×240 parent and a 1000×600 dialog on an
empty workspace. The harness compares exact pixel rectangles for centering,
clipping and a client-driven shrink to 380×180 without another size proposal.
The dialog then requests a maximum width of 520 and minimum height of 470.
Check that River displays exactly 520×470 and that clearing both hints
restores 764×428. Only these two proposals should appear in the trace
between setting and clearing the limits. The harness tests both orders of
parent and child destruction. It also checks client
fullscreen requests before the first configure and after mapping, followed
by exit and restoration. With `--xdg` the harness also starts a new manager
with an invalid configuration and stderr connected to Linux's `/dev/full`.
Configuration fallback, reload, close and shutdown must still work when
every diagnostic write fails.

### Deliberately delaying configures

Run `python3 -B scripts/headless.py --late-configure` with the xdg fixture
built. This optional test **intentionally causes River configure timeouts**.
The client continues dispatching events while it delays its reply to two
successive resizes. Wadi must center the old 320×240 buffer at (130, 240)
and then (98, 240). The client [acknowledges only the latest configure](https://wayland.app/protocols/xdg-shell#xdg_surface)
and paints a 493×696 buffer. Reset must produce 621×696. The harness checks
the rendered pixels, exactly one proposal per resize and a normal close.

Timeout counts can exceed the number of requests. River 0.5.2's
[XdgToplevel.configure](https://github.com/riverwm/river/blob/v0.5.2/river/XdgToplevel.zig)
can track the same overdue serial in another transaction. Check the
`propose_dimensions` requests and the client's `ack_configure` events
before attributing a timeout to repeated proposals. This controlled case
doesn't explain every timeout observed under stress.

### Output and motion checks

Combining `--outputs` and `--xdg` tests a client launched after disabling
both outputs. The client must acknowledge its first configure while parked.
Reconnecting an output must restore keyboard focus and display the client
in the expected rectangle.

For motion the harness temporarily enables centered scrolling and reverses
direction before the first transition finishes. It checks for a final settle,
no size proposals during motion and a quiet interval afterwards. Printed
timestamps measure WM render handling. They cannot measure pixel presentation.

### GTK and Xwayland

Build Wadi and the release examples first. Install PyGObject with GTK 3
and Cairo bindings, US XKB data and grim. On Arch Linux these include
`python-gobject`, `gtk3`, `python-cairo` and `xkeyboard-config`. The first
command needs only Wayland. The second also needs Xwayland and a River
build with Xwayland enabled.

```sh
python3 -B scripts/toolkits.py
python3 -B scripts/toolkits.py --xwayland
```

The second command repeats the same test on a fresh X display supplied by
the private River process. A title rule sets the initial width. Super+Minus
resizes the window. Return opens a modal dialog whose parent relationship
triggers another rule. The test checks both rectangles in a capture, types
`a` into the dialog, closes it and types `a` into the parent. Neither close
nor resize shortcuts should reach GTK. The virtual keyboard stays connected
with a fixed US keymap so that both backends interpret the same keycodes.

On River 0.5.2, GTK 3.24.52 and Xwayland 24.1.15 both backends passed
five consecutive runs. The X11 run printed wlroots XCB window errors and
`Failed to get window property` at close. For comparison, run
`python3 -B scripts/toolkits.py --xwayland-control`. GTK destroys its own
windows with no Wadi process or virtual keyboard. The control reproduced
XCB errors for the just-destroyed XIDs, but didn't reproduce the property
read error. Keep the compositor diagnostics visible while investigating.
The test confirms final geometry and input delivery. X11 teardown still
needs investigation.

### Chromium

Build Wadi and its release examples. Install Chromium, grim, US XKB data
and util-linux. This optional Linux test needs unprivileged user and
network namespaces. Run it as a regular user.

```sh
python3 -B scripts/browser.py
```

The script runs Wayland Chromium with a [temporary profile](https://chromium.googlesource.com/chromium/src/+/main/docs/user_data_dir.md)
and two local pages. Only the browser enters an isolated network namespace.
It uses its normal sandbox. The private compositor has no Xwayland.

Return opens a second top-level window. Typing `a` changes its background,
which the test checks in a capture. Super+Q closes it and restores focus
to the first page. Typing `a` there opens a select menu. The test requires
an `xdg_popup.configure` in the browser trace, selects the second option
and checks the resulting page color. Wadi must keep one managed window,
resize it and close it normally. The trace and profile disappear on exit.
This checks Chromium's native picker behavior. Other versions or browsers
can present their menus differently.

## Stress and shutdown diagnostics

```sh
python3 -B scripts/stress.py --cycles 10 --windows 16 --exit-mode close
python3 -B scripts/stress.py --cycles 30 --windows 24 --exit-mode kill
python3 -B scripts/stress.py --cycles 25 --windows 16 --exit-mode mixed
```

Each cycle opens real clients, traverses columns, resizes, stacks, splits,
alternates successful and failed SIGHUP reloads, exercises a retained Lua
binding and checks for zero windows and no focus after removal. The harness
records Foot's Wayland traffic in its private directory, checks for protocol
errors and removes temporary files on exit. A failed run prints the tail of
the relevant traces. Use close for normal close requests, kill for sudden
client loss and mixed for concurrent SIGTERM and SIGKILL.

On River 0.5.2 and Foot 1.28.0, the first two commands completed 160 and
720 client lifecycles respectively, with 100 and 300 reloads. The 24-window
run logged one River configure timeout. River may present imperfect frames
when tracked clients miss its deadline. This remains a load-testing concern.

**Known intermittent failure in mixed mode.** A terminating Foot client can
commit a null buffer, receive an outstanding frame callback and reattach a
buffer before a new configure. River reports xdg_surface error 3. This is
consistent with the [xdg-shell remap rules](https://wayland.app/protocols/xdg-shell#xdg_surface).
The same trace and error were reproduced in a separate headless Sway 1.12
session without Wadi by concurrently terminating ten redrawing Foot clients.
The WM cannot order a client's surface commits. Keep treating the error as
a test failure and recheck with later Foot versions.

The headless scenarios share a single disposable session, deliberately keeping
two client windows across the manager handoff. Run `python3 scripts/headless.py --help`
to see optional fixtures. The default and full paths both request normal
window closes before shutdown. Optional Python maintenance checks use
`ruff check scripts` and `ruff format --check scripts`.

### Comparing clients

Use the small xdg-shell fixture to separate abrupt socket loss from the
shutdown behavior of the terminal. This client paints solid colors and uses
the default SIGTERM disposition. Foot performs additional work on SIGTERM.
Keep the original Foot check when comparing the two.

```sh
cargo build --release --locked --example test-xdg
python3 -B scripts/stress.py --client xdg --cycles 25 --windows 16 --exit-mode mixed
python3 -B scripts/stress.py --client xdg --cycles 10 --windows 16 --exit-mode close
```

With Wadi b4ec247 the fixture completed 400 mixed terminations and 160
normal closes across 350 reloads. The first mixed run logged a River
configure timeout. A repeat checked each child exit status and registered
six open Wadi file descriptors at each cycle boundary. The mixed run's
first and last Wadi PSS samples were 1,712 and 1,736 KiB. Longer tests
are needed to distinguish allocator retention from steady growth.

### Correlating timeouts with client loss

Use `--river-debug` to include River's transaction log on stderr. Logging
changes timing. Keep both runs under the same instrumentation. Check the
saved files for all warnings and errors as well as the counts below.

```sh
(
set -e
for mode in close mixed; do
    python3 -B scripts/stress.py --client xdg --cycles 100 --windows 24 \
        --exit-mode "$mode" --river-debug 2>"target/river-$mode.log"
    awk '
        /debug\(wm\): sent [0-9]+ tracked configure/ { seen++; sent = $3; gone = 0 }
        /debug\(wm\): window .* unmapped/ { gone++ }
        /error\(wm\): timeout occurred/ {
            print "timeout after", sent, "tracked configure(s) and", gone, "unmap(s)"
            total++
        }
        END { if (!seen) exit 1; print total+0, "timeouts" }
    ' "target/river-$mode.log"
done
)
```

River 0.5.2 counts tracked configures at
[management finish](https://github.com/riverwm/river/blob/v0.5.2/river/WindowManager.zig).
A [commit after acknowledgement](https://github.com/riverwm/river/blob/v0.5.2/river/XdgToplevel.zig)
decrements that count. A client can disappear between those points. The
log reports the number of outstanding requests at the start of the wait
and subsequent unmaps. It cannot identify which client owed a commit.

On 2026-12-20 with Wadi 3b3805d and River 0.5.2, each run completed
2,400 xdg client lifecycles and 1,000 reload attempts. Both close and mixed
runs used the same fixture, with River debug logging enabled. In the first
mixed trial a temporary wrapper supplied the debug flag. The repeat used
the checked-in command above.

| Exit mode | Elapsed | Configure timeouts | First → final RSS (KiB) |
|---|---:|---:|---:|
| Sequential close | 103.76 s | 0 | 4,412 → 4,460 |
| Concurrent SIGTERM and SIGKILL | 70.80 s | 5 | 4,404 → 4,448 |
| Concurrent repeat | 68.59 s | 1 | 4,356 → 4,400 |

Each of the six timeouts followed one tracked configure and 16–18 unmaps
during batch shutdown. The sequential run and the concurrent repeat both
held six Wadi file descriptors at all 100 cycle boundaries. The timings
include different shutdown operations, so they are unsuitable for comparing
manager speed. The results are consistent with clients exiting before a
commit. They do not establish the cause of every timeout.
