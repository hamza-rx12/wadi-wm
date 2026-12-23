# P01 · Fixed-cadence baseline

Use the [S13 tools and release builds](nested-evaluation.md#reproduction),
including the nested fixture build. Run on Linux from the project root.
Keep the machine otherwise quiet and retain the raw JSON lines. Each
command builds its own private displays. No inherited desktop is used.

```sh
python3 -B scripts/test-workloads.py
timeout 300s python3 -B scripts/compare-nested.py
timeout 580s python3 -B scripts/workloads.py --modes river ipc embedded > baseline.jsonl
python3 -B scripts/workloads.py --summary baseline.jsonl > baseline.csv
```

The first comparison repeats S13 unchanged. The second uses the same
[private stack setup](../scripts/perf_stack.py) with independent timed
phases. Three rounds rotate the first stack. Within each phase, two warmup
transitions establish both endpoints. An odd number of timed transitions
forces a changed final state. Check it again outside timing and reset before
the paired run. Capture comes second in rounds one and three, first in round
two. Increase `--repeat` for longer active phases and extend the timeout.
Use `--modes embedded` to try one stack.

| Phase | Work in one slot | Slots × period |
|---|---|---|
| Empty, static | No input, first with no clients and later with two focused/visible tiles | 5 × 140 ms each |
| Updates | Alternate full-background ANSI clears through a FIFO into one Foot | 9 × 100 ms |
| Outputs | Switch between one viewport and mixed-scale virtual heads with one live client | 5 × 220 ms |
| Focus | Alternate Super+H and Super+L across two half-width tiles | 5 × 140 ms |
| Resize, drag | Move 96 pixels back and forth during a held Super+button operation | 5 × 170 ms each |
| Scroll | Grow the right tile by 64 pixels first. Navigation now reveals clipped content | 5 × 140 ms |
| Churn | Alternate launching a private xdg client and waiting for its exit | 5 × 200 ms |
| Interrupt | Reverse a Lua floating move after 85 ms during a 180 ms animation | 5 × 400 ms |

The outputs and interruption cases use nested fixtures. River uses the
same single-head terminal actions where comparable. Drag runs after the
scrolling test and detaches the right tile. Churn starts from that state.
Button down, button up, client setup and the initial animation check
are outside the timed intervals. Operations within a phase use absolute
deadlines. Overruns do not shift the planned schedule or skip inputs.
The CSV records maximum input lateness per run.

With capture enabled, grim samples the outer output until the expected
row matches or a slot expires. Observation time includes input transport
and readback. A late first matching sample is retained. Misses count
unmatched slots, not missed display frames. Empty and static times measure
readback only. A return to the original animation position does not prove
each intermediate frame appeared. The warmup independently checks a
position strictly between the endpoints. Without capture, verify the
endpoint and inspect aggregate dispatch and swap counts. Per-input
presentation and coalescing cannot be reconstructed from that endpoint.

CPU comes from 100 Hz process ticks. Raw CPU milliseconds are ordered
as parent, manager/host and optional worker. Total CPU includes Sway or
River. It excludes Foot, test clients, input devices, grim and the
sampler. PSS is sampled after each phase. Sway denied smaps access, so
its RSS is a separate field in JSON. Counter order is host event loop
returns less the observation wake, timed waits, redraws, swaps, dispatches,
policy updates, proposals and Lua calls. River has no matching host
counters. System-wide scheduler wakeups and physical presentation are
unavailable. For capture-on runs divide total measured CPU by matching
observations to get CPU per verified result. For all runs the input
denominator includes every scheduled slot, including idle polls.

## S13 reproduction

On 2026-12-23 with base `e09e3be`, the original script ran first with
the [S13 environment](nested-evaluation.md#controlled-release-comparison).
Ryzen AI 9 HX 370, quiet platform setting and powersave governor, unpinned.
Temperature and background work were uncontrolled. WLR_RENDERER selected
pixman and LIBGL_ALWAYS_SOFTWARE requested software GLES. P01 did not
query the actual GL renderer. No acceleration inference follows from
those variables.

| Stack | Active CPU %, median (range) | Active PSS MiB | Median ms to observe focus / scroll / resize |
|---|---|---|---|
| River + Wadi | 7.08 (7.04–9.59) | 15.71 | 27.91 / 27.46 / 26.32 |
| Embedded | 130.94 (129.66–139.65) | 99.87 | 53.98 / 55.54 / 64.92 |
| IPC | 131.79 (130.20–139.30) | 100.24 | 52.39 / 52.31 / 59.33 |

These are three runs per stack and 108 observations per action per stack.
The original capture-driven benchmark again showed a large gap. Both
nested modes submitted a median 236 frames. The difference between
S13 and this rerun illustrates why small differences need paired tests.

## Fixed schedule

The sampler control measures its own process while adding 25 ms of CPU
per slot for five slots. One run measured 2 ms per control slot and 24 ms
with added work. The short sample and tick quantization make this a
sensitivity check only. A separate test forces a missed observation and
checks that the next action still runs.

The [complete CSV](workloads.csv) reports medians and min–max across
three runs, including timed seconds, CPU utilization, CPU milliseconds
per scheduled input, PSS MiB, scheduling delay, host wakes, redraws and
submissions. Observation medians, ranges and nearest-rank p95 pool
matching samples. All 456 capture checks matched across 168 timed phases.
Maximum input lateness was 0.89 ms. Early development runs with a missing
River fixture socket and an animation reaching the snap zone were discarded.
The final run passes the explicit private socket and always moves away
from that edge before reversing.

| Median CPU ms per slot without capture | River | Embedded | IPC |
|---|---:|---:|---:|
| Empty / static | 0 / 0 | 0 / 0 | 0 / 0 |
| Terminal updates | 0 | 34.44 | 34.44 |
| Focus | 2 | 120 | 132 |
| Scroll | 4 | 120 | 126 |
| Resize | 2 | 94 | 94 |
| Drag | 2 | 50 | 50 |
| Churn | 4 | 108 | 112 |
| Output changes | — | 48 | 68 |
| Interrupted motion | — | 178 | 188 |

Focus cost with capture rose to 6, 158 and 154 ms respectively. A single
10 ms tick changes a five-slot average by 2 ms, so treat small River
differences and zeros cautiously. Both nested modes submitted ten frames
for five focus changes, fifteen for five resize motions and five for five
drag motions without capture. These counts warrant tracing client commits
and damage before suppressing any work. The cost remains high without
readback. Compare capture-free samples for attribution.
