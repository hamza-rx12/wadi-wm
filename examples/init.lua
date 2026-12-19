local wadi = require("wadi")

wadi.layout {
    gaps = 10,
    margin = 10,
    border = 2,
    default_column_width = 0.5,
    center_focused_column = true,
}

wadi.animation { enabled = false, duration = 180, easing = "ease_out_cubic" }

wadi.bind("Super+H", wadi.focus_left)
wadi.bind("Super+L", wadi.focus_right)
wadi.bind("Super+Return", function()
    wadi.spawn("foot", "-T", "Wadi terminal")
end)
