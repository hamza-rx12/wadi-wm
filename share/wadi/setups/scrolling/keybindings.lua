-- Every shortcut of this setup.
local wadi = require("wadi")

-- Session.
wadi.bind("Super+Return", { "foot" })
wadi.bind("Super+D", { "fuzzel" })
wadi.bind("Super+Q", wadi.close_window)
wadi.bind("Super+F", wadi.toggle_fullscreen)
wadi.bind("Super+Shift+R", wadi.reload)
wadi.bind("Super+Shift+Escape", wadi.stop)
wadi.bind("Super+Escape", wadi.lock)

-- Focus and move windows.
wadi.bind("Super+H", wadi.focus_left)
wadi.bind("Super+J", wadi.focus_down)
wadi.bind("Super+K", wadi.focus_up)
wadi.bind("Super+L", wadi.focus_right)
wadi.bind("Super+Shift+H", wadi.move_left)
wadi.bind("Super+Shift+J", wadi.move_down)
wadi.bind("Super+Shift+K", wadi.move_up)
wadi.bind("Super+Shift+L", wadi.move_right)

-- Stack a window in the column to its left, or split it out again.
wadi.bind("Super+comma", wadi.stack_left)
wadi.bind("Super+period", wadi.split_right)

-- Sizes. Super+R steps through the widths in init.lua.
wadi.bind("Super+R", wadi.next_column_width)
wadi.bind("Super+minus", wadi.narrow)
wadi.bind("Super+equal", wadi.widen)
wadi.bind("Super+Shift+minus", wadi.shrink)
wadi.bind("Super+Shift+equal", wadi.grow)
wadi.bind("Super+0", wadi.reset_size)

-- Let one window float, and move the focus between both layers.
wadi.bind("Super+Shift+Space", wadi.toggle_floating)
wadi.bind("Super+Space", wadi.switch_layer)

-- Workspaces. Wadi itself binds Super+1 to 9, and with Shift to take the window.
wadi.bind("Super+Page_Up", wadi.previous_workspace)
wadi.bind("Super+Page_Down", wadi.next_workspace)

-- Displays.
wadi.bind("Super+O", wadi.focus_next_output)
wadi.bind("Super+Shift+O", wadi.move_to_next_output)
wadi.bind("Super+Ctrl+O", wadi.move_workspace_to_next_output)

-- Volume, brightness and screenshots. The first two also work while locked.
local hold = { repeating = true, locked = true }
wadi.bind("XF86AudioRaiseVolume", { "wpctl", "set-volume", "-l", "1", "@DEFAULT_AUDIO_SINK@", "5%+" }, hold)
wadi.bind("XF86AudioLowerVolume", { "wpctl", "set-volume", "@DEFAULT_AUDIO_SINK@", "5%-" }, hold)
wadi.bind("XF86AudioMute", { "wpctl", "set-mute", "@DEFAULT_AUDIO_SINK@", "toggle" }, { locked = true })
wadi.bind("XF86MonBrightnessUp", { "brightnessctl", "set", "5%+" }, hold)
wadi.bind("XF86MonBrightnessDown", { "brightnessctl", "set", "5%-" }, hold)
wadi.bind("Print", { "sh", "-c", 'area=$(slurp) && grim -g "$area" - | wl-copy' })
