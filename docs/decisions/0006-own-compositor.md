# 6. Build Wadi's own compositor

**Accepted by the owner on 25 December 2026.** Wadi becomes its own Wayland
compositor on Smithay. Progress no longer waits for River or stays within
what River offers. This replaces the reference role given to River in
[decision 4](0004-scrolling-contract.md). The scrolling behavior recorded
there still holds.

## Why

- The owner wants blur, rounded corners, transparency, shadows and similar
  effects. A River window manager places windows but does not draw them.
- Wadi will run on the owner's main computer. Low input latency, low power
  use, a small footprint and reliability come before appearance.

## What happens to River

It was removed on 1 January 2027, in A03 of the [redesign](0010-standard-wm-and-layouts.md). Until then
the River adapter stayed buildable as a comparison for performance and layout behavior. Every change
of the engine had to be made there too, and Wadi's own host covers what it did. The local tag
`river-final` is the last version with both.

## Effects must be optional

Each effect is off by default and configured separately in Lua.
These are requirements for the renderer, not finished work.

1. **Off means absent.** With every effect off, Wadi compiles no effect
   shaders, allocates no effect buffers, adds no render passes and keeps
   the same damage as before. Tests should assert this with counters.
2. **Pay per window.** An effect on one window must not disable occlusion,
   damage tracking or direct scanout for unrelated windows.
3. **Lua configures, Rust draws.** No Lua runs while rendering a frame.
4. **Fail safe.** If a shader or buffer fails, draw the window without
   the effect and report it once. Lock screens never use effects.
5. **Measure each one.** Publish CPU and GPU time and power against the
   same scene with the effect off before calling it ready.

Blur needs the most care. It samples what lies behind a window, so damage
below it grows by the blur radius. Translucent windows also stop hiding
what is underneath.

The direct host currently draws with Pixman into CPU buffers and repaints the
whole head. Effects need GPU rendering with damage tracking there first.
The Winit host already uses GLES.

## Consequences

Wadi takes over work River did: seats, sessions, display setup, locking,
protocol coverage and recovery when the compositor itself fails. The
[lock contract](0005-backend-presentation.md) and
[hardware gates](../hardware-readiness.md) still apply. The
[roadmap](../roadmap.md#own-compositor) orders this work.
