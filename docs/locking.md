# C06 · Screen locking

**Verified on 25 December 2026 in the disposable guest only.** No physical
display was used.

When Wadi drives a display directly, a lock program can lock it through
`ext-session-lock-v1`. Wadi has no lock screen of its own. Any program that
speaks the protocol works, for example swaylock. Wadi starts it by itself
when you are [away](configuration.md#locking-when-idle) or press a shortcut.

Inside another desktop Wadi still offers no locking, because it cannot see
what its parent shows. Use the parent's lock there.

## What happens

1. A lock request stops normal drawing and input at once. Wadi draws a black
   frame on every display, without a cursor.
2. Each frame remembers which lock it was drawn for. The display reports when
   it finished showing a frame. Wadi tells the program "locked" once every
   connected display finished a black frame for this lock.
3. Only then do the lock program's own surfaces and the cursor appear. A
   display without a lock surface stays black.
4. An unlock from the program that holds the lock restores the windows.

While locked, Wadi runs no shortcut except [bindings](configuration.md#media-keys)
that you marked `locked = true`. Those can only start a program or switch
the displays off. The lock
screen does not receive these keys.

These never count as proof: a frame from before the lock, a frame that was on
its way when the seat left, a timeout, or having no display at all.
[heads.rs](../src/direct/heads.rs) holds this rule in `Flip::proof` and
`proven`. The one function that paints direct frames checks the lock first.

## If something fails

| Event | Result |
|---|---|
| The lock program dies | The screen stays black and locked. Wadi starts the configured program again, up to three times, and each key press allows three more. Another program can also take over, from another console if needed. While the first is alive, others are refused. |
| The WM worker dies | It restarts behind the lock. |
| A display is added or returns | It shows black until the program covers it. |
| You switch consoles | Ctrl+Alt+F1 to F12 still work. On return only the lock is drawn. |
| **Wadi itself dies** | **The lock is gone.** Applications close, and the console that started Wadi is usable by whoever sits there. |

The last row matters before daily use. Start Wadi so that its console logs out
when it ends, for example with `exec`. Lock or log out of other consoles too.
Wadi does not protect them.

## Repeat the tests

Build the guest files as described for [GPU output](gpu-output.md#repeat-the-tests),
with the base from [real seats](seats.md#repeat-the-tests).

```sh
python3 -B scripts/lab/run.py --lock --renderer pixman "$base" "$logs/pixman"
python3 -B scripts/lab/run.py --lock --gpu /dev/dri/renderD128 "$base" "$logs/gles"
```

Each run boots once per engine mode, with two displays and one of them
rotated at scale 2.

## Results

Both engine modes passed with Pixman and with GLES on a 3D virtual GPU.

- With completions held back on both displays, no confirmation came. Each
  display then finished its own black frame first.
- Captures of both displays showed only black, the lock surfaces and the
  cursor. This held through shortcuts, a killed worker, unplug and replug, a
  console switch and a killed lock program.
- Keys reached the lock program and no window. The same key and click reached
  a window after the unlock.
- A lock requested on another console, or without any display, was confirmed
  only after Wadi showed a black frame.
- A still locked screen used no CPU over 1.5 seconds.
- swaylock 1.8.6 locked both displays, showed typing feedback, covered a
  returned display and unlocked after Enter. It ran from a throwaway copy of
  the lab with a dummy password module, so no real password check was tested.
  That test is not in the repository.
- A lock requested while both displays were off was confirmed without switching
  them on. A disabled display cannot show a window, and the first picture after
  waking was the lock.
- **Idle and sleep.** swayidle 1.9.1, swaylock 1.8.6 and systemd-logind ran in
  a throwaway copy of the lab. Nothing locked while the pointer moved. The lock
  followed after one second at rest. When asked to sleep, logind started its
  sleep step about 70 ms later, after Wadi had confirmed the lock. Without
  swayidle it started unlocked. All four boots agreed, two per engine mode.
  The sleep step was replaced by a log line, so the guest never slept.
  swayidle ran as root, because the guest has no polkit. That test is not in
  the repository.

- **Built-in locking.** The guest profile `--away` locks by time and by
  shortcut and switches the display off, with a test program as the lock
  screen. swaylock 1.8.6 also ran through Wadi's defaults in a throwaway copy
  of the lab. It locked by itself and unlocked with a typed password in eight
  of eight rounds. The password module accepts anything. Without one, swaylock
  exits after locking. Wadi started it three more times and stayed black.
- That trial found a bug from the first version. A lock program that drew
  before the confirmation never got the keyboard, so nobody could type a
  password. The `--lock` profile now covers this order.

Planted bugs checked the tests. The guest caught windows drawn after a lost
lock program and shortcuts that ran under the lock. The unit test caught a
stale frame and a single display counting as proof. Clicks are
stopped in three places. The guest saw a leak only with all three removed.

The first version of the guest test missed the shortcut and click bugs. It now
checks the worker, the workspace and an unlocked click.

## Limits

- One display finishing before the other was not separated in the guest. The
  unit test covers it.
- Wadi draws only on the main plane of each display. A real driver could leave
  another plane lit. Check this on hardware.
- Wadi locks when idle but not yet before sleep. A program such as swayidle
  must do that, see the [setup](configuration.md#locking-when-idle).
- Without an installed lock program, Wadi never locks. It says so at the start.
- logind waits for a lock only for a limited time, 5 seconds by default. A
  lock program that takes longer lets the computer sleep unlocked.
- A change on the lock screen repaints both displays in full.
