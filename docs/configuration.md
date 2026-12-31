# Lua configuration

Wadi reads the user's [XDG config home](https://specifications.freedesktop.org/basedir/latest/)
at `$XDG_CONFIG_HOME/wadi/init.lua`. Empty, relative or absent XDG_CONFIG_HOME
falls back to `$HOME/.config/wadi/init.lua`. A missing file selects defaults.
An invalid file at this location prints a diagnostic and selects defaults at startup.
Run this without a Wayland connection before trying the [example](../examples/init.lua).

```sh
target/release/wadi --check-config examples/init.lua
target/release/wadi --check-config
```

Use `local wadi = require("wadi")`. Lua 5.5 modules alongside init.lua can
be loaded with `require("keys")` from keys.lua or keys/init.lua. Use trusted
files only. Super+Shift+R or SIGHUP reloads. A valid candidate takes effect
in the next manage sequence. An invalid one leaves the previous bindings,
closures and layout intact. Deleting the default file restores defaults on reload.

### Saving applies

In Wadi's own compositor, saving a file applies it at once. This covers every file
that the configuration used or looked for, such as modules, setups, plugins and
`local/init.lua`, but not the files that a package installed or a module that only a
function of a shortcut loads. A save without a change does nothing. On River, use the shortcut.

```lua
wadi.auto_reload(false) -- only the shortcut reloads
```

With a mistake, the last working configuration stays in use, and a panel at the top
of the screen shows the file, the line and the reason. It goes away when the mistake
is fixed. A click hides it until the next one. The same text is in the log and in
`wadi --check-config`:

```text
wadi: ~/.config/wadi/setups/scrolling/appearance.lua:8: appearance has no option "corner_radios", did you mean "corner_radius"?
  7 |     inactive_border = "#404650",
> 8 |     corner_radios = 12,
  9 |     title_bars = false,
```

A session that starts with a mistake runs with the built-in defaults until it is
fixed. A window manager plugin that keeps failing also leads to the defaults and the
panel. Mistakes that show only when a shortcut runs a function are in the log only.

The panel shows up to three lines of your file, so keep passwords out of the
configuration. The screen lock covers it.

Use `wadi --config FILE` to run a particular configuration, such as
`target/release/wadi --config examples/arrows.lua` in a private River
session. Wadi checks an explicit file before taking control. A missing or
invalid file at startup exits with an error on River. Wadi's own compositor exits
only for a missing one. Both reload methods read that
same path. If it disappears, Wadi keeps the last working configuration.
Modules are relative to the chosen script. The [nested session example](../README.md#try-it)
uses this option without changing the XDG environment for other apps.

The main script and module files must be regular UTF-8 text files up to
1 MiB each. Dotted names such as `require("helpers.keys")` find
`helpers/keys.lua` or `helpers/keys/init.lua`. Wadi replaces the default
[Lua file searcher](https://www.lua.org/manual/5.5/manual.html#pdf-package.searchers)
so probing a named pipe cannot wait for a writer. Module caching and
`package.preload` still work. The same file checks apply to
`package.searchpath`, `loadfile` and `dofile`. The last two require a file
name. They never read stdin. Source is read synchronously, so keep configuration
files on responsive local storage.

## Setups

A setup is a whole named configuration: window manager, shortcuts and
appearance. The main file names the one to use, so trying another never means
replacing `~/.config/wadi`. Every folder is optional. A single `init.lua` keeps
working.

```text
~/.config/wadi/
├── init.lua                  # Names the setup
├── setups/
│   ├── scrolling/
│   │   ├── init.lua          # Window manager and its settings
│   │   ├── appearance.lua    # Loaded with require("appearance")
│   │   └── keybindings.lua
│   └── gaming/init.lua
├── plugins/
│   └── my-tiling/init.lua    # Your own window managers
└── local/init.lua            # Only this computer, such as display scales
```

```lua
-- init.lua
local wadi = require("wadi")
wadi.setup("scrolling")
wadi.bind("Super+F1", wadi.switch_setup("scrolling"))
wadi.bind("Super+F2", wadi.switch_setup("gaming"))
```

How a setup is split into files is up to you. Keep everything it needs in its
folder, and it can be shared by copying that folder.

- `wadi.setup("NAME")` runs `setups/NAME/init.lua` at that line. Later lines of
  the main file win over it, and `local/init.lua` runs last and wins over both.
  Only the main file can choose a setup, and only once. A name has letters,
  digits, `-` and `_`.
- Two calls do not follow that order. `wadi.use` and `wadi.on` for one event
  each work once in the whole configuration, and a second one is an error.
- `wadi.switch_setup("NAME")` returns an action for `wadi.bind`. Create it while
  the configuration loads. A setup that does not exist is an error then. Put
  these shortcuts in the main file, so that every setup has them.
- A switch keeps every window. It lasts until logout, also through a reload or a
  crash of the window manager. It ends earlier if the main file names another
  setup or the switched one is gone when you reload, or if repeated crashes lead to the built-in defaults.
- A mistake in any part rejects the whole load and keeps what runs. A part that
  failed halfway counts even if the main file caught the error with `pcall`.
- `require` and `wadi.lua` in a setup or in `local/` look in its own folder
  first, then next to the main file. Each part gets its own copy of a module.
  Load modules at the top of a file. In a shortcut's function, `require` only
  looks next to the main file.
- `wadi.autostart` programs start at login only. A switch starts none.
- `wadi --check-config` also loads every setup that a switch can lead to.

### Plugins and shipped files

A plugin is a window manager. The setup chooses one and sets its options:

```lua
local wm = wadi.plugin("floating")
wm.snap_distance = 12
wadi.use(wm)
```

`scrolling` and `floating_rust` are part of the program. Every other name is a
folder with an `init.lua`. Wadi looks for `plugins/NAME` in the setup's own
folder, next to the main file, then in `wadi/` below each folder in
`XDG_DATA_DIRS`, normally `/usr/local/share` and `/usr/share`. Setups are found
the same way, without the first step.

- Yours wins over a shipped one of the same name, so an update cannot replace
  it. The name of a built-in plugin is an error.
- An update replaces shipped files. To change one, copy it under a new name:

```sh
wadi --list
wadi --copy-setup scrolling my-scrolling
wadi --copy-plugin floating my-floating
```

Copying takes the one that `wadi --list` shows and never overwrites anything. Wadi ships the setups `scrolling` and
`floating`, and the plugin [`floating`](floating.md).

## During load

Settings take effect only after the whole call passes validation. If Lua
catches a setting error with `pcall`, the previous values stay in place.

- `wadi.layout { ... }` merges supplied fields. Unknown names fail validation.
  Gaps between slots (`gaps`) and outer `margin` default to 10 and accept
  0–4096 logical pixels. The `border` defaults to 2 and accepts 0–256.
  `default_column_width` takes 0.001–1, rounded to thousandths, default 0.5.
  Alternatively set `column_width_px` to 1–65535. Set the boolean
  `center_focused_column` to true for centering. It defaults to false.
- `wadi.layout { column_widths = { 0.45, 0.6, 0.75, 0.9, 1 } }` sets the
  width presets. Supply 1–64 ratios in increasing order, each distinct
  after rounding to thousandths. The defaults are 0.333, 0.5, 0.667 and 1.
  This list leaves the initial column width unchanged.
- `wadi.appearance { focused_border = "#70CAC0", inactive_border = "#404650" }`
  sets the two border colors. The example shows the defaults. Both accept
  opaque `#RRGGBB`. Set `wadi.layout { border = 0 }` to hide borders.
- `wadi.appearance { title_bars = true }` lets apps draw their own title bars in
  [Wadi's own compositor](nested.md#fullscreen-and-title-bars). Without it, apps
  leave them out if they can. It has no effect on River.
- `wadi.appearance { corner_radius = 12 }` rounds the corners of windows and their
  borders in Wadi's own compositor. It takes 0–64 logical pixels. The default 0
  turns it off. It needs a GPU and has no effect on River. See
  [visual effects](effects.md).
- `wadi.appearance { focused_opacity = 1, inactive_opacity = 0.9 }` lets windows
  show what is behind them in Wadi's own compositor. Both take 0.1–1 and default
  to 1, which is opaque. They need a GPU and have no effect on River. See
  [visual effects](effects.md#transparency).
- `wadi.appearance { shadow_size = 24, shadow_opacity = 0.5 }` draws soft shadows
  around windows in Wadi's own compositor. The size takes 0–64 logical pixels, and
  the default 0 turns them off. The opacity takes 0.1–1 and defaults to 0.5. They
  need a GPU and have no effect on River. See [visual effects](effects.md#shadows).
- `wadi.appearance { blur_size = 20 }` blurs what shows through transparent windows
  in Wadi's own compositor. It takes 0–64 logical pixels, and the default 0 turns it
  off. It needs an opacity below 1 and a GPU, and has no effect on River. See
  [visual effects](effects.md#blur).
- `wadi.x11(false)` turns off [X11 apps](nested.md#x11-apps) in Wadi's own
  compositor. They are on by default. A reload applies a change, and turning
  them off closes the open ones.
- `wadi.bind("Super+H", wadi.focus_left)` adds or replaces a binding.
  `wadi.unbind("Super+H")` removes it. Names are case insensitive. Combine
  Super, Shift, Ctrl or Alt with an XKB keysym such as Return, comma or F2.
  Wadi uses the active keyboard layout. The limit is 512 active bindings
  including defaults. Replacing a binding frees its previous callback.
- `wadi.bind("Super+B", { "firefox", "--new-window" })` starts a program, given
  as a list of 1 to 128 strings. There is no shell. All bound programs together
  can take 16 KiB. See [media keys](#media-keys) for its options.

### Keyboard layout and typing

These settings apply to [Wadi's own compositor](nested.md). On River, Wadi
checks them, prints one line saying they have no effect and leaves the
keyboard to River.

```lua
wadi.keyboard {
    layout = "us,fr",
    options = "compose:ralt,grp:alt_shift_toggle",
    typing_rate = 25, typing_delay = 400,
}
```

- `layout`, `variant`, `model` and `options` take comma-separated
  [XKB names](https://xkbcommon.org/doc/current/structxkb__rule__names.html).
  Use at most four layouts and no more variants than layouts. A setting you
  leave out uses `XKB_DEFAULT_*` or the system default. `options = ""`
  selects no options.
- `typing_rate` sets repeats per second in apps, 0 to 100. Zero disables
  repeat. `typing_delay` is the wait in milliseconds, 100 to 5000.

Wadi compiles the keymap while loading. An unknown layout, model or option
rejects the whole configuration and keeps the current one. `wadi
--check-config` reports the same errors.

On reload, a new keymap applies at once. Held keys stay held and their
releases still arrive. Caps Lock, Num Lock and the selected layout reset.
An unchanged keymap keeps all of them. In a layout without Latin letters,
shortcuts use the Latin letter that another configured layout has on that key.
[Recovery](nested.md#failure-handling) keeps the current keyboard settings.

### Monitor scale

This applies to [Wadi's own compositor](nested.md). On River, Wadi checks it
and prints one line saying it has no effect.

```lua
wadi.output("eDP-1", { scale = 1.6 })
```

- The name is the one in `wayland-info -i wl_output`. A name that is not
  connected is kept for when it is. Use up to 16 names.
- `scale` is a number from 1 to 4, rounded to the nearest 120th. An output
  without a setting uses 1. Test outputs have their own defaults.
- A reload applies a new scale at once and keeps every app. A bad value
  rejects the whole configuration and keeps the current one.
  [Recovery](nested.md#failure-handling) keeps the current scales.

See [fractional scale](scale.md) for how apps are drawn.

### Repeating held keys

Shortcuts run once per press by default. To enable repeat for direct
focus, move and resize shortcuts, add this during configuration.

```lua
wadi.keyboard { repeat_delay = 400, repeat_rate = 25 }
```

Hold Super+H to move left immediately, again after 400 ms and then up to
25 times per second. The delay is an integer from 100 to 5000 ms, default
400. The rate accepts integers from 0 to 60 Hz. Zero disables repeat.
These settings affect Wadi shortcuts only. They leave typing in apps alone.

The eligible actions are `focus_left`, `focus_right`, `focus_up`,
`focus_down`, the four corresponding `move_*` actions, `narrow`, `widen`,
`grow` and `shrink`. Bind them directly. A Lua function wrapping one of
these actions still runs only once per press. Launch, close, toggles,
workspace and monitor changes also run once.

Releasing the key, pressing another key, reaching a limit, changing the
layout externally or installing a new configuration cancels repeat.
The next key press starts a new delay. Wadi needs River XKB bindings v2
or later to stop when an unbound key interrupts a shortcut.
In Wadi's own compositor, a changed modifier, a lock, a console switch or a
newly opened window also cancels it. Reaching a limit does not.

### Media keys

```lua
local hold = { repeating = true, locked = true }
wadi.bind("XF86AudioRaiseVolume", { "wpctl", "set-volume", "@DEFAULT_AUDIO_SINK@", "5%+" }, hold)
wadi.bind("XF86AudioLowerVolume", { "wpctl", "set-volume", "@DEFAULT_AUDIO_SINK@", "5%-" }, hold)
wadi.bind("XF86MonBrightnessUp", { "brightnessctl", "set", "5%+" }, hold)
wadi.bind("XF86AudioPlay", { "playerctl", "play-pause" }, { locked = true })
```

- `locked = true` lets the key work while the screen is locked. Only a program
  given as a list may use it, so no Lua or window action can run there. Bind
  only programs that are safe for anyone at the keyboard.
- `repeating = true` runs it again while the key is held, after `repeat_delay`
  and at `repeat_rate`, or 25 times per second if that is unset. The next run
  waits until the previous program has exited. Direct focus, move and resize
  actions accept it too, without turning on repeat for the others.

These two options apply only to Wadi's own compositor. River ignores them and
Wadi says so. The compositor starts these programs itself, so they also work
while the WM worker is stuck. After repeated crashes the
[default shortcuts](nested.md#failure-handling) replace them.

### Touchpad and swipes

```lua
wadi.touchpad { natural_scroll = true }

wadi.swipe(3, "up", wadi.workspace_down)
wadi.swipe(3, "down", wadi.workspace_up)
wadi.swipe(3, "left", wadi.focus_right, { repeating = true })
wadi.swipe(3, "right", wadi.focus_left, { repeating = true })
```

| Touchpad setting | Value |
|---|---|
| `natural_scroll` | Content follows the fingers. |
| `tap` | Tap to click. On unless you set it to `false`. |
| `clickfinger` | Two or three fingers click right or middle, instead of a corner. |
| `disable_while_typing` | Ignore the touchpad while typing. |
| `speed` | Pointer speed, -1 to 1. |
| `scroll_speed` | Scrolling distance, 0.1 to 10 times. |

Any other setting left out keeps libinput's default for the device. A reload applies
to connected touchpads, and one plugged in later gets the same. Mice keep
their own settings.

`wadi.swipe` takes 3 to 5 fingers, the direction the fingers move and any
action that `wadi.bind` accepts. Use `false` to remove one. An action runs once
per swipe, after about 9 mm. With `repeating = true` it runs again every 16 mm
and in reverse when the fingers turn back. A `repeat_rate` turns this on for
direct focus, move and resize actions, as it does for keys. A swipe keeps the
axis it started on. Nothing bound runs under a lock.

Once a number of fingers has a binding, apps no longer see swipes with it.
They get every other swipe, and all pinches and resting fingers.

This applies only to Wadi's own compositor when it drives the display. In a
window, the outer desktop owns the touchpad. River ignores it too and Wadi
says so.

### Locking when idle

These are the defaults, so you only write what you want to change:

```lua
wadi.idle { lock = 300, displays_off = 330, displays_off_locked = 30 }
wadi.lock_screen { program = { "swaylock", "-f" } }
```

Times are whole seconds without input, up to a day. `false` turns one off.

| Setting | Effect |
|---|---|
| `lock` | Start the lock program. |
| `displays_off` | Switch every display off. |
| `displays_off_locked` | The same on a locked screen, counted from the lock or the last input. The earlier of the two times wins. |

Wadi has no password screen of its own. It starts a separate program, by
default [swaylock](https://github.com/swaywm/swaylock), and any program that
speaks `ext-session-lock-v1` works. If the program is not installed, Wadi says
so and does not lock, because nothing could unlock the screen again. The
displays still switch off. See [locking](locking.md) for what a lock promises.

Both actions can have a shortcut. `displays_off` may also work on the lock
screen:

```lua
wadi.bind("Super+Escape", wadi.lock)
wadi.bind("Super+F12", wadi.displays_off, { locked = true })
```

`wadi.on_idle` starts any other program after a time, up to 32 of them. They
run on the lock screen too:

```lua
wadi.on_idle(900, { "systemctl", "suspend" })
```

Any key press, click, scroll or movement switches the displays back on. The
press also reaches the lock screen or the focused window. With at least one
display still on, Wadi leaves the others as they are.

A visible video player can hold every time back. It cannot while its window is
hidden, on another workspace or behind the lock. Time on another console
counts as time away.

**Before sleep.** Wadi also locks when the computer is about to sleep, and
sleep waits until the screen is really locked. This is on by default.
`wadi.lock_screen { before_sleep = false }` turns it off. The lock program must
either stay open or, like `swaylock -f`, exit only once it has locked.

**The laptop lid.** Closed without another display, Wadi locks at once and
switches the panel off. With another display, only the panel goes. Its windows
move to the other display and nothing locks. They
[stay there](decisions/0002-workspaces.md) when the lid opens.
`wadi.lid(false)` turns this off. Whether the computer sleeps is up to logind,
see [the lid and sleep](locking.md#the-lid-and-sleep).

**Staying awake.** Browsers and games often ask for the screen to stay on over
D-Bus. Wadi honours that until the program lets go or exits, but not on the
lock screen or from another console.

Both need the `wadi-helper` program next to `wadi-nested`, see
[sleep and D-Bus](locking.md#sleep-and-d-bus).

If you prefer swayidle or a similar program for everything, turn the three
times and `before_sleep` off and add `wadi.lid(false)`. Such programs still learn how long you have been away, and
[wlopm](https://git.sr.ht/~leon_plickat/wlopm) can switch displays.

All of this needs a Wadi that owns the displays. Inside another desktop, that
desktop locks. River ignores these settings and Wadi says so.

### Starting programs with the session

```lua
wadi.autostart { "waybar" }
```

`wadi.autostart` starts one program per call, once per session. A reload or a
restarted WM never starts it again. If the configuration is broken at login,
the programs start after the first reload that works. Wadi does not restart a
program that exits. River ignores `autostart` and Wadi says so.

## Window rules

```lua
wadi.rule { app_id = "wadi-scratch", floating = true, width = 0.55, height_px = 420 }
wadi.rule { app_id = "wadi-scratch", title = "Logs", workspace = 3 }
wadi.rule { has_parent = true, width_px = 640 }
```

Try `foot -a wadi-scratch -T Logs` in the test session with these rules.
The first two rules combine to open a floating terminal on workspace 3.
Wadi follows the new window. All supplied match fields must match exactly.
Use at least one of `app_id`, `title` or boolean `has_parent`. A missing
string never matches. Clients supply these strings and may change them.
Do not use them as proof of identity.

Supply at least one placement field. Choose a workspace number,
a boolean `floating`, or sizes. For each axis use a ratio (`width` or
`height`, 0.001–1) or pixels (`width_px` or `height_px`, 1–65535).
The last matching rule wins for each field separately. Up to 256 rules
are compiled into Rust data. They run once at initial management, including
when Wadi takes over existing windows. A reload or title change preserves
manual placement. Without overrides, dialogs follow their parent's workspace
and float. See [layout](layout.md) for sizing and focus behavior.

## During a key callback

Pass a built-in directly to bind for native dispatch or pass a Lua function
to combine actions. Call `wadi.focus_left()` inside a callback. Other built-ins
are focus_right, focus_up, focus_down, move_left, move_right, move_up,
move_down, stack_left, split_right, toggle_fullscreen, close_window, lock, displays_off, reload and stop.
`wadi.spawn("foot", "-T", "two words")` passes separate arguments directly
to the program. It never splits a shell command. Supply a nonempty program
name and up to 127 arguments as UTF-8 strings of at most 4096 bytes each,
without NUL bytes. Use `tostring` to pass a number. Wadi's own compositor
skips programs once one shortcut asks for more than 16 KiB in total.

Actions are buffered until the callback succeeds. An error discards that
batch. Changes to Lua variables are not rolled back. Relative sizes and
floating moves accumulate within a callback. Wadi sends only the resulting
proposal. A close request requires the selected window to still be the last
keyboard target. Changing focus and closing the newly selected window
requires two separate shortcuts. A panel holding focus protects the window
behind it from Super+Q.

The VM has a 16 MiB memory limit and instruction hooks for accidental loops.
Allow roughly one million instructions during load and 100,000 per callback.
Limit each callback to 64 actions. These are guardrails for trusted scripts.
Hooks cannot bound native functions or file access. Keep callbacks
short and load modules during startup. The VM is dropped when no callbacks
are registered.

The budget covers Lua instructions, including protected retry loops. The
[Lua runtime](https://www.lua.org/source/5.5/lgc.c.html) can run finalizers
without instruction hooks. A [close handler](https://www.lua.org/manual/5.5/manual.html#3.3.8)
can also run while an instruction limit error is unwinding. Wadi rejects
`__gc` and `__close` and snapshots the metamethods when attaching a
metatable. Updating a method inside an existing `__index` table works.
To replace `__index` itself, call `setmetatable` again. The shared string
metatable exposes a view of its methods. Wadi's `xpcall`
runs the message handler after unwinding the protected call so its instructions
are counted as well. These measures cannot make untrusted scripts safe.

Use focus_next_output, move_to_next_output, move_workspace_to_next_output,
next_workspace or previous_workspace as direct actions. To jump to an
arbitrary workspace, bind a closure. Both rules and actions take a Lua
integer from 1 to 4294967295. Moving a window follows it.

```lua
wadi.bind("Super+F1", function() wadi.workspace(10) end)
wadi.bind("Super+Shift+F1", function() wadi.move_to_workspace(10) end)
```

Use `workspace_up` and `workspace_down` to navigate vertically without
wrapping. They skip gaps between occupied numbers on the active output.
Up goes back to workspace 1 if there is no lower occupied number. Down
offers one empty workspace below the last occupied one. Add
`move_to_workspace_up` and `move_to_workspace_down` to carry the focused
window along. Workspace numbers and width preferences stay stable.

To choose an output by position, use `focus_output_left`,
`move_to_output_left` or `move_workspace_to_output_left`. Replace `left`
with `right`, `up` or `down` for the other directions. These actions
stop at the edge. In the [arrow example](../examples/arrows.lua), press
Super+Alt+Right to focus the screen on the right, add Shift to send one
window or Ctrl+Shift to send the workspace. Wadi follows either transfer.
See [how the destination is chosen](decisions/0002-workspaces.md).

Bind widen, narrow, grow, shrink and reset_size for keyboard resizing.
Within a callback use `wadi.column_width(0.67)` or `wadi.window_height(0.4)`
for a ratio. The corresponding column_width_px and window_height_px take
1–65535 logical pixels including the border.

For a matching pair of join and split keys, bind `stack_or_split_left` and
`stack_or_split_right`. A lone tile joins the adjacent column on that side.
A stacked tile splits into a new column on that side, even at the edge.
The [arrow example](../examples/arrows.lua) uses Super+[ and Super+] with
the XKB key names `bracketleft` and `bracketright`. These follow the active
keyboard layout. Pick different symbols if brackets need extra modifiers.

Bind `next_column_width` and `previous_column_width` to step through the
presets in either direction. Wadi compares the current column's outer
width with the resolved presets. It skips equal sizes, wraps at each end
and leaves floating windows alone. [The arrow example](../examples/arrows.lua)
uses Super+R and Super+Shift+R for widths and moves reload to Super+Ctrl+R.
With the initial half-width, stepping forward selects 60% and stepping
backward from there selects 45%. Super+0 resets the column and row.

The toggle_floating and switch_layer actions change window mode and layer
focus respectively. Sizing and movement act on the selected layer.

## Observing windows

Use `wadi.on(name, function(window) ... end)` during load. Register one
observer per event. `window_open` and `window_close` report the initial
and last known metadata. `focus_changed` reports the keyboard target or
nil when focus clears. A new configuration also learns the current focus
if present. Reload resets Lua state and discards pending observations from
the old configuration. Locked sessions and shutdown suppress notifications.

Each snapshot contains an integer `id` local to this Wadi process and optional
`app_id`, `title` and `parent_id`. Wadi runs observers after flushing Wayland
requests. Keep them short and use them to update Lua state. Actions are only
available in key callbacks. For example, remember the previous selection
and jump to it if it still exists.

```lua
local previous, current
wadi.on("focus_changed", function(window)
    if window and window.id ~= current then
        previous, current = current, window.id
    end
end)
wadi.bind("Super+Tab", function()
    if previous then wadi.focus_window(previous) end
end)
```

`focus_window` ignores stale IDs. In Wadi's own compositor the scrolling WM
switches to the workspace of the window. On River it ignores hidden workspaces. Selecting a column outside the viewport scrolls it into view. Errors in observers are diagnosed
and other callbacks remain available.

## Pointer

Super+left drag detaches a tile and moves it as a floating window. Super+right
drag adjusts the bottom-right corner or the tile's column and row sizes.
In Wadi's own compositor a plain left drag also resizes a floating window by its
edges and corners. They can be grabbed on the border and up to 8 pixels outside
it, where the cursor changes. A Lua WM turns this on for a window by placing it
with `floating = true`, and should then accept `begin_drag` with `edges`.
Grabbing a moving tile starts from its last rendered position. Detaching a
partly visible tile brings it inside the work area. A terminal may also
adjust its dimensions to fit whole cells.
Client requests can specify other edges. On tiles the grid controls placement.
The two bindings accept modifiers and Left or Right. Use false to disable.

```lua
wadi.mouse { move = "Alt+Left", resize = "Alt+Right", focus_follows_mouse = true }
```

Click to focus by default. With `focus_follows_mouse`, entering a window
can also focus it if the pointer moved since the last management batch.
The first coordinate sample establishes a baseline. A new window scrolling
under a still pointer does not take focus just because of the crossing.
Explicit input, layer focus, fullscreen, drags and changes to the underlying
layout take precedence. River reports position opportunistically, so this
is an estimate of movement between batches.

## Experimental motion

```lua
wadi.animation { enabled = true, duration = 180, easing = "ease_out_cubic" }
```

Motion defaults off. Duration is an integer in milliseconds from 0 to 2000,
default 180. Zero skips motion. Choose linear or ease_out_cubic (default).
Translations between existing equal-sized slots on the same work area
can animate. Workspace replacement, resize, new clients, drag and output
changes snap. Animation uses no Lua callbacks. Hardware pacing is unverified.

## Choose a local policy

Scrolling is selected when an init file has no `wadi.use` call. To try the
Rust floating policy, start Wadi in a private River session with
`wadi --config examples/floating-rust.lua`. The profile is also valid
with `wadi --check-config examples/floating-rust.lua`.

```lua
local wadi = require("wadi")
local wm = require("wadi.wm.floating_rust").new()
wm.snap_distance = 12
wadi.use(wm)
wadi.bind("Super+Shift+H", wadi.action("move_left"))
```

Each `new()` returns an independent options table associated with its
module. Assignments can use computed keys. Wadi validates the selected
table after evaluating the init file. `wadi.wm.scrolling` is also available
for explicit selection. Use the legacy `wadi.layout {border = 2}` for the
shared border width with either policy. Existing border colors still use
`wadi.appearance`. River rejects requests for blur, rounded corners and
shadows.

Call `wadi.action(name)` after selection to resolve names into direct
bindings. The floating policy supplies `move_left`, `move_right` and
`bring_to_front`. Both support common directional focus. Inherited
scrolling shortcuts are omitted with floating. Explicit direct bindings
to unsupported actions fail validation. Callback-generated actions are
checked when returned, before any of that callback's actions are applied.
Scrolling layout options and placement rules require scrolling.

Reload keeps client IDs and focus when eligible. Changing implementation
rebuilds its private window state. Editing the snap distance updates
placement from remembered coordinates. Appearance or binding edits
preserve the active policy and positions. A failed reload keeps the old
policy and keys. Native recovery drops floating-only bindings and restores
scrolling defaults for available keys. Reload the profile to select the
floating policy again.

The [Lua profile](../examples/floating.lua) selects the shipped plugin
`floating` with the same options and actions. See [both examples and the snapping experiment](floating.md).

### Neovim completion with LuaLS

`wadi --luals POLICY` prints one editor module to stdout without connecting
to Wayland. Use `scrolling`, `floating_rust` or the path to a trusted Lua
**policy implementation**. For Lua, the command evaluates the top level
and validates the descriptor and presence of the three functions as in check mode.
It never invokes the policy handlers. The generated file declares the
exact settings class `Wadi.Settings.<id>`. Name it in a `---@type` line above
`wadi.plugin`.

Try it in a disposable workspace from the repository root. This assumes
Neovim already uses LuaLS. Keep the generated library outside Lua's runtime
module search path so the stubs cannot shadow real implementations.

```sh
cargo build --release --locked
trial=$(mktemp -d)
mkdir "$trial/types" "$trial/workspace"
refresh_wadi_types() (
    tmp=$(mktemp "$trial/types/.pending.XXXXXX") || exit 1
    target/release/wadi --luals "$1" > "$tmp" &&
        mv "$tmp" "$trial/types/$2.lua"
)
refresh_wadi_types scrolling scrolling
refresh_wadi_types floating_rust floating_rust
refresh_wadi_types share/wadi/plugins/floating/init.lua floating
printf '{"workspace.library":["%s/types"]}\n' "$trial" > "$trial/workspace/.luarc.json"
printf '%s\n' '---@type Wadi.Settings.floating' 'local wm = require("wadi").plugin("floating")' 'wm.snap_distance = 12' > "$trial/workspace/init.lua"
```

Open `$trial/workspace/init.lua` with `$trial/workspace` as the LuaLS root.
Request completion after `wm.` and try adding `wm.columns = 3`. The
`inject-field` warning comes from the exact class. Change the class
and the plugin to `floating_rust` to repeat the experiment with the Rust schema.

Re-run the matching `refresh_wadi_types` line after editing a schema.
Rebuild first for Rust changes. Reusing the same destination replaces
obsolete fields and docs. A failed generation leaves the last good file
in place. Correct the error and refresh again before relying on completions.
Reload the workspace if the server still has an older definition cached.
To undo this trial, close the disposable workspace.

Types cover settings of an annotated variable. The editor cannot enforce
all runtime constraints such as bounds, increasing ratios or computed keys.
Keep using `--check-config` with the actual configuration.
See the [automated LuaLS check](testing.md#luals-settings).

### Lua-authored policies

Load a trusted local file with `wadi.lua`. Relative paths start beside the
init file. Use the returned options table exactly once with `wadi.use`.
For a policy that declares a `step` setting and a `raise` command, the
configuration would look like this.

```lua
local wadi = require("wadi")
local wm = wadi.lua("policy.lua")
wm.step = 16
wadi.use(wm)
wadi.bind("Super+Space", wadi.action("raise"))
```

The file returns a table with a `descriptor` table and three functions,
`initialize`, `update` and `propose`. Keep private state in local variables
captured by the functions. `--check-config` evaluates the top level and
validates the descriptor, handlers, options and bindings without calling
the handlers. There is one policy file load attempt per configuration.
Repeated factory calls for that file reuse its definition and return
independent options tables.
A descriptor for the settings above could look like this.

```lua
descriptor = {
    id = "local_wm", version = 1, actions = {"raise"},
    fields = {
        {name="step", description="Move distance", kind="integer",
         min=1, max=256, default=8},
    },
}
```

`version` is the version of this format, so it is always 1.
`can = {"maximize", "minimize"}` names what the plugin can do with a window. Apps and
bars then offer those buttons, and the plugin gets the events. Leave out what it cannot do.
`actions` and `fields` are optional dense arrays. Use lowercase identifiers
distinct from reserved names. Common directional focus is already available.
Each field needs a name, description, kind and default. Use integer `min`
and `max` for `integer`, a boolean for `boolean`, and a string from the
`choices` array for `choice`. A `size` is a ratio or `{pixels=320}`.
`ratios` is an increasing array of up to 64 ratios. Ratios range from
0.001 to 1 and round to thousandths. A `group` has nested `fields` and
uses their defaults instead of a group default. The same Rust validator
checks defaults and overrides. `settings.border` comes from shared layout.

#### Semantic callbacks

All IDs are canonical unsigned decimal **strings**. Keep them as strings
even when they look small. Lua numbers cannot represent every 64-bit ID.
Each callback gets fresh snapshots. Mutating one cannot change host state.

- `initialize(live, settings, past)` receives all current facts. `live.windows`
  contains `id`, optional `parent`, `focusable` and `hints` with
  `min_width`, `min_height`, `max_width` and `max_height`. Its `width` and
  `height` are the size that the app chose for its first frame. Zero means
  unknown, as always on River.
  `live.outputs` contains `id`, full `area` and optional `usable` rectangles.
  `past` says what the last window manager had, see [workspaces](#workspaces-of-a-plugin).
- `update(view, event)` runs in delivery order. The view contains `live`,
  `settings`, `dirty`, lifecycle-adjusted `previous` decisions and, for
  window updates and closes, `old_window`. Return a boolean requesting
  recalculation. Lifecycle changes other than window updates force it.
  An optional second result gives the selected window ID for commands
  in the same batch. Returning just `true` defers selection until proposal,
  so a queued close cannot rely on a guessed selection.
- `propose(view)` runs once for a dirty batch. Return a table containing
  decisions. A clean batch reuses accepted targets. Redraws, animation
  samples, ordinary pointer motion and identical reports need no policy call.

| `event.kind` | Additional fields |
|---|---|
| `open`, `update` | `window` |
| `connect`, `output` | `output` |
| `close`, `disconnect`, `end_drag` | `id` |
| `focus` | `id`, and `reveal=true` if the window may be out of sight, such as on another workspace |
| `maximize` | `id`, and `on`, which is `false` to return it to its old place. Only with `can` |
| `minimize` | `id`. Only with `can`. It comes back with `focus` and `reveal=true` |
| `workspace` | `output` and `number` of a workspace that the last decision reported, chosen in a bar |
| `navigate` | `direction` is `left`, `right`, `up` or `down` |
| `command` | Declared action `name` |
| `begin_drag` | Last submitted slot `sample` with work `area`, boolean `moving`, and for resize only, `edges` with left, right, top and bottom flags. `grip` has the pointer as `x` and `y` from the outer corner of the window, on River always its middle |
| `drag` | `id` and cumulative logical deltas `dx`, `dy` |

Return the ID of the window that has the focus now as a second value, or `false` if
none has. A shortcut can use it before the next decision, such as to go fullscreen. Without
it, the window of the last decision counts until then.

Accept a host-initiated grab with a third return value of `true` on
`begin_drag`. For instance, `return false, event.sample.id, true` accepts
without rearranging. Return `false` in that position to cancel, for
example on output loss. Ending the drag or closing its window clears it.

#### Decisions and failure

`targets` is a dense array. Hide with `{id="1", hidden=true}` or place
with `{id="1", output="2", x=0, y=0, width=400, height=300, border=2,
floating=true}`. Positions are global logical coordinates. Sizes include
borders. Geometry requires signed 32-bit integers with representable right
and bottom edges and positive content size. Omitted `floating` is false.
An omitted target retains its previous placement unless `hide_rest=true`.
Add `maximized=true` to a window that is maximized, and `minimized=true` to a hidden
one that is minimized. Apps and bars are told, and a maximized window is drawn without
round corners and shadow. The engine does nothing else with either, so the plugin
chooses the place. A plugin can refuse a request by changing nothing.
Cover every new window, including the initial inventory after replacement.

Supply `active` and `focus` IDs explicitly or omit to clear. Optional
`stack` lists every live window once, bottom first, including hidden ones.
Omit it to preserve order. `raise_focus=true` raises the validated focus
last. The engine validates the entire proposal before publication. Seat
and lock rules still govern keyboard focus.

#### Workspaces of a plugin

A window manager with workspaces or tags can also report them, so that bars show
them. Leave `workspaces` out if there are none.

```lua
workspaces = {
    { output = "1", number = 1, name = "web", shown = true },
    { output = "1", number = 4, shown = false },
}
```

Each has a positive `number` that is unique on its output. `name` can be left out,
and bars then show the number. It takes up to 64 bytes without control characters.
Several can be `shown` at once. A decision holds up to 128, and one without the
list clears it. When the user chooses one in a bar, `update` gets a `workspace` event.
Show it and move the focus there, or return `false` to refuse. The engine passes
workspaces on and does nothing else with them.

Windows can keep their workspaces when the user switches to another window manager.
Both sides are optional. The old one says where its windows are, in a function next to
`propose`:

```lua
homes = function()
    return { ["12"] = { output = "1", number = 4 } }  -- by window ID
end
```

The new one gets the same table as `past.homes` in `initialize`, along with
`past.shown`, the number shown on each output ID, and `past.active`, the output that had
the focus:

```lua
initialize = function(live, settings, past)
    for _, w in ipairs(live.windows) do
        local home = past.homes[w.id]  -- nil for a new window
    end
end
```

`past` names only live windows and outputs. After that the new one gets a `focus` event
with `reveal` for the window that had the focus. A window manager without workspaces
needs neither part. Wadi keeps what it found for the next one, but not through a crash.
`past` is empty at the start, after a crash and when a plugin with a `state` table gets new
settings.
Wadi calls `homes` once per switch and never otherwise. The switch may still fail, so
`homes` must change nothing. If it fails, only the workspaces are lost.

The separate policy VM has no configuration, file, package, process or
compositor APIs. The source must be regular UTF-8 text up to 1 MiB.
Allow roughly one million Lua instructions at load and 100,000 per
callback with a 16 MiB VM limit. Metadata strings allow 256 bytes, with
up to 128 actions, 128 fields total, eight field levels and 64 choices per
field. Target and stack arrays cannot exceed the live window count.

Use trusted code only. Hooks cannot interrupt an expensive native library
call or guarantee a wall-clock deadline.

#### Explicit reload and private state

Super+Shift+R or SIGHUP re-evaluates the configuration and its local
modules with a fresh module cache. Nothing watches files in the background.
If the selected policy path, source bytes, descriptor, state opt-in and
validated settings (including border width) match, Wadi keeps the running
policy VM. Binding and color edits alone preserve private history.

For settings changes, a policy may return an optional `state` table
alongside its callbacks. Capture it in the callbacks. Wadi replaces the
candidate table's entries with a copy from the running policy before
calling `initialize`. Use at most 16,384 entries, with integers, booleans
or strings up to 256 bytes as keys and values. Other values reject that
reload. Rebuild any derived data from live facts during initialization.
Only the table contents transfer. The floating example retains positions
and stacking and ends any grab on a settings change.

In Wadi's own compositor the same table also survives
[a crash of the WM](nested.md#failure-handling). Wadi copies it after each
decision without running plugin code, so keep it small. More than 16 KiB is
not kept.

Without this table, a settings edit starts fresh. Changing the selected
implementation, policy path, descriptor or policy source (including
comments) also starts fresh. The new policy receives the live inventory,
the [workspaces](#workspaces-of-a-plugin) of the old one and a chance to honor
the previous focus. A failed candidate keeps the
old policy and bindings. A failed active callback or invalid
decision triggers [native recovery](#native-recovery), removing direct Lua
policy commands and restoring available scrolling defaults.

## Native recovery

This section describes the River client. Wadi's own compositor
[restores the arrangement first](nested.md#failure-handling).

Press **Super+Ctrl+Shift+Escape** to reset window placement when the
manager is responsive. This reserved XKB shortcut bypasses Lua bindings
and the policy command handler. Binding or unbinding it is a load error.
It is disabled under lock. The separate **Super+Shift+Escape** default
and `wadi.stop()` still release the manager role.

At management, recovery cancels the grab, held key, queued actions and
pending replacement. It clears fullscreen and rebuilds workspace 1 from
live IDs in opening order on the first usable screen. Parent hints still
allow floating dialogs. Hidden windows return. Old workspaces, sizing
edits and stacking history can be lost. The last accepted eligible focus
is preferred, then the newest eligible client. With no output, clients
remain parked until reconnect. The active configuration remains installed.

A returned policy error or an invalid proposal triggers the same rebuild
once. Failed code receives no more updates. Later lifecycle events still
update the inventory. A failed rebuild releases Wadi's manager role without
closing clients or ending River. Native code is trusted. A call that never
returns, a panic, an abort or a process crash can disable Wadi. In-process
recovery requires control to return. The private test exercises the chord
after the Lua instruction budget interrupts a callback.
