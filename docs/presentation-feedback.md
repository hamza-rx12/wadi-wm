# P13 · Can the nested host confirm a lock?

**Defer ordinary nested locking.** [P14](decisions/0005-backend-presentation.md) revises the hardware prerequisites. Keep the ordinary lock manager
unadvertised. P10 removed the redraw heuristic. P13 checked both the
actual requests and the supported client APIs. No lock behavior changed.

## What the private parent saw

On the P12 runtime (`8466d85`), each of four ordinary release runs
mapped a colored Foot window, checked its pixels on the private parent
and verified that the inner registry omitted the session lock manager.
Both IPC and embedded modes ran under headless Sway with Pixman and
again with GLES2 requested on the render-only node. This checks protocol
traffic. See [P12](sustained.md) for separate GL identity measurements.

Each trace showed the same sequence on the outer xdg window.

| Observed | Meaning |
|---|---|
| Parent advertised `wp_presentation` v2 | The client could negotiate the protocol. The installed XML also describes v3. |
| Mesa bound v1 and received `clock_id` | The connection learned which clock timestamps would use. |
| 5 buffer attachments, 6 commits, 10 frame requests | Both Winit and Mesa requested pacing callbacks. Counts can vary with scheduling. |
| 0 `wp_presentation.feedback` requests | No per-commit presentation result was requested. |

### Reproduce

Use the [private test dependencies](testing.md) and [P03 render node](renderer-isolation.md).
The trace option sets client debugging only for the host in a disposable
environment. No inherited display, physical output or user session is used.
The host also writes diagnostics to stderr. Keep the logs private.

```sh
set -e
cargo build --locked --release --features nested --bin wadi-nested
logs=$(mktemp -d)
for parent in pixman gles2; do
  for mode in ipc embedded; do
    log="$logs/$parent-$mode"
    timeout 35s python3 -B scripts/nested.py --mode "$mode" \
      --presentation-trace "$parent" 2>"$log"
    grep -E 'wp_presentation|get_xdg_surface|wl_surface[#@][0-9]+\.(attach|frame|commit)' "$log"
  done
done
```

Find the surface ID passed to `get_xdg_surface` in each log. Follow that
ID through attachment and commit. Look for a feedback request naming
the same surface before commit. A registry announcement, clock event
or callback completion alone cannot identify the displayed buffer.

## Where the evidence ends

Checked the installed Wayland 1.26.0 core XML, wayland-protocols 1.50
and Cargo.lock sources. The [session lock protocol](https://wayland.app/protocols/ext-session-lock-v1)
requires a locked image presented on every output with sensitive content
hidden before confirmation. The [presentation protocol](https://wayland.app/protocols/presentation-time)
associates feedback with a surface commit. A request resolves once,
with presentation or discard. The optional `sync_output` identifies one
synchronization output. Multiple bindings can report the same output.
It cannot enumerate every region actually visible to a user.

1. In `src/nested/render.rs` the lock path clears the entire target,
   composites accepted covers, finishes rendering and calls
   `backend.submit`. A successful return records a submission. Inner
   frame callbacks pace clients. Only the isolated fixture can associate
   a submission ticket with its external black-frame check.
2. Smithay 0.7.1 `src/backend/winit/mod.rs:326–351` calls
   `pre_present_notify` and swaps the EGL surface. Winit 0.30.13
   `src/platform_impl/linux/wayland/window/state.rs:252–258` requests
   `wl_surface.frame`. This signals when more rendering is appropriate.
   Neither operation returns a presentation receipt to Wadi.
3. [Winit's Wayland extension](https://docs.rs/winit/0.30.13/winit/platform/wayland/trait.WindowExtWayland.html)
   exposes a raw xdg toplevel. Its raw window handle also contains a
   surface pointer (`window/mod.rs:680–685`). Neither provides a safe
   typed surface and connection for feedback. Importing foreign handles
   requires unsafe calls in wayland-backend 0.3.17
   (`src/sys/mod.rs:57,102`), forbidden by Wadi. Smithay’s server-side
   presentation global would serve inner clients. A separate connection
   cannot submit requests for Winit's surface.

## Options and acceptance conditions

Retain the current backend for nested testing. A supported Winit API
that returns commit-specific outcomes could preserve the current event
loop. A Winit fork would add ongoing integration and upgrade work.
Owning the Wayland client connection and surface directly would also
require taking over window configuration, input, scaling, EGL lifecycle
and event dispatch. Either change needs review. Neither alone proves
coverage when the outer window is hidden, spans displays or shares a
framebuffer across virtual heads. A direct backend would need its own
completion and coverage evidence. H01 remains separately gated.

Any future candidate must meet all of the following conditions.

- Before submission, associate feedback with the exact pending opaque
  commit on the same surface and connection. Serialize intervening commits.
  Dispatch replies on the host loop. Tie each result to the acquisition,
  surface lifetime, commit and current output configuration.
- A delayed result leaves acquisition pending. Discard, failed swap,
  supersession, stale owner or changed topology invalidates the affected
  evidence. Recompute coverage after removal, addition or reconfiguration.
  Never treat an empty set of heads as successful proof.
- A missing capability calls for declining unsupported acquisition.
  Bound pending work and handle failure without granting on timeout.
  Once acquired, retain opaque fallback and isolated input on locker
  loss, worker failure or output change. Do not expose the normal scene.
- Confirm only after current positive evidence covers all required heads.
  Neither the private screenshot nor a clock event can substitute.
  Re-run [lock and cover tests](nested.md#private-session-lock) in both
  modes and require real backend completion tests before enabling support.
