# 8. Keep embedded and IPC engine modes

**Accepted by the owner on 25 December 2026.** Wadi's compositor supports two
ways to run the WM engine. Both stay available, tested and compared.

| Mode | How it runs | If the engine crashes or hangs |
|---|---|---|
| Embedded | Direct function calls inside the compositor | It can take down the compositor and every app |
| IPC | A separate worker process over a private socket | The compositor and apps keep running while the worker is replaced |

Choose with `--wm-mode=embedded` or `--wm-mode=ipc` on `wadi-nested`. IPC is
the default. The River client has no such modes.

## Rules

- One runner and one set of plugins serve both modes. A plugin cannot tell
  which mode it runs in, and the same input gives the same decisions.
- The compositor validates every decision in both modes.
- Every compositor milestone tests both modes. Performance reports list them
  side by side with the worker's CPU and memory counted in the IPC total.
- Drawing a frame never waits for the worker.

## What exists and what it costs

Both modes work in the nested and guest hosts. The
[worker replay](../worker.md) measured 13 µs per window move through IPC
versus 0.5 µs embedded with scrolling. [H05](../daily-driver-trials.md#results)
measured whole-stack medians of 2.35 versus 1.76 CPU ms per action and about
42 versus 41 MiB on Radeon. A 120 Hz frame lasts 8.3 ms. Energy and latency on
real hardware are unmeasured, so the default can still change with evidence.

## What recovery does not preserve yet

Apps and their windows survive a worker crash. Their arrangement does not.
[Recovery](../nested.md#failure-handling) rebuilds default scrolling, so
workspaces, column sizes, floating positions, the chosen WM and custom
settings can reset. Only one automatic restart is allowed, then recovery
needs Super+Ctrl+Shift+Escape.

E03 in the [roadmap](../roadmap.md#own-compositor) covers this. The host should
keep the last accepted arrangement and offer it to the new worker. Restart
the chosen WM first and fall back to native scrolling if it fails again.
Limit repeated restarts so a crash loop cannot drain the battery.

Neither mode protects apps if the compositor process itself crashes.
