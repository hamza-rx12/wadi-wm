# Visual effects

Effects exist only in Wadi's own compositor. Each one is off by default and set by
itself in `wadi.appearance`. The WM engine and the window managers know nothing
about them. Effects need a GPU. Without one Wadi draws windows as if they were off
and says so in the log once.

| Effect | Setting | State |
|---|---|---|
| Round corners | `corner_radius = 12` | Works |
| Transparency | `focused_opacity = 1`, `inactive_opacity = 0.9` | Works |
| Shadows | `shadow_size = 24`, `shadow_opacity = 0.5` | Works |
| Blur | | [Planned](roadmap.md#own-compositor) |

## Round corners

The radius belongs to the outer edge of the border. The app's image inside it gets a
smaller one, so the border keeps its width around the corner. Fullscreen windows,
menus, panels and the lock screen stay square. A click in the small area outside a
round corner still belongs to the window.

Only the four corner squares of a window pass through a shader. Everything else is
drawn as without the effect. Without a
rounded window on screen nothing is compiled or drawn.

A focus change repaints a round window as a whole. With square corners Wadi can
often repaint its border alone.

## Transparency

One opacity belongs to the window with the focus and one to all others, from 0.1 to
1. The windows behind and the desktop show through. The border keeps its full
color. Fullscreen windows, menus, panels and the lock screen stay opaque.

With two different opacities, a focus change repaints both windows as a whole.

The surfaces of one app fade together: what an opaque surface hides stays hidden.
Where an app blends two visible surfaces by itself, each one is faded, so that part
is a little less transparent. An app that is transparent by itself, such as a
terminal with its own opacity, still shows the border color behind it unless Wadi
fades it too.

Where a round border meets a transparent image, each covers its own part of a pixel.
No line shows between them at any opacity.

Smithay 0.7.1's CPU renderer darkens a faded image without an alpha channel instead
of showing what is behind it. This is why transparency also needs a GPU.

## Shadows

The size says how far a shadow fades from the edge of a window, in 0–64 logical
pixels. It is black, lies a quarter of its size lower than the window and follows
round corners. The opacity, 0.1–1, belongs to its darkest part. Half of it is left
at the edge of the window.

- A shadow never shows through its own transparent window. That of a neighbor can
  show faintly at the edge of a transparent one.
- Tiled windows cast theirs under all windows, so they never darken a neighbor.
  Floating windows cast theirs on every window below them.
- A window that left the screen keeps the part of its shadow that is still on it.
- Fullscreen windows, menus, panels and the lock screen cast none. A shadow stays
  on its own display and inside the area that panels leave free.

A shader computes the shadow from the distance to the window, so there is no
blurred image to keep. It draws only around the window. New content repaints the
window without its shadow, and a move repaints both.

## Checks

```sh
python3 -B scripts/nested.py --mode ipc --corners
python3 -B scripts/nested.py --mode embedded --corners
python3 -B scripts/nested.py --mode ipc --opacity
python3 -B scripts/nested.py --mode embedded --opacity
python3 -B scripts/nested.py --mode ipc --shadows
python3 -B scripts/nested.py --mode embedded --shadows
```

The profiles compare pixels at scale 1 and 1.6. Only corners may change, switching
the effect off restores the earlier picture, and the screen after partial repaints
must equal a complete one. A round window at 99.9% opacity must look like an opaque
one. Every wallpaper pixel beside a window must have the darkness that the formula of
its shadow gives. The [scale test](scale.md) in the guest repeats this on
real display buffers, on a normal and a rotated head, with GLES and Pixman.

## Cost

A terminal filled its whole window again for every frame, beside a second window.
Five runs of 2.5 seconds each alternated between the cases on an AMD Strix GPU, in
the nested host at 1280x720, embedded engine, GLES. Medians per frame:

| Case | CPU | GPU |
|---|---:|---:|
| Before the feature | 1247 µs | 260 µs |
| Corners off | 1241 µs | 241 µs |
| Radius 16 | 1266 µs | 246 µs |

The runs of one case differ by more than the cases do, so no cost was measurable.
A second run of four rounds compared transparency:

| Case | CPU | GPU |
|---|---:|---:|
| Before both features | 1152 µs | 240 µs |
| Off | 1267 µs | 256 µs |
| Opacity 0.9 | 1093 µs | 242 µs |
| Opacity 0.9 and radius 16 | 1203 µs | 240 µs |

This too is within the noise. A third run of four rounds compared shadows:

| Case | CPU | GPU |
|---|---:|---:|
| Before shadows | 1247 µs | 216 µs |
| Off | 1005 µs | 231 µs |
| Size 24 | 1190 µs | 228 µs |
| Size 24 and radius 12 | 1351 µs | 249 µs |

New content does not draw a shadow again. In a fourth run three terminals scrolled
back and forth with animations, which repaints the shadows in every frame:

| Case | CPU | GPU |
|---|---:|---:|
| Before shadows | 1468 µs | 418 µs |
| Off | 1466 µs | 412 µs |
| Size 24 | 1243 µs | 423 µs |
| Size 24 and radius 12 | 1432 µs | 408 µs |

No cost was measurable here either. Power and the laptop's own display were not
measured.
