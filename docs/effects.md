# Visual effects

Effects exist only in Wadi's own compositor. Each one is off by default and set by
itself in `wadi.appearance`. The WM engine and the window managers know nothing
about them.

| Effect | Setting | State |
|---|---|---|
| Round corners | `corner_radius = 12` | Works |
| Transparency, shadows, blur | | [Planned](roadmap.md#own-compositor) |

## Round corners

The radius belongs to the outer edge of the border. The app's image inside it gets a
smaller one, so the border keeps its width around the corner. Fullscreen windows,
menus, panels and the lock screen stay square. A click in the small area outside a
round corner still belongs to the window.

Only the four corner squares of a window pass through a shader. Everything else is
drawn as without the effect, and apps' opaque areas still skip blending. Without a
rounded window on screen nothing is compiled or drawn. Pixman has no shaders, so
corners stay square there and the log says so once.

A focus change repaints a round window as a whole. With square corners Wadi can
often repaint its border alone.

## Checks

```sh
python3 -B scripts/nested.py --mode ipc --corners
python3 -B scripts/nested.py --mode embedded --corners
```

The profile compares pixels at scale 1 and 1.6. Only corners may change, switching
the effect off restores the earlier picture, and the screen after partial repaints
must equal a complete one. The [scale test](scale.md) in the guest repeats this on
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
Power, focus changes and the laptop's own display were not measured.
