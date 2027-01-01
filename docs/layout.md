# Scrolling layout

A workspace is an ordered vector of nonempty columns. An ID occurs once.
Each column remembers its selected row. The active column's row determines
focus. Closing a selected item chooses the next sibling or the previous one
at the end. A new window opens immediately to the right. Horizontal moves
exchange columns and vertical moves reorder the stack. Stacking transfers
the focused row to its left neighbor and keeps its height preference.
Splitting gives that row a new column with default dimensions.
With the optional paired shortcuts, a single tile joins below the selected
row of the requested neighbor. If there is no neighbor the tile stays put.
A tile in a stack splits out on the requested side. In both cases the same
window keeps focus. Each command runs to completion before layout, so
intermediate changes in column order never reach the screen.

Arrange uses logical pixels. Subtract margins, then resolve widths. A ratio
of 500 thousandths allocates half of (usable width + gap), rounded down,
less one gap. Thus two halves fit with at most one spare pixel. The border
is inside each slot. Divide remaining height among rows and assign leftover
pixels from the top. Clamp spacing and borders to keep positive content.
If rows outnumber pixels, keep the selected row visible with vertical overflow.

For a selected column spanning [L,R) and viewport width W, any offset in
[R-W,L] reveals it. Clamp the previous offset into that interval, then
clamp to strip bounds. Center mode instead aligns the column midpoint with
the viewport midpoint and permits empty space at either end. Use i64 for
strip coordinates and narrow only visible placements for the protocol.

On a 1000-pixel output with 10-pixel margins and gaps, two columns occupy
485 pixels each. Open a third and the offset advances 495 pixels. Focus the
second and the offset stays put. Focus the first and it returns to zero.
Try `cargo test --test layout two_half_widths` and vary the width in the test.

Slots reserve space independently of client responses. Frame calculation
centers smaller content, crops larger content and intersects the decorated
rectangle with the work area. Empty intersections are hidden. Geometry and
focus are deterministic. Navigation is constant time, lookup and arrangement
are linear, and arrangement streams results without building a new list.

An explicit height may be a ratio or logical pixels. Each row first receives
one pixel. Honor requested sizes if they fit and share the rest among automatic
rows. When requests exceed available space, scale the extra pixels in proportion
and carry integer division remainders into the next requested row. If every
row has a fixed preference, unused space stays below the stack. Width and
height include borders. Super+0 returns to the configured width and automatic
height.

Width presets use the same margin and gap calculation as arrangement. Compare
the current slot including both borders with the preset widths in logical
pixels. A drag, keyboard resize or transfer changes that starting point.
There is no separate preset index to keep in sync. If multiple ratios resolve
to one pixel width, a single step skips them. The selected preference remains
a ratio for future output changes.

Carrying a tile between workspaces or outputs preserves the source column's
width preference and the row's own height preference. The new column resolves
ratios against the destination work area. A pixel preference can shrink to
fit a smaller output and recover its original size on return. Any remaining
rows keep their column width.

Each desktop workspace wraps the strip and an ordered list of floating
windows. A window belongs to exactly one of the two. New floats start
centered at 60% of the work area's width and height. Keyboard navigation
cycles floats when that layer has focus. The focused window is raised.
Floating offsets are measured from the work area origin. Clamp the emitted
rectangle on smaller outputs and preserve the preference across transfers.
Toggling back to tiled creates a new column.

Floating windows can advertise preferred minimum and maximum content
dimensions. The layout adds borders when comparing those bounds with the
requested outer size, fits the result inside the work area and then centers
or clamps the position. A maximum width of 520 with a two-pixel border on
each side permits an outer width of 524. When dragging a leading edge,
apply the limit before moving that edge so the opposite side stays put.
The application can change or remove its limits without replacing the
workspace's saved size. A window larger than the available area can still
be clipped. A tiled window keeps the column width and row allocation so
its preferences cannot displace its neighbors.

The desktop accepts one-time placement preferences for new windows. A live
parent supplies the initial output and workspace, including when the parent
was hidden. By default a child floats and a top-level window tiles. An explicit
workspace or mode overrides the corresponding default. The new window takes
focus. Closing a focused child returns focus to its parent only if the parent
still belongs to the selected workspace. Missing parents are harmless.

## Try the layout in the screenshots

The [left](images/scroll-left.png) and [right](images/scroll-right.png)
views show one 1280×720 output. The first terminal displays the example
config. The session itself used these rules to mix fixed and relative sizes.

```lua
local wadi = require("wadi")
wadi.layout { gaps = 12, margin = 14, default_column_width = 0.45 }
wadi.rule { app_id = "config", width_px = 620 }
wadi.rule { app_id = "probe", width_px = 460 }
```

In [a window](running.md#in-a-window) with this configuration, open `foot -a config`, then `foot -a probe`,
then another Foot window. Press Super+Comma to stack the third below the
second. Open one more window. Press Super+H twice, then Super+L twice.
Watch the border follow focus and the middle stack move as a unit. The
terminal backgrounds and text come from Foot and the programs inside it.
