# 2. Number workspaces independently on each output

**Accepted.** Super+1 through Super+9 select a number on the active output.
Shift carries the focused window. Super+Page Up and Super+Page Down cycle
occupied workspaces in numeric order, wrapping at the ends. Lua can address
higher positive numbers directly.

This keeps a workspace shortcut predictable when a second screen is attached.
A global number would also need to decide whether a shortcut moves focus to
another monitor or takes its workspace. Here Super+O explicitly changes
outputs in connection order. Add Shift to move a window or Ctrl to move
a whole workspace. Movement follows the destination.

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

Run `cargo test --test desktop` for focus, sizing and collision cases.
The [output scenarios](../testing.md) also cover scale, rotation and a
window opening without a connected output.
