# P02 · Who spends the CPU time?

Base `bde261b`, [P01 machine, inputs and process boundaries](workloads.md).
Use Linux perf with permission to sample user cycles of the private test
processes. The run used perf 7.3.7-1 without changing kernel settings.
The ordinary Rust build has no timing counters. The optional fixture starts
collecting inclusive wall times only after the first timing query.

```sh
cargo build --release --locked --examples
cargo rustc --locked --release --bin wadi -- -C debuginfo=1
cargo rustc --locked --release --features nested-fixture --bin wadi-nested -- -C debuginfo=1
timeout 230s python3 -B scripts/attribution.py --perf > samples.jsonl
timeout 230s python3 -B scripts/attribution.py > controls.jsonl
python3 -B scripts/profile_report.py samples.jsonl controls.jsonl > attribution.csv
python3 -B scripts/test-workloads.py
```

Run sequentially. Keep raw profiles private. The harness records only
specified private PIDs. It attaches after startup and discards warmup and
verification samples by PID and monotonic timestamp. Sway denied perf
attachment and smaps access here. The nested recording targets the host
and its actual worker. Both River processes were accessible. If user-cycle
sampling is denied, the second command still collects process and thread
data. Record the gap and rerun the pair where sampling is available.

Each capture-free phase has a sampled run and a control with the same
timing counters enabled. These are diagnostic pairs, too few to estimate
a stable profiler penalty. Use P01 for repeated timing ranges. Repeated
interruptions use the two example floating policies, each copied unchanged
across nested modes with the same 180 ms linear animation. River uses
the comparable scrolling workloads. Foot runtime is separate. No grim
runs inside these windows. The short-lived xdg client, input helpers,
profiler and harness are outside the stack totals.

## Reading the evidence

[Per-workload CSV](attribution.csv) gives whole-phase CPU milliseconds
from 100 Hz ticks for control and sampled stacks, then sampled components.
Parent means River or Sway. Host means Wadi or wadi-nested. The worker
column is zero when absent. The main thread, llvmpipe and Foot columns
use Linux task schedstat execution time for threads present at both
boundaries. They overlap the corresponding process totals. The JSON
also records runnable queue delay separately from execution. Sleep and
blocked time are absent from CPU figures. Snapshots bracket extra
observation requests and may differ from tick totals.

Dispatch through submit columns are inclusive host wall milliseconds
from the fixture. Dispatch includes blocking in calloop and may extend
across a query boundary. It is unsuitable as a CPU or latency measure.
Clients covers Wayland request dispatch. Policy covers synchronous engine
dispatch and reply handling including IPC transport work on the host.
Worker execution is separate. Render includes scene preparation, damage,
drawing and callbacks. Draw includes EGL setup, rendering and submission.
Subtract draw from render for an upper bound on scene preparation.
Damage times only the placement comparison. Submit can wait for other
threads. These nested intervals cannot be summed.

The last columns count user-cycle samples at a requested 199 Hz with
4096-byte DWARF stacks, unresolved leaves including empty chains,
stacks mentioning common allocation or copy symbols and stacks mentioning
Gallium. Categories can overlap. The last field gives accessible PSS.
Sampling is sparse for short calls and JIT code often has no symbol.
A missing copy or allocator symbol cannot establish zero copies or
allocations. See raw frames and mappings for details.

## Findings

Across the nine active windows per nested mode, the median share of
observed host thread execution in llvmpipe threads was 93.4% embedded
(range 85.0–95.6%) and 95.3% IPC (85.6–96.5%). This pools different
workloads to show the consistency of attribution. It does not estimate a
typical user's workload mix.

| Sampled sum across windows, ms | Embedded | IPC |
|---|---:|---:|
| Mesa llvmpipe thread CPU | 3470 | 4560 |
| Host main thread CPU | 328.5 | 391.7 |
| Sway main thread CPU | 26.4 | 40.6 |
| Other persistent host thread CPU | 18.9 | 27.3 |
| Worker CPU from schedstat | — | 5.9 |
| Foot CPU outside totals | 278.5 | 254.7 |
| Render wall time | 473.4 | 621.1 |
| Draw including submit | 464.8 | 609.7 |
| EGL submit | 363.8 | 484.3 |
| Client request dispatch | 16.9 | 16.7 |
| Engine dispatch and receive | 2.43 | 1.74 |
| Placement damage comparison | 0.27 | 0.32 |

Software rendering threads dominate each active nested workload. The
largest measured section of the render path is submission. The remaining
render work outside draw took 8.6 and 11.4 ms total. For five embedded
focus changes, 540 ms of parallel llvmpipe execution coincided with
51.1 ms of render wall time. The distinction explains how CPU can exceed
100% without each action taking hundreds of milliseconds. The actual
worker contributed less than a single 10 ms process tick in each phase.
Across eight River phases, River main-thread CPU totaled 64.6 ms, Wadi
5.0 ms and Foot 173.5 ms. The River mix omits virtual topology and both
floating animation runs.

The most frequent identifiable nested leaves were pthread_barrier_wait
(348 embedded, 364 IPC), pthread_cond_wait (78, 62) and pthread_mutex_lock
(68, 67). User cycles there can reflect synchronization overhead. They
cannot measure how long threads slept. A further 826 and 867 unresolved
leaves were inside Gallium. Empty chains accounted for 1196 and 1243
samples. On River, wl_event_loop_dispatch accounted for 12 of 57 samples,
30 chains were empty and six leaves were unresolved inside Pixman.
Prefer task runtimes over converting these sample counts to CPU shares.

During focus, host PSS included roughly 30 MiB heap, 28 MiB LLVM,
12 MiB anonymous mappings and 8 MiB libnvidia-gpucomp in each mode.
A mapped library alone does not establish GPU use. The worker's largest
mapping was 1552 KiB of the binary. River's largest two were 3600 KiB
of wlroots memory and 3480 KiB of shared Foot buffers. PSS apportions
shared pages once per process. The JSON retains the six largest mapping
groups per process. Heap ownership and allocation rates remain open.

### Control and limits

| Stack | Control CPU ms | Sampled CPU ms | Median phase difference (range), ms | Unresolved leaves / samples |
|---|---:|---:|---:|---:|
| River + Wadi | 30 | 60 | 0 (0–20) | 44 / 57 |
| Embedded | 4750 | 3820 | −30 (−230–0) | 2279 / 2805 |
| IPC | 4920 | 5000 | 0 (−60–110) | 2316 / 2863 |

These are sums and paired sampled-minus-control differences across the
listed phases, including idle. The control ran second. The negative
embedded difference illustrates uncontrolled scheduling, frequency and
frame count variation. No stable slowdown factor can be inferred.
Only five IPC samples and no embedded or River samples mentioned the
selected allocation or copy symbols. A symbol-level allocation ranking
is unresolved. The high share of unknown samples also limits any ranking
inside the driver.

For P03, hold the parent and input stream constant and verify the actual
renderer after removing the software override. If software rasterization
explains the high host CPU, a verified GPU path should reduce llvmpipe
time. Matching terminal updates directly on Sway tests the competing
hypothesis that the parent is expensive. Replay the engine independently
as a scale check. No renderer or policy behavior changed in P02.
