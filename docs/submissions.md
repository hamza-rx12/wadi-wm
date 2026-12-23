# P05 · Why focus can take two submissions

Base `688552e`. Use the [P03 environment](renderer-isolation.md), the
release fixture and [S13 replay](nested-evaluation.md). The optional trace
starts with packet 9 enabled after warmup. Timestamps are microseconds from
that host's monotonic origin. The ordinary host has no trace code.

```sh
python3 -B scripts/compare-nested.py --trace 2>sw.trace
python3 -B scripts/compare-nested.py --trace --gpu-parent 2>gpu.trace
python3 -B scripts/frames.py sw.trace gpu.trace
python3 -B scripts/test-workloads.py
```

Inspect the first Super+H press (`input 0 35 1`). In the software embedded
run, serials 13 and 14 set activation. The border swap completed 5.19 ms
after receipt, before either acknowledgement. Both clients then attached
damaged buffers. The next parent opportunity led to a swap at 38.06 ms.
An acknowledgement alone cannot prove a pixel change. Smithay 0.7.1
consumes attachment and damage inside the buffer handler, so the fixture
samples both beforehand. ID zero covers surfaces without a mapped toplevel
ID, including subsurfaces. The summary counts reasons since the previous
swap, with a mapped damaged attachment taking precedence over state-only
commits. These are associations, not proof that every pixel differed.

One diagnostic run each, 36 focus, 36 scroll and 36 resize steps plus
grab and release. CPU includes the parent, host and actual worker when
present. Capture and trace affect timing, and other benchmark work overlapped
this diagnostic run. Use the separate untraced comparison for speed.

| Renderer | Mode | Redraws | Swaps | Buffer only | CPU ms/step |
|---|---|---:|---:|---:|---:|
| llvmpipe | Embedded | 239 | 237 | 128 | 129.3 |
| llvmpipe | IPC | 246 | 244 | 135 | 153.6 |
| Radeon | Embedded | 223 | 221 | 112 | 8.7 |
| Radeon | IPC | 223 | 221 | 112 | 9.0 |

All four had 110 dispatches and decisions, 72 focus changes, 36 additional
geometry steps and one state-only swap at resize start. One software IPC
geometry change shared its swap with a buffer. Two redraws per run needed
no submission. No swaps were unclassified. The state-only root commit
does not exclude synchronized descendant changes or frame requests.
Waiting for clients before showing focus would couple latency to their
response. Skipping later submissions could strand callbacks. Keep the
existing one-pending-request rule and the animation and lock handshakes.
No production scheduling change or speedup is claimed.

Use `scripts/nested.py --pacing` and `--input` separately with
`--mode ipc` and `--mode embedded` for the static, continuous update,
animation interruption, delayed configure, worker and input checks.

Both modes passed. Each delivered 12 callbacks for 12 pixel-only swaps
with zero policy calls and zero static or settled redraws. The input suite
passed 21 checks across the two modes.
