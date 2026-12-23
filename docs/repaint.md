# P04 · Damage on static tiles

Base `fe80d50`. Use the [P03 machine and release setup](renderer-isolation.md).
The previous conservative box and the new path run in the same process.
Three pairs reverse order in the middle. Each phase alternates ten
focus changes, one per 140 ms. The script captures outside the timed
interval. Timing includes diagnostic logging. CPU sums schedstat deltas
for surviving parent, host and worker threads. First-swap time runs from
fixture key receipt to the first completed submit, before any subsequent
client repaint. The [raw phases](repaint.csv) preserve run spread.

```sh
for clients in '' --exact
do
    python3 -B scripts/repaint.py $clients
    python3 -B scripts/repaint.py $clients --gpu-parent
done
```

The P03 pair uses `--exact`. Each toplevel occupies 621 × 696 content
pixels. In the trace both roots reported 6 × 15 buffer damage around
focus, in addition to descendant commits. The first repaint preceded
those commits. Stacking changed even though neither tile moved.
The old merged physical rectangle covered 882,000 pixels. Smithay
0.7.1's OutputDamageTracker expects render elements for the entire
scene. Our host clips surface trees separately, clears solid backgrounds
under them and projects virtual heads into one framebuffer. Keep the
existing history and use Smithay rectangle subtraction and opaque regions
for the narrow case with measured savings.

A buffer of age one already contains the last submission. Only when
there is no client or forced damage, every placement matches by ID except
color and all tiles are disjoint can we clear just the exposed strips.
A single opaque root region must cover each affected content rectangle.
Otherwise the old background can show through. Check at most eight
tiles and submit at most eight strips. Overlap, popups, panels, movement,
missing opacity and older buffers take the conservative path. History
still records the larger box so a later buffer can recover safely.
Lock drawing remains an independent full clear.

## Validation

Run `scripts/nested.py` separately with `--damage`, `--xdg`, `--panels`,
`--outputs`, `--locking`, `--pacing` and `--input` for each of
`--mode embedded` and `--mode ipc`. Both passed. The damage test holds
two XRGB clients through four focus changes, then generates 24 seeded
navigation and resize steps. Fixture packet 10 forces a fresh full draw,
bypassing age and border selection. Compare all 1280 × 720 RGB pixels
before and after. Checks also cover clipped delayed sizes, popup movement,
panels, scaled heads and locked cover loss. This oracle shares scene
construction and GLES drawing. It checks incremental damage independently
of history but cannot detect a layout error common to both paths or prove
parent presentation. Existing input checks cover overlapping floating
windows, drag cancellation and focus recipients.

## Results

Each row compares old and new medians, with three runs per setting.
Area is total repaint in megapixels over 30 actions, including client
updates and buffer recovery. Full counts include age fallbacks.

| Foot | Renderer | Mode | CPU ms/action | First swap ms | MP | Full |
|---|---|---|---:|---:|---:|---:|
| Exact | Software | Embedded | 114.0 → 58.9 | 4.46 → 1.83 | 52.92 → 26.78 | 0 → 0 |
| Exact | Software | IPC | 111.5 → 60.0 | 4.39 → 1.82 | 52.92 → 26.78 | 0 → 0 |
| Exact | Radeon | Embedded | 2.48 → 2.81 | 0.82 → 0.83 | 54.76 → 53.04 | 2 → 3 |
| Exact | Radeon | IPC | 4.21 → 3.53 | 1.30 → 1.33 | 53.88 → 53.04 | 2 → 3 |
| Default | Software | Embedded | 106.5 → 106.4 | 4.80 → 4.78 | 52.04 → 52.04 | 0 → 0 |
| Default | Software | IPC | 105.2 → 105.0 | 4.85 → 5.02 | 52.04 → 52.04 | 0 → 0 |
| Default | Radeon | Embedded | 2.90 → 2.93 | 0.65 → 0.68 | 52.15 → 52.20 | 2 → 3 |
| Default | Radeon | IPC | 3.62 → 3.10 | 0.88 → 0.82 | 53.02 → 52.20 | 2 → 3 |

Only the exact software pair used the shortcut, 30 times per mode.
Each qualifying swap painted and submitted 10,568 pixels. Both modes
still swapped 60 times. Default Foot did not qualify and the Radeon
path normally reported age two. Its higher embedded CPU median and
small latency increases have overlapping ranges and no strip draws.
Retain the bounded improvement for qualifying software scenes only.
The CSV reports requested EGL damage, not GPU memory traffic.
