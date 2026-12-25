# River feasibility and protocol notes

## Target and evidence

The starting tree was a Rust 2024 hello-world binary, with no commits,
dependencies, tests or remote. The development host runs River 0.5.2. This was
the latest tagged release on [Codeberg](https://codeberg.org/river/river/tags)
and the GitHub mirror when checked on 2026-12-20. The stable protocol
XML in `/usr/share/river-protocols/stable` matched the
[0.5.2 source](https://github.com/riverwm/river/tree/v0.5.2/protocol) byte for
byte. A two-output headless registry advertised management v6, XKB bindings v3
and layer shell v1. The online reference can lag a release. Use interface
versions at runtime, independent of River's package version.

[River](https://github.com/riverwm/river) split policy into a separate process
in 0.4. [river-classic](https://codeberg.org/river/river-classic) continues
the older integrated tiler. Its riverctl and external layout generators
cannot provide this contract. Modern River makes a scrolling WM feasible
without building a compositor. Only one WM may be active. Discovery alone
doesn't guarantee control. Wadi treats `unavailable` as a startup failure.
For a deliberate handoff it requests `stop`, waits for `finished` and destroys
its objects. It never requests `exit_session` (v4), which disconnects **all**
clients.

| Global | Wadi binds | If missing or too old |
|---|---|---|
| [river_window_manager_v1](../protocols/river-window-management-v1.xml) | v3–6 | Refuse startup because content clipping requires v3 |
| [river_xkb_bindings_v1](../protocols/river-xkb-bindings-v1.xml) | v1–3 | Warn and continue without keyboard shortcuts |
| [river_layer_shell_v1](../protocols/river-layer-shell-v1.xml) | v1 | Warn and use the full output rectangle |

Newer advertisements are capped at the highest version compiled into
Wadi. `--probe` lists advertised River versions without binding the manager.
Only v6 management with v3 XKB and v1 layer shell has been tested live,
on River 0.5.1 in a Fedora 45 container and 0.5.2 on the development host.

## The two transactions

Read the [protocol](https://isaacfreund.com/docs/wayland/river-window-management-v1/),
[design rationale](https://isaacfreund.com/blog/river-window-management/) and
[WindowManager.zig](https://github.com/riverwm/river/blob/v0.5.2/river/WindowManager.zig).

```text
River → objects, changes, input → manage_start
Wadi  → focus, bindings, proposals, fullscreen, order → manage_finish
River → configure clients, wait, send available dimensions → render_start
Wadi  → position, borders, visibility, clips → render_finish
                       ↖ another render can occur without a manage
```

Each start requires exactly one corresponding finish. Rendering requests
are also legal during manage and take effect on render_finish. Management
requests during render are fatal. Internal work can request manage_dirty.
A manager handoff can start with a render-only sequence before the first
window announcements. Treat the first manage and its following render as
the initial desktop transaction.
River 0.5.2 waits up to 100 ms for tracked configures in its current
implementation. That is neither a frame clock nor a guaranteed client deadline.

- Window, output and seat are server-created children. Assign child dispatch
  data when decoding the event. Get a window node once. Close is advisory.
  Retire on closed or removed, including dependent objects and pending targets.
  Never use a bare reusable wire ID as lasting identity.
- [Window.manageStart](https://github.com/riverwm/river/blob/v0.5.2/river/Window.zig)
  announces the window before its initial app ID, title and optional parent.
  Keep its ID pending until manage_start. Discard closed targets and apply
  placement rules there in announcement order. App ID and title may be null.
  Later metadata updates do not reapply initial placement.
- `dimensions_hint` supplies preferred content bounds before management.
  A zero bound means no preference. [XdgToplevel.handleCommit](https://github.com/riverwm/river/blob/v0.5.2/river/XdgToplevel.zig)
  can change these during the window's lifetime. Wadi retains nonempty
  hints by window ID and recomputes visible floating slots when they
  change. Actual dimensions arrive separately during rendering.
- New windows need a proposal or fullscreen, actual dimensions and a finished
  render to appear. Zero proposal lets a client decide. Hints are optional.
  If no slot is available, propose 0×0 once and hide the window until it can
  be placed. Without that request, a client started while all outputs are
  disconnected can wait indefinitely for its first configure.
  Even a positive proposal can be quantized, ignored or answered late.
  Keep stable slots and center smaller content. Clip larger content. Don't
  chase a terminal's cell rounding with a configure loop.
- Nodes take global signed logical coordinates. Output rectangles already
  account for logical scaling and orientation. Window geometry excludes
  borders. v2 set_clip_box is window-relative including decorations. Zero
  disables clipping, so hide fully offscreen windows. v3 set_content_clip_box
  independently crops content and changes where borders are drawn.
  Wadi uses both for partial visibility and client overflow.
- Fullscreen and inform_fullscreen are separate. River takes over geometry
  and clipping. On exit, restore both proposal and position during manage.
  The XML specifies implicit exit on output removal. In 0.5.1 and 0.5.2
  [Output.manageStart](https://codeberg.org/river/river/src/tag/v0.5.2/river/Output.zig)
  sends removal for both disable and destruction, but only destruction
  clears the window's fullscreen assignment. While that assignment remains,
  [Window.manageFinish](https://codeberg.org/river/river/src/tag/v0.5.2/river/Window.zig)
  ignores proposed dimensions. Wadi explicitly sends `exit_fullscreen`
  to the live window even if the old output object is gone. This request
  takes no output argument.
- Each seat routes focus. window_interaction covers more than clicks.
  [XKB bindings](https://isaacfreund.com/docs/wayland/river-xkb-bindings-v1/)
  take keysyms and seat modifiers. Wadi enables bindings during manage,
  disables them while locked and acts once per press by default.
  [Optional repeat](configuration.md#repeating-held-keys) requires v2 for
  `stop_repeat`. [KeyboardGroup.handleKey](https://codeberg.org/river/river/src/tag/v0.5.2/river/KeyboardGroup.zig)
  stops repeating held bindings on another physical key event, including
  an unbound key. The main key generates `released` even if modifiers change.
  [Seat.manageStart](https://codeberg.org/river/river/src/tag/v0.5.2/river/Seat.zig)
  iterates bindings, so a release or stop must match the held binding before
  cancelling it. Repeat never runs from a timer outside a manage sequence.
  Pointer bindings take Linux button codes. op_start_pointer gives cumulative
  motion and release, with explicit op_end. v6 adds touch operations.
  Position (v2) alone cannot trigger a manage sequence. River's
  [Seat.manageStart](https://github.com/riverwm/river/blob/v0.5.2/river/Seat.zig)
  sends a pointer crossing before a changed position. Decide whether to
  focus on entry only after collecting both observations.
- [Layer shell](https://github.com/riverwm/river/blob/v0.5.2/protocol/river-layer-shell-v1.xml)
  is opt-in. Binding implies supporting panels' global non-exclusive areas
  and respecting exclusive and non-exclusive focus.
  [River's panel arrangement](https://github.com/riverwm/river/blob/v0.5.2/river/LayerShellOutput.zig)
  starts with the output box and applies reservations. Wadi intersects the
  result with the current logical output bounds so even a stale or oversized
  hint cannot place tiles on another screen. An empty intersection parks
  affected windows until a valid work area returns. Device and keymap setup
  have separate input-management, libinput-config and xkb-config protocols.

## Replacing the manager

River keeps client windows alive across a handoff. The new manager receives
fresh objects and Wadi rebuilds its workspaces from the announcements and
placement rules. Use a configuration reload to keep the current layout.

Two details of River 0.5.2 matter during recovery.

- The [session lock event](../protocols/river-window-management-v1.xml#L242)
  is specified for the first manage sequence if the session is locked.
  [WindowManager.manageStart](https://codeberg.org/river/river/src/tag/v0.5.2/river/WindowManager.zig)
  can update the last reported state while there is no manager to receive
  the event. A trace of a replacement during a lock showed only the later
  unlock. Wadi records each observed lock as an empty directory in the
  user's private [XDG runtime directory](https://specifications.freedesktop.org/basedir/latest/).
  The Wayland socket's device and inode distinguish nested sessions even
  if the display name is reused. A replacement finding the marker starts
  with bindings and focus requests disabled. Only `session_unlocked`
  clears the marker. This costs a check on startup and a filesystem
  operation on each transition, with no idle timer.
- [Window.manageStart](https://codeberg.org/river/river/src/tag/v0.5.2/river/Window.zig)
  resends the app ID, title and size hints on a fresh object. It only
  sends a parent if the remembered relation changed. In a trace with
  an open xdg-shell dialog, the first manager saw `parent` and the second
  did not. Wadi follows the [parent event contract](../protocols/river-window-management-v1.xml#L532).
  Inferring parentage from a shared app ID could target the wrong window.
  Use Super+Shift+Space to float the dialog or a matching [placement
  rule](configuration.md) if its metadata distinguishes it.

**Limits of lock recovery.** Keep Wadi running while locked. The marker
only records locks that reached Wadi. It cannot detect a lock that began
while Wadi was absent. An unnamed socket, an unavailable private runtime
directory or a failed write can prevent recovery. Wadi diagnoses these
conditions and still honors live lock events. An unlock while Wadi was
absent can leave a stale marker. A fresh lock and unlock via the session's
locker with Wadi running restores input. River and the locker remain
responsible for protecting the session.

## Browser windows and popups

The web API name does not identify the Wayland role. In the
[Chromium test](testing.md#chromium), `window.open()` with the popup option
created an independent `xdg_toplevel`. Chromium 159 did not set a parent
on that window. River announced it to Wadi, which gave it a column and
focus. A parent rule would have no effect in this case. The first title
can also be a file URL before the page sets its title.

The select menu used an [xdg_popup](https://wayland.app/protocols/xdg-shell#xdg_popup).
River's [handleNewPopup](https://github.com/riverwm/river/blob/v0.5.2/river/XdgToplevel.zig)
attaches it to the owning [window's popup tree](https://github.com/riverwm/river/blob/v0.5.2/river/Window.zig).
Wadi sees no new window and leaves workspace selection alone.

## X11 clients via Xwayland

With Xwayland enabled, [River's Window](https://github.com/riverwm/river/blob/v0.5.2/river/Window.zig)
exposes the X11 class as the app ID and forwards the title and managed
parent through the same interfaces Wadi uses for native windows.
An override-redirect parent can be absent. Wadi needs no X11 connection.

[XwaylandWindow.configure](https://github.com/riverwm/river/blob/v0.5.2/river/XwaylandWindow.zig)
can run at both management and rendering finish, since an X11 window needs
its position as well as its size. River 0.5.2 substitutes the current size
for a zero dimension, converts coordinates and sizes to 16-bit fields and
doesn't wait for an acknowledgement. A configure therefore needn't mean
updated pixels are available immediately. The [GTK test](testing.md#gtk-and-xwayland)
checks final pixels and keyboard delivery for both backends.

## Limits and precedents

### Corners, transparency and blur

The two clip requests take rectangles. A decoration surface can draw a
curved border, but it cannot cut away the application's opaque corners.
Apps can draw their own transparent corners. Rounding every window would
need a compositor mask. Wadi can set border colors and thickness.

The River 0.5.2 [server](https://github.com/riverwm/river/blob/v0.5.2/river/Server.zig)
and a private `wayland-info` probe showed `wp_alpha_modifier_v1` and no
`ext_background_effect_manager_v1`. Alpha changes a surface's opacity.
It cannot blur the scene behind it. Even the Wayland
[background effect protocol](https://wayland.app/protocols/ext-background-effect-v1)
requires a client's own `wl_surface` and compositor support for blur.
Wadi receives River window handles for other applications. There is no
global blur or corner radius setting to apply on this version of River.

### Motion and gestures

Scrolling is WM-side translation and clipping. No general scene transform,
snapshot, opacity control or WM animation clock appears in this XML.
Wadi implements
[interruptible position changes](decisions/0003-presentation.md) with
active-only deadlines and one outstanding motion request. Motion is opt-in.
Resizing every frame involves clients and can stall. Size changes snap.
[Touch gestures](https://github.com/riverwm/river/blob/v0.5.2/protocol/river-touch-gestures-v1.xml)
target touchscreens. The headless registry advertised v1, but this XML was
absent from the installed stable set. The standard pointer gestures protocol
delivers to focused clients. The presence
of swipe processing in [Cursor.zig](https://github.com/riverwm/river/blob/v0.5.2/river/Cursor.zig)
doesn't provide a global WM touchpad binding. On River Wadi uses
keyboard navigation and pointer drags.

### Related projects

[River's tinyrwm](https://codeberg.org/river/tinyrwm) is the reference for
minimal scope. [Canoe](https://github.com/roblillack/canoe) demonstrates an
independent Rust stacking WM with click focus and output transfers.
[Niri's scrolling layout](https://github.com/niri-wm/niri/blob/main/src/layout/scrolling.rs)
suggests keeping column ordering, active selection and view offset explicit.
Its compositor has direct rendering and gesture access that Wadi cannot assume.
Wadi implements those state transitions independently in the [Rust layout
engine](layout.md).

## River events entering the engine

Rechecked the bundled XML against the tagged 0.5.2 source and installed
files for R06. [WindowManager.manageStart](https://codeberg.org/river/river/src/tag/v0.5.2/river/WindowManager.zig)
visits outputs, windows and seats before sending the boundary. The adapter
records output connections and retirements immediately, combines geometry
reports at manage start and opens surviving newcomers in announcement order.
Only that first open carries compiled placement rules. Later parent and hint
changes update facts. Title and app ID changes update observer metadata only.

- Super+H queues one navigation event. The engine resolves the selection,
  validates one proposal and supplies focus to the seat. The private
  restart test counts one focus request, zero at the edge, then one back.
- Output removal retires the logical ID and parks old placements. Scrolling
  transfers or parks workspaces once. The adapter exits fullscreen even if
  the old proxy is gone and proposes the newly accepted targets.
- A close during a drag retires its target before processing any pending
  delta. The policy invalidates the grab. The adapter ends the operation on
  a surviving seat and skips resize requests on the dead window.

A failed policy batch triggers one native rebuild at the management
boundary. If rebuilding fails, Wadi finishes management and releases the
manager role. Clients stay with River.

The recovery chord uses the existing [XKB binding protocol](../protocols/river-xkb-bindings-v1.xml).
The XML matches River 0.5.2. [XkbBinding.zig](https://codeberg.org/river/river/src/tag/v0.5.2/river/XkbBinding.zig)
checks requested enablement before matching. Each seat installs recovery
independently of configured keys, with the same management-only enable and
disable requests. A live binding, enabled owner and unlocked session are
required. Lock clears the request and removing its seat invalidates it.

## Render list order

The [node XML](../protocols/river-window-management-v1.xml) leaves initial
order undefined and allows `place_top` during management. In River 0.5.2,
[Window.manageStart](https://codeberg.org/river/river/src/tag/v0.5.2/river/Window.zig)
appends newly announced nodes and removes closing ones.
[WmNode](https://codeberg.org/river/river/src/tag/v0.5.2/river/WmNode.zig)
implements `place_top` by removing and appending a node. Wadi establishes
the requested order even if the initial insertion order changes. A seat
focus request alone has no role in this calculation.

## Nested lock confirmation

The [session lock XML](https://gitlab.freedesktop.org/wayland/wayland-protocols/-/blob/main/staging/ext-session-lock/ext-session-lock-v1.xml)
requires a locked frame on every output and no possible exposure of
sensitive content before `locked`. The reviewed local XML is
`staging/ext-session-lock/ext-session-lock-v1.xml` under
`/usr/share/wayland-protocols`. Smithay 0.7.1's SessionLocker sends
`locked` on explicit grant and `finished` on drop without a grant.
The manager's client filter controls registry visibility.

The private headless Sway parent advertised `wp_presentation` version 2.
In `stable/presentation-time/presentation-time.xml`, feedback belongs
to a particular surface submission and terminates with `presented` or
`discarded`. A different connection's surface cannot stand in for the
window. Smithay 0.7.1 Winit submit calls pre_present_notify and swaps EGL
buffers. Winit 0.30.13 uses wl_surface.frame to pace future redraws.
A second redraw gives no proof that the previous submission was shown.

Winit exposes raw handles here. Importing a foreign display and surface
through wayland-backend 0.3.17 requires unsafe calls, which this checkout
allows only for [screenshots](nested.md#screenshots). The ordinary host therefore withholds the manager global.
The [private observer](nested.md#private-session-lock) exercises state
transitions only. Revisit ordinary support with safe ownership of the
parent connection and surface, per-commit feedback, visible coverage of
all heads and explicit handling of discard, disconnect and output change.
The nested window cannot secure its parent session. See the
[P13 traces and backend options](presentation-feedback.md).

### Lock surface identity

Smithay 0.7.1 session_lock/lock.rs tracks a list of wl_output resources
until unlock. A client can bind the same output twice, and destroying
one role does not release the recorded binding. Its LockSurface exposes
the root but hides the role resource needed to retire a specific cover.
Keep Smithay manager admission and confirmation. Handle the lock object's
requests and cover roles directly in the nested adapter. Validate the
owner before granting unlock or creating a cover. Identify a duplicate
by the live output ID across bindings, and retire by exact role or root.
An unplug retires its cover even if the old client objects survive.

Only one configure per cover can be outstanding. Acknowledge its exact
serial, coalesce further size changes, and use the committed logical
surface size after Smithay buffer processing. A stale size stays hidden
until a matching commit. The XML requires a null attachment to fail.
Destroying an active cover instead restores opaque black on its head.
No production lock global is enabled by these fixture checks.
