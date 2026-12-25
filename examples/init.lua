local wadi = require("wadi")

wadi.layout {
    gaps = 10,
    margin = 10,
    border = 2,
    default_column_width = 0.5,
    center_focused_column = true,
}

wadi.animation {
    enabled = false, duration = 180, easing = "ease_out_cubic",
}
wadi.appearance {
    focused_border = "#70CAC0", inactive_border = "#404650",
}

-- Try opening a scratch terminal with foot -a wadi-scratch
wadi.rule {
    app_id = "wadi-scratch", floating = true,
    width = 0.55, height_px = 420,
}

wadi.bind("Super+H", wadi.focus_left)
wadi.bind("Super+L", wadi.focus_right)
-- Keyboard layout and options for Wadi's own compositor. River ignores them.
-- wadi.keyboard { layout = "us", options = "compose:ralt" }
-- Scale of one monitor in Wadi's own compositor. River ignores it.
-- wadi.output("eDP-1", { scale = 1.6 })
-- Uncomment to repeat direct focus, move and resize shortcuts while held.
-- wadi.keyboard { repeat_delay = 400, repeat_rate = 25 }

wadi.bind("Super+Return", function()
    wadi.spawn("foot", "-T", "Wadi terminal")
end)
