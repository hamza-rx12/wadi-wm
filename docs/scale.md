# C07 · Fractional scale

**Verified on 25 December 2026 in private sessions and the disposable guest.**
No physical display was used.

Set a monitor's scale in `init.lua`. See the
[setting](configuration.md#monitor-scale) for its limits and names.

```lua
wadi.output("eDP-1", { scale = 1.6 })
```

## How it stays sharp

- A scale is stored in whole 120ths, the unit clients receive. 1.6 is 192.
- Apps that support `fractional-scale-v1` draw at exactly that scale. Wadi
  starts each window on a whole pixel and gives it the size of its buffer, so
  nothing is stretched. All sides of a border get the same number of pixels.
- Other apps draw at the next whole scale, 2 for 1.6, and Wadi shrinks the
  result. They look slightly softer and use more memory.
- The engine and its plugins keep working in logical units. Only
  [outputs.rs](../src/nested/outputs.rs) turns those into pixels.
- Clicks are matched against the drawn pixels.
- A window hears its new scale before its new size, so moving to another
  monitor costs it one frame, not two.

## Results

`scripts/test-scale.rs` draws a window whose every pixel stores its own
position. A capture then shows any stretching, shift or missing line.

- Scales 1, 1.25, 1.5, 1.6, 1.75 and 2 passed in both engine modes, for a
  window, a window with an invisible shadow and a popup. Every pixel matched.
  Borders were even. Clicks on the corner pixels reached the right pixel.
- Two monitors at 1.6 and 1.25 passed, also in the guest with the second one
  rotated. That covers moving a window, unplugging, returning, a lock over
  both and an idle check, with Pixman and with GLES. The guest compares
  colors within one level.
- A rejected value changed nothing. A crashed WM worker kept the scale.
- foot 1.28 and kitty received 1.6 and drew 610 pixels for 381 units, which is
  exact. A GTK 3 window drew at 2 and was shrunk.
- Moving the cursor repainted 1,845 of 921,600 pixels at 1.6, and 957 at 1.
- The existing profiles give the same pixels at whole scales as before.

Unit tests cover eight scales on awkward display sizes. Neighbouring regions
always meet, and every pixel leads to a position that leads back to it. Of
four planted bugs, the live test caught three. A unit test
missed the fourth until it tried several monitor positions.

## Limits

- With neither gaps nor borders, neighbouring windows can overlap or leave a
  line by one pixel at some positions. Exact buffers win over exact edges.
- If a display is not a whole number of units wide, an app that covers it can
  miss the last row or column. 2560 × 1600 at 1.6 divides evenly.
- Wadi sets only the scale. Position, resolution, refresh rate and rotation
  have no settings.
- A direct display accepts only the guest's outputs so far.
- Text quality on a real panel was not judged.

## Repeat the tests

```sh
cargo build --release --locked --examples
cargo build --release --locked --features direct-input,nested-fixture --bins
python3 -B scripts/nested.py --mode ipc --scale
python3 -B scripts/nested.py --mode embedded --scale
```

For the guest, prepare the files and base as for [seats](seats.md#repeat-the-tests)
and run `scripts/lab/run.py --scale` with each renderer.
