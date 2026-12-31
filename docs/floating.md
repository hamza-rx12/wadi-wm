# Floating in Lua and Rust

## Configure the example

Wadi starts with scrolling. The shipped [setup](configuration.md#setups)
`floating` selects this window manager, or select it yourself:

```lua
local wadi = require("wadi")
local wm = wadi.plugin("floating")
wm.snap_distance = 12
wadi.use(wm)
```

`floating` is the shipped Lua plugin and `floating_rust` the same window manager
in Rust. Both accept these actions through `wadi.action("NAME")`:

| Action | Effect |
|---|---|
| `bring_to_front` | Raise the focused window |
| `move_left`, `move_right`, `move_up`, `move_down` | Move it by 32 pixels |
| `narrow`, `widen` | Move its right edge by 64 pixels |
| `shrink`, `grow` | Move its bottom edge by 64 pixels |
| `toggle_maximized` | Fill the usable area with it, or return it to its old place |
| `minimize` | Put it away with its dialogs |
| `restore_minimized` | Bring back the one that was put away last, from any workspace |

The [Lua](../examples/floating.lua) and [Rust](../examples/floating-rust.lua)
profiles are single files. Without an installed Wadi, tell it where the plugins
are and check both without a display. Run from the checkout.

```sh
cargo build --release --locked
export XDG_DATA_DIRS="$PWD/share"
trial=$(mktemp -d)
cp examples/floating.lua examples/floating-rust.lua "$trial/"
target/release/wadi --check-config "$trial/floating.lua"
target/release/wadi --check-config "$trial/floating-rust.lua"
```

Only in a disposable River session with its own socket and no other
manager, run `target/release/wadi --config "$trial/floating.lua"` or
`target/release/wadi --config "$trial/floating-rust.lua"`. Edit the
selected file and press Super+Shift+R to reload. For a small experiment,
open three windows with snapping set to zero. Move the third left three
times. Its requested x is now 24. Set the distance to 24 and reload to
snap it to zero. Setting it back to zero restores x=24. Switching
implementations instead rebuilds the cascade from the live windows.
Super+Ctrl+Shift+Escape recovers scrolling. Super+Shift+Escape releases
the manager role and leaves River running.

For a hands-off trial, use the [private client checks](testing.md#live-floating-clients).
The harness creates its own socket, records input inside temporary Foot
clients and disables only a virtual output. Never run the input or output
commands separately against a personal session.

## Implement the policy

The [plugin](../share/wadi/plugins/floating/init.lua) runs in a Lua VM of its
own, using the [public callbacks](configuration.md#lua-authored-policies).
It keeps stacking, requested positions, sizes and workspaces in a flat state table.
Numeric indices order the IDs. Each string ID maps to its packed position, size,
workspace number and output. `shown1` is the workspace that output 1 shows.
Initialization rebuilds window facts and fills in missing positions.
The [Rust implementation](../examples/floating_rust/mod.rs) uses the public
Rust policy interface. Run `cargo run --locked --example policies` to
validate the Rust catalog without constructing the policies.

## Shared behavior

Every window is on a numbered workspace of one output, and each output shows one
of its workspaces. Windows open on the workspace in use, dialogs on that of
their parent. The [rules for numbers and unplugging](decisions/0002-workspaces.md)
are those of scrolling. Positions are local to the usable origin of the output,
so a window that changes output keeps its place there. An open starts at 40 × (1 + live count
before open modulo 8) on both axes, at the top of the stack. A window opens in
the size that its app chose, also when another setup resized it before. With
`natural_size = false`, or on River, it takes a share of the usable area
instead, `default_width` 0.6 and `default_height` 0.7. Each also accepts
`{ pixels = 800 }`. Fit content hints
with the shared border and clamp to the usable rectangle, shrinking the border
to leave one content pixel.

Super and the right mouse button drag the bottom right corner. In Wadi's own
compositor any edge or corner can be dragged with the left button, on the border
or up to 8 pixels outside it. An app can also start a resize from its edges. The opposite edges stay in place, down to 32
pixels or the limits of the app. A dragged edge stops at the border of the
usable area once it is within `snap_distance`. The window then keeps that size,
also through a smaller output, until it closes or another setup or window
manager takes over.

Each move uses the displayed outer origin. Drag deltas accumulate from
the original sample. Remember the requested coordinates across output loss.
For each axis clamp first, then snap to the nearest usable edge when
the distance is **at most** `snap_distance` (integer 0–4096, default 12).
At equal distances prefer left or top. Zero leaves clamping alone.
The example declares 32 px horizontal moves and `bring_to_front`. Raising
the focused window is idempotent when it is already on top.

Keyboard focus goes to the highest eligible ID that the active output shows.
An explicit focus raises the selected eligible window. For navigation,
consider eligible centers strictly in the requested half-plane. Minimize
squared Euclidean distance, breaking ties by lowest ID. Double the center
coordinates before comparison to keep half pixels exact. No candidate
leaves selection unchanged. It stays on the active output. Close removes the ID
and exposes the next eligible window. Output removal cancels a grab and moves the
workspaces to another output with their order and offsets. With none, hide all and
clear focus, until an output takes them over. A grab also ends when its window
goes out of sight.

| Action | Effect |
|---|---|
| `workspace_1` to `workspace_9` | Show that workspace of the active output |
| `move_to_workspace_1` to `move_to_workspace_9` | Take the focused window there |
| `next_workspace`, `previous_workspace` | Go to the next one with windows, around the end |
| `focus_next_output` | Use the next output |
| `move_to_next_output` | Take the focused window to what the next output shows |
| `move_workspace_to_next_output` | Take the whole workspace. A taken number becomes the lowest free one |

The `floating` setup binds them to the keys that scrolling uses. Unlike scrolling,
there are no actions for a direction, and dragging a window cannot take it to
another output yet.

### Maximized and minimized windows

These work in Wadi's own compositor through the buttons of an app, a double click on
its title bar, bars and keys. The setup uses Super+M, Super+N and Super+Shift+N. River
has only the keys.

- **A maximized window** fills the usable area, so a bar stays visible, and has no border,
  round corners or shadow. Its old place and size are kept. It stays maximized through a
  workspace switch, another output and being minimized.
- Dragging it by more than `snap_distance` takes it off, in its old size below the pointer.
  Resizing it with keys or its edges starts from the full area. The keys that move a window
  leave it alone.
- A window whose app sets a maximum size below the usable area cannot be maximized. If that
  changes later, or a larger output shows it, it has its normal place until it fits again.
- Maximizing or returning a window ends a drag of it.
- **A minimized window** is out of sight on its own workspace until it is brought back. Its
  dialogs go and return with it, and so does the whole family if a dialog is minimized.
  A dialog that opens meanwhile brings it back.
- Choosing a window focuses the dialog of it that was used last, if that is on the same
  workspace.
- A bar lists it and brings it back to its workspace. `restore_minimized` does the same
  without a bar. A workspace with nothing but minimized windows stays in the list.

## Three-window fixture

Run `cargo test --locked --bin wadi config::policy::tests::floating` for
the [paired replay](../src/config/policy/tests/floating.rs). It checks the
accepted decisions at every batch boundary, including clean redraws.


Outputs 1 and 2 have usable origins (−800,20) and (0,20), each 800×600.
Output 3 returns at (50,20). All placed windows are visible with 316×196
content and a 2 px border, from a default size of 320×200 pixels. The offsets column lists live IDs in ID order
as ID(x,y). The stack is bottom first.

| Batch | Live offsets | Stack | Focus | Output |
|---|---|---|---|---|
| Open 1 | 1(40,40) | 1 | 1 | 1 |
| Open 2 | 1(40,40) 2(80,80) | 12 | 2 | 1 |
| Open 3 | 1(40,40) 2(80,80) 3(120,120) | 123 | 3 | 1 |
| Drag 3 by (−60,−40) | 1(40,40) 2(80,80) 3(60,80) | 123 | 3 | 1 |
| Right | unchanged | 132 | 2 | 1 |
| Left | unchanged | 123 | 3 | 1 |
| Focus 1 and raise | unchanged | 231 | 1 | 1 |
| Close 1 | 2(80,80) 3(60,80) | 23 | 3 | 1 |
| 20 redraws | unchanged | 23 | 3 | 1 |
| Disconnect 1 | unchanged | 23 | 3 | 2 |
| Disconnect 2 | 2 and 3 hidden | 23 | none | none |
| Connect 3 | 2(80,80) 3(60,80) | 23 | 3 | 3 |
