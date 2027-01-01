# Testing Wadi

Run [the CI commands](../CONTRIBUTING.md) first. The pure layout suite
includes reproducible generated operation sequences. Its seed and failing
step can be used to shrink a failure. It covers 32 seeds of 1000 transitions,
changing dimensions and settings between steps.

## One answer per shortcut

```sh
cargo test --locked --features nested-fixture --bin wadi-nested every_window_manager
```

This moves the focus four times in scrolling, the Rust floating policy and the Lua one. Each
step costs one update and one decision and gives the expected places, focus and order. 256
frames afterwards cost neither, and call no Lua.

## Lua policy boundary

Run the following replay without a display.

```sh
cargo test --locked --lib policy_entries_on_redraw_and_navigation -- --nocapture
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

Run `cargo test --locked --features nested --bin wadi-nested active::tests` for ordered event
comparisons, malformed proposals and isolated faults. Each throwing,
looping or memory-exhausting child has a five-second timeout.

### Floating parity and reload

```sh
cargo test --locked --lib config::policy::tests::floating
cargo test --locked --features nested --bin wadi-nested settings_trial_cannot_mutate_running_lua_state
cargo test --locked --test cli policy_selection_validates_evaluated_config
```

The [fixture](floating.md#three-window-fixture) runs through both engines
in one test. It compares live IDs,
focus, active output, stacking, visibility and slot fields at each step
and checks expected geometry. Both engines reuse their target buffers for
20 redraws. Arbitrary pixel moves in threshold and tie cases use the same
drag samples and deltas on both sides. The declared horizontal actions
also run in a deterministic 256-step sequence. The CLI matrix runs each
setting and action case against both IDs.

`tests/recovery.rs` injects duplicate and stale IDs, broken geometry and explicit failure,
then opens a client, closes another and disconnects the output while the policy is failed.
A new policy gets each survivor exactly once from the engine, and each can have the focus.
These replays do not establish how a physical unplug races a real client exit.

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

These are the interactions that [policy extraction](decisions/0004-scrolling-contract.md) must not
change. The last column names the profile of [nested.py](../scripts/nested.py) that shows them with
real windows, next to the unit tests.

| Interaction | Observable result | Profile |
|---|---|---|
| Super+H twice from tile 3 with defaults | Focus moves to 2 without scrolling. Focusing 1 reveals the left pair | `--input` |
| Stack, split and cycle widths | Focus follows the row. Presets step from the current size and wrap | `--scripts` |
| Set width and widen twice in one callback | The app hears only of the final size | `--scripts` |
| Yield focus to a panel | A panel with the keyboard gets the keys, and the window gets the focus back | `--panels` |
| Drag a tile, release or lose it | It floats, follows cumulative motion and stops on release or cancellation | `--input`, `--outputs` |
| Grab a moving window, or one half outside the screen | It stays where it was drawn, and the first pixel of movement counts | `--scripts` |
| Super+Q, or focus left then close in one callback | An ordinary close removes the intended window. Changing focus first closes none | `--input`, `--scripts` |
| Move a window or workspace | Selection follows the transfer | `--scripts`, `--workspaces` |
| Lose the active output or the last one | Displaced tiles return, and apps survive a time without outputs | `--outputs` |
| Open and resize a dialog | Parent focus returns on close. Hints bound floats | `--xdg`, `--gtk` |
| Reload existing Lua or reject a bad edit | Direct bindings and rules work. A failed reload keeps the old callbacks usable | `--scripts`, `--autoreload` |

### Follow a change through the code

The host sends new windows, actions and drags to the engine in order, see
[manager.rs](../src/nested/manager.rs). Accepted decisions drive focus, slots and stacking.
It then proposes changed sizes, and fits what each app really drew into its slot. An app that
resizes itself can need only this last step.

- Super+H maps to `Navigate(Left)`. The selected layer interprets it.
  Try `cargo test --locked --test layout two_half_widths` and inspect the
  [positions](../tests/layout.rs) after each move. The first move changes
  selection while both columns already fit. Only the second shifts the view.
- In the profile `--scripts`, Super+M sets 400 px against a 500 px default. Each
  `widen` reads the geometry left by the previous edit. Two 64 px steps
  bring the width to 528 px. Subtracting both borders gives a single
  524 px content proposal.
- A pointer grab starts from the last picture on the screen. A move detaches the tile. Deltas use its fitted rectangle as
  their origin, so the first motion still counts after clamping.
- Close checks the last keyboard target against the current selection.
  Only the later `closed` event removes the window and lets the desktop
  restore focus and rearrange survivors.
- Output removal calls `Desktop::disconnect` before management. Whole
  workspaces migrate or park.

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
records the accepted bottom-to-top order. At 48 ms, tile 2 rises above 3 even though target
IDs remain 1, 2, 3. The replay cannot verify physical presentation.

## Compositor in CI

The default build has no Smithay code, so two more jobs cover it. The
[container](../.github/headless.Containerfile) supplies Sway, Foot, GTK 3 and test tools from Fedora 45.
Its base is pinned by digest, but packages can change, so compare the versions in the build log when a
failure appears from nowhere.

**compositor** lints every feature combination people build and runs the
unit tests with `direct-input,nested-fixture`. **nested** runs
[nested-suite.sh](../scripts/nested-suite.sh) against Wadi's own compositor,
once with the engine embedded and once over IPC, each split over two
computers. A headless Sway is the
private parent and Mesa renders in software. The container has no network,
no capabilities and no host display.

CI does not run the VM tests, [Chromium](#gtk-and-chromium), real hardware, a GPU or the ordinary nested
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
    -v "$PWD/share:/wadi/share:ro" -v "$PWD/target/release:/wadi/target/release:ro" \
    wadi-nested:check sh scripts/nested-suite.sh ipc
```

On Ubuntu 26.04 the direct features need `libpixman-1-dev`, `libgbm-dev`,
`libudev-dev`, `libinput-dev` and `libseat-dev` besides `libxkbcommon-dev`. One unit test also needs
`libwayland-client0` at run time.

## Every check at once

[check.py](../scripts/check.py) builds everything, then runs the unit tests,
each nested profile and [Chromium](#gtk-and-chromium) in both engine modes, and the VM tests. Each job
has its own container or virtual machine, so eight of each kind run together:

```sh
python3 -B scripts/check.py "$logs/all" --base "$base" --gpu /dev/dri/renderD128
python3 -B scripts/check.py "$logs/some" --only '^(scale|blur)-'
```

It needs two container images. Build `wadi-nested:check` as above, and `wadi-chromium:check` the same way
with `--target chromium`. Without `--base` it leaves out the VM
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

## GTK and Chromium

The profile `--gtk` opens a [GTK 3 app](../scripts/gtk_app.py), once over Wayland and once as an X11 app.
A rule for its title sets the width, and another one the size of its modal dialog. The test compares both
rectangles in a picture, resizes the window, types into the dialog, closes it and types into the parent.
GTK must get only these keys and never a shortcut.

The profile `--chromium` opens two local pages in Chromium without a network. Return opens a second window,
which gets the keyboard, and Super+Q returns to the first. There `a` opens a select menu. It has to be an
`xdg_popup` and never a window of its own. Chromium's own sandbox is off, since the container gives it no
rights for that. Other browsers can show their menus differently. The image is large, so this check runs
only with `check.py`, or by itself:

```sh
podman build --target chromium --tag wadi-chromium:check - < .github/headless.Containerfile
python3 -B scripts/check.py "$logs/browser" --only '^(gtk|chromium)-'
```

## Many apps at once

The profile `--crowd` opens 24 apps at once, presses 185 shortcuts and ends all of them together with
SIGTERM and SIGKILL while the configuration reloads, once with a broken file. Nothing of them may stay
in Wadi, and the next app opens as usual. It does this three times.

## River

Until 1 January 2027 Wadi also ran as a client of River, with a test suite of its own. The local tag
`river-final` is the last version with both. `git show river-final:docs/testing.md` describes that suite
and its results. Reports in this folder that name River are from that time.
