local wadi = require("wadi")
local wm = wadi.plugin("floating_rust")
wm.snap_distance = 12
wadi.use(wm)

wadi.bind("Super+Shift+H", wadi.action("move_left"))
wadi.bind("Super+Shift+L", wadi.action("move_right"))
wadi.bind("Super+Space", wadi.action("bring_to_front"))
