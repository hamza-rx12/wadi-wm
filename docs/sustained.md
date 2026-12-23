# P12 · Repeated nested rendering

**P12 recommendation at the time of testing** — Defer H01. See [P14](decisions/0005-backend-presentation.md) for the revised experiment criteria. Keep River as the reference. The evidence for each lock
prerequisite is independent of the cost of rendering.

* [P10](nested.md#private-session-lock) withholds the lock protocol in
  ordinary builds. The instrumented observer checks a full black image
  on a private parent before allowing a grant. Winit and Smithay still
  give this host no trustworthy completion signal for each active head.
  Neither an EGL swap nor a subsequent redraw proves presentation.
* [P11](nested.md#independent-cover-lifetime) exercised independent role
  and root loss, replacement, malformed covers and locker disconnect.
  Virtual heads still share one parent framebuffer. Physical hotplug and
  independent scanout remain open.

Require a credible per-head completion and failure path plus separate
authorization before a hardware experiment. These runs make no claim
about session safety, daily readiness, power or physical input latency.

## Reproduce

Start at the P12 revision with the [P03 prerequisites](renderer-isolation.md).
Use the render-only node and disposable headless displays. Build and run
serially because both feature sets write the same executable.

```sh
set -e
cargo build --release --locked
cargo build --release --locked --examples
cargo build --release --locked --features nested-fixture --bin wadi-nested
timeout 950s python3 -B scripts/sustained.py > nested.jsonl
timeout 300s python3 -B scripts/sustained.py --mode river > river.jsonl
cargo build --release --locked --features nested --bin wadi-nested
timeout 300s python3 -B scripts/sustained.py --ordinary > ordinary.jsonl
python3 -B scripts/sustained_report.py nested.jsonl river.jsonl ordinary.jsonl
```

The host and its parent persist for three windows per selection. Each
window repeats [P01](workloads.md) with capture off and on, reversing
order in the middle window. Compare the two updates records with the
same round and renderer to see what screenshot observation costs.
Warmups, final pixel checks and transitions fall outside timed phases.

* Common active work includes nine terminal repaints and five each of
  focus, resize, scroll, drag and client churn. Only nested fixtures add
  five virtual output changes and five interrupted animations. Each
  window reloads Rust floating, Lua floating with animation, then
  scrolling. The lock probe checks black, purple and unlocked content.
  In the first IPC window a pidfd targets the verified private worker
  under cover. Check the replacement, cover and restored client, then
  keep the replacement for the next two windows.
* Ordinary release uses empty and repaint phases only. No fixture
  packets, renderer probe, counters, injected input or lock grant.
  Auto and forced software describe requests in this build. Context
  identities come exclusively from instrumented runs.
* CPU is summed process user and system time at 100 Hz for parent, host
  and any worker, or River and Wadi. Clients and sampler are excluded.
  Use uncaptured intervals for CPU and host swap counts. Captured
  intervals give send-to-first-matching-screenshot median and nearest
  rank p95. These include capture overhead. Misses stay separate.
* After clients exit, wait 600 ms and sample three seconds of idle.
  PSS excludes inaccessible Sway memory, whose RSS is separate in JSON.
  FD counts cover Wadi processes only. Compare within each stack.
  Three windows can reveal persistent growth but cannot rule out a slow leak.

## Instrumented results on the P11 runtime at bcf2658

P03 probes identified the GLES2 Sway parent as Radeon 890M throughout.
Both nested modes reported EGL 1.5 and OpenGL ES 3.2 Mesa 26.3.1-arch1.3.
Auto used Radeon 890M (radeonsi), forced software used llvmpipe
(LLVM 23.1.5, 256 bits). River used Pixman. Each nested stack accumulated
66 seconds of timed phases including idle across three windows, River
47 seconds. This is a short repeated workload on one machine.

Values run left to right in time. CPU and swaps cover the 34 common
active actions per window. Observation columns give the range of three
window statistics in ms. All 510 common observations matched.

| Stack | CPU ms/action | Swaps | Median | p95 | Settled MiB | FDs |
|---|---|---|---|---|---|---|
| River + Wadi | 2.35 / 2.65 / 2.06 | unavailable | 31–32 | 35–37 | 10.9 / 10.9 / 10.9 | 6 |
| IPC Radeon | 3.24 / 3.53 / 3.53 | 59 / 59 / 60 | 32–36 | 41–52 | 38.5 / 39.0 / 39.1 | 30+4 |
| Embedded Radeon | 2.94 / 3.53 / 3.82 | 59 / 59 / 60 | 32–35 | 50–54 | 38.2 / 38.3 / 38.3 | 26 |
| IPC software | 80.29 / 80.59 / 80.88 | 59 / 59 / 59 | 48–53 | 56–59 | 88.8 / 95.1 / 94.1 | 32+4 |
| Embedded software | 82.35 / 80.29 / 84.71 | 59 / 59 / 59 | 52–53 | 57–59 | 87.6 / 92.6 / 92.6 | 28 |

All settled intervals recorded zero CPU ticks and all nested fixtures
recorded zero idle swaps. FDs stayed constant. Software PSS rose by
about 5 MiB from first to last. Radeon embedded CPU rose by three ticks
across the 34 actions from first to last. The ranges overlap IPC.
The clear cost penalty is software rendering. Both nested stacks also
used more CPU than River on this mix. Different parents and the extra
compositor limit attribution. P09 used a different workload and parent,
so these differences do not establish a revision regression.

All 120 nested-only observations matched. Per five output changes,
IPC submitted 19–20 times on Radeon and 17–18 on software. Embedded
submitted 10 on either renderer. Track this IPC overhead separately.
Output p95 ranged from 34 to 82 ms. Five interrupted movements used
90–92 swaps and 20–32 CPU ms/action on Radeon versus 180–212 on
software. Their p95 of 309–323 ms includes the deliberate 85 ms
reversal delay and animation. With five samples p95 is the maximum.

The first exploratory IPC run expected a second automatic recovery
and timed out. [Fallback is bounded](nested.md#failure-handling).
The corrected runs excluded that partial series. Both IPC stacks
recovered once under cover and finished two more windows. All 12
lock cycles and 36 reloads completed. Screenshots sample specific
states and cannot exclude a transient exposure between observations.

## Ordinary release

All 108 repaint observations matched. Each selection has three windows
of nine updates per capture condition. The p95 is the slowest match
per window. Idle ticks were zero throughout and FDs stayed constant.

| Requested | CPU ms/update | Median ms | p95 ms | Settled MiB | FDs |
|---|---|---|---|---|---|
| IPC auto | 2.22 / 1.11 / 2.22 | 33–35 | 35–36 | 38.4 throughout | 30+4 |
| Embedded auto | 1.11 / 3.33 / 2.22 | 34–38 | 36–54 | 37.7 / 37.8 / 37.8 | 26 |
| IPC software | 35.56 / 36.67 / 34.44 | 50–53 | 54–58 | 85.6 throughout | 32+4 |
| Embedded software | 36.67 / 34.44 / 31.11 | 49–55 | 56–59 | 84.9 throughout | 28 |

Sway logged EGL_BAD_ALLOC during device enumeration as in P03 and
could not launch swaybg. The parent continued to render the test
surface. The ordinary update-only series preserves the cost ordering.
It cannot quantify instrumentation overhead for the full fixture mix.
