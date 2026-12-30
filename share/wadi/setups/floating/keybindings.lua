-- Every shortcut of this setup. Super with the left mouse button moves a window,
-- with the right one it resizes it.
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
wadi.bind("Super+Shift+H", wadi.action("move_left"))
wadi.bind("Super+Shift+J", wadi.action("move_down"))
wadi.bind("Super+Shift+K", wadi.action("move_up"))
wadi.bind("Super+Shift+L", wadi.action("move_right"))
wadi.bind("Super+Space", wadi.action("bring_to_front"))

-- Sizes. These move the right and the bottom edge.
wadi.bind("Super+minus", wadi.action("narrow"))
wadi.bind("Super+equal", wadi.action("widen"))
wadi.bind("Super+Shift+minus", wadi.action("shrink"))
wadi.bind("Super+Shift+equal", wadi.action("grow"))

-- Fill the display, or put away and bring back the last one that was put away.
wadi.bind("Super+M", wadi.action("toggle_maximized"))
wadi.bind("Super+N", wadi.action("minimize"))
wadi.bind("Super+Shift+N", wadi.action("restore_minimized"))

-- Workspaces. With Shift, the focused window comes along.
for number = 1, 9 do
    wadi.bind("Super+" .. number, wadi.action("workspace_" .. number))
    wadi.bind("Super+Shift+" .. number, wadi.action("move_to_workspace_" .. number))
end
wadi.bind("Super+Page_Up", wadi.action("previous_workspace"))
wadi.bind("Super+Page_Down", wadi.action("next_workspace"))

-- Displays.
wadi.bind("Super+O", wadi.action("focus_next_output"))
wadi.bind("Super+Shift+O", wadi.action("move_to_next_output"))
wadi.bind("Super+Ctrl+O", wadi.action("move_workspace_to_next_output"))

-- Volume, brightness and screenshots. The first two also work while locked.
local hold = { repeating = true, locked = true }
wadi.bind("XF86AudioRaiseVolume", { "wpctl", "set-volume", "-l", "1", "@DEFAULT_AUDIO_SINK@", "5%+" }, hold)
wadi.bind("XF86AudioLowerVolume", { "wpctl", "set-volume", "@DEFAULT_AUDIO_SINK@", "5%-" }, hold)
wadi.bind("XF86AudioMute", { "wpctl", "set-mute", "@DEFAULT_AUDIO_SINK@", "toggle" }, { locked = true })
wadi.bind("XF86MonBrightnessUp", { "brightnessctl", "set", "5%+" }, hold)
wadi.bind("XF86MonBrightnessDown", { "brightnessctl", "set", "5%-" }, hold)
wadi.bind("Print", { "sh", "-c", 'area=$(slurp) && grim -g "$area" - | wl-copy' })
