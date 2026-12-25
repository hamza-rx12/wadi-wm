-- Windows that overlap freely, all on one workspace.
local wadi = require("wadi")

local wm = wadi.plugin("floating")
wm.default_width = 0.6
wm.default_height = 0.7
wm.snap_distance = 12
wadi.use(wm)

require("appearance")
require("keybindings")
