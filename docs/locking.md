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

## Sleep and D-Bus

`wadi-helper` is a small process that talks to D-Bus, so the compositor never
does. Build it beside the compositor. It needs libdbus:

```sh
cargo build --release --locked --features helper --bin wadi-helper
```

Wadi starts it when a setting needs it and ends it when none does. They share
one socket and one-byte messages.

- **Sleep.** The helper holds a delay inhibitor from logind. When sleep is
  announced, Wadi locks. The helper lets go once the lock is confirmed and
  takes a new inhibitor after waking. Without a lock program, or if it
  fails twice before it locks, Wadi lets the computer sleep and prints a
  warning. An unlock before the computer slept is followed by one more lock. On another console or without a display
  nothing of Wadi is visible, so the lock request is enough.
- **Staying awake.** It offers `org.freedesktop.ScreenSaver` on the session
  bus. A request ends with the program that made it. Only one program can
  own that name. If another desktop has it, the helper waits in line and takes
  over when that one closes. A video that already plays then has to ask again,
  for example after a pause. See [beside another desktop](tty.md#beside-another-desktop).
- **Trust.** Any program on a bus can send the helper a signal. It believes
  only what the bus itself or logind announced to everyone.
- **Failures.** Wadi starts a crashed helper again, up to three times a minute.
  After that it stays off until the next reload that finds it missing.
  Without the helper everything else works, but sleep does not wait. A missing
  bus costs only what needed it. If a bus goes away for more than about two
  seconds, that part stays off until Wadi starts again.

The helper uses the [dbus](https://crates.io/crates/dbus) crate, which binds the
reference library libdbus. It was chosen on 25 December 2026 over zbus, which
brings an async runtime, and rustbus, without a release since 2023. The helper
has one thread for each bus, about 0.7 MB of its own memory, and does not wake
when other programs use the buses.

## The lid and sleep

Wadi reads the lid from libinput and never asks for sleep itself. By default
logind sleeps when the lid closes, unless the computer is docked. Its
`HandleLidSwitch` settings change that. Wadi locks in either case, but only
while its own console is active, and only with a lock program installed.

Logind [checks again and again](https://github.com/systemd/systemd/blob/v262/src/login/logind-button.c)
while the lid is closed, and counts another display only while it is switched
on. Wadi switches displays off when nobody is there. A closed laptop with
another display may then fall asleep. Coming back to Wadi's console could do
the same, because the displays start dark. This follows from the source of systemd
262 and was not tried. `HandleLidSwitch=ignore`, or on external power
`HandleLidSwitchExternalPower=ignore`, prevents it.

A key press lights the panel even if the lid counts as closed, so a broken
sensor leaves nobody in the dark. If the computer wakes up closed, the panel
stays off.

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

- **Sleep.** `tests/helper.rs` runs the real helper on a private bus with a
  stand-in for logind. The guest profile `--sleep` runs the compositor with a
  stand-in for the helper, in both engine modes and with both renderers. The
  answer waited while a frame was held back. In a throwaway copy of the lab,
  the real helper, systemd-logind and swaylock 1.8.6 worked together. In eight
  of eight sleeps, logind started its sleep step 30 to 60 ms after the request
  and after the confirmed lock. That step was only a log line, and Wadi ran as
  root because the guest has no polkit.

- **Lid.** The guest profile `--lid` closes and opens a virtual lid switch, in
  both engine modes and with both renderers: alone, with another display that
  comes and goes, closed before the start, from another console and turned off.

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
- `loginctl lock-session` does nothing in Wadi yet.
- The lid was only tried with a virtual switch. The first port of the guest
  played the panel.
- No computer has really slept or woken up under Wadi.
- Without an installed lock program, Wadi never locks. It says so at the start.
- logind waits for a lock only for a limited time, 5 seconds by default. A
  lock program that takes longer lets the computer sleep unlocked.
- A change on the lock screen repaints both displays in full.
