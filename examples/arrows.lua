-- A keyboard-driven layout. Keep the default home row keys as aliases.
local wadi = require("wadi")

wadi.layout {
    center_focused_column = true,
}

wadi.bind("Super+T", function() wadi.spawn("foot") end)
wadi.bind("Super+W", wadi.toggle_floating)

-- Focus across columns and up or down through workspaces.
wadi.bind("Super+Ctrl+Left", wadi.focus_left)
wadi.bind("Super+Ctrl+Right", wadi.focus_right)
wadi.bind("Super+Ctrl+Up", wadi.workspace_up)
wadi.bind("Super+Ctrl+Down", wadi.workspace_down)

-- Move a whole column horizontally or one window vertically.
wadi.bind("Super+Ctrl+Shift+Left", wadi.move_left)
wadi.bind("Super+Ctrl+Shift+Right", wadi.move_right)
wadi.bind("Super+Ctrl+Shift+Up", wadi.move_to_workspace_up)
wadi.bind("Super+Ctrl+Shift+Down", wadi.move_to_workspace_down)
