# 10. One standard WM with layouts, and an engine that knows no desktop

**Accepted by the owner on 31 December 2026.** Of this, the engine as a crate of its
own (A01), a canvas that tests it (A02), and a host that reads nothing but the decision (the
second part of A03) are built. The [roadmap](../roadmap.md#wm-redesign) orders the steps A01 to A11.

The engine gets smaller and knows no particular idea of a desktop. One complete WM ships
with Wadi and takes interchangeable layouts. Libraries are optional. That gives two ways
to extend Wadi:

- **A layout** arranges windows inside the standard WM. In Lua it can be one function.
- **A WM of your own** replaces everything above the engine and needs none of our
  libraries.

## Why

- Floating exists three times: as a layer of scrolling, in Rust and in Lua. Workspaces
  for the last two cost 395 and 280 lines, maximize another 193 and 149.
- The engine and scrolling imported each other before A01, so nobody could use one alone.
- One new event needs five definitions between the host and Lua. Reporting workspaces
  touched 16 files and maximize 23.
- Another arrangement of windows needs a whole WM today, with its own focus, displays
  and dialogs.

## The parts

```text
host         displays, input, drawing, lock, fullscreen
  │ events           ▲ one decision
  ▼                  │
engine       windows, displays, checks, recovery, last resort       crates/engine
  │
  ├─ standard WM     workspaces, displays, floating, rules, actions  crates/standard
  │    └─ layouts    scrolling, tiling, floating, yours in Rust or Lua
  │
  └─ your own WM     anything, in Rust or Lua

kit          workspaces, floating, nearest window, strip             crates/kit
             Uses the engine's types only. Only WMs and layouts use it
```

- **Dependencies point one way.** The engine needs only the standard library. The kit
  needs the engine, and the standard WM needs both. The compiler refuses the reverse.
- **The host reads nothing but the decision.** It holds the places, which windows are
  minimized, the stacking order, the focus, the active display, whether the WM accepts a
  grab, and groups for bars. A window that it leaves out is hidden. The active display is
  that of the focused window unless the WM names another.
- **A definition declares what is fixed**: settings, actions, and whether the WM can
  maximize and minimize.
- **A WM gets no raw input**, only wishes and grabs. There is one seat, so nothing names
  one.
- **Groups are the only trace of a desktop in the engine.** They are today's list of
  workspaces for bars. The engine draws no conclusion from it.
- **One indirect call per event and one per arrangement.** No Lua runs while drawing.

## The interfaces

These are sketches. Each milestone settles the details.

```rust
trait Wm {
    type Action;
    type Settings: PartialEq;
    /// Take in one event. True asks for a new decision.
    fn update(&mut self, now: &Now, event: Event<Self::Action>) -> Result<bool>;
    fn decide(&mut self, now: &Now, out: &mut Decision) -> Result<()>;
    // Optional: save and restore.
}

enum Event<A> {
    // Facts that `now` already contains.
    Opened(WindowId), Changed(WindowId), Closed(WindowId), Displays,
    // What the user or an app wants.
    Focus(WindowId), Reveal(WindowId), Action(A),
    Maximize(WindowId, bool), Minimize(WindowId), Show(Group),
    // Without a window, the background. Without edges, a move.
    Grab(Option<WindowId>, Edges), Drag(i32, i32), Release,
}

trait Layout {
    fn insert(&mut self, tile: Tile);
    fn remove(&mut self, id: WindowId) -> Option<Tile>;
    fn focus(&mut self, id: WindowId);
    /// The layout chooses the next one after a removal.
    fn focused(&self) -> Option<WindowId>;
    /// For the layout that follows.
    fn order(&self) -> Vec<WindowId>;
    /// For a reload that can still be refused.
    fn copy(&self) -> Result<Box<dyn Layout>>;
    fn arrange(&mut self, room: &Room, out: &mut Vec<Place>) -> Result<()>;
    // Optional: focus and move by direction, resize, maximize, own actions, save and restore.
}
```

Each workspace has its own layout and keeps the state of every layout it used. A wrapper
called `List` turns one `arrange` function into a complete layout. If a layout fails,
only its workspace changes to scrolling.

Some rules do not show in the sketches:

- `now` still has the old window during `Changed` and `Closed`.
- A WM hears `Drag` only between a `Grab` that it accepted and exactly one `Release`. The
  engine sends that `Release` too when the window closes. A new WM starts without a grab.
- Without a display a focus counts as none. Lua sees only displays with a usable area.
- An action is the ID of its WM or layout, its place in that list, and an optional number
  or size.

The configuration names one or more layouts. With a single one it reads as today.

```lua
wadi.use(wadi.plugin("scrolling"), wadi.plugin("main_stack"))
wadi.bind("Super+Y", wadi.next_layout)
```

### A layout, as a community developer writes it

```lua
return {
  id = "main_stack", version = 2, kind = "layout",
  fields = { { name = "main_width", kind = "size", default = 0.6,
               description = "Width of the main window" } },
  arrange = function(l)              -- windows in order and an area in, rectangles out
    if #l.windows == 1 then return { l.area } end
    local main, rest = l.cut(l.area, l.state.width or l.settings.main_width)
    return { main, table.unpack(l.rows(rest, #l.windows - 1)) }
  end,
  -- Optional from here on.
  resize = function(l, dx)
    l.state.width = (l.state.width or l.settings.main_width) + dx / l.area.width
  end,
  actions = { make_main = function(l) l.swap(l.focus, 1) end },
}
```

### A WM that uses none of our libraries

Windows lie on an endless plane, and the display is a view that moves over it.

```lua
local s = { x = 0, y = 0, at = {} }  -- Wadi saves this, so it survives a crash
local hold                           -- what the mouse holds

local function update(now, e)
  if e.kind == "opened" then
    s.at[e.id], s.focus = { x = s.x + 60, y = s.y + 60 }, e.id
  elseif e.kind == "closed" then
    s.at[e.id] = nil
    if s.focus == e.id then s.focus = now.stack[#now.stack] end
  elseif e.kind == "focus" then
    s.focus = e.id
  elseif e.kind == "grab" then       -- a window, or the background if there is no ID
    local it = s.at[e.id] or s
    hold = { it = it, x = it.x, y = it.y, sign = e.id and 1 or -1 }
  elseif e.kind == "drag" then
    hold.it.x, hold.it.y = hold.x + hold.sign * e.dx, hold.y + hold.sign * e.dy
  elseif e.kind == "release" then
    hold = nil
  end
  return true                        -- ask me to decide again
end

local function decide(now)
  local display, out = now.outputs[1], { windows = {}, focus = s.focus, grab = hold ~= nil }
  if not display then return out end
  local left, top = display.usable.x - s.x, display.usable.y - s.y
  for i, w in ipairs(now.windows) do
    local at = s.at[w.id]
    out.windows[i] = { id = w.id, output = display.id, x = left + at.x, y = top + at.y,
      width = math.max(400, w.hints.width), height = math.max(300, w.hints.height) }
  end
  return out
end

return { id = "canvas", version = 2, state = s, update = update, decide = decide,
         actions = { go_home = function() s.x, s.y = 0, 0 return true end } }
```

Both ran against small stand-ins, not in Wadi. They need more than today's Lua offers:
a state with decimal numbers and with tables inside tables.

## What the owner decided

| Question | Decision |
|---|---|
| Input | No raw input for plugins. New: a grab can start on the background |
| One WM per session | One at a time, replaceable at any moment. Changing a layout does not replace the WM |
| Rust plugins | A crate compiled into someone's own Wadi, with one line to register it. Lua is the easy way to share. Nothing is loaded while Wadi runs |
| Workspaces | They belong to WMs. The engine keeps the list for bars, renamed `Group` |
| Safety net | The same WM, then default scrolling with fixed settings and no Lua, then a tiny WM in the engine that shows one window at a time |
| Shared shortcuts | A known action that the WM or layout lacks does nothing, and `wadi --check-config` lists it. An unknown name stays an error |
| The owner's files | All three setups work unchanged. `main_stack` runs as it is until the last step, and the owner decides about a converted one |
| River | Its adapter stays through A02. A03 tags the last version and removes it |
| Three more layout functions | `focused`, `order` and `copy`, which an independent review found missing. Accepted on 1 January 2027 |

## What it costs

- There is one more interface to learn and to keep.
- A bug in the standard WM touches every layout.
- A shortcut that does nothing is easier to overlook than an error.
- A WM in Lua changes once, to version 2.
- Until the redesign is merged, a fix may have to go to two branches.
- From A11 on the interface is a promise to others.

Today one decision of scrolling takes 0.5 to 1.8 µs embedded and 13 to 19 µs through the
worker. Lua floating takes 31 to 86 µs with three windows and about 410 µs with twenty. A
120 Hz frame lasts 8,300 µs. One more indirect call per arrangement should not show. That
is a guess until A05 measures it.

## Alternatives

- **Only whole WMs, as today.** Every new one repeats workspaces, floating and dialogs.
- **Layouts inside the engine.** It would then need workspaces, which
  [decision 7](0007-wm-factory.md) rejected.
- **Loading Rust plugins while Wadi runs.** Rust promises no stable binary interface, and
  a fault would happen inside Wadi.
- **Each WM as a program of its own.** It needs a public protocol. That can come later.
- **Keeping River.** Its adapter and its test suite are 3,905 lines, and every change to
  the engine has to be made there too.

## What it replaces

| Decision | Change | In |
|---|---|---|
| [2](0002-workspaces.md) | Workspaces are no longer handed to another WM. Layouts share one WM, which keeps them | A11 |
| [4](0004-scrolling-contract.md) | Scrolling stays the default, but is no longer the last step of recovery | A04 |
| [6](0006-own-compositor.md) | River is no longer a reference or a default | A03 |
| [7](0007-wm-factory.md) | An action that the WM lacks is no longer an error. Its next steps are the milestones here | A06 |
| [9](0009-restoring-a-wm.md) | A third quick failure leads to the last resort instead of a stop | A04 |

## Details that followed

These came up while writing and reviewing the milestones and are not decisions of the
owner. They can change with evidence.

- The rules below the sketches come from the same review. Today's behavior and the two
  examples need them.
- A layout built on `List` gets `focused`, `order` and `copy` for free.
- A WM without saved state hears `Displays`, then `Opened` for each window, then which one
  had the focus. It needs no separate start function (A10).
- A focused window out of sight then gets no keys. Today the whole decision is refused, and
  that stays so until A10.
- Handing workspaces over ends in A11 and not when floating becomes a layout in A08. The owner's
  `tiling` setup is a WM of its own until then, and would reset them.
- The interface can change freely until A11.

Zoom, tab bars and one window across two displays need work in the host first. They are not
part of this.
