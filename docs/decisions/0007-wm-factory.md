# 7. Keep the engine layout-agnostic and settings plugin-defined

**Direction accepted by the owner on 25 December 2026.**
[Decision 10](0010-standard-wm-and-layouts.md) continues it since 31 December
2026 with one standard WM, layouts inside it and optional libraries. Where the
two differ, decision 10 counts. Steps such as A01 are in the
[roadmap](../roadmap.md#wm-redesign).

The engine is a factory for window managers. It provides mechanisms: live
windows and outputs, ordered events, validated decisions, focus, stacking,
recovery and atomic replacement. A plugin written in Rust or Lua provides
the behavior, whether scrolling, tiling, floating or something new.
Native scrolling stays the default. It also takes over after repeated
failures, and A04 puts a last resort in the engine behind it. Scrolling should
use the same interface as any other plugin.

Three things stay separate.

| Part | Owns | Example |
|---|---|---|
| Engine and host | Mechanisms, safety, rendering | Validate focus, draw a border |
| WM plugin | Behavior, plus the settings and actions it accepts | Columns, `stack_left` |
| User configuration | Values and key bindings | Gaps of 10, Super+R |

## What already works

- [Definition](../../crates/engine/src/descriptor.rs) declares a plugin's settings,
  types, ranges, defaults and actions. Rust and Lua plugins share it.
- An unknown setting, wrong type, value out of range or explicit binding to
  an action the active WM lacks is rejected before the swap. The old
  configuration keeps running. Inherited default keys that do not apply
  are dropped. A06 changes this for actions: a known one that the WM lacks
  will do nothing, and `wadi --check-config` will list it.
- The same schema generates editor completion.
- Inside native plugins, commands are typed. Scrolling cannot receive a
  floating command.

So `column_widths` with the floating WM is already an error today.

## Where scrolling still leaks out

A01 ended the first point. A03 ends the next two and A06 the last two.

1. Shared types lived in scrolling modules. The engine imported `OutputId` and
   `DragKind` from `desktop`, and `WindowId`, `Slot`, `Direction` and `Size`
   from `layout`. Now it is a crate that cannot import from scrolling.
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

Decision 10 orders these steps and changed one of them: default shortcuts are
shared by all layouts, so a plugin does not bring its own.

- The shared types are in a crate of their own since A01. Next, give WMs one
  registration point (A03). Behavior stays the same, so replay tests must match.
- Let a Rust plugin declare its settings and commands once, and derive the
  schema and conversion from that (A06). The compiler then checks Rust plugins.
  Try a small `macro_rules!` before adding a procedural macro dependency.
- Validate Lua plugins and all user settings at load, as now. Lua types can
  only be checked at runtime. Generated editor types catch many mistakes
  earlier.
- Keep plugin settings grouped by plugin ID, so settings for an inactive WM
  can be kept and checked without being applied.

## Configuration domains

The compositor (outputs, input, rendering), WM, appearance and key bindings
become separate domains of one Lua configuration, loaded and swapped
together. Files are a user's choice. A single `init.lua` must keep working
and modules stay optional. The owner's example tree is a reference only.

The owner decided the following on 25 December 2026. Setups, `local/` and
switching [work](../configuration.md#setups), and so do `plugins/` and
[shipped files](../configuration.md#plugins-and-shipped-files).

- **Setups, not themes.** A setup is a whole named configuration: compositor,
  WM, appearance and key bindings. One setting in the root file selects it,
  so trying another configuration never means replacing `~/.config/wadi`.
  Switching validates the complete new setup first and keeps the current one
  if anything fails. The word theme is left for the future shell.
- **`init.lua` stays the entry point**, at the root and in each setup. A root
  file without any setup must keep working.
- **No `plugin.toml` for now.** A plugin's Lua table already declares its ID,
  version, fields and actions. Revisit if something must read that metadata
  without running Lua.

```text
~/.config/wadi/
├── init.lua            # Selects the setup
├── plugins/            # WMs shared by every setup
│   └── tiling/init.lua
├── setups/
│   ├── default/init.lua
│   └── minimal/init.lua
└── local/              # Settings for this machine, such as monitors
```

The owner added the following on the same day.

- **`local/` overrides the setup.** A scale or touchpad setting belongs to the
  computer, whichever setup runs.
- **A shortcut can switch setups.** It lives in the root file, so every setup has
  it. Expect one or two switches a day, more while testing.
- **Plugins and setups are meant to be shared**, and Wadi ships default ones.

- **A switch lasts until logout.** The file always tells what the next login
  brings, and logging in again leaves a bad setup.
- **Shipped files stay outside `~/.config`**, such as in `/usr/share/wadi`, and
  Wadi finds them there. An update then never overwrites a change or leaves an
  old copy. A command copies one under a new name for editing.

Still open: what Wadi shows about a shared setup before it runs.

On 30 December 2026 the owner agreed to let plugins report workspaces, so that bars can
show them. It is optional and a plain list of output, number, name and whether it shows.
The engine checks the list, passes it on and sends back which one the user chose. It
draws no conclusion from it, so a plugin can mean tags or anything else by them. Fixed
workspaces in the engine were rejected, because every window manager would have to
follow the same idea. Decision 10 keeps this, and A01 renames the list to groups.

On the same day the owner agreed to maximized and minimized windows in floating. They
follow the same rule: a plugin declares that it can do them and marks its targets, and the
engine passes requests and marks on. So a plugin without them needs no change. In scrolling,
maximize should later mean a column as wide as the display, which is part of A08.

The future `wadi-shell` is a separate project with its own configuration.
It stays out of scope until Wadi is ready for daily use. Wadi must always
run without it.
