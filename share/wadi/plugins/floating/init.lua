-- Windows that overlap freely. Super with a mouse button moves or resizes one.
-- Wadi runs this file in a Lua VM of its own, without access to files or programs.
local min, max = math.min, math.max
local descriptor = {
    id = "floating", version = 1,
    actions = {
        "bring_to_front", "move_left", "move_right", "move_up", "move_down",
        "widen", "narrow", "grow", "shrink",
    },
    fields = {{
        name = "natural_size", kind = "boolean", default = true,
        description = "Open a window in the size that the app chooses.",
    }, {
        name = "default_width", kind = "size", default = 0.6,
        description = "Width of any other new window: a share of the screen, or pixels.",
    }, {
        name = "default_height", kind = "size", default = 0.7,
        description = "Height of any other new window: a share of the screen, or pixels.",
    }, {
        name = "snap_distance", kind = "integer", min = 0, max = 4096, default = 12,
        description = "Distance in logical pixels for snapping to a usable edge. Zero disables snapping.",
    }},
}

-- Logical pixels that one action moves a window or its right or bottom edge.
local moves = {
    move_left = {-32, 0}, move_right = {32, 0}, move_up = {0, -32}, move_down = {0, 32},
}
local resizes = {
    widen = {64, 0}, narrow = {-64, 0}, grow = {0, 64}, shrink = {0, -64},
}

-- Numeric keys store stacking order. String IDs index requested positions and
-- sizes, including values currently hidden by snapping or a smaller output.
-- A size of zero follows the app or the settings until the user resizes the window.
local state, windows = {}, {}
local drag

local function open(w)
    windows[w.id] = w
    if not state[w.id] then
        local offset = (1 + #state % 8) * 40
        state[w.id] = string.pack("i4i4i4i4", offset, offset, 0, 0)
        state[#state + 1] = w.id
    end
end

local function remove(id)
    for i, other in ipairs(state) do
        if other == id then
            table.remove(state, i)
            return
        end
    end
end

local function focus()
    for i = #state, 1, -1 do
        local id = state[i]
        if windows[id].focusable then return id end
    end
end

local function raise(id)
    if not id or id == state[#state] or not windows[id] or not windows[id].focusable then return false end
    remove(id)
    state[#state + 1] = id
    return true
end

local function screen(live)
    for _, output in ipairs(live.outputs) do
        if output.usable then return output.usable, output.id end
    end
end

local function snap(value, limit, distance)
    local pos = min(max(0, value), limit)
    if min(pos, limit - pos) > distance then return pos end
    return pos <= limit - pos and 0 or limit
end

local function border(width, height, requested)
    return min(requested, (min(width, height) - 1) // 2)
end

-- Fit an outer size into the area and the limits of the app.
local function fit_size(w, width, height, area, wanted)
    local h = w.hints
    local edges = 2 * border(area.width, area.height, wanted)
    local function fit(preferred, lower, limit)
        if lower > 0 then preferred = max(preferred, lower + edges) end
        return min(limit, preferred)
    end
    width = fit(width, h.min_width, area.width)
    height = fit(height, h.min_height, area.height)
    local b = border(width, height, wanted)
    if h.max_width > 0 then width = min(width, max(h.min_width, h.max_width) + 2*b) end
    if h.max_height > 0 then height = min(height, max(h.min_height, h.max_height) + 2*b) end
    return width, height, b
end

local function share(size, available)
    if type(size) == "table" then return size.pixels end
    return available * math.floor(size * 1000 + 0.5) // 1000
end

local function rect(w, area, settings)
    local x, y, width, height = string.unpack("i4i4i4i4", state[w.id])
    local own = w.hints
    if width == 0 and settings.natural_size and own.width > 0 and own.height > 0 then
        width, height = own.width + 2*settings.border, own.height + 2*settings.border
    elseif width == 0 then
        width = share(settings.default_width, area.width)
        height = share(settings.default_height, area.height)
    end
    local b
    width, height, b = fit_size(w, width, height, area, settings.border)
    return snap(x, area.width - width, settings.snap_distance),
           snap(y, area.height - height, settings.snap_distance), width, height, b
end

-- A squared distance between doubled centers can take 65 bits. Split
-- before multiplying so even extreme logical outputs compare exactly.
local function distance(dx, dy)
    dx, dy = math.abs(dx), math.abs(dy)
    local a, b = dx >> 16, dy >> 16
    local c, d = dx & 65535, dy & 65535
    local low = ((a*c + b*d) << 17) + c*c + d*d
    return a*a + b*b + (low >> 32), low & 0xffffffff
end

local function neighbor(view, area, direction)
    local current = focus()
    if not current then return end
    local function center(w)
        local x, y, width, height = rect(w, area, view.settings)
        return 2*x + width, 2*y + height
    end
    local x, y = center(windows[current])
    local best, high, low
    -- Live order is ascending ID, so keep the first equal distance.
    for _, w in ipairs(view.live.windows) do
        if w.focusable then
            local u, v = center(w)
            local dx, dy = u - x, v - y
            if (direction == "left" and dx < 0) or (direction == "right" and dx > 0)
                or (direction == "up" and dy < 0) or (direction == "down" and dy > 0) then
                local hi, lo = distance(dx, dy)
                if not best or hi < high or (hi == high and lo < low) then
                    best, high, low = w.id, hi, lo
                end
            end
        end
    end
    return best
end

local function move(id, x, y)
    local function clamp(n) return min(2147483647, max(-2147483648, n)) end
    local _, _, width, height = string.unpack("i4i4i4i4", state[id])
    local next_place = string.pack("i4i4i4i4", clamp(x), clamp(y), width, height)
    if state[id] == next_place then return false end
    state[id] = next_place
    return true
end

-- Resize one axis. The opposite edge stays, and an edge close to the border of
-- the screen stops there. Returns the wanted length and the room for it.
local function stretch(start, length, delta, leading, trailing, limit, distance)
    if leading then
        if start + delta <= distance then delta = -start end
        return max(32, length - delta), min(start + length, limit)
    end
    if trailing then
        local gap = limit - start - length
        if gap - delta <= distance then delta = gap end
        length = max(32, length + delta)
    end
    return length, limit - start
end

local function resize(view, area, d, dx, dy, distance)
    local e, w, s = d.edges, windows[d.id], view.settings
    local width, wide = stretch(d.x, d.width, dx, e.left, e.right, area.width, distance)
    local height, high = stretch(d.y, d.height, dy, e.top, e.bottom, area.height, distance)
    width, height = fit_size(w, width, height, {width=wide, height=high}, s.border)
    local x = e.left and d.x + d.width - width or d.x
    local y = e.top and d.y + d.height - height or d.y
    -- A press without a real change must not fix a size.
    local a, b, c, h = rect(w, area, s)
    if a == x and b == y and c == width and h == height then return false end
    local place = string.pack("i4i4i4i4", x, y, width, height)
    if state[d.id] == place then return false end
    state[d.id] = place
    return true
end

local function update(view, e)
    local kind, id = e.kind, e.id
    local area = screen(view.live)
    if kind == "open" then
        open(e.window)
    elseif kind == "update" then
        windows[e.window.id] = e.window
    elseif kind == "close" then
        remove(id)
        windows[id], state[id] = nil, nil
        if drag and drag.id == id then drag = nil end
    elseif kind == "focus" then
        return raise(id), focus()
    elseif kind == "navigate" then
        return area ~= nil and raise(neighbor(view, area, e.direction)), focus()
    elseif kind == "command" then
        id = focus()
        if e.name == "bring_to_front" then return raise(id), id end
        if not area or not id then return false end
        local x, y, width, height = rect(windows[id], area, view.settings)
        local by = moves[e.name]
        if by then return move(id, x + by[1], y + by[2]), id end
        by = resizes[e.name]
        local corner = {right = by[1] ~= 0, bottom = by[2] ~= 0}
        local from = {id=id, x=x, y=y, width=width, height=height, edges=corner}
        return resize(view, area, from, by[1], by[2], 0), id
    elseif kind == "begin_drag" then
        local s = e.sample
        if not area or not windows[s.id] or not windows[s.id].focusable
            or s.area.x ~= area.x or s.area.y ~= area.y
            or s.area.width ~= area.width or s.area.height ~= area.height then return false end
        local x, y = s.x - area.x, s.y - area.y
        if min(x, y) < -2147483648 or max(x, y) > 2147483647 then return false end
        drag = {id=s.id, x=x, y=y, width=s.width, height=s.height, edges=e.edges}
        return raise(s.id), s.id, true
    elseif kind == "drag" then
        if not drag or drag.id ~= id then return false end
        if drag.edges then return area ~= nil and resize(view, area, drag, e.dx, e.dy, view.settings.snap_distance), focus() end
        return move(id, drag.x + e.dx, drag.y + e.dy), focus()
    elseif kind == "end_drag" then
        if drag and drag.id == id then drag = nil end
        return false
    else
        -- Output lifecycle changes invalidate the submitted grab geometry.
        drag = nil
        return true, focus(), false
    end
    return true, focus()
end

local function propose(view)
    local area, output = screen(view.live)
    local result = {stack=table.move(state, 1, #state, 1, {}), hide_rest=true, active=output}
    if not area then return result end
    result.focus, result.targets = focus(), {}
    for i, w in ipairs(view.live.windows) do
        local x, y, width, height, b = rect(w, area, view.settings)
        result.targets[i] = {id=w.id, output=output, x=x+area.x, y=y+area.y,
                             width=width, height=height, border=b, floating=true}
    end
    return result
end

return {
    descriptor = descriptor, state = state,
    initialize = function(live)
        for _, w in ipairs(live.windows) do open(w) end
    end,
    update = update, propose = propose,
}
