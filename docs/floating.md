# Floating Rust example

Run `cargo run --locked --example policies` for the development catalog.
It validates both definitions without calling a constructor. Run
`cargo test --locked --test floating` for the [replay](../tests/floating.rs).
The [example](../examples/floating_rust/mod.rs) is compiled as external
consumer code. Wadi starts scrolling by default. The
[floating profile](../examples/floating-rust.lua) selects the Rust example
and binds its movement actions.

All windows use the first connected output with a usable area. Positions
are local to its usable origin. An open starts at 40 × (1 + live count
before open modulo 8) on both axes, at the top of the stack. The preferred
outer size is 320×200. Fit content hints with the shared border and clamp
to the usable rectangle, shrinking the border to leave one content pixel.

Each move uses the displayed outer origin. Drag deltas accumulate from
the original sample. Remember the requested coordinates across output loss.
For each axis clamp first, then snap to the nearest usable edge when
the distance is **at most** `snap_distance` (integer 0–4096, default 12).
At equal distances prefer left or top. Zero leaves clamping alone.
The example declares 32 px horizontal moves and `bring_to_front`. Raising
the focused window is idempotent when it is already on top.

Keyboard focus goes to the highest eligible live ID in stacking order.
An explicit focus raises the selected eligible window. For navigation,
consider eligible centers strictly in the requested half-plane. Minimize
squared Euclidean distance, breaking ties by lowest ID. Double the center
coordinates before comparison to keep half pixels exact. No candidate
leaves selection unchanged. Close removes the ID and exposes the next
eligible window. Output removal cancels a grab, retains order and offsets,
and uses the next usable output. With none, hide all and clear focus.

## Three-window fixture

Outputs 1 and 2 have usable origins (−800,20) and (0,20), each 800×600.
Output 3 returns at (50,20). All placed windows are visible with 316×196
content and a 2 px border. The offsets column lists live IDs in ID order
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
