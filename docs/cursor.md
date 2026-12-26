# C02 · Mouse and cursor

**Verified in private sessions and the Arch guest on 25 December 2026.
No physical mouse or display has been used.**

A relative mouse moves a visible cursor across every output of Wadi's own
compositor. IPC and embedded engine modes run the same code and passed the
same tests. The engine sees only drags, never motion or cursor images.

## Behavior

- [Pointer](../src/nested/pointer.rs) is the only owner of the position. It
  is kept in desktop coordinates, so a delta means the same distance on
  outputs of different scale or rotation.
- [Confinement](../src/nested/outputs.rs) keeps a position that is on an
  output. Otherwise it takes the nearest point of any output. Motion slides
  along edges and cannot rest in a gap or in the corner beside a smaller
  output. A step longer than a gap can cross it.
- The cursor appears at the first motion, from the middle of the first
  output. A pause, lock, output change, fullscreen switch or engine restart
  ends grabs and hover but not the position. The cursor returns there, or to
  the nearest point left, and a click works without moving first.
- Clients can supply a surface, name a shape through
  [cursor-shape-v1](https://wayland.app/protocols/cursor-shape-v1) or hide
  the cursor. Hotspots, attach offsets and output scale are applied. A
  client that exits takes its image with it.
- Named shapes come from the XCursor theme in `XCURSOR_THEME` and
  `XCURSOR_SIZE`, loaded once when first used. Without a theme, every shape
  is a built-in arrow. Programs get `XCURSOR_SIZE` too, because X11 apps would
  otherwise derive a larger size from a high display. Animated themes show their first frame, because
  animation would need a timer.
- An image the renderer cannot represent is skipped and reported once. An
  extreme buffer scale used to end the guest session for every client. The
  same guard now covers windows, which shared that failure path.
- In a nested window the outer compositor draws named shapes, so hover costs
  no frame. Wadi draws only surfaces supplied by clients.

The `xcursor` crate (MIT) was already in the lock file through Smithay. It
adds one direct dependency and no new package.

## Drawing cost

Cursor and window damage are separate rectangles, at most six, so a cursor
far from an updating window does not repaint the space between them. The
guest host used to repaint a full head for every flip. It now records what
each of its two buffers missed and repaints only that. Motion submits only
the outputs that show the cursor, once per refresh however fast the mouse is.

| Guest measurement, Pixman, 800×600 | IPC | Embedded |
|---|---:|---:|
| CPU per second of 250 Hz motion, hidden cursor | 28–32 ms | 25–35 ms |
| CPU per second of 250 Hz motion, visible cursor | 25–30 ms | 27–33 ms |
| Same with a temporary build that repaints fully | 35 ms | 48 ms |

Each value is a six-second sample with 10 ms ticks, from three runs for the
normal build and one for the full repaint. The hidden case also varied by
up to 17 ms between builds. The cursor's cost is therefore below what this test
resolves, and the full-repaint gap is only an indication. Over 88 draws in
one instrumented run, the medians were 0.25 ms to paint and 0.05 ms to
submit. Setting a mode on a newly connected output blocked for up to 14 ms.

After motion stops, neither process used a CPU tick for a second. These
numbers come from a small software-rendered virtual display. They say
nothing about a real GPU, latency or battery life.

## Tests

```sh
python3 -B scripts/nested.py --mode ipc --cursor
python3 -B scripts/nested.py --mode embedded --cursor
timeout -k 10s 160s python3 -B scripts/lab/run.py --mouse "$base" "$logs/mouse"
```

The nested profile runs in CI. It compares each partial draw with a full
one. The [guest profile](../scripts/lab/mouse.py) sends relative events to
a virtual mouse through libinput and KMS. It compares captured pixels with
the reported cursor on both heads, including a rotated head at scale 2. It
also checks clicks, resize drags, a pause during a drag, unplugging the
output under the cursor, mouse loss and client exit. Follow the
[guest setup](virtual-outputs.md#repeat-the-test) first. Generated unit
tests check 48,000 motions over random layouts and changes between them.

Existing guest tests now leave 50 ms between a motion, a key and a click.
Libinput reads each device in turn, so events queued on two devices during
one draw have no common order. They had been sent microseconds apart.

An independent review found the fullscreen, engine restart and extreme scale
failures. The first and last were reproduced in the guest before the fix.
No test covers a cursor on the lock screen, a border recolored under a
client cursor, or damage that arrives while only one output is busy.

## Limits

- Loading a shape reads its theme file on the event loop once per output
  scale. On this machine an ordinary Adwaita shape took 2 ms and its largest,
  the 4.7 MB progress spinner, took 5–10 ms.
- Destroying only the `wl_subsurface` role leaves its pixels until the next
  commit of that window. Smithay 0.7.1 gives no notice of it.
- The cursor is drawn by software. A hardware cursor plane needs a real
  driver to judge, and belongs with GPU output (C04) and hardware (C05).
- Acceleration uses libinput's default and has no setting yet.
- In a nested window, Winit does not report the pointer leaving. A
  client-supplied image can stay at the edge until the window loses focus.
- The nested lock screen repaints fully on every cursor motion.
