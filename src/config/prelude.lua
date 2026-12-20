-- Lua runs finalizers with hooks disabled. A close handler may also run
-- while unwinding an instruction hook. Keep both outside the config API.
local setmeta, getmeta, kind, walk, raise = setmetatable, getmetatable, type, next, error
local originals = setmeta({}, {__mode = "k"})

-- Strings share a built-in metatable. Expose its methods without allowing
-- a later assignment to install a close handler on every string.
getmeta("").__metatable = {__index = string}

function setmetatable(object, meta)
    if kind(meta) ~= "table" then
        return setmeta(object, meta)
    end
    -- A check alone lets a script add __close after attachment. Snapshot
    -- the metamethods, preserving references to ordinary method tables.
    local copy = {}
    for key, value in walk, meta do
        if key == "__gc" or key == "__close" then
            raise("Wadi does not support __gc or __close handlers", 2)
        end
        copy[key] = value
    end
    originals[copy] = meta
    return setmeta(object, copy)
end

function getmetatable(object)
    local meta = getmeta(object)
    return originals[meta] or meta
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
