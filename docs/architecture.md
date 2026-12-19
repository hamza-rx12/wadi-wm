# Architecture

Use one Cargo package with a pure Rust library and a binary. A library lets
tests and simulations drive the same policy without constructing protocol
objects. Split crates only if dependencies or consumers justify it.

- **Transport** in src/river owns the connection-facing state. One event queue
  dispatches server-created objects, stores proxies, observations (including
  actual dimensions), and the last requests per object. Use wayland-client
  object identity at this boundary and assign private monotonic window IDs
  for policy. Never let a stale action acquire a replacement window.
- **Policy** owns placement membership and focus. A workspace owns its
  ordered columns, rows, preferred sizes and horizontal offset. Start with
  one shared keyboard selection across seats. Separate workspaces per output
  once the single-view path is tested. Keep windows while outputs are absent.
- **Layout** takes a logical work area and validated options, and yields
  target slots. Changes to focus reveal the selected column. Render reconciles
  the actual content with the slot independently. Future animations interpolate
  presentation only. Keep last sent values separate from observed values.
- **Input** converts bindings and interactions to ordered actions. Apply only
  to live targets at a transaction boundary. Rust handles built-ins directly.
  Lua builds typed settings and actions at load time. A replacement must be
  complete before changing bindings. No free-running script per frame.
- **Runtime** dispatches pending events, flushes and blocks. Add file descriptor
  multiplexing when signals, child reaping or active deadlines require it.
  Keep expensive work away from the period River waits for a finish.

## Dependencies considered

[wayland-client](https://docs.rs/wayland-client/) supplies queues, registry
helpers and proxy lifetimes. [wayland-scanner](https://docs.rs/wayland-scanner/)
and wayland-backend generate typed bindings from pinned MIT XML at build
time. This avoids writing a wire codec and requiring River headers in CI.
Keep generated code out of policy. The Rust backend avoids a client library
FFI requirement. Track the 0.31 client family together through Cargo.lock.

[calloop](https://docs.rs/calloop/) is a good fit for many dynamic sources,
at the cost of another dispatch layer. Start with the queue and evaluate
a small poll set for a fixed number of descriptors. [mlua](https://docs.rs/mlua/)
offers safe Lua integration, hooks and memory limits. Vendoring the interpreter
costs C compilation and makes security updates our responsibility but gives
consistent semantics across distros. Avoid async and serialization features
until needed. Review the resolved tree and advisories when upgrading. No
project license has been selected by the owner.

The runtime now waits on exactly two descriptors using rustix poll and
signal-hook's self-pipe. This avoids blocking signals in launched programs.
SIGCHLD prompts nonblocking waits on tracked children. SIGINT and SIGTERM
request a manager handoff. Launch requests are executed after flushing the
manage response, with an argument vector and no implicit shell. rustix was
already in the Wayland tree. signal-hook adds its small registry dependency
and avoids writing unsafe signal handlers.

## Workspace ownership

The desktop owns an ordered set of logical screens. Each screen has one
current numbered workspace and a sorted map of nonempty inactive ones.
Switching swaps whole workspaces, preserving column order, row focus and
offset. Window transfers follow the moved window and insert it as a fresh
column. A whole-workspace transfer preserves the layout. If its number is
taken, choose the lowest free positive number. Cycling populated workspaces
keeps transferred numbers above nine accessible. An empty inactive workspace
requires no storage.

On unplug, transfer all nonempty workspaces to a surviving screen, preserving
focus on the removed screen's current workspace if it was active. On final
unplug, retain one screen without a logical output until the next connection.
Window closures continue to apply there. Replugging does not attempt to
recognize physical monitors. River logical output identities can change.

## Position animation

Layout and presentation have independent change flags. Changes to layout
invalidate presentation. New client dimensions or keyboard focus can change
presentation alone. A render sequence with neither change still receives
render_finish, without visiting each window. The xdg-shell fixture compares
a title-only update with a client-driven resize.

The layout target remains authoritative. Motion stores a starting slot,
a monotonic timestamp and settings. Render samples the current position
using elapsed time, including on render-only sequences. An interruption
samples the old trajectory at the new start time. The same frame calculation
handles partial clipping at every position. The compositor still controls
presentation.

Only a render with unfinished motion arms a deadline, about 16.67 ms later.
An incoming manage sequence consumes that deadline. If the deadline expires
first, request manage_dirty once and wait for River to respond. There is no
catch-up loop. This is a scheduling target independent of monitor refresh.
Resizing is client-dependent and stays outside this interpolation path.
