# How Wadi works

The default Wadi executable runs as a single Wayland client of modern River. One event queue owns
the order in which changes reach the manager. A single mutable `State` applies
them. River keeps compositing even when the manager hands control to another
process. See [protocols](protocols.md) for the contract and version constraints.

The optional [nested host](nested.md#asynchronous-worker) owns its own
Wayland display. Its `src/nested/wm` adapter runs the same policy sources
directly or in one child process. The host validates returned decisions
against a separate live inventory before updating presentation.
The [backend presentation decision](decisions/0005-backend-presentation.md)
describes which guarantees a future direct display host must provide.

## Where to start reading

There are two crates. `wadi-engine` keeps the live windows and displays and
checks every decision. It uses only the standard library and knows no way to
arrange windows. `wadi` holds everything else: a library with scrolling, and
the programs. It needs the engine. The engine cannot need it back, because
Cargo refuses two crates that need each other. Neither library needs a
graphical session or a Lua VM to run. `cargo test -p wadi-engine` builds the
engine alone and runs its own tests, among them [a canvas](testing.md#the-canvas)
that needs nothing else. More of its tests are in the
`tests/` of `wadi`, next to those that need a window manager of ours. Try `cargo test --doc`
to step through a window manager of a few lines and a three-column layout.

| Path | Responsibility |
|---|---|
| [crates/engine/src/lib.rs](../crates/engine/src/lib.rs) and [engine.rs](../crates/engine/src/engine.rs) | Maintain the logical inventory, dispatch events and validate one decision batch |
| [crates/engine/src/geometry.rs](../crates/engine/src/geometry.rs) | Define sizes, rectangles and the slot of a window, and clip its actual content |
| [crates/engine/src/descriptor.rs](../crates/engine/src/descriptor.rs) and [state.rs](../crates/engine/src/state.rs) | Describe the settings and actions of a window manager, and pack its private state into bytes |
| [src/layout.rs](../src/layout.rs) | Order columns and rows, keep selection valid and transfer tiles |
| [src/layout/geometry.rs](../src/layout/geometry.rs) | Resolve column and row sizes, scroll the strip and produce slots |
| [src/layout/motion.rs](../src/layout/motion.rs) | Sample and interrupt position changes using explicit timestamps |
| [src/desktop.rs](../src/desktop.rs) and [space.rs](../src/desktop/space.rs) | Own output-local workspaces, floating windows and focus policy |
| [src/desktop/output.rs](../src/desktop/output.rs) | Choose a neighboring screen from current logical rectangles and transfer focus, a window or a workspace |
| [src/active.rs](../src/active.rs) | Route semantic input to one scrolling, Rust floating or Lua policy and coordinate replacement |
| [src/main.rs](../src/main.rs) | Parse CLI options and report failures |
| [src/input.rs](../src/input.rs) | Define typed actions, XKB key descriptions and default shortcuts |
| [src/config](../src/config/) | Load files, run Lua, validate settings, compile rules and dispatch observers |
| [src/river/protocol.rs](../src/river/protocol.rs) and [dispatch.rs](../src/river/dispatch.rs) | Generate bindings from [XML](../protocols/) and collect server events |
| [src/river/mod.rs](../src/river/mod.rs) | Coordinate management, rendering, timing and teardown |
| [actions.rs](../src/river/actions.rs), [seat.rs](../src/river/seat.rs) and [pointer.rs](../src/river/pointer.rs) | Execute commands, synchronize bindings and control pointer operations |
| [src/river/scene.rs](../src/river/scene.rs) | Apply validated targets and compare bottom-to-top order with the last submission |
| [src/river/window.rs](../src/river/window.rs) | Compare proposals and frames with requests already sent for each window |
| [src/river/runtime.rs](../src/river/runtime.rs) | Poll Wayland and signals, launch programs, reap children and reload configuration |

[tests](../tests/) exercise both libraries and the CLI. [scripts](../scripts/)
contains the private compositor harness and dev-only Wayland clients.
[benches](../benches/) measures layout without those processes.

## Who owns what

| Question | Source of truth |
|---|---|
| Which objects and client sizes has River announced? | `State.windows`, `outputs` and `seats` hold proxies and observations. A window's `actual` comes from the dimensions event. The engine inventory stores content bounds and live logical IDs. |
| Where should the window belong? | The active policy owns grouping. Scrolling uses one `Desktop` with workspaces and layers. The floating examples use an ordered set of windows without workspaces. |
| Which window can receive keys? | Each seat remembers its focus request. Layer focus and session lock can interrupt it. Seats currently share the desktop selection. |
| Which size and position does the layout want? | The engine accepts one target per ID. A window caches its placed `slot` for presentation. Explicit hiding clears it. |
| What should be visible now? | `Motion` samples the target at render time. `Slot::frame` reconciles that sample with actual client content and the output. |
| What has already been requested? | Each adapter window caches its last proposal, visibility, border and frame. The frame cache proves only that Wadi queued requests. River owns physical presentation. |

Window identity is independent of a reusable Wayland object ID. The
wayland-client child factory runs before event dispatch, so it assigns a
monotonic `WindowId` with a relaxed atomic counter. The event loop owns all
later mutations. Output IDs come from a counter in `State`. Stale window IDs
cannot select a new occupant of an old wire ID. A closed window loses its
node and proxy, and any pending placement, action or drag must find a live
target before proceeding.

A logical screen owns one selected workspace and a sorted map of nonempty
inactive workspaces. Each has a tiled strip, floating order, focused layer
and scroll position. See [layout](layout.md) for sizing and focus rules and
[decision 2](decisions/0002-workspaces.md) for transfers and unplug behavior.

## Follow a key press

Open three half-width tiles. With the third focused, press Super+H.

```text
XKB pressed → look up Key in the active Config → queue Navigate(Left)
manage_start
  place new windows using their first metadata batch
  apply ordered actions and pointer operations
  install a validated replacement configuration if one is pending
  finish one policy batch, validate targets, synchronize focus and bindings
  apply targets, propose changed sizes and submit stacking changes
  queue manage_finish
River configures clients as needed and reports actual dimensions
render_start
  sample motion, clip and submit changed positions, borders and visibility
  queue render_finish
flush → run pending observers and deferred work → block for more events
```

Both phases have their own finish even when every calculation can be skipped.
River can send a render before the first manage or send several renders
after one manage. A dirty engine needs a new decision. Adapter `refresh`
handles fullscreen and motion settings. `redraw` invalidates presentation
alone, for example after a client resizes. A title-only update usually needs
neither. A panel taking keyboard focus can change the border without changing
the selected tile. A close action must still match the last keyboard target.

A focus move within the visible pair keeps the offset. Moving again reveals
the next column to the left. If all three tiles retain their sizes, Wadi can
change visibility and positions without making new size proposals. See
[decision 3](decisions/0003-presentation.md) for the optional motion path.

## Presenting decisions

A complete decision in live ID order can exchange its buffer with the
accepted targets after validation. Partial and reordered batches first
merge into scratch storage. Both paths check the same geometry, focus and
stack invariants. No new decision is needed to sample a frame.

The adapter applies every target, including hidden IDs. A placed slot may
still have no visible intersection. Its proposed size survives clipping
and its motion can bring it back into view. A client size report updates
`actual` and can invalidate the frame without changing the desired slot.
For an interrupted drag, sample the previous motion at the last submitted
frame time so the grab starts where the window was drawn.

The scene caches submitted order separately from keyboard focus. Keep the
longest bottom prefix whose IDs are still in relative order, then raise
the remaining nodes in order. With no known order, raising all except the
bottom node suffices. Removing nodes alone preserves survivor order.
The adapter never sends a raise for an ID absent from the accepted stack.

## Lua and the event loop

The [configuration API](configuration.md) compiles direct bindings, placement
rules and options to Rust data. Configuration with only native actions can
release the VM. A Lua key callback runs during management and produces a
bounded sequence of actions. Failure discards that sequence. No script runs
inside native layout or animation sampling. An explicitly selected
[Lua policy](#lua-policy-adapter) can compute targets during management.
Observers receive metadata snapshots after a successful flush and cannot enqueue commands. They can remember
state for the next key callback.

SIGHUP and the reload shortcut request a fresh configuration after the
current responses are flushed. A valid candidate requests a management
sequence. Commands already queued run with their original VM before the
swap. Bindings are keyed by shortcut, so changing a callback can reuse a
River binding object. A failed load preserves the live settings and script.

The [runtime decision](decisions/0001-event-loop.md) describes why a single
blocking loop is sufficient and where synchronous work still carries risk.
Use `WADI_TRACE=1` to follow transactions or `WADI_TRACE=timing` to measure
two intervals per bound key batch. See [performance](performance.md).

## Dependencies and maintenance

[wayland-client](https://docs.rs/wayland-client/) supplies registry helpers,
object lifetimes and event queues. [wayland-scanner](https://docs.rs/wayland-scanner/)
and wayland-backend generate bindings for the pinned MIT XML at build time.
Using the Rust backend avoids a system libwayland-client dependency.
[libxkbcommon](https://xkbcommon.org/) handles keysym names.
[mlua](https://docs.rs/mlua/) provides memory limits and instruction hooks.
Vendoring Lua 5.5 gives predictable semantics and adds a C build step. Lua
updates and advisory checks are part of maintaining Wadi.

`wadi-panel` alone uses skrifa and zeno, to read fonts and draw letters.
`wadi-helper` alone uses libdbus, through the dbus crate, see
[sleep and D-Bus](locking.md#sleep-and-d-bus).
Keep these dependencies at the binary boundary. `wadi-engine` has none,
so `cargo tree -p wadi-engine` prints one line.
Review lockfile changes and licenses before distribution. A license for
Wadi itself has yet to be selected.

## Live facts and decisions

[Inventory](../crates/engine/src/lib.rs) consumes changes in order. Allocate increasing
IDs per kind, independent of reusable wire numbers. Open appends a hidden
placeholder on top, close retires it immediately (even in the same batch),
and output loss or a changed work area parks affected targets. Parent
references are weak. Resolve them against live windows. A rejected decision
cannot resurrect retired objects.

Publish at most one target per live ID, even if a policy groups that window
several ways. New windows need an explicit target. Omitting an existing
target or the entire stacking list keeps its lifecycle-adjusted value.
Supply active output and focus each time. A replacement stack must list
every live ID once, bottom first. Focus requires a focusable, intersecting
placement on the active output. Seats and locks can still veto it.
Hints are preferences. Overlap and offscreen slots are legal. Hidden windows
have no slot. The validator checks the merged result in reusable storage
bounded by peak inventory before committing any edit.

Try `cargo test --locked --test decisions`. A valid hide followed by a bad
last entry must leave the first window placed. A real close before that
same rejection must still remove it.

## Scrolling commands

[Desktop::command](../src/desktop/actions.rs) interprets sizing, transfers,
stacking and layer commands. Its caller supplies current output facts and
hints. A clean target can answer a geometry query. After any edit the
desktop resolves the selected slot locally before the next relative edit.
Only the final arrangement reaches the host. A false result at an edge lets
the host stop repeat. Run `cargo test --locked --test desktop ordered_edits`
to follow a 400 px column through two widen steps and a preset wrap.

[Desktop drag operations](../src/desktop/drag.rs) choose whether to detach
a tile, preserve the grab origin and apply cumulative deltas. River supplies
the last submitted sample and translates resize edges. Only the adapter
knows whether a seat is alive, input is locked, a panel owns the keyboard
or a close still belongs to the previous keyboard target. It controls
pointer operations on the wire, fullscreen negotiation, repeat deadlines,
callbacks, launches, reload and shutdown.

## Dispatching a policy batch

The [Engine example](../crates/engine/src/engine.rs) is a complete window
manager and runs under `cargo test --doc`. Supply any type with the `Wm` trait
and its settings. The first dispatch initializes it from live facts. Use
`dispatch` for an ordered batch or `push` per event followed by `finish` at
the management boundary. Identical reports are filtered. `update` gets each
event together with `Now`, the facts after it. Changes coalesce into one
`decide`, which fills a `Decision`. Once it passes every check the engine keeps
it as `Accepted`. Read `accepted()` directly on redraw.
An explicit `hide_rest` covers every omitted ID, including new windows.
Raising the validated focus preserves the order of all other nodes.

Common navigation and focus carry no scrolling assumptions. [Scrolling](../src/desktop/scrolling.rs)
uses its own commands and settings. A failed `update`, `decide` or validation
quarantines that policy. Lifecycle input still updates the inventory.
`into_inventory` and `from_inventory` provide a fresh start from facts,
without preserving private groups. [Recovery](configuration.md#native-recovery) uses this boundary.
`save` and `restore` carry private state to a fresh policy in a new process.
See [decision 9](decisions/0009-restoring-a-wm.md).
Run `cargo test --locked --test engine` to see 100 redraws and 100
unchanged output reports add zero updates or decisions.

## Local policy definitions

[Definition](../crates/engine/src/descriptor.rs) validates schema version 1 and a
stable lowercase ASCII ID beginning with a letter. Later characters may
also be digits and underscores. Use `lookup` on a local list of schemas.
It rejects duplicate IDs. No constructor, display or VM runs at lookup.
Descriptions, ranges, choices, nested groups and defaults are available
from the same immutable schema. Child fields supply group defaults.
The host owns identity, appearance and the effective border extent.

[Scrolling](../src/desktop/descriptor.rs) supplies the named commands used
to register direct Lua bindings. The loader translates legacy pixel and
ratio width aliases into a single size. Ratios use integer thousandths.
Argument-taking calls such as `workspace(n)` still construct typed commands
in their existing Lua adapters. The catalog lists the directly bindable
commands. Navigation is common. Stack, split and width cycling belong to
scrolling. Resolve names when preparing bindings. Omit unsupported
inherited defaults and reject unsupported explicit requests.
`cargo test --locked --test descriptors` drops the catalog before dispatching
a native command. The engine receives only its typed value.

## Atomic replacement

[Candidate](../crates/engine/src/engine.rs) pairs typed settings with the complete
host configuration or binding map. The host prepares these independently
of live state. The [local development host](../examples/local/mod.rs)
checks the catalog, settings and effective bindings first. Duplicate key
requests fail. Unsupported inherited actions drop out before installation.

At the management boundary Wadi finishes the old batch, including queued
commands and callbacks, under its original settings. A failed active batch
takes the recovery path. A dirty or failed engine cannot accept a candidate.
Once clean, the host uses the latest inventory, including all arrivals and
retirements since preparation.

- With identical settings, `apply` replaces only the host bundle. It skips
  cloning, initialization and layout.
- With changed settings, `apply` copies the current private state, live facts
  and accepted decisions. It requires a clone with independent mutable
  state. The copy computes and validates a new decision. Workspaces,
  offsets and remembered positions survive. This temporarily costs memory
  proportional to the live inventory and private state on settings edits.
- For a different policy, `switch` starts from a fresh instance and hidden
  placeholders. It offers the previous eligible focus before the first
  decision. Historical groups, stacking and geometry may reset. A missing
  initial target needs an explicit hide or `hide_rest`.

The commit point is the assignment of the validated engine and host
bundle on the single event-loop thread. No events, callbacks or protocol
requests intervene. On rejection the working instance, decisions, settings
and keys survive. Direct `Engine::configure` is for active-policy input
only. Use a candidate for rejectable edits. Only the final scene reaches
River. Old observer snapshots retain their Lua owner through the next
successful flush and follow the existing lock and shutdown restrictions.
The native recovery binding remains seat-owned across replacements.

Run `cargo test --locked --test replacement`. At the same requested x=12,
changing snap distance from 12 to 0 moves the displayed edge from 0 to 12.
Rebinding a key alone leaves the target buffer untouched. Switching back to
scrolling retains the current clients and focus. The River host uses these
same candidate operations for both built-in Rust policies. A tagged engine
owns the current live inventory and dispatches only to the active variant.
Lua registers factory identity during configuration evaluation and resolves
direct actions before installation. Native policy dispatch takes typed events,
and a native-only configuration can release Lua.

## Lua policy adapter

R13 loads a local policy source through the configuration file reader, then
checks its descriptor with the same version 1 schema validator used by Rust
policies. A policy owns a separate Lua VM with a 16 MiB memory cap and
roughly 100,000 Lua instructions per callback. The VM does not expose
configuration helpers, module loading, filesystem access, process launching
or Wayland handles. Local policy source is trusted. The limits
help Wadi recover from accidental loops and excessive allocation. Native
library calls can still block the event loop.

The adapter converts each engine event and view into fresh Lua tables. IDs are
canonical decimal strings to avoid Lua number precision loss. Wadi formats
each ID into at most 20 stack bytes before Lua interns it. Fresh snapshots
still incur [measurable allocation and conversion costs](performance.md#steady-allocation-estimates). Results must
have the expected fields, dense bounded arrays and integer geometry. The
existing engine validates live IDs, uniqueness, focus, output geometry and
stacking before swapping accepted decisions. `update` can request a new decision
and update the selected ID. `finish` invokes `propose` once after a dirty batch
and skips it when the accepted targets remain current. Ordinary rendering
does not call the policy.

Lua keeps some names that Rust no longer uses. A plugin written for an older
Wadi still runs, and errors read as before.

| Lua and messages | Rust |
|---|---|
| `propose` | `Wm::decide` |
| `view` | `Now` |
| `workspaces` of a result | `Decision::group` |
| `floating` of a target | `Slot::raised` |

On explicit reload, Wadi re-reads local configuration modules and prepares
a candidate VM. It retains the active policy source (up to 1 MiB) for
exact comparison. The path, descriptor including action order, and presence
of a state table must also agree. With identical settings, `apply_with`
swaps only the host bundle. On a settings change it can copy a bounded
flat state table using raw access, initialize the candidate and validate
its decision against the latest inventory. No running Lua callback executes
to produce that copy. Policies without transferable state use `switch`
on settings edits. Changed policy code always uses `switch`. Loading,
copy, initialization and `propose` failures leave the old VM installed.

Errors from an active callback quarantine that policy, after which the
host rebuilds native scrolling from the full live inventory. Native-only
configuration still releases its configuration VM when it has no callbacks or
observers. See the [callback contract](configuration.md#lua-authored-policies).
