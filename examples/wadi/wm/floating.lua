-- Configuration runs here. Wadi loads the implementation in its own VM.
local wadi = require("wadi")
return {
    new = function()
        return wadi.lua("wadi/wm/floating/policy.lua")
    end,
}
