# P16 · Two-hour nested stability run

All eight private stacks finished 46 rotations in 7,350.49 seconds
(2 h 2 min 30 s). No host stalled or restarted. All 12,512 scheduled
screenshot observations matched, including the static controls.
All eight parent and host processes, current workers and private
directories passed teardown checks. This was one run on the P15 runtime
(`a1aeb38`) using the P16 harness on 23–24 December 2026 UTC.

## Method

Use the [P12 workloads and prerequisites](sustained.md). Keep the two
release binaries separate. A single Python process runs one window at
a time in a fixed order while the other seven stacks idle. Start timing
after all eight hosts launch. Finish the current rotation after two hours.
An individual window has a 150-second watchdog. Preserve both output files
on failure. The progress log contains private process IDs and diagnostics.

```sh
set -e
run=$(mktemp -d)
cargo build --release --locked
cargo build --release --locked --examples
cargo build --release --locked --features nested --bin wadi-nested
cp target/release/wadi-nested "$run/ordinary"
cargo build --release --locked --features nested-fixture --bin wadi-nested
timeout -k 40s 9000s python3 -B scripts/soak.py "$run/ordinary" \
  >"$run/windows.jsonl" 2>"$run/progress.log"
python3 -B scripts/soak_report.py "$run/windows.jsonl" "$run/progress.log"
python3 -B scripts/sustained_report.py "$run/windows.jsonl" >"$run/windows.csv"
```

Each IPC fixture lost its verified worker once, under lock in window one.
Both automatic replacements survived 45 more windows. No manual recovery
or fresh host was substituted. The four fixtures completed 184 lock
cycles and 552 policy reloads. They also made 920 virtual output changes per capture
condition, plus warmups and resets. Ordinary builds ran only the empty
and repaint phases. P03 probes identified Radeon 890M and llvmpipe
(LLVM 23.1.5) under Radeon GLES2 Sway in the fixtures. Ordinary rows
describe requested selection. As in P12, Sway reported EGL_BAD_ALLOC
during device enumeration and missing swaybg. All pixel checks completed.

## Results

Each row covers 46 windows. The fixture mix has 34 common actions per
window, ordinary has nine updates. CPU is median uncaptured stack CPU
ms/action from 100 Hz ticks including Sway and any worker. Swaps are
uncaptured ranges for the same mix. Times are medians of per-window
screenshot p50 and nearest-rank p95 in milliseconds. They include
capture cost and do not measure scanout. PSS in MiB excludes restricted
Sway memory. FDs count host and worker. Shared mappings across eight
concurrent stacks affect PSS, so compare within a row.

| Build and mode | Renderer | CPU | Swaps | p50 / p95 | PSS first / last / max | FDs |
|---|---|---|---|---|---|---|
| Fixture IPC | Radeon | 3.24 | 59–62 | 29.0 / 31.6 | 31.2 / 31.8 / 31.9 | 30+4 |
| Fixture embedded | Radeon | 2.94 | 59–62 | 28.6 / 32.1 | 30.7 / 30.6 / 30.8 | 26 |
| Fixture IPC | Software | 78.67 | 59 | 30.6 / 47.0 | 65.8 / 70.1 / 71.6 | 32+4 |
| Fixture embedded | Software | 78.82 | 59 | 30.5 / 44.9 | 63.3 / 68.2 / 70.6 | 28 |
| Ordinary IPC | Auto | 1.11 | unavailable | 28.3 / 30.0 | 30.9 / 31.1 / 31.3 | 30+4 |
| Ordinary embedded | Auto | 1.11 | unavailable | 30.1 / 32.2 | 30.0 / 30.2 / 30.4 | 26 |
| Ordinary IPC | Software | 35.56 | unavailable | 30.3 / 32.7 | 61.7 / 61.9 / 62.0 | 32+4 |
| Ordinary embedded | Software | 34.44 | unavailable | 30.2 / 32.6 | 60.6 / 60.8 / 60.9 | 28 |

- All 360 gaps between windows recorded zero stack ticks. In 368
  three-second settled samples there was one tick total (IPC Radeon).
  No fixture swapped during a settled sample. Scheduling lag peaked at
  1.56 ms rounded up. The longest window ran 33.52 seconds.
- FDs stayed constant. All 184 fixture resource checks found zero live
  client entries across the five tracked collections, one output and
  unchanged placement capacities. Software fixture PSS fluctuated.
  Comparing first and last ten-window medians, IPC rose from 68.9 to
  69.8 MiB and embedded from 66.8 to 67.8. This warrants monitoring.
  It neither establishes a leak nor rules out slower retention.
- Median window p95 decreased in every row from the first ten to last
  ten windows. Ordinary software CPU rose from 31.1 to 36.7 ms/update
  in IPC and 30.6 to 36.7 embedded. Fixture software CPU fell in both.
  Short samples, other system load and fixed order limit attribution.
- Five output changes took 18–20 swaps for IPC Radeon, 15–19 for IPC
  software and 10 embedded, consistent with [P15](output-submissions.md).
  Five interrupted motions took 90–95 swaps across configurations.
  The longest per-window motion p95 was 326.1 ms including the reversal.

These are intermittent synthetic workloads with extended idle periods.
Continuous saturation, diverse real applications, independent repeats,
driver reset, physical hotplug, power and suspend remain untested.
