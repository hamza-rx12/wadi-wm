# P08 · Worker cost and recovery

Base `f79e0d4`. On the [P03 machine](renderer-isolation.md), run this
Linux release test three times serially. It uses the ordinary nested feature
with test-only timers, an actual child, and no display.

```sh
cargo test --locked --release --features nested --bin wadi-nested wm::ipc::tests::worker_cost -- --ignored --exact --nocapture --test-threads=1
```

Replay one output and three windows through scrolling, Rust floating and
Lua floating. Use 1,000 cumulative move deltas, 1,000 resize deltas and
30 reloads per profile and run. Each step checks published decisions,
drag state, inventory and profile against the embedded runner. This
includes unchanged decisions. Each request completes before the next
input. The production host remains asynchronous. Its embedded backend
constructs a runner directly and returns no WM socket. Live sessions
also check child count.

The [run data](worker.csv) give min, upper median, nearest-rank p95,
p99 and max in ns or bytes. Cost and switch totals repeat across the six
metrics of each phase. Metric indices 0–5 in stdout follow CSV row order.
The table uses the median of three run medians, and median per-operation
child CPU from schedstat summed across all child threads. Times are µs.

| Policy | Work | Embedded | Round trip | Worker CPU | Request / reply bytes |
|---|---|---:|---:|---:|---:|
| Scrolling | Move | 0.54 | 13.12 | 6.37 | 8 / 71 |
| Scrolling | Resize | 0.60 | 12.03 | 5.79 | 8 / 71 |
| Scrolling | Reload | 430 | 516 | 545 | 6 / 406 |
| Rust floating | Move | 0.45 | 12.98 | 5.70 | 8 / 72 |
| Rust floating | Resize | 0.10 | 9.24 | 4.30 | 8 / 71 |
| Rust floating | Reload | 406 | 455 | 479 | 6 / 163 |
| Lua floating | Move | 85.85 | 100.35 | 98.79 | 8 / 72 |
| Lua floating | Resize | 30.93 | 41.39 | 38.87 | 8 / 71 |
| Lua floating | Reload | 968 | 1017 | 1031 | 6 / 163 |

Round trip includes request conversion, send, test poll, worker work,
receive and decode. Publication happens afterward. Embedded time includes
cloning decisions. Host CPU includes both paths and assertions, so use
[P03](renderer-isolation.md) and the desktop comparison for combined IPC
cost. Context switches include voluntary waits and preemption. Host
postcard encoding and reply decoding medians ranged from 0.08–0.33
and 0.64–2.38 µs respectively. The child codec is included in its CPU.
One reusable 64 KiB plus one byte buffer per endpoint bounds packet
storage. Batch and snapshot vectors allocate. No allocator hook was
installed, leaving exact allocation counts unknown.

Keep process isolation and the current transport. The serial replay
does not predict overloaded queue delay. Separate tests cover coalescing
1,000 deltas, the 128-entry bound, stale sequences and malformed data.
Use the private input, locking and pacing suites for pressure, live pixels,
policy switches, recovery, idle and callbacks. [P06](frame-latency.md)
measures actual input to decision time under rendering load.
