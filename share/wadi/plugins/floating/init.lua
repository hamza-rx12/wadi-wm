-- Windows that overlap freely, on numbered workspaces of each display. Super
-- with a mouse button moves or resizes one.
-- Wadi runs this file in a Lua VM of its own, without access to files or programs.
local min, max = math.min, math.max
local descriptor = {
    id = "floating", version = 1,
    actions = {
        "bring_to_front", "move_left", "move_right", "move_up", "move_down",
        "widen", "narrow", "grow", "shrink", "next_workspace", "previous_workspace",
        "focus_next_output", "move_to_next_output", "move_workspace_to_next_output",
        "toggle_maximized", "minimize", "restore_minimized",
    },
    -- What the buttons of apps and bars can ask for.
    can = {"maximize", "minimize"},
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

-- "workspace_1" to "workspace_9", and the same with the focused window.
local numbers = {}
for number = 1, 9 do
    for _, name in ipairs {"workspace_", "move_to_workspace_"} do
        numbers[name .. number] = {number = number, carry = name ~= "workspace_"}
        table.insert(descriptor.actions, name .. number)
    end
end

-- Numeric keys store the stacking order of all windows. String IDs index requested
-- positions and sizes, including values currently hidden by snapping or a smaller
-- output, and the workspace. A size of zero follows the app or the settings until the
-- user resizes the window. A maximized window fills the screen, and the rest is where
-- it returns to. The last number is zero, or grows with every minimized window.
-- "shown" with the ID of an output is the number of the workspace there. Without
-- outputs, the last one keeps its windows until another takes over.
local state, windows = {active = "", shown = 1}, {}
local drag
-- Whether a dialog is away with its window. Forgotten when that can change.
local gone = {}
local format = "i4i4i4i4I4s1BI2"

local function place(id)
    return string.unpack(format, state[id])
end

local function home(id)
    local _, _, _, _, number, output = place(id)
    return output, number
end

-- Change some of it. Returns whether anything differs.
local function put(id, new)
    local x, y, width, height, number, output, maximized, minimized = place(id)
    local packed = string.pack(format, new.x or x, new.y or y, new.width or width,
        new.height or height, new.number or number, new.output or output,
        new.maximized or maximized, new.minimized or minimized)
    if state[id] == packed then return false end
    if new.minimized then gone = {} end
    state[id] = packed
    return true
end

local function here()
    return state.active, state["shown" .. state.active]
end

-- A window with all that it belongs to, itself first.
local function family(id)
    local left, next_one = #state, id
    return function()
        local this = next_one
        if left == 0 or not this or not state[this] then return end
        left, next_one = left - 1, windows[this].parent
        return this
    end
end

-- Why a window is away. Dialogs go and return with their window.
local function minimized(id)
    local away
    for w in family(id) do
        local _, _, _, _, _, _, _, order = place(w)
        if order > 0 then away = w end
    end
    return away
end

-- The same as a yes or no. Many dialogs in a row are walked only once.
local function away(id)
    local _, _, _, _, _, _, _, order = place(id)
    local parent = windows[id].parent
    if order > 0 or not parent or not state[parent] then return order > 0 end
    if gone[id] == nil then
        gone[id] = false
        gone[id] = away(parent)
    end
    return gone[id]
end

local function visible(id)
    if not state[id] then return false end
    local _, _, _, _, number, output, _, order = place(id)
    if state["shown" .. output] ~= number or order > 0 then return false end
    return not windows[id].parent or not away(id)
end

-- The numbers with windows, in order and as a set.
local function occupied(output)
    local list, set = {}, {}
    for _, id in ipairs(state) do
        local where, number = home(id)
        if where == output and not set[number] then
            set[number] = true
            list[#list + 1] = number
        end
    end
    table.sort(list)
    return list, set
end

local function go(output, number)
    local key = "shown" .. output
    local changed = state.active ~= output or state[key] ~= number
    state.active, state[key] = output, number
    return changed
end

-- Give whole workspaces a new home. A taken number becomes the lowest free one.
local function rehome(from, list, output)
    local _, taken = occupied(output)
    local new, free = {}, 1
    for _, number in ipairs(list) do
        while taken[free] do free = free + 1 end
        new[number] = taken[number] and free or number
        taken[new[number]] = true
    end
    for _, id in ipairs(state) do
        local where, number = home(id)
        if where == from and new[number] then put(id, {output=output, number=new[number]}) end
    end
    return new
end

local function connect(live, output)
    if #live.outputs > 1 then
        state["shown" .. output] = 1
        return
    end
    local last, number = here()
    for _, id in ipairs(state) do put(id, {output=output}) end
    state["shown" .. last] = nil
    go(output, number)
end

local function disconnect(live, output)
    local left = live.outputs
    if #left == 0 then return end
    local was_active = state.active == output
    if was_active then
        -- IDs grow, and a longer one is higher.
        local function after(o)
            return #o.id > #output or #o.id == #output and o.id > output
        end
        state.active = left[#left].id
        for i = #left, 1, -1 do
            if after(left[i]) then state.active = left[i].id end
        end
    end
    local shown = state["shown" .. output]
    state["shown" .. output] = nil
    -- The one that was visible chooses its number first.
    local list, set = occupied(output)
    table.sort(list, function(a, b) return a ~= b and (a == shown or b ~= shown and a < b) end)
    local new = rehome(output, list, state.active)
    if was_active and set[shown] then go(state.active, new[shown]) end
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
        if windows[id].focusable and home(id) == state.active and visible(id) then return id end
    end
end

local function raise(id)
    if not id or id == state[#state] or not windows[id] or not windows[id].focusable then return false end
    remove(id)
    state[#state + 1] = id
    return true
end

local function minimize(id)
    if minimized(id) then return false end
    local root, last = id, 0
    for w in family(id) do root = w end
    for _, other in ipairs(state) do
        local _, _, _, _, _, _, _, order = place(other)
        last = max(last, order)
    end
    return put(root, {minimized=min(last + 1, 65535)})
end

-- Bring a window back with its family, above all others. Returns the window, or
-- the dialog of it there that was used last.
local function restore(id)
    if not away(id) then return end
    local back = {}
    for _, other in ipairs(state) do
        if away(other) then back[#back + 1] = other end
    end
    for w in family(id) do put(w, {minimized=0}) end
    for _, other in ipairs(back) do
        if not away(other) then raise(other) end
    end
    local output, number = home(id)
    for i = #state, 1, -1 do
        local where, there = home(state[i])
        if where == output and there == number then
            for w in family(state[i]) do
                if w == id then return state[i] end
            end
        end
    end
end

-- A window opens beside its parent and is shown.
local function open(w)
    windows[w.id], gone = w, {}
    if not state[w.id] then
        if w.parent and state[w.parent] then
            go(home(w.parent))
            restore(w.parent)
        end
        local offset = (1 + #state % 8) * 40
        local output, number = here()
        state[w.id] = string.pack(format, offset, offset, 0, 0, number, output, 0, 0)
        state[#state + 1] = w.id
    end
end

-- Go to a window and raise it.
local function choose(id)
    if not windows[id] or not windows[id].focusable then return false end
    local restored = restore(id)
    id = restored or id
    local moved = go(home(id))
    return raise(id) or moved or restored ~= nil
end

-- Move the focused window and follow it.
local function carry(output, number)
    local id = focus()
    if not id then return false end
    put(id, {output=output, number=number})
    return choose(id)
end

local function cycle(forward)
    local output, number = here()
    local list = occupied(output)
    local next_one, around
    for i = 1, #list do
        local n = list[forward and i or #list + 1 - i]
        if n ~= number then
            around = around or n
            if (n > number) == forward then next_one = next_one or n end
        end
    end
    next_one = next_one or around
    return next_one ~= nil and go(output, next_one)
end

local function next_output(live, action)
    local next_one
    for i, o in ipairs(live.outputs) do
        if o.id == state.active then next_one = live.outputs[i % #live.outputs + 1].id end
    end
    if not next_one or next_one == state.active then return false end
    local number = state["shown" .. next_one]
    if action == "focus_next_output" then return go(next_one, number) end
    if action == "move_to_next_output" then return carry(next_one, number) end
    local from, shown = here()
    local _, set = occupied(from)
    return set[shown] ~= nil and go(next_one, rehome(from, {shown}, next_one)[shown])
end

local function usable(live, id)
    for _, o in ipairs(live.outputs) do
        if o.id == id then return o.usable end
    end
end

-- Where a visible window can be.
local function room(live, id)
    if visible(id) then return usable(live, (home(id))) end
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

local function fits(w, area)
    local width, height = fit_size(w, area.width, area.height, area, 0)
    return width == area.width and height == area.height
end

-- Fill the screen or return. A window that cannot grow so far stays as it is.
local function maximize(live, id, on)
    local area = usable(live, (home(id)))
    if on and area and not fits(windows[id], area) then return false end
    if not put(id, {maximized=on and 1 or 0}) then return false end
    -- Where a drag started belongs to the other size.
    if drag and drag.id == id then drag.over = true end
    return true
end

-- Whether a window is maximized, and fits. The app can set a limit later, and
-- another screen can be larger. It has its normal place meanwhile.
local function filling(w, area)
    local _, _, _, _, _, _, maximized = place(w.id)
    return maximized == 1 and fits(w, area)
end

-- Position, outer size, border, and whether the window is maximized.
local function rect(w, area, settings)
    local x, y, width, height, _, _, maximized = place(w.id)
    if maximized == 1 and fits(w, area) then return 0, 0, area.width, area.height, 0, true end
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
        if w.focusable and visible(w.id) and home(w.id) == state.active then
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
    return put(id, {x=clamp(x), y=clamp(y)})
end

-- Take a maximized window off the edges. It returns to its old size and stays below
-- the pointer.
local function pull(area, d, settings)
    local w, grip = windows[d.id], d.grip
    put(d.id, {maximized=0})
    local _, _, width, height = rect(w, area, settings)
    d.x = d.x + grip.x - grip.x * width // area.width
    d.y = d.y + grip.y - min(grip.y, height // 2)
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
    return put(d.id, {x=x, y=y, width=width, height=height, maximized=0})
end

local function restore_last()
    local last, latest = 0, nil
    for _, id in ipairs(state) do
        local _, _, _, _, _, _, _, order = place(id)
        if order > last then last, latest = order, id end
    end
    return latest ~= nil and choose(latest)
end

local function command(view, name)
    local live, target = view.live, numbers[name]
    if target then
        local output, shown = here()
        if target.number == shown then return false end
        if target.carry then return carry(output, target.number) end
        return go(output, target.number)
    end
    if name == "next_workspace" or name == "previous_workspace" then
        return cycle(name == "next_workspace")
    end
    if name:find("next_output", 1, true) then return next_output(live, name) end
    if name == "restore_minimized" then return restore_last() end
    local id = focus()
    if name == "minimize" then return id ~= nil and minimize(id) end
    if name == "toggle_maximized" then
        if not id then return false end
        local _, _, _, _, _, _, maximized = place(id)
        return maximize(live, id, maximized == 0)
    end
    if name == "bring_to_front" then return raise(id) end
    local area = id and room(live, id)
    if not area then return false end
    local x, y, width, height = rect(windows[id], area, view.settings)
    local by = moves[name]
    if by then return not filling(windows[id], area) and move(id, x + by[1], y + by[2]) end
    by = resizes[name]
    local corner = {right = by[1] ~= 0, bottom = by[2] ~= 0}
    local from = {id=id, x=x, y=y, width=width, height=height, edges=corner}
    return resize(view, area, from, by[1], by[2], 0)
end

-- The result of an event. A drag also ends when its window leaves, since where it
-- started belongs to the area there.
local function changed(result)
    local selected = focus() or false
    if drag then
        local output, number
        if visible(drag.id) then output, number = home(drag.id) end
        if drag.over or output ~= drag.output or number ~= drag.number then
            drag = nil
            return result, selected, false
        end
    end
    return result, selected
end

local function update(view, e)
    local kind, id = e.kind, e.id
    if kind == "open" then
        open(e.window)
        return changed(true)
    elseif kind == "update" then
        windows[e.window.id], gone = e.window, {}
        return changed(true)
    elseif kind == "close" then
        remove(id)
        windows[id], state[id], gone = nil, nil, {}
        return changed(true)
    elseif kind == "focus" then
        return changed((e.reveal or visible(id)) and choose(id))
    elseif kind == "maximize" then
        return changed(maximize(view.live, id, e.on))
    elseif kind == "minimize" then
        return changed(minimize(id))
    elseif kind == "workspace" then
        local _, set = occupied(e.output)
        local exists = state["shown" .. e.output] == e.number or set[e.number]
        return changed(exists and go(e.output, e.number) or false)
    elseif kind == "navigate" then
        local current = focus()
        local area = current and room(view.live, current)
        return changed(area ~= nil and raise(neighbor(view, area, e.direction)))
    elseif kind == "command" then
        return changed(command(view, e.name))
    elseif kind == "begin_drag" then
        local s, area = e.sample, room(view.live, e.sample.id)
        if not area or not windows[s.id].focusable
            or s.area.x ~= area.x or s.area.y ~= area.y
            or s.area.width ~= area.width or s.area.height ~= area.height then return false end
        local x, y = s.x - area.x, s.y - area.y
        if min(x, y) < -2147483648 or max(x, y) > 2147483647 then return false end
        local output, number = home(s.id)
        drag = {id=s.id, x=x, y=y, width=s.width, height=s.height, edges=e.edges,
                grip=e.grip, output=output, number=number}
        return choose(s.id), s.id, true
    elseif kind == "drag" then
        local area = drag and drag.id == id and room(view.live, id)
        if not area then return false end
        if drag.edges then
            return resize(view, area, drag, e.dx, e.dy, view.settings.snap_distance), focus()
        end
        if filling(windows[id], area) then
            local far = max(math.abs(e.dx), math.abs(e.dy)) > view.settings.snap_distance
            if not far then return false, focus() end
            pull(area, drag, view.settings)
        end
        return move(id, drag.x + e.dx, drag.y + e.dy), focus()
    elseif kind == "end_drag" then
        if drag and drag.id == id then drag = nil end
        return false
    end
    if kind == "connect" then connect(view.live, e.output.id) end
    if kind == "disconnect" then disconnect(view.live, id) end
    -- Output lifecycle changes invalidate the submitted grab geometry.
    drag = nil
    return true, focus() or false, false
end

local function propose(view)
    local live, targets, workspaces = view.live, {}, {}
    for _, o in ipairs(live.outputs) do
        workspaces[#workspaces + 1] = {output=o.id, number=state["shown" .. o.id], shown=true}
    end
    for _, o in ipairs(live.outputs) do
        for _, number in ipairs(occupied(o.id)) do
            -- Wadi takes no more than this.
            if number ~= state["shown" .. o.id] and #workspaces < 128 then
                workspaces[#workspaces + 1] = {output=o.id, number=number, shown=false}
            end
        end
    end
    for _, w in ipairs(live.windows) do
        local area = room(live, w.id)
        if area then
            local x, y, width, height, b, maximized = rect(w, area, view.settings)
            targets[#targets + 1] = {id=w.id, output=home(w.id), x=x+area.x, y=y+area.y,
                                     width=width, height=height, border=b, floating=true,
                                     maximized=maximized}
        elseif away(w.id) then
            targets[#targets + 1] = {id=w.id, hidden=true, minimized=true}
        end
    end
    local connected = state["shown" .. state.active] and #live.outputs > 0
    return {
        targets = targets, workspaces = workspaces, hide_rest = true,
        stack = table.move(state, 1, #state, 1, {}),
        active = connected and state.active or nil,
        focus = usable(live, state.active) and focus() or nil,
    }
end

-- Windows stay on the workspaces that another window manager had them on.
local function initialize(live, _, past)
    local first, shown = past.active, {}
    for _, o in ipairs(live.outputs) do
        local key = "shown" .. o.id
        shown[key] = state[key] or past.shown[o.id] or 1
        state[key] = shown[key]
        if o.usable then first = first or o.id end
    end
    if state.active == "" and live.outputs[1] then
        state.active, state.shown = first or live.outputs[1].id, nil
    end
    local output, number = here()
    for _, w in ipairs(live.windows) do
        local new = not state[w.id]
        open(w)
        if new and past.homes[w.id] then put(w.id, past.homes[w.id]) end
        -- It may have gone to the parent.
        go(output, number)
    end
    for key, last in pairs(shown) do state[key] = last end
end

-- For the next window manager. Without outputs, windows have no place.
local function homes()
    local list = {}
    for _, id in ipairs(state) do
        local output, number = home(id)
        if output ~= "" then list[id] = {output=output, number=number} end
    end
    return list
end

return {
    descriptor = descriptor, state = state, initialize = initialize, homes = homes,
    update = update, propose = propose,
}
