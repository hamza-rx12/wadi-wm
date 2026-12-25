-- A first try in a console of its own, see docs/tty.md.
local wadi = require("wadi")

wadi.output("eDP-1", { scale = 1.6 })

wadi.touchpad { natural_scroll = true }
wadi.swipe(3, "up", wadi.workspace_down)
wadi.swipe(3, "down", wadi.workspace_up)
wadi.swipe(3, "left", wadi.focus_right, { repeating = true })
wadi.swipe(3, "right", wadi.focus_left, { repeating = true })

-- A short trial needs no locking, and no lock program may be installed yet.
wadi.idle { lock = false, displays_off = false, displays_off_locked = false }
wadi.lock_screen { before_sleep = false }
wadi.lid(false)
