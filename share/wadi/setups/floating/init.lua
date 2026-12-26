-- Windows that overlap freely, all on one workspace.
local wadi = require("wadi")

local wm = wadi.plugin("floating")
wm.natural_size = true -- Windows open in the size that their app chooses.
wm.snap_distance = 12
wadi.use(wm)

require("appearance")
require("keybindings")
