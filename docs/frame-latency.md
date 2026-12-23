# P06 · Input to host submission

Base `e173c98`. Use the [P05 replay](submissions.md) and the P03
renderers. The S13 sequence waits for observed results between actions.
Grim runs in parallel with host work. The [measurements](latency.csv)
exclude the time from swap to a matching screenshot. The separate S13
comparison reports capture-inclusive observations.

```sh
python3 -B scripts/compare-nested.py --trace 2>sw.trace
python3 -B scripts/compare-nested.py --trace --gpu-parent 2>gpu.trace
python3 -B scripts/latency.py sw.trace gpu.trace > latency.csv
python3 -B scripts/test-workloads.py
```

Run 0 uses llvmpipe, run 1 Radeon. Check both GL renderer lines in each
trace. Each host has its own monotonic Instant origin. All stage columns
are milliseconds relative to reading the H/L key press or held resize
motion, except these intervals.

* **wait** spans decision acceptance to redraw consumption. It includes
  geometry, configure generation, client dispatch and waiting for Winit.
* **draw** spans redraw consumption to entering Smithay submit. It includes
  scene preparation, bind, age recovery, drawing and finish.
* **egl** spans entering submit to the successful swap marker. It includes
  Winit notification, EGL and host bookkeeping. GPU execution may continue.

The decision boundary includes asynchronous worker response when relevant.
Match the first subsequent attached client buffer by toplevel ID
after an acknowledgement of a configure serial sent within that action.
The client column requires attachment. A later swap in that action is
reported as client_swap. This is a temporal association and cannot identify
the first physically visible change. Optional stages can be absent. Never
carry an unfinished input across the next action. The test includes an
interrupted input, an unrelated serial and a different client.

## What the parent tells us

Smithay 0.7.1 `backend/winit/mod.rs` calls pre_present_notify before
EGL swap. Winit 0.30.13 Wayland `window/mod.rs` coalesces requests and
`event_loop/mod.rs` suppresses redraw while the callback is outstanding.
The next opportunity includes waiting until work requests another redraw.
The Wayland wl_surface.frame contract gives scheduling guidance. The
backend exposes no presentation timestamp or target deadline. Buffer age
describes repair work. Neither boundary proves scanout, a missed refresh
or disappearance of pre-lock pixels. Packet arrival during drawing and
kernel queue residence precede input receipt and remain unmeasured.

## Results

One session per mode and renderer, 36 samples per action in each.
All 432 steps reached both a first swap and a swap following an acknowledged
client attachment before the next step. No superseded input in this paced
trace. With only 36 observations p99 is the maximum. See the CSV for
ranges, nearest-rank tails, counts and individual stage distributions.

| Renderer | Mode | Focus | Scroll | Resize |
|---|---|---:|---:|---:|
| Software | Embedded | 4.85 / 47.10 | 4.44 / 46.93 | 5.77 / 32.73 |
| Software | IPC | 6.01 / 44.81 | 6.01 / 47.85 | 4.64 / 39.04 |
| Radeon | Embedded | 0.89 / 2.55 | 1.01 / 3.10 | 0.95 / 3.90 |
| Radeon | IPC | 1.26 / 3.39 | 1.17 / 3.16 | 1.23 / 4.53 |

Cells are median first / client swap ms. Median first EGL intervals
ranged from 3.54 to 4.64 ms on software and 0.08 to 0.14 on Radeon.
Decision medians stayed below 0.19 ms and decision-to-redraw below
0.15 ms. Subsequent client work waits on a combination of client CPU,
single-loop dispatch, drawing and parent opportunities. No avoidable
timer or configure loop emerged. Keep pacing, worker isolation and
the lock handshake unchanged. The idle windows had zero redraws in
all four traces. Use the two-mode input, output, locking and pacing
scenarios for delayed workers, disconnects, interrupted animation,
callbacks, client exit, lock isolation and output churn.

These scenarios passed in both modes, including 12 pixel-only callbacks
per mode without policy work and no redraws after settling.
