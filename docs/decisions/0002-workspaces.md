# 2. Number workspaces independently on each output

**Accepted.** Super+1 through Super+9 select a number on the active output.
Shift carries the focused window. Super+Page Up and Super+Page Down cycle
occupied workspaces in numeric order, wrapping at the ends. Lua can address
higher positive numbers directly.

Optional vertical navigation uses those same numbers. For example, when
workspaces 1 and 4 contain windows, moving down from 1 visits 4 and then
the empty workspace 5. Another step down stops there until a window opens.
Moving up returns through 4 to 1. Leaving an empty workspace requires no
renumbering. The bottom empty workspace exists only while selected.

This keeps a workspace shortcut predictable when a second screen is attached.
A global number would also need to decide whether a shortcut moves focus to
another monitor or takes its workspace. Here Super+O explicitly changes
outputs in connection order. Add Shift to move a window or Ctrl to move
a whole workspace. Movement follows the destination.

The optional directional actions use the [logical rectangles](../protocols.md)
reported before manage_start. Wadi looks beyond the requested edge, ignoring
outputs with no usable area. A screen directly across from any part of the
current screen takes priority over diagonal screens. Within each group the
shortest distance between rectangles wins. Ties favor alignment of the centers
across the travel axis and then the lower output ID. Panel reservations never
shift an edge. If there is no candidate the action does nothing.

Each screen retains nonempty workspaces with their own layout and scroll
position. Leaving an empty workspace discards it. Moving a single tile
creates a column with the source width and row height preferences. Moving
the entire workspace keeps all columns and floats intact. A number collision
picks the lowest free positive number on the destination. For example,
moving workspace 2 to a screen with populated 1 and 2 creates workspace 3.

When an output disappears, surviving screens retain their own workspaces.
The active surviving screen accepts the displaced ones. If the removed
screen was active, Wadi follows its current populated workspace. Removing
the final output parks the desktop until another logical output arrives.
Wadi has no persistent hardware identity map, so reconnecting a monitor
does not send workspaces back automatically.

## Another window manager takes over

Windows stay on their workspaces, and each display keeps showing the same one, unless the
focused window is on another. The engine still knows no workspaces. It asks the outgoing policy once where each window
belongs and gives the answer to the next one. Reporting this with every decision would
also survive a crash, but costs time on each event for something rarely needed.

A policy without workspaces passes on what it found. A window that opened meanwhile goes
to the shown workspace, or to its parent. Positions, sizes, column order and minimized
windows are not carried over. Recovery after a failure still puts everything on
workspace 1, where the user can see it. So does a switch while no display is connected.

Run `cargo test --test desktop` for focus, sizing and collision cases.
The [output scenarios](../testing.md) also cover scale, rotation and a
window opening without a connected output.
