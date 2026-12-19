-- Lua runs finalizers with hooks disabled. A close handler may also run
-- while unwinding an instruction hook. Keep both outside the config API.
local setmeta, kind, get, raise = setmetatable, type, rawget, error
function setmetatable(object, meta)
    if kind(meta) == "table" and (get(meta, "__gc") ~= nil or get(meta, "__close") ~= nil) then
        raise("Wadi does not support __gc or __close handlers", 2)
    end
    return setmeta(object, meta)
end

-- A native xpcall message handler can itself fail inside the instruction
-- hook. Run it under a separate protected call after the first one returns.
local protect = pcall
local function handle(handler, ok, ...)
    if ok then
        return true, ...
    end
    local handled, value = protect(handler, (...))
    if handled then
        return false, value
    end
    return false, "error in error handling"
end

function xpcall(f, handler, ...)
    if kind(handler) ~= "function" then
        raise("xpcall expects a message handler", 2)
    end
    return handle(handler, protect(f, ...))
end
