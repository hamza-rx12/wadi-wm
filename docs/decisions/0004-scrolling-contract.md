# 4. Preserve scrolling behavior while separating policy from River

**Accepted. [Decision 6](0006-own-compositor.md) later ended River's role as
the required reference.** The rest still applies.

River remains the reference compositor. Its private
sessions already exercise real clients, input, output loss and manager
handoff. Keeping this host fixed lets us check the [same interactions](../testing.md#scrolling-contract)
against both the current code and each step of extraction.

## Ownership before extraction

The [River adapter](../../src/river/mod.rs) owns live objects, client reports,
seat focus, locks, negotiation and presentation. It also interprets actions
such as resizing and detaching a dragged tile. The Rust [Desktop](../../src/desktop.rs)
owns output-local workspaces and selection. Each [Space](../../src/desktop/space.rs)
combines ordered floats with a tiled [Workspace](../../src/layout.rs).
Desktop uses `selected_tiles` to guard shift, stack and split operations.
When carrying a tile, `Space::take` and `receive` use `DetachedTile` to preserve
the row's preferred height and its column's preferred width across outputs.

## Boundary verified on River

- The host translates input and lifecycle changes, enforces seat and lock
  rules, and controls protocol order, launches and presentation. A redraw
  can fit actual content into an existing target without calling a WM.
- The Rust engine owns live IDs and constraints, orders semantic events,
  routes actions, validates decisions and retains the inventory for recovery.
- One active WM proposes placement, visibility, stacking and focus. Scrolling
  owns columns, layers, sizing, navigation and per-output workspaces. Other
  policies need no workspace model. Plugins receive no raw input, Wayland
  objects, renderer handles, launch or session control.

Keep native scrolling as default and fallback. Local Rust and Lua
WMs now use the same Lua configuration interface. Lua may compute targets only
on relevant policy events for an explicitly selected Lua WM. Native layout
and every frame path stay Lua-free.

The [River review](../roadmap.md#river-milestone-review) records evidence and
open risks. The next planned evaluation uses a nested Smithay host
with the engine embedded, then an asynchronous worker and recovery. Dedicated
physical sessions and daily-use trials follow nested validation. X11
compatibility, themes and a separate shell are optional future work. Wadi
must run without a shell.
