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
| Blur | `blur_size = 20` with an opacity below 1 | Works |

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

## Blur

The size says how far colors spread, in 0–64 logical pixels. Blur shows only behind
windows with an opacity below 1. What it shows depends on the window:

- Tiled windows show the blurred desktop, which is the background and the panels
  below windows. A floating window that lies under a tile is not shown.
- Floating windows show everything below them, other windows included.

Wadi draws that part once, shrinks it to a quarter in both directions and spreads it
with one horizontal and one vertical Gaussian pass. It keeps only the small picture:
one per display for all tiles, and one for each transparent floating window. On a
2880x1800 display the shared one takes 1.3 MB. It is made again only when something
in it changes, so typing, scrolling tiles and an idle desktop reuse it. A floating
window needs a new one when it moves and whenever something below it changes. If the
GPU cannot make one, for example without free memory, Wadi says so and draws without
blur until the next reload.

Menus, panels and launchers are not blurred, and neither are apps that are
transparent by themselves.

## Checks

```sh
python3 -B scripts/nested.py --mode ipc --corners
python3 -B scripts/nested.py --mode embedded --corners
python3 -B scripts/nested.py --mode ipc --opacity
python3 -B scripts/nested.py --mode embedded --opacity
python3 -B scripts/nested.py --mode ipc --shadows
python3 -B scripts/nested.py --mode embedded --shadows
python3 -B scripts/nested.py --mode ipc --blur
python3 -B scripts/nested.py --mode embedded --blur
```

The profiles compare pixels at scale 1 and 1.6. Only corners may change, switching
the effect off restores the earlier picture, and the screen after partial repaints
must equal a complete one. A round window at 99.9% opacity must look like an opaque
one. Every wallpaper pixel beside a window must have the darkness that the formula of
its shadow gives. A sharp edge in the wallpaper must become a Gaussian curve behind a
blurred window, and a counter must show that no needless picture was made. The
[scale test](scale.md) in the guest repeats this on
real display buffers, on a normal and a rotated head, with GLES and Pixman. For blur
it only shows that a plain background stays as it is.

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

No cost was measurable here either. Blur of size 20 was measured in three rounds, at
opacity 0.9 and 0.8. Medians per frame, where all includes shadows and round corners:

| Workload | Opacity only, CPU / GPU | Blur, CPU / GPU | All, CPU / GPU |
|---|---:|---:|---:|
| New content in a window | 838 / 145 µs | 628 / 176 µs | 625 / 164 µs |
| Tiles scroll | 525 / 295 µs | 710 / 340 µs | 667 / 345 µs |
| New content below a floating window | 891 / 203 µs | 1797 / 673 µs | 1915 / 698 µs |

Only the last case makes a new picture for every frame. Its cost grows with the size
of the floating window. A video below a transparent floating window is the case to
avoid on battery. Power and the laptop's own display were not measured.
