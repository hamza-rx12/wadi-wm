-- Borders, title bars and animations.
local wadi = require("wadi")

wadi.layout { border = 2 }
wadi.appearance {
    focused_border = "#70CAC0",
    inactive_border = "#404650",
    title_bars = false,
}
wadi.animation { enabled = false, duration = 180, easing = "ease_out_cubic" }
