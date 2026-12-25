-- Columns side by side on an endless strip, on numbered workspaces.
local wadi = require("wadi")

local wm = wadi.plugin("scrolling")
wm.gaps = 10
wm.margin = 10
wm.default_column_width = 0.5
wm.column_widths = { 0.333, 0.5, 0.667, 1.0 }
wm.center_focused_column = false
wadi.use(wm)

require("appearance")
require("keybindings")
