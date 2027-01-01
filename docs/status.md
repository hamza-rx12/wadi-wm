# Wadi status

**H05 assessed in the guest and private sessions. Standalone daily use is deferred.**
Wadi is [its own compositor](decisions/0006-own-compositor.md) and no longer runs on River.
It runs in a window, in the [disposable Arch guest](virtual-lab.md), and with
[`--tty`](tty.md) for a short trial on a real computer.
The [running guide](running.md) covers interactive sessions and guest
tests. The owner ran one short [physical trial](tty.md#evidence).

**Next** — A04 of the [WM redesign](roadmap.md#wm-redesign), a last resort inside the engine. A01 to A03
are done. The
[design](decisions/0010-standard-wm-and-layouts.md) was accepted on 31 December 2026. Most of it is not
built yet, and its two Lua examples ran only against stand-ins. It happens
on the branch `wm-redesign`. Work outside the WM can go on in `master`. Physical work still needs
[separate authorization and isolation](hardware-readiness.md).

## Open problems in priority order

| Problem | Current evidence and impact | Next check |
|---|---|---|
| 1. GPU output is unproven on hardware | [C04](gpu-output.md) draws with GLES in a 3D guest and shares client GPU buffers. In the guest, small repaints cost more CPU than with Pixman and memory is about 40 MiB higher. A GPU reset or failed allocation ends the session. | Repeat the cost and power comparison on a real GPU. |
| 2. Seats and displays are unproven on hardware | [C05](seats.md) switches consoles through libseat as an ordinary user, in the guest with seatd. [H06](tty.md) adds logind and real display selection, also only in the guest. Short [trials](tty.md) on the owner's laptop drew on the GPU and felt smooth. | Longer runs, then latency, power, suspend and an external display. |
| 3. A lock ends with Wadi | [C06](locking.md) locks every display in the guest. If Wadi itself dies, the console that started it is open. Extra planes on real displays are unchecked. Locking before sleep was never tried with a real suspend. | Define a launch that logs out on exit, then check planes on hardware. |
| 4. A WM that keeps failing takes the controls away | After a third quick failure Wadi [stops managing windows](nested.md#failure-handling). They stay visible, but get no clicks or keys until Super+Ctrl+Shift+Escape or a change of the configuration. Tests provoke it, and no case from daily use is recorded. | A04 of the [redesign](roadmap.md#wm-redesign) shows one window at a time instead. |
| 5. X11 apps and games are untried in daily use | [X11 apps](nested.md#x11-apps) and [mouse capture](nested.md#games-that-capture-the-mouse) work in private sessions only so far. | Try real X11 apps and a game on the owner's laptop. |
| 6. Software rendering costs much more CPU | [H05](daily-driver-trials.md#results) medians were 67–73 CPU ms/action on llvmpipe versus 1.8–2.4 on Radeon. Automatic selection can fall back to software. | Verify the actual renderer when investigating slowdowns. |
| 7. Longer-term retention remains open | Software fixture PSS ended 4–6 MiB above the first sample in P12, P16 and H05. Descriptors stayed constant. | Compare longer independent runs and varied applications before attributing growth. |
| 8. `close_window()` inside a Lua function does nothing | Shown on 1 January 2027 in both engine modes: `wadi.bind(key, wadi.close_window)` closes the app, and a function that calls it leaves it open without a message. It only worked on River. The check that mistakes of a callback close nothing proves nothing until then. | The host closes the window that had the focus when the key was pressed, as on River. |

IPC uses more swaps than embedded on output changes. [P15](output-submissions.md)
explained this. Keep those draws and recheck if output batching changes.

### What a window manager of your own cannot do yet

The [canvas](testing.md#the-canvas) of A02 uses nothing but the engine. These are the places where it had to
give up or work around something.

| Gap | Solved in |
|---|---|
| A drag cannot start on the background, so the mouse cannot move the view. | A10 |
| A focused window that moves out of sight makes the whole decision invalid. The canvas asks for itself what is in sight, with the same function as the engine, and drops the focus. A drag ends with it: if the mouse pulls a window behind a bar, moving back with the same press does nothing. | A10 |
| A WM cannot know which app a window belongs to. | A10 |
| Nothing tells a WM which display the user is on, except through a focused window. Without one, the canvas opens a new window on the first display. | A10 |
| The two engine modes differ for a window beyond `i32`. The worker refuses the decision with `unrepresentable slot` and is restarted. The embedded engine hides the window, but after a later failure it can restore neither the canvas nor the defaults, so window management ends until the window closes or the display changes. One drag by `i32::MAX` showed both. | A10 |
| Zoom, and one window across two displays. The canvas puts a window on the display that shows most of it. | Later, needs work in the host |

## Verified progress

- **A03, third part** — [One list](../src/managers.rs) names every window manager. Before, seven
  files each listed them by hand. The canvas proves it: it is 35 lines of its own and one line in the list, and a
  configuration chooses it like any other. It is only in test builds. The configuration and the host use one
  interface and never ask which window manager is running. [How to add one](architecture.md#adding-a-window-manager-in-rust)
  is described.
  A shortcut names its window manager now, so it does nothing in another one, also inside a Lua function. Which
  actions repeat while a key is held, and which need a number or a size, is part of a definition. Saved
  state begins with the ID of its window manager.
  Small things changed for a configuration. `default_column_width` also takes `{ pixels = 600 }`, as sizes of plugins
  do. Some messages about wrong values of `wadi.layout` read differently. State that an older Wadi saved is not
  read, which matters only if the worker dies during an update. An action that needs a value can be bound without a
  function, as in `wadi.action("workspace", 3)`, also for a window manager that is not the standard one. A value for an
  action that takes none is refused. `column_width_px` works for a plugin with a size named
  `default_column_width`.
  An independent review found four mistakes, which are fixed and have tests. One was older: after a reload that changed
  nothing, an error inside a Lua plugin lost its file and line. A second look at the fixes found nothing else to
  fix in the code. All 129 jobs of `check.py` passed in 527 s afterwards.
  The tests of window managers run in a plain `cargo test` again. New ones, in both engine modes where it matters, cover
  actions of another window manager, a changed gap that keeps columns and sizes, the number of a shortcut after
  a reload, placement rules and foreign state. Each of seventeen deliberate faults made a test fail.
  Measured on mains power in the power-saver profile, before and after: a step of scrolling with 8 columns takes
  402 ns through the old `enum` and through the new interface, and 396 ns without either. So both cost about 6 ns. One drag
  event through the worker stays at 10.3 µs for scrolling, with both builds pinned to two cores and run in turn. Not
  pinned and each in its own folder, the new build was slower in six of nine runs, up to 24 µs. From one folder, both had
  medians near 11 µs and single runs up to 17, so the cause is probably not the code. Floating stays at 11 µs in Rust and 125 µs in Lua.
  Loading a configuration became slower by 0.03 to 0.2 ms, since the default shortcuts are looked up by name.
  A reload takes 0.54 ms instead of 0.47 with scrolling, and 1.87 instead of 1.70 with floating in Lua.
  The program did not get shorter. Without tests and comments it has 201 lines more, because the definitions, checks
  and traits that replace the lists need more than the lists did. The compositor keeps its size. `wadi`,
  which only checks configurations, grew from 2.1 to 2.5 MB, since the linker can no longer leave out the code that
  runs a window manager.
- **A03, second part** — The host reads nothing but the decision of a window manager. Whether the mouse may
  hold a window is an answer in the decision now, and the engine ends a grab when the button is up, the
  window closes or another one has the focus. A grab that ended does not come back. What a WM can do with
  a window is part of its definition. A fullscreen shortcut finishes the open decision and reads its focus,
  also for a Lua plugin that never said what it chose, where it took the wrong window before. In both
  engine modes, tests cover a drag that the WM refuses, a window that opens during one, and a fullscreen
  shortcut inside a Lua function. Each of eleven deliberate faults made a test fail.
  Such a function now works like separate shortcuts in two more ways: a floating window that it focuses
  on the way to another one is raised, and a drag ends if another window has the focus in between.
  The mouse no longer moves a window whose grab has ended, which happened through the worker when a
  window opened during a fast drag.
  A press now costs one more decision, less than 1.1 µs for the WMs in Rust and 110 µs for floating in Lua. Nothing else
  changed beyond noise: a step of scrolling with 8 columns took 214 ns before and after, and one drag event
  of scrolling through the worker 10.5 to 10.8 µs (release, quiet profile, medians of 1000).
  An independent review found nothing serious. All 129 jobs of `check.py` passed in 510 s afterwards.
- **A03, first part** — Wadi no longer runs on River. The local tag `river-final` keeps the last version that
  did. About 7,500 lines went: 2,400 of Rust, 1,900 of test scripts and 2,550 of protocol descriptions.
  The program `wadi` now only checks and copies configurations, and without arguments it prints its help. Both
  programs read the configuration through one library, and the compiler then found four functions that
  only River had used. The default build contains no Wayland library. `focus_follows_mouse` worked only on
  River, so it is refused with a message.
  Before the River suite went, its checks were compared with those of Wadi's own compositor. Rules,
  callbacks, the arrow example, a grab in the middle of a scroll, a full disk for messages, dialogs of
  GTK 3 on Wayland and X11, and a second window and picker of Chromium have a check there now, in both engine
  modes. [24 apps that end at once](testing.md#many-apps-at-once) during a reload are new too.
  What only River had is no longer tested: a WM that hands over to another one while the apps and
  the lock stay, River's configure timeouts, and the time Wadi took to start and to answer a key there.
  The virtual keyboard of that suite and its protocol file are still in the tree, but nothing runs them.
  An independent review found no change in the compositor by accident. It found five checks of the River suite
  that were still missing, and weak new tests. Both are corrected, and the new profiles passed in 24
  sessions at once. Before these last corrections of tests and documents, all 129 jobs of `check.py`
  passed in 481 s in the quiet profile. Chromium runs only there, not on GitHub.
- **The checks no longer depend on the speed of the computer.** With 16 private sessions and 24 busy
  processes at once, 16 of 320 runs failed. Nearly all of those checks guessed how long something
  takes. They [ask Wadi](testing.md#waiting-in-a-private-session) now whether the picture is final.
  Under the same load none of 160 runs failed. `check.py` also ends the container or virtual machine
  of a job that hangs.
  The search found mistakes in Wadi around a window manager that fails, each fixed with a test that
  fails without the fix. The error panel did not name the wrong line of a plugin that failed twice.
  Wadi then loaded that plugin once more by itself. And a file saved while the window manager was
  hanging or being replaced did not count.
  An independent review found the save during a hang, two mistakes in its first fixes, and checks that had become
  too patient: they allow more time now, but not more work. One double click is still repeated, since
  foot allows only 0.3 s for it.
  The full run passed all 120 live and unit checks.
  Later `vm-login-gpu` failed once in the quiet profile. Its test read the question of the previous login and
  pressed Enter before the console of the new one was ready, which discards the key. With one second of delay
  there it failed 4 of 4 times. It waits for the new login now, and passes with the same delay.
  Known and open: if the window manager never answers from the login on, twice, Wadi does not notice
  the saved fix, and only Super+Shift+R loads it. This is older than these changes. A file that hangs
  the window manager and is written twice, within a minute of another failure, can end without any. The
  next save or Super+Ctrl+Shift+Escape starts one again. X11 apps can
  [forget what was copied](nested.md#x11-apps), a bug of xwayland-satellite. A mistake that comes in the
  instant in which a clicked panel ends is only in the log. An experiment that stops random programs of
  a session still failed in 1 of 240 runs: foot can confirm a new size before it draws it, and a
  comparison of two pictures can fall in between.
- **A02** — A [canvas](testing.md#the-canvas) without workspaces, columns or layers runs on the engine and
  needs none of our libraries. It lives in the tests of the engine, so the compiler proves that. An ordinary
  release build does not contain it. 18,000 random steps with up to three displays, and with none, gave a
  valid decision every time, and a canvas restored in between decided the same as one that never stopped.
  The state is also restored in the middle of a drag, and with changes that came after the last decision.
  Nine wrong decisions are refused, and the last good one stays. Private sessions in both engine modes
  moved the view and one window, and the picture after a failure equals the one before. After two quick
  failures scrolling starts, not the canvas. An independent review found no mistake in the engine or in
  ordinary builds. It made 12 mistakes in the canvas on purpose, and four passed all tests. Each has a test
  now that fails with it.
  The complete run, in the quiet profile of the laptop at 2 GHz, passed 121 of 122 checks. `vm-login-gpu` failed
  once and passed alone. The review fixes came after that run. They change tests, and one condition that only
  test builds have, so the unit tests and the checks `canvas` and `restore` ran again and passed.
  That was a mistake in the test, which is fixed, see the entry above.
  The engine did not change. What the canvas cannot do is [listed above](#what-a-window-manager-of-your-own-cannot-do-yet).
- **A01** — The engine is a [crate of its own](architecture.md#where-to-start-reading) that uses only
  the standard library. The compiler now refuses an engine that needs a window manager. Its types have
  neutral names. Lua, saved state and messages keep theirs, so nobody notices a change.
  A program hashed every result of 379,239 random engine events, and of the strip, motion, switches and
  recovery. The hashes equal those of the old build. No test was removed, no expected value changed, and
  six tests are new. In the [benches](performance.md#the-engine-as-a-crate), direct scrolling got 6%
  cheaper and the rest stays within the noise. All 120 live and unit checks passed in one run, in both
  engine modes, with four sessions and four virtual machines at once.
  An independent review found no change in behavior. It found one gap that the public crate opens: a window
  manager in Rust can place a window at any `i64`, and a debug build of the engine panicked at the ends.
  Such a window is hidden now, with a test. One thing stays open, since no window
  manager of Wadi gets there: a [window beyond `i32`](#what-a-window-manager-of-your-own-cannot-do-yet).
- **X11 apps survive a change of title bars.** The owner lost VLC twice when switching to a setup with
  another `title_bars` value. Wadi withdrew the KDE decoration global and offered it again, and
  xwayland-satellite 0.8.3 crashes when a global that it does not know goes away. Wadi keeps the global
  now. `--x11` reproduced the crash in both engine modes and passes since, also with a display that comes
  and goes. The next release of xwayland-satellite should not crash either.
- **Windows keep their workspace in another setup.** The owner asked for it on 31 December 2026, since
  every switch put all windows on workspace 1. The [plugin contract](configuration.md#workspaces-of-a-plugin)
  has an optional `homes` function and a third argument of `initialize` for it. Both versions of
  `floating` agreed with scrolling in over 100 generated switches. Private sessions in both engine modes switched
  between scrolling, both versions of `floating` and a plugin without workspaces, on two displays.
  Sizes, positions and minimized windows are still not carried over.
  An independent review found two placement mistakes, both fixed with a test: a new window could land on
  the workspace of a dialog that opened before it, and a plugin that has workspaces but no working `homes`,
  or the reverse, brought back older facts. A switch without any display still puts all windows on workspace 1.
  All 120 live and unit checks passed in one run, next to three more virtual machines as load.
- **A slow return to the console no longer restarts the window manager.** Wadi called its worker late if
  opening displays and input devices took over 2 seconds, although the answer was there. A forced delay
  of 2.5 s restarted it on an ordinary return before the fix, and not after it. No one has seen this on a real
  computer. The virtual machine check that freezes the worker had 2 seconds for several steps and failed
  on a busy computer, so test builds in the lab wait up to 20 s.
- **CI of `master` failed on `6aefd16`** although every check passed. The compositor step had grown from 5
  to 8 minutes, its limit. Two computers per engine mode share the profiles now.
- **CI of `master` failed once on `91375e4`**, in the embedded `locking` check. The test bar takes and
  sends Wayland messages only during a command, so its picture for the final display size could stay
  unsent. Under CPU pressure this came back in both engine modes, and one more command always released
  it. The test asks again now, and passed 321 times under the same pressure. Wadi was not at fault.
- **F13** — [Maximize and minimize](nested.md#maximize-and-minimize) in `floating`, from an app's
  title bar, bars and [keys](floating.md#maximized-and-minimized-windows). A plugin declares
  that it can do them, so others need no change, and scrolling offers neither. Private sessions in both
  engine modes checked both versions of `floating`: every way in and out, an answer for each app
  request, a bar that needs room, fullscreen on top, dragging a maximized window off, a crash of the
  worker and a reload to scrolling. A GTK 4 window and the taskbar of Waybar worked in both
  modes. Both versions of `floating` agreed in all generated runs. Scrolling costs the same as
  before. An event in the Lua `floating` takes up to 2% longer, and it holds up to 352
  windows instead of 355.
  An independent review found eight problems. Seven are fixed, each with a test that fails without
  its fix: a window jumped when it was maximized during a drag, choosing a window could lead
  to the workspace of its dialog, a request to return a window could get lost with the
  worker, a maximized app could be told to choose its own size, a request to
  minimize could cancel one to see a window under scrolling, a maximized window could stay smaller than a
  larger display, and about 70 nested dialogs exceeded the budget of Lua. The
  eighth stays: bars hear of a change to a window on a hidden workspace once it is visible.
  The full run passed all 120 live checks.
  Known and open: scrolling has no full-width column yet, a dock is planned for `wadi-shell`, and
  the owner has not tried it yet.
- **F12** — [Workspaces for bars](nested.md#workspaces-for-bars). A window manager can report
  its workspaces, and a bar shows and switches them. `floating` has [numbered workspaces on every
  display](floating.md#shared-behavior) now, in Lua and Rust. Until now it used the first
  display only. Private sessions in both engine modes checked two displays, tags, reloads, the
  lock and a crash. Both versions of `floating` agreed through 6,000 random steps with up to four
  displays. Workspace buttons in Quickshell worked with scrolling and floating in both modes.
  Navigation in scrolling costs the same as before within about 1%. An event in the Lua
  `floating` takes 9–12% longer, 0.19 ms with ten windows, and it holds up to 355 windows
  instead of 543.
  An independent review found that a window resized with the mouse while a key sent it to a
  smaller display could stop the plugin. That is fixed with a test, together with two smaller
  findings. Known and open: with the worker, two workspaces chosen in one request
  follow each other instead of changing at once, Quickshell can miss a new display until the next
  change, and the owner has not tried it yet. The workspace buttons of Waybar worked later, with
  scrolling and floating.
  The trials also found two older bugs, both fixed with tests. A Quickshell bar quit
  when a display was unplugged, because Smithay 0.7.1 disconnects a program that empties
  the surface of a panel it has destroyed. And in `floating`, a window that opened during a drag
  made the worker fail and restart.
  The first full run passed 116 of 118 checks, the second all of them. `drag-ipc` failed because
  its test did not wait for the second app, which is fixed. `vm-seat-gpu` failed because an
  animation had not ended 30 s after five console switches. **Its cause is unknown.** That run took
  almost twice as long as the second, so it may only have been slow, but its log cannot rule
  out a frozen app. The test now reports progress and fails only if nothing moves for 15 s.
  Since then 44 boots with 440 switches showed no freeze.
- **F11** — A [window list](nested.md#window-list), so bars can show, switch to, fullscreen
  and close windows. Private sessions in both engine modes checked titles, displays, parents,
  hidden workspaces, the lock, replugged displays, replaced window managers, an app that
  stops reading and no work while nothing changes. The guest named the right one of two
  heads with both renderers. The taskbars of Waybar and Quickshell worked in both modes. An
  independent review found seven problems. Six are fixed, and each test was seen to fail
  without its fix: fullscreen on and off at once stayed on, an app with a broken title
  disconnected every bar, and with the worker, hidden windows could lose their display after a
  replug and a changing bar made the active window blink. The seventh stays: a plugin can
  refuse to show a window that a bar made fullscreen, which then is fullscreen once it shows.
  A second review of the fixes found one more way to lose the display, also fixed.
  The full run passed 115 of 116 checks. `vm-bars-cpu` failed because its new test missed an
  app that closed at once. The corrected test passed on both renderers. Known and open:
  the owner has not tried it yet.
- **F10** — [Popups of panels](nested.md#popups-of-panels), so a bar can have menus and
  tooltips. Private sessions in both engine modes checked places, grabs, clicks and every
  way to end, and counted the repainted pixels. The guest showed them on a rotated head
  with both renderers. GTK 4 and Quickshell opened theirs. An independent review found
  that a grab sent before the panel is named was lost, which is what Qt does, and that one
  click could not change from one menu to the next, also in apps. Both are fixed with
  tests, together with six smaller findings. Closing any popup no longer repaints the
  whole screen. Known and open: popups of windows lose their shadow, and a menu bar can
  only be tried for real once `wadi-shell` has one. The owner has not tried it yet.
  The full run passed 112 of 114 checks, and `river` and `vm-seat-gpu` only alone. Both
  tests are older than F10 and had timing faults. The first read a window's position too
  early. The second held a worker for up to 1.9 s, and Wadi replaces it after 2 s. It now
  takes at most 1.2 s. That this was the cause is likely, not certain: a longer hold gave
  the same failure, but the log of the failed run was lost. `check.py` now keeps those.
  They showed a third old fault in the next run: `vm-loss` started a session before the
  new seat manager listened. A late manager failed on purpose, and passes with the fix.
  CI of `master` at `9d34fd6` [failed once](https://github.com/hamza-rx12/wadi-wm/actions/runs/52203255161)
  in `panel` with the worker. The test counted workers while Wadi replaced that of a broken
  plugin, which leaves none for up to 16 ms. It waits for the new one now.
- **F09** — A [panel that changes](nested.md#layer-panels) repaints only itself, on its
  own display, instead of everything. Private sessions in both engine modes and the
  guest with two heads and both renderers counted the pixels and compared them with
  complete repaints. A bar that changes every frame takes [half the GPU
  time](performance.md#panel-updates). CPU time, and a bar that changes once per
  second, showed no measurable gain. An independent review found that a bar hidden
  beyond the edge got no frames in the nested host. That is fixed with a test. A second
  review of the fixes found gaps in the tests, needless blur for a hidden panel, and a
  lock screen that missed changes of an independent subsurface, all fixed. Known and
  open: pixels stay for a while if an app destroys only a [`wl_subsurface`
  object](nested.md#layer-panels). Power was not measured, and no real bar was tried.
  [Hosted CI](https://github.com/hamza-rx12/wadi-wm/actions/runs/52192055570)
  passed at `2d99c58`.
- **F02** — [Drag and drop](nested.md#drag-and-drop) between apps. Private sessions
  in both engine modes checked every event, refusals, mistakes of apps and early
  ends. The guest dragged over two displays. GTK 3 and 4, Qt 6 and Firefox dragged
  text into each other. An independent review and these apps found leftover cursor
  pixels on real displays, a stuck right click after a drag, and drags that GTK 3
  could not start with the IPC engine. All are fixed and tested. A crash of the
  receiving app no longer looks like a finished move. The owner has not tried it
  yet.
  [Hosted CI](https://github.com/hamza-rx12/wadi-wm/actions/runs/52019260892)
  passed at `9aea5aa`.
- **F08** — [Saving a file applies it](configuration.md#saving-applies), and a panel
  shows mistakes with their line and a suggestion. Private sessions in both engine
  modes saved files in place, by rename and through symbolic links, added missing
  ones and started with a broken one. Neither process woke up in a second without a
  save. An independent review found letters cut off at some scales, no panel for a
  plugin that fails after its file loaded, and a path that ended the worker. All
  are fixed and tested. The owner has not tried it yet.
  [Hosted CI](https://github.com/hamza-rx12/wadi-wm/actions/runs/52006726491)
  passed at `67d4cea`.
- **V01d** — [Blur](effects.md#blur) shows behind transparent windows and is off by
  default. Private sessions in both engine modes compared it with a Gaussian curve
  and counted the pictures it makes. They also covered a rotated display. An
  independent review found colors from the opposite screen edge and an error that
  could end the session, both fixed. New content and scrolling reuse one small
  picture. A window that changes below a transparent floating one costs about three
  times the GPU time per frame. The owner has not tried it yet. This completes the
  planned effects.
  [Hosted CI](https://github.com/hamza-rx12/wadi-wm/actions/runs/51986312822)
  passed at `d3024ee`.
- **V01c** — [Shadows](effects.md#shadows) are off by default and computed in the
  shader. Private sessions in both engine modes compared every wallpaper pixel with
  the formula, and the guest checked a normal and a rotated head, with GLES and
  Pixman. No cost was measurable on the owner's GPU in the nested host, also not
  while windows move.
  The owner has not tried it yet.
  [Hosted CI](https://github.com/hamza-rx12/wadi-wm/actions/runs/51980684269)
  passed at `e100424`.
- **V01b** — [Transparent windows](effects.md#transparency) have one opacity with
  the focus and one without, both off by default. Private sessions in both engine
  modes and the guest compared pixels. No cost was measurable on the owner's GPU
  in the nested host. Smithay's CPU renderer cannot fade some apps, so it draws
  them opaque. The owner has not tried it yet.
  [Hosted CI](https://github.com/hamza-rx12/wadi-wm/actions/runs/51973656107)
  passed at `3a324af`.
- **V01a** — [Round window corners](effects.md) are the first visual effect, off by
  default. Private sessions in both engine modes and the guest compared pixels at
  several scales and on a rotated head. No cost was measurable on the owner's GPU
  in the nested host. The owner has not judged it on the laptop yet. An
  independent review found a broken build variant and hidden surfaces shining
  through the edge, both fixed with tests or lints.
  [Hosted CI](https://github.com/hamza-rx12/wadi-wm/actions/runs/51908933197)
  passed at `9c70aac`.
- **F01** — The owner's first trial with VLC and the floating setup found four
  problems. Tapping now clicks by default. Programs get the cursor size of
  Wadi. [Floating windows](floating.md) open in the size of their app and resize
  by any edge. Private sessions test sizes and edges in both engine modes, and
  the guest tests tapping on a virtual touchpad. An independent review found that
  the grab zone took clicks from menus and other displays, which is fixed with
  tests. The cursor over VLC itself and a real touchpad are for the owner to
  confirm. [Hosted CI](https://github.com/hamza-rx12/wadi-wm/actions/runs/51902024176)
  passed at `65a15ff`.
- **C08f, step 3** — Games can [capture the
  mouse](nested.md#games-that-capture-the-mouse) in private sessions, as Wayland
  and X11 apps and in both engine modes. No real game or physical mouse was
  tried. The test met a startup race in xwayland-satellite 0.8.3, which can
  delay the window of the first X11 app. Upstream has fixed it, unreleased.
  An independent review found no way to trap the user. It found that a click
  right after a lock could land at an old position, which is fixed with a test.
  [Hosted CI](https://github.com/hamza-rx12/wadi-wm/actions/runs/51895864587)
  passed at `66233e2`.
- **C08f, step 2** — [Middle click paste](nested.md#middle-click-paste) and
  [bringing windows forward](nested.md#bringing-windows-forward) work in private
  sessions, for Wayland and X11 apps and in both engine modes. The test found
  that a middle click into an unfocused window pasted nothing with the separate
  engine process. An independent review found that selecting there could fail
  too, that an app could take the focus back without input, and that a click
  could undo a workspace switch. All are fixed with tests. No browser, larger
  app or real display was tried. [Hosted CI](https://github.com/hamza-rx12/wadi-wm/actions/runs/51892334696)
  passed at `9cf024d`.
- **C08f, step 1** — [X11 apps](nested.md#x11-apps) open through
  xwayland-satellite, which starts with the first one. Private sessions ran
  xterm and xclip with version 0.8.3 in both engine modes, also at scale 1.6. No
  larger app, game or real display was tried. Changing displays crashed the
  program, because Wadi reused the number of a removed display. An independent
  review then found that an app asking about an unplugged display could end
  Wadi itself, which is older than this work. Both are fixed with tests that
  fail on the old build. [Hosted CI](https://github.com/hamza-rx12/wadi-wm/actions/runs/51888210777)
  passed at `aa07ab6`.
- **C08l** — [Beside another desktop](tty.md#beside-another-desktop), `wadi-session`
  asks whether to start a private session, and the helper takes over the requests
  to stay awake when the other desktop closes. A video in Zen did not keep Wadi
  awake because Omarchy owned the D-Bus name. With a private bus it did, for seven
  minutes with a lock after 100 seconds. The questions and the start from a login
  screen ran in the guest with stand-ins for the D-Bus tools. No real login screen
  was tried. [Hosted CI](https://github.com/hamza-rx12/wadi-wm/actions/runs/51882359470)
  passed at `3857ebb`.
- **G01b** — Wadi finds [plugins and setups](configuration.md#plugins-and-shipped-files)
  by name, also shipped ones, and copies them. An Arch package installs it with
  [`wadi-session`](tty.md#start-a-session). The guest ran that command through a
  real login with the shipped floating setup. The owner installed the package on
  26 December 2026. Locking and unlocking with swaylock worked on the laptop. The floating WM moves and resizes with the keyboard.
  A tiling WM that exists only in the owner's `~/.config/wadi/plugins` passed
  100,000 random events. Private sessions in both engine modes ran it with the
  owner's whole configuration: actions, mouse, reload, a WM crash and switches.
  An independent review found nine points, all fixed.
  [Hosted CI](https://github.com/hamza-rx12/wadi-wm/actions/runs/51858450189)
  passed at `7766789`, together with the setups and floating work.
- **G01a** — [Setups](configuration.md#setups), settings for one computer and a
  shortcut to switch. Unit tests and private sessions in both engine modes
  cover order, modules, broken setups, reloads and crashes. The owner switched
  setups on the real display on 25 December 2026.
- **Floating** — The [floating WM](floating.md#shared-behavior) opens windows at
  a share of the screen and resizes them with the mouse. The owner found both
  missing on the first switch to a floating setup. Rust and Lua agree in
  generated tests, and private sessions drag a corner in both engine modes.
- **C08g** — Apps leave out their [title bars](nested.md#fullscreen-and-title-bars)
  unless they or `title_bars = true` want them. Private sessions checked it in
  both engine modes with a test client and foot. GTK apps and browsers were not
  tried. [Hosted CI](https://github.com/hamza-rx12/wadi-wm/actions/runs/51842473193)
  passed at `b0824e3`, together with H06.
- **H06** — `wadi-nested --tty` runs in a [real console](tty.md)
  with a time limit. The guest checked it with seatd and in a login session of
  the real logind, in both engine modes and with both renderers. An independent
  review found nine points. All that matter for the trial are fixed with tests.
  A refused external display still ends the session instead of staying dark. The
  owner's first run showed windows on the real panel, but drew on the CPU. The
  GPU check used a layout that the display refuses. After the
  fix it drew on the GPU in two more runs. It felt smooth, and console switches
  and swipes worked. Hosted CI only builds it.
- **C08k** — Closing the [laptop lid](locking.md#the-lid-and-sleep) locks and
  switches the panel off, or moves its windows if another display is on. The
  guest checked it with a virtual switch, in both engine modes and with both
  renderers. No real lid or dock was tried. [Hosted
  CI](https://github.com/hamza-rx12/wadi-wm/actions/runs/51819132977) passed at
  `3c24712` and only builds it. An independent review found nine points. A quick
  close, a lid closed before the start and locking after a broken configuration
  are fixed with tests.
- **C08j** — Wadi [locks before sleep](locking.md#sleep-and-d-bus) and programs
  can keep the screen on over D-Bus, through a small separate `wadi-helper`.
  The helper passed on a private bus and the compositor in the guest, in both
  engine modes and with both renderers. With real logind and swaylock in a
  throwaway guest, sleep always started after the confirmed lock. No computer
  really slept. [Hosted CI](https://github.com/hamza-rx12/wadi-wm/actions/runs/51810725375) passed at
  `c1fdc34`. It tests the helper and only builds the rest. An independent review
  found nine points. Forged bus signals and a refused inhibitor, which could
  end the protection silently, are fixed with tests.
- **C08i** — Wadi [locks and switches displays off](configuration.md#locking-when-idle)
  without swayidle or wlopm. The password screen stays a separate program,
  which Wadi starts again if it dies. The guest checked times, shortcuts,
  inhibitors, a missing, killed and broken lock program, a WM crash and a
  console switch, in both engine modes and with both renderers. Real swaylock
  passed in a throwaway guest and exposed a bug in `master` since C06: a lock
  program that drew before the confirmation never got the keyboard. It is
  [fixed](locking.md#results) and tested. [Hosted CI](https://github.com/hamza-rx12/wadi-wm/actions/runs/51802145515)
  passed all four jobs at `3b9e88d` and only builds this.
- **C08h** — Programs such as wlopm [switch displays off](seats.md#switching-displays-off)
  and any input brings them back, even without the program. The guest checked
  two displays in both engine modes and with both renderers, including locks
  taken in the dark, frames in flight, hotplug and console switches. Real
  displays and the power saved are untested. [Hosted CI](https://github.com/hamza-rx12/wadi-wm/actions/runs/51792924471)
  passed all four jobs at `2589610`. It has no display controller and only
  builds this.
- **C08e** — [Idle time](nested.md#idle-time) reaches programs through the
  standard protocols, visible inhibitors hold it back and Lua starts programs
  once per session. Private sessions in both engine modes covered timers,
  activity, hidden and visible inhibitors, the lock, reload and a WM crash.
  The guest repeated activity with real input and console switches. A
  throwaway guest with swayidle, swaylock and logind showed that sleep
  [waits for the confirmed lock](locking.md#results). No machine really slept.
  [Hosted CI](https://github.com/hamza-rx12/wadi-wm/actions/runs/51788873785)
  passed all four jobs at `bfc44f4`, after a race in the test was fixed.
- **C08d** — [Touchpad settings and swipes](configuration.md#touchpad-and-swipes)
  come from Lua, and apps receive every gesture that is not bound. A virtual
  touchpad in the guest passed through the kernel and libinput in both engine
  modes and with both renderers: natural and faster scrolling, tapping,
  swipes, pinch, reload, hotplug, a console switch and a lock. No physical
  touchpad was used, so the distances still need a feel test. [Hosted CI](https://github.com/hamza-rx12/wadi-wm/actions/runs/51778681964)
  passed all four jobs at `8576144`.
- **C08c** — [Media keys](configuration.md#media-keys) start programs without
  the WM worker or Lua, repeat while held and can work under a lock. Direct
  shortcuts repeat in the own host too. Private sessions in both engine modes
  and the guest with both renderers covered rates, slow programs, a stopped
  worker, locks, reloads and console switches. No physical media key was
  pressed. All four jobs
  [passed on GitHub](https://github.com/hamza-rx12/wadi-wm/actions/runs/51766711896)
  at `854ec44`, without the guest tests.
- **C08b** — [Screenshots](nested.md#screenshots) work through `grim`, `slurp`
  and `hyprpicker`, and `wl-copy` needs no window. They equal the screen in
  both engine modes, and the panel bytes in the guest with both renderers, at
  fractional scales and rotated. A lock hides windows and clipboard content.
  This found that rotated outputs were painted upside down since H03. The old
  guest checks assumed the same mistake. All four jobs
  [passed on GitHub](https://github.com/hamza-rx12/wadi-wm/actions/runs/51761544039)
  at `7679487`, without the guest tests. Next check is capture cost on a real
  GPU.
- **C08a** — [Fullscreen and title bars](nested.md#fullscreen-and-title-bars)
  work in every host and in both engine modes, with all three example WMs.
  Fullscreen covers bars, keeps dialogs and a focused launcher visible, and
  survives other monitors, workspaces, locking, unplugging and a killed
  worker. An app can move or resize its window only during its own press.
  Smithay cleared the announced window capabilities on unmap, which would
  have hidden fullscreen buttons. Wadi now keeps them. The nested suite
  passed in both modes and every guest profile with both renderers. All four jobs
  [passed on GitHub](https://github.com/hamza-rx12/wadi-wm/actions/runs/51751165444)
  at `4cc79f1`, without the guest tests.
- **E03** — A failed WM [returns with the same arrangement](decisions/0009-restoring-a-wm.md)
  in private sessions. Killing the worker gave the same picture for scrolling
  and both floating examples, on two outputs. The guest input test now requires
  the same focus and column widths after a crash. A second quick failure uses
  default scrolling and a third stops. All four jobs
  [passed on GitHub](https://github.com/hamza-rx12/wadi-wm/actions/runs/51745501675)
  at `4c52e40`, without the guest tests.
- **C07** — [Fractional scale](scale.md) passed in both engine modes, in
  private sessions and in the guest with both renderers. At six scales every
  pixel of a test client reached the screen unchanged, with even borders and
  exact clicks. Mixed scales passed moves, rotation, unplugging and locking.
  foot and kitty drew at 1.6. GTK 3 fell back to 2. All four jobs
  [passed on GitHub](https://github.com/hamza-rx12/wadi-wm/actions/runs/51741007113)
  at `0c7f9d0`, without the guest tests.
- **C06** — [Screen locking](locking.md) passed in the guest in both engine
  modes and with both renderers. A lock is confirmed only after every display
  finished a black frame drawn for it. No window pixel, key or click leaked
  through a killed worker, a killed lock program, unplugging or a console
  switch. A new lock program can take over from a dead one. swaylock worked
  with a dummy password module. All four jobs
  [passed on GitHub](https://github.com/hamza-rx12/wadi-wm/actions/runs/51735991025)
  at `0d1a90e`, without the guest tests.
- **C05** — [Real seats](seats.md) passed in the guest in both engine modes and
  with both renderers. Wadi ran without privileges and kept every client
  through console switches, also during a drag, an animation, a pending flip
  and a stuck worker. While away it used no CPU. A killed host left usable
  consoles. A dead seat manager made libseat spin one core. Wadi now
  notices and stops. All four jobs
  [passed on GitHub](https://github.com/hamza-rx12/wadi-wm/actions/runs/51732002077)
  at `74d58b6`.
- **C04** — [GPU output](gpu-output.md) passed all guest profiles with GLES on
  a 3D virtual GPU and with Pixman, plus private sessions on a Radeon, in
  both engine modes. Client GPU buffers showed exact pixels. An invalid
  buffer affected only its own client. A full-screen GPU buffer frame cost
  0.6–1.1 ms of host CPU in the guest, against 1.1–1.8 for shared memory with
  Pixman. All four jobs
  [passed on GitHub](https://github.com/hamza-rx12/wadi-wm/actions/runs/51726243077)
  at `d3a9bd6`, without a GPU.
- **C03** — [Launching](nested.md#launching-programs) and
  [keyboard settings](configuration.md#keyboard-layout-and-typing) passed in
  both engine modes, also pinned to one CPU and in the CI container. Real
  programs got whole arguments, the right display and no host descriptors.
  120 quick launches left no zombies. Running apps survived a killed worker,
  and nothing started while locked. Foot received Compose and French text
  after a reload. Bad settings changed nothing. A configuration with two
  layouts loads in about 7 ms instead of 2 on this machine. The five guest
  profiles still pass, but keyboard settings were not tried in the guest
  or on a physical keyboard. All four jobs
  [passed on GitHub](https://github.com/hamza-rx12/wadi-wm/actions/runs/51722111767)
  at `d6a9386`.
- **C02** — A [relative mouse and visible cursor](cursor.md) passed private
  tests and guest boots in both engine modes. Captured pixels matched the
  reported cursor on two heads, one rotated at scale 2. Unplug, pause, mouse
  loss and client exit left no stale cursor, button or drag. The guest now
  repaints only damaged areas. All four jobs
  [passed on GitHub](https://github.com/hamza-rx12/wadi-wm/actions/runs/51719048260)
  at `61c66d9`. Physical mice remain untested.
- **C01** — [CI jobs](testing.md#compositor-in-ci) lint, test and run Wadi's own
  compositor in both engine modes. Reproduced in Ubuntu 26.04 and sandboxed
  Fedora 45 containers, twice per mode. The new jobs' commands caught a
  planted compile error, a failing test and a reversed window drag. The
  default lint missed the compile error, and every unit test passed with
  the reversed drag. All four jobs
  [passed on GitHub](https://github.com/hamza-rx12/wadi-wm/actions/runs/51712656680)
  at `87f4914` in under four minutes.
- **H05** — [Daily-driver assessment](daily-driver-trials.md) defers standalone
  use. Six guest boots, matched private workloads and application trials
  passed except one Foot stress run, which hit the known intermittent
  Foot termination error. No physical, energy or full-day evidence exists.
- **H04 guest** — [Six IPC and five embedded pauses](virtual-resume.md)
  retained clients across interrupted resize and unplug. A delayed flip
  drained before the new frame appeared and the client got its callback.
  Destroying released test buffers resolved a one-descriptor increase.
  The final idle samples showed stable descriptors and CPU ticks. Only
  the nested fixture tested locking across reactivation. QMP stop and
  continue did not exercise driver suspend.
- **H03 guest** — [Two virtual scanouts](virtual-outputs.md) passed
  removal during fullscreen, delayed flip handling, interrupted resize
  and reconnect in IPC and embedded modes. Four clients survived zero
  outputs. A delayed IPC focus response did not reclaim a removed head.
  Lock hotplug remains limited to the nested fixture.
- **H02 guest** — [Three clients](virtual-input.md) passed focus,
  interrupted resize, inactive release, reload, keyboard and tablet
  reconnection and worker recovery on two boots. The lab owns activation
  and keeps DRM during pauses. A guest-only cursor setting resolved an
  intermittent [H00 pixel mismatch](virtual-lab.md) across six rerun boots.
- **H01 guest** — [Four launches](direct-output.md) across two cold
  boots matched 20 client and background captures and 24 flip completions.
  Each competing host failed with EBUSY. Fresh logs and a serial handshake
  fixed a relaunch race. Locking remains unavailable on the direct host.
- **H00** — Two [guest boots](virtual-lab.md) passed Wadi artifact
  checks, software-rendered pixels, serial recovery after GPU removal
  and independent QMP shutdown. Both overlays were discarded.
- **P17** — [Hardware gates and rollback](hardware-readiness.md)
  distinguish single-output experiments from standalone lock support.
  The review did not access a physical seat or change session settings.
- **P16** (`600141b`) — [Two-hour soak](stability-soak.md) completed 368 windows,
  184 fixture lock cycles and both planned IPC recoveries. No missed
  observations or unexpected replacements. All stacks passed teardown.
- **P15** — [Output traces](output-submissions.md) accounted for all
  observed swaps. No production scheduling changes. Both modes passed
  input, pacing, locking, cover and output tests.
- **P14** — [Backend decision](decisions/0005-backend-presentation.md)
  separates a disposable display test from standalone lock support.
  Retain Winit for nested work. Smithay’s page-flip event lacks a Wadi
  submission ID, so late events across resets need explicit handling.
- **P13** (`2490664`) — [Parent traces](presentation-feedback.md) showed Mesa binding
  the presentation protocol but no requests for individual frame feedback
  in four ordinary runs. Winit lacks a safe API for that evidence.
  The ordinary protocol remains withheld.
- **P12** (`8466d85`) — [Repeated rendering](sustained.md) covered 27 private
  windows. All settled samples recorded zero CPU ticks. Instrumented nested
  hosts submitted no idle frames. Both IPC stacks recovered once under
  cover and finished two further windows. River used 2.1–2.7 CPU ms/action
  on the common mix. Different compositor stacks limit direct comparison.
- **P11** (`bcf2658`) — [Independent cover tests](nested.md#independent-cover-lifetime)
  verified role replacement and black fallback on virtual heads.
- **P10** (`e73b58f`) — Removed the lock grant based on a second redraw.
  The private observer remains a test fixture.

The [roadmap](roadmap.md) tracks wider milestones and [known issues](roadmap.md#known-issues-and-next-trials).

## Keeping this file current

Update this snapshot in the same commit as each advance, new problem,
resolution or priority change. Give the evidence, impact and next check.
Distinguish proposed work from work underway. Move resolved items out of
the open list and link their verification. Keep recent results here and
detailed measurements in the linked reports.

Git preserves each snapshot. Use `git log --oneline -- docs/status.md`
to find changes and `git show <revision>:docs/status.md` to read the state
at any revision from this file's introduction onward.
