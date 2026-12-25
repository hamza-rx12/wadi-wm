# 7. Keep the engine layout-agnostic and settings plugin-defined

**Direction accepted by the owner on 25 December 2026. The open questions
below are not decided.**

The engine is a factory for window managers. It provides mechanisms: live
windows and outputs, ordered events, validated decisions, focus, stacking,
recovery and atomic replacement. A plugin written in Rust or Lua provides
the behavior, whether scrolling, tiling, floating or something new.
Native scrolling stays the default and the recovery policy. It should use
the same interface as any other plugin.

Three things stay separate.

| Part | Owns | Example |
|---|---|---|
| Engine and host | Mechanisms, safety, rendering | Validate focus, draw a border |
| WM plugin | Behavior, plus the settings and actions it accepts | Columns, `stack_left` |
| User configuration | Values and key bindings | Gaps of 10, Super+R |

## What already works

- [Definition](../../src/wm/descriptor.rs) declares a plugin's settings,
  types, ranges, defaults and actions. Rust and Lua plugins share it.
- An unknown setting, wrong type, value out of range or explicit binding to
  an action the active WM lacks is rejected before the swap. The old
  configuration keeps running. Inherited default keys that do not apply
  are dropped.
- The same schema generates editor completion.
- Inside native plugins, commands are typed. Scrolling cannot receive a
  floating command.

So `column_widths` with the floating WM is already an error today.

## Where scrolling still leaks out

1. Shared types live in scrolling modules. The engine imports `OutputId` and
   `DragKind` from `desktop`, and `WindowId`, `Slot`, `Direction` and `Size`
   from `layout`.
2. Adding a native WM means editing [active.rs](../../src/active.rs),
   [input.rs](../../src/input.rs), [Config](../../src/config/mod.rs) and the
   reserved IDs in the [Lua schema decoder](../../src/config/policy/schema.rs).
   Each lists every built-in policy by hand.
3. `Config` always carries scrolling fields. `wadi.layout` mixes scrolling
   settings with the shared border.
4. Default shortcuts name scrolling commands directly.
5. A Rust plugin lists its fields in a schema and again when converting
   values into its settings type. The compiler cannot catch a mismatch.

## Direction for the next steps

- Move the shared types into a neutral module, then give built-in WMs one
  registration point. Behavior stays the same, so replay tests must match.
- Let a Rust plugin declare its settings and commands once, and derive the
  schema and conversion from that. The compiler then checks Rust plugins.
  Try a small `macro_rules!` before adding a procedural macro dependency.
- Validate Lua plugins and all user settings at load, as now. Lua types can
  only be checked at runtime. Generated editor types catch many mistakes
  earlier.
- Let each plugin declare its own default bindings.
- Keep plugin settings grouped by plugin ID, so settings for an inactive WM
  can be kept and checked without being applied.

## Configuration domains

The compositor (outputs, input, rendering), WM, appearance and key bindings
become separate domains of one Lua configuration, loaded and swapped
together. Files are a user's choice. A single `init.lua` must keep working
and modules stay optional. The owner's example tree is a reference only.

Open questions, each needing the owner's decision before implementation:

1. **What belongs in a theme?** The example puts monitors, input and key
   bindings inside a theme. Switching theme would then change hardware
   settings and shortcuts. Suggested: themes hold appearance and assets
   only, with everything else outside.
2. **Is `plugin.toml` needed?** A Lua plugin already returns its ID, version,
   fields and actions. A second file could disagree with it. Suggested:
   skip it until something must read metadata without running Lua.
3. **`config.lua` or `init.lua`?** Suggested: keep `init.lua`, which is
   documented and works with existing files.

The future `wadi-shell` is a separate project with its own configuration.
It stays out of scope until Wadi is ready for daily use. Wadi must always
run without it.
