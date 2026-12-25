# C05 · Real seats

**Verified on 25 December 2026 in the disposable guest only.** No physical
display, keyboard or mouse was used.

With `--seat`, Wadi borrows the display and input devices from a seat
manager through libseat. It runs as an ordinary user. When you switch to
another console it gives the devices up, and when you come back it takes
them again. Applications keep running in between.

`--virtual-input` still opens the devices as root for the older profiles.
Both refuse to start outside the lab guest.

## What happens on a switch

1. Ctrl+Alt+F1 to F12 asks the seat manager for another console. The host
   handles these keys before the lock screen, the WM and every binding, so
   they work while the WM worker is stuck.
2. The seat manager takes the devices back first and tells Wadi afterwards.
   A frame drawn in between is refused. Wadi logs `display refused` and
   waits. If no seat change follows within three seconds, it stops.
3. Wadi drops held keys, buttons and drags, closes its input devices and
   stops drawing.
4. On return it opens the input again, reads the state of the displays, sets
   them from dark and redraws everything. Expect a short black flash.

Input devices are found through udev. A keyboard or mouse can leave and
return without pausing the session.

## A lost seat manager

libseat 0.9.3 does not report a dead `seatd`. It wakes its caller forever
instead, which kept one core busy. [session.rs](../src/direct/session.rs)
sends a harmless request after 16 wakes without news. That fails if the
manager is gone. Smithay 0.7.1 then panics, which Wadi catches in that one
place to stop through its normal exit path. Applications are lost.

A killed `seatd` also leaves that console without a keyboard. Wadi has no
right to repair it. In the guest, restarting `seatd` and then starting and
quitting Wadi restored it.

## Switching displays off

Wadi switches displays off [when idle](configuration.md#locking-when-idle) or
by shortcut. Programs can do it through
`wlr-output-power-management-unstable-v1`. All of this works only here, never
inside another desktop.

1. Wadi waits for the frame in flight, then disables the controller, its plane
   and its connector. This is not a black picture.
2. A dark display gets no frames. Apps that only show there receive no frame
   callbacks, so an animation stops by itself.
3. Any input except a release switches the displays on if all of them are off.
   The host does this itself. The next frame repaints everything.

A [lock](locking.md) taken in the dark is confirmed at once. A display that is
unplugged while dark returns switched on. After a console switch the displays
stay dark until the first input.

The guest profile `--power` checks this with two displays against the kernel's
own report. It covers held frames, an animated app, both kinds of lock, a
console switch, a replug, a killed client and a killed worker. A dark session
with an animated app used no CPU for a second.

In a throwaway copy of the lab, swayidle 1.9.1, swaylock 1.8.6 and wlopm 1.0.0
locked the guest, switched its display off and saw it return with movement.
It also returned after swayidle was gone.

No real display has been switched off yet. The power saved is unmeasured.

## Repeat the tests

Use the [3D guest setup](gpu-output.md#repeat-the-tests). The base must be
new, because older ones lack `seatd`, `setpriv` and libseat.

```sh
base="$HOME/.cache/wadi-lab/arch-7.3.6-c05"
logs=$(mktemp -d)
python3 -B scripts/lab/build.py "$base"
python3 -B scripts/lab/run.py --seat --renderer pixman "$base" "$logs/pixman"
python3 -B scripts/lab/run.py --seat --gpu /dev/dri/renderD128 "$base" "$logs/gles"
python3 -B scripts/lab/run.py --loss --renderer pixman "$base" "$logs/loss"
```

Each profile boots once per engine mode, except that `--loss` kills the host
in the first boot and `seatd` in the second.

## Results

- Wadi ran as user 1000 with no capabilities.
- The [H04 resume profile](virtual-resume.md) passed with real console
  switches in place of its scripted pauses. It covers a drag, a pending
  flip, a stuck and a killed worker, and a display unplugged while away.
  Pixels matched after every return, and no input leaked to a client.
- Ten switches during a full-screen animation lost no client. Every boot
  met at least one refused display operation and continued.
- While away the host and worker used no CPU for 1.5 seconds. Descriptors
  stayed within one between two rounds of five switches.
- After a killed host, three consoles were usable again within a second.
- All earlier guest profiles and private suites still pass.

This passed in both engine modes, with Pixman and with GLES on the 3D guest.

## Limits

- The profiles here use `seatd`. The [console profile](tty.md#evidence) repeats
  switches and a killed host with logind, which most desktops use.
- The guest has no suspend, real graphics driver or monitor timing.
- Taking the display back always resets it. Reusing the picture that is
  already there could avoid the black flash later.
- `--renderer=auto` loads the graphics driver before it falls back to Pixman.
  Without a GPU this keeps about 100 MiB resident instead of 15.
  `--renderer=pixman` avoids it.
- Wadi still reads test commands from standard input and stops when it
  closes. This must go before real use.
- There is one seat and no login session entry. [Locking](locking.md) came later.
