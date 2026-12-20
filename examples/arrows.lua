-- A keyboard-driven layout. Keep the default home row keys as aliases.
local wadi = require("wadi")

wadi.layout {
    center_focused_column = true,
    column_widths = { 0.45, 0.60, 0.75, 0.90, 1.0 },
}

wadi.bind("Super+T", function() wadi.spawn("foot") end)
wadi.bind("Super+W", wadi.toggle_floating)

-- Keep both directions next to each other and give reload its own key.
wadi.bind("Super+R", wadi.next_column_width)
wadi.bind("Super+Shift+R", wadi.previous_column_width)
wadi.bind("Super+Ctrl+R", wadi.reload)

-- Join the neighboring column or split the selected row out of a stack.
wadi.bind("Super+bracketleft", wadi.stack_or_split_left)
wadi.bind("Super+bracketright", wadi.stack_or_split_right)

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

-- Alt targets a monitor. Shift carries the window, Ctrl+Shift the workspace.
for _, key in ipairs({ "Left", "Right", "Up", "Down" }) do
    local side = key:lower()
    wadi.bind("Super+Alt+" .. key, wadi["focus_output_" .. side])
    wadi.bind("Super+Alt+Shift+" .. key, wadi["move_to_output_" .. side])
    wadi.bind("Super+Alt+Ctrl+Shift+" .. key, wadi["move_workspace_to_output_" .. side])
end
