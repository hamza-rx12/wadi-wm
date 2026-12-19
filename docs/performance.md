# Performance baseline

Run in the repository root on Linux with the [headless test tools](testing.md).

```sh
cargo build --release --locked
cargo bench --locked --bench layout
python3 -B scripts/measure.py
```

The layout harness uses one warm-up batch and nine measured batches of
1,048,576 / column count steps. Each step navigates, reversing at an edge,
arranges a 1920×1080 workspace and computes a frame for every slot assuming
the requested content size was accepted. No protocol dispatch, clients,
animation or output rendering are timed. Compare like workloads and repeat
on the same CPU and power profile before drawing conclusions.

## First sample

Measured on 2026-12-19 with implementation 29eeb64, release Rust 1.97.1,
AMD Ryzen AI 9 HX 370, Linux 7.3.6-17-omarchy, no CPU pinning. Results
are for this machine and run only.

| Columns | Median ns per step | Batch range in ns per step |
|---:|---:|---:|
| 8 | 277 | 269–308 |
| 64 | 2,049 | 1,941–2,903 |
| 512 | 15,722 | 15,366–18,094 |
| 2,048 | 62,647 | 61,599–70,778 |

On headless River 0.5.2 with pixman, two 1280×720 outputs and no configuration
file, startup from process launch to reading the first render-finish trace
had a 2.033 ms median over 10 starts. For 100 focus changes with three Foot
clients, launching wtype to reading the matching render-finish trace took
6.315 ms median, 8.679 ms p95 and 10.062 ms maximum. Both include subprocess
startup and trace I/O. The trace records queuing a finish before socket flush.
These are neither isolated WM handling times nor input-to-photon latency.

| Idle workload, tracing off | Seconds | CPU ticks at 100 Hz | Voluntary / involuntary switches | RSS / PSS (KiB) |
|---|---:|---:|---:|---:|
| Empty | 5.002 | 0 | 0 / 0 | 3,680 / 1,198 |
| Three terminals | 5.001 | 0 | 0 / 0 | 3,692 / 1,208 |

Counters come from /proc/PID/stat, status and smaps_rollup after 500 ms to
settle. Zero tick deltas indicate activity below this sample's resolution.
Context switches are a proxy for process activity and do not measure system
wake-ups or energy. The terminal processes and compositor are excluded.

For animation use the headless test's motion trace. In one interrupted run
there were 16 active samples over 207.750 ms, including two only 286 µs
apart when input arrived. No repeated size proposals were observed. This
does not establish refresh synchronization. Before enabling by default,
measure presentation intervals on real displays, collect longer idle
samples on battery and investigate allocations with heaptrack. Use perf
stat or perf record on a controlled workload if CPU samples regress.
