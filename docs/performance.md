# Performance baseline

Run in the repository root on Linux with the [headless test tools](testing.md).

```sh
cargo build --release --locked
cargo bench --locked --bench layout
cargo bench --locked --bench scrolling
python3 -B scripts/measure.py
```

The layout harness uses one warm-up batch and nine measured batches of
1,048,576 / column count steps. Each step navigates, reversing at an edge,
arranges a 1920×1080 workspace and computes a frame for every slot assuming
the requested content size was accepted. No protocol dispatch, clients,
animation or output rendering are timed. Compare like workloads and repeat
on the same CPU and power profile before drawing conclusions.

## R02 native baseline

Measured 2026-12-21 at `ae4fe33cc9751528cdc6bfaa78b028a7e5a47072` before
engine extraction. AMD Ryzen AI 9 HX 370, Linux 7.3.6-17-omarchy x86_64,
rustc and Cargo 1.97.1, optimized Cargo bench and release profiles.
The machine was discharging on the quiet platform profile. CPU 2 reported
amd-pstate-epp, powersave, energy preference power and a 2 GHz ceiling.
The profile and limits remained the same at the checks between runs.
Frequency, temperature and other desktop activity were uncontrolled.

### Compare the same workload across revisions

The [scrolling workload](../benches/scrolling.rs) starts with IDs 1 through N
on output 1 at (0, 0), 1920×1080, half widths, gap and margin 10, border 2,
centering off. From the last column, go left N−1 times and right N−1 times,
repeating continuously across batches. Each step navigates once, arranges
once and consumes every slot and the focus ID through `black_box`.
Before timing, check focus, slot order, count and outer rectangles for a
full round trip. There are two 945×1060 columns in view, 955 px apart.
Keep those inputs and checks when substituting the engine for `step`.

Both benchmarks exclude construction, protocol traffic, Lua and display
presentation. The original `layout` measures a tiled `Workspace` including
frame calculation and failed moves at edges. The new `scrolling` measures
`Desktop` navigation and target arrangement, excluding frame calculation
and failed moves. Subtracting the two would mix several differences.

Run in Bash with the same CPU affinity and power profile. Each process
discards one warmup batch per size and reports the median of nine batches.
The table gives the median of five process medians in ns/step, followed
by their range. Each batch visits 1,048,576 slots.

```sh
unset WADI_BENCH_SCALE
for run in 1 2 3 4 5; do
  cat /sys/firmware/acpi/platform_profile /sys/devices/system/cpu/cpu2/cpufreq/{scaling_governor,energy_performance_preference,scaling_max_freq} /sys/class/power_supply/BAT1/status
  taskset -c 2 cargo bench --locked --bench layout
  taskset -c 2 cargo bench --locked --bench scrolling
done
```

| Columns | Steps/batch | layout ns | scrolling ns |
|---:|---:|---:|---:|
| 8 | 131,072 | 273 (272–274) | 232 (230–233) |
| 64 | 16,384 | 1,957 (1,949–1,984) | 1,640 (1,629–1,643) |
| 512 | 2,048 | 15,112 (15,089–15,152) | 12,688 (12,623–12,808) |
| 2,048 | 512 | 60,422 (60,195–61,398) | 50,631 (50,220–50,944) |

### Allocations

Profile the binaries directly with Heaptrack 1.5.0 to exclude Cargo and
rustc. The command below assumes zstd output. Compare the folded stacks as
well as the totals.

```sh
for name in layout scrolling; do
  bin=$(cargo bench --locked --bench "$name" --no-run --message-format=json |
    python3 -c 'import json,sys; print(next(a["executable"] for a in map(json.loads,sys.stdin) if a.get("target",{}).get("name")==sys.argv[1] and a.get("executable")))' "$name")
  for scale in 1 4; do
    out=target/r02-$name-$scale
    WADI_BENCH_SCALE=$scale heaptrack --record-only -o "$out" "$bin"
    heaptrack_print -f "$out.zst" -l1 -F "$out.stacks" > "$out.txt"
    tail -9 "$out.txt"
  done
done
```

| Workload | Calls at 1× | Calls at 4× | Peak heap at both scales |
|---|---:|---:|---:|
| layout | 2,669 | 2,669 | 189.99K |
| scrolling | 2,673 | 2,673 | 190.11K |

These are whole-process counts. At both scales 2,657 calls came from
inserting windows. Creating four desktops accounted for the extra four.
No navigation, arrangement or frame allocations appeared in the stacks.
Increasing post-warmup work from 37,748,736 to 150,994,944 slot visits
added zero observed calls. Warmup also scales and the untimed verification
sweep stays fixed. This is an indirect check for recurring allocation.
Each profile reported 544 B outstanding at exit in Rust stack-overflow
thread bookkeeping. Profiling timings are excluded from the table above.

### Private River measurements

After `cargo build --release --locked`, run
`for run in 1 2 3; do timeout 90s python3 -B scripts/measure.py; done`.
Use the [private session prerequisites](testing.md#private-integration-session).
River 0.5.2, pixman, two headless 1280×720 outputs, Foot 1.28.0, wtype 0.4,
defaults and no CPU pinning. Each run measured ten starts then two separate
100-key passes with three terminals. Startup is the median to the first
managed render trace. Other cells show median / p95 / max.

| Run | Startup ms | Dispatch to manage finish µs | Dispatch to render finish µs | wtype launch to render trace ms |
|---|---:|---:|---:|---:|
| 1 | 2.062 | 9.733 / 47.729 / 84.958 | 2122 / 3894 / 4455 | 6.700 / 9.109 / 10.647 |
| 2 | 2.180 | 8.921 / 36.909 / 102.672 | 1918 / 4538 / 5788 | 6.069 / 8.837 / 10.031 |
| 3 | 1.903 | 8.055 / 23.794 / 37.841 | 1967 / 4464 / 5991 | 6.245 / 9.758 / 11.944 |

[Finish timestamps](#timing-a-bound-key) measure queuing requests before
the final flush. Actual presentation and physical input latency are unknown.
After 500 ms settling, all six untraced idle samples (5.001–5.003 s) showed
zero Wadi CPU ticks at 100 Hz and zero voluntary or involuntary context
switches. Empty RSS/PSS ranged over 3,700–3,832 / 1,302–1,356 KiB, and
three-terminal RSS/PSS over 3,716–3,844 / 1,315–1,364 KiB. These short
process samples cannot establish system wakeups, power use or battery life.

### Rerun before extraction

Use a fresh directory even with uncommitted work. This Bash subshell
exports tracked files at the measured revision and keeps build products
separate. To compare timings, replace the two single benchmark runs with
the five pinned pairs above.

```sh
(
  set -eo pipefail
  base=$(mktemp -d /tmp/wadi-baseline.XXXXXXXX)
  git archive ae4fe33cc9751528cdc6bfaa78b028a7e5a47072 | tar -x -C "$base"
  echo "$base"
  cd "$base"
  export CARGO_TARGET_DIR="$base/target"
  cargo test --locked --test scrolling_replay
  cargo bench --locked --bench layout
  cargo bench --locked --bench scrolling
)
```

## R07 engine comparison

Measured 2026-12-21 with the benchmark and engine at `0d7e58b` and the
River adapter at `0e84966`. Same machine, compiler, CPU 2 and frequency
settings as [R02](#r02-native-baseline). The battery was charging throughout
these checks. Compare the two scrolling paths in this run to control for
that difference. As before, temperature and background work were uncontrolled.

```sh
unset WADI_BENCH_ENGINE WADI_BENCH_SCALE
for run in 1 2 3 4 5; do
  taskset -c 2 cargo bench --locked --bench layout
  taskset -c 2 cargo bench --locked --bench scrolling
  WADI_BENCH_ENGINE=1 taskset -c 2 cargo bench --locked --bench scrolling
done
```

Same sweeps, untimed checks and slot consumption as R02. The engine path
dispatches one navigation event, validates the batch, updates stacking
and reads back every placed slot and the focus. Host presentation and
protocol requests remain outside the measurement. Values are the median
of five process medians in ns/step with their range.

| Columns | Original layout | Direct scrolling | Engine scrolling | Engine cost over direct |
|---:|---:|---:|---:|---:|
| 8 | 274 (274–277) | 231 (230–233) | 381 (380–386) | +150 ns (+65%) |
| 64 | 1,969 (1,960–1,990) | 1,635 (1,624–1,654) | 2,172 (2,168–2,211) | +537 ns (+33%) |
| 512 | 15,208 (15,174–15,505) | 12,573 (12,534–12,718) | 16,367 (16,341–16,672) | +3,794 ns (+30%) |
| 2,048 | 60,756 (60,497–61,819) | 50,208 (50,008–50,613) | 64,683 (64,533–65,637) | +14,475 ns (+29%) |

Both direct controls stayed within 1% of their R02 medians. The engine
adds measurable CPU time for changed layouts. These IDs arrive in live
order, so the validator can reuse the whole proposal buffer. A preliminary
single run before that change took 419 ns at eight columns and 77,082 ns
at 2,048. Unordered or partial policies still require a merge. This
benchmark does not cover those costs or the adapter's node requests.

For allocation counts, repeat the [Heaptrack procedure](#allocations) with
an `r07` file prefix. For the third run use the scrolling binary with
`WADI_BENCH_ENGINE=1` and a distinct `r07-engine` prefix. Calls at 1× and
4× and folded stacks matched after normalizing raw addresses.

| Workload | Calls at each scale | Peak heap at each scale |
|---|---:|---:|
| layout | 2,669 | 189.99K |
| direct scrolling | 2,673 | 190.11K |
| engine scrolling | 2,782 | 567.14K |

The engine retains live facts, stacking and separate validated and pending
targets. Peak heap for the full benchmark grew by 377.03K compared with
direct scrolling. Quadrupling steady navigation added zero observed
allocation calls. Each profile still reported 544 B outstanding at exit.

### R07 private River measurements

Repeated the [three private runs](#private-river-measurements) on River
0.5.2 with the same two headless outputs and three Foot terminals.
Startup uses ten launches. Other cells show median / p95 / max over 100
keys per pass. Dispatch timing uses the timing trace. The launch test uses
the verbose trace, which now includes input and proposal diagnostics.

| Run | Startup ms | Dispatch to manage finish µs | Dispatch to render finish µs | wtype launch to render trace ms |
|---|---:|---:|---:|---:|
| 1 | 1.563 | 5.530 / 14.176 / 17.322 | 1,315 / 1,944 / 2,862 | 4.492 / 5.621 / 7.170 |
| 2 | 1.588 | 5.800 / 17.392 / 27.541 | 1,350 / 2,290 / 2,714 | 4.466 / 5.518 / 6.289 |
| 3 | 1.697 | 2.740 / 10.900 / 19.606 | 1,252 / 1,994 / 2,074 | 3.987 / 5.605 / 7.044 |

All six untraced idle samples lasted 5.001 s each and showed zero Wadi CPU
ticks at 100 Hz and zero context switches. Empty RSS/PSS ranged over
3,856–3,880 / 1,363–1,408 KiB. With three terminals it was 3,868–3,892 /
1,371–1,417 KiB. Memory readings were higher than R02. Timing medians
were lower, with substantial variability and a different charging state.
These runs cannot isolate the cause or establish a physical input latency
or battery-life improvement.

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
River can issue a render-only sequence before announcing the desktop. The
original startup sample used the first render trace, so it can precede
management of the outputs and seat. The script now waits for their first
management transaction and the following render.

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

## Timing a bound key

The measurement script now runs the same 100 focus changes twice, first
with full tracing and then with `WADI_TRACE=timing`. Both passes check the
expected focus ID at every step. In timing mode the first accepted XKB
press after startup in each management batch starts a monotonic clock.
Wadi samples it after queuing `manage_finish` and again after queuing the
corresponding `render_finish`. Only then does it print both intervals.
Releases and additional render-only sequences do not generate samples.

The first interval includes action execution, layout and queuing management
requests. The second also includes the trip through River, client configure
handling when needed, scheduling delays and queuing presentation requests.
Neither includes physical input, time before dispatch, flushing the final
request or actual display presentation. Trace I/O can affect subsequent
work. Use the external measurement separately to include launching wtype
and reading the trace. The two passes run at different times.

Three repetitions on 2026-12-20, using the same machine and headless
setup with the timing instrumentation added to 7fbaf2b, gave the following
intervals. Each cell lists median, 95th percentile and maximum for the run.

| Run | Dispatch to manage finish (µs) | Dispatch to render finish (ms) | wtype launch to render trace (ms) |
|---|---:|---:|---:|
| 1 | 7.004 / 22.002 / 54.432 | 1.792 / 3.785 / 6.604 | 6.319 / 8.732 / 10.103 |
| 2 | 10.054 / 45.405 / 87.373 | 1.996 / 4.079 / 5.913 | 6.499 / 8.537 / 10.810 |
| 3 | 7.799 / 22.673 / 256.700 | 1.837 / 4.021 / 5.475 | 5.704 / 8.688 / 10.547 |

Startup through the first managed render trace took 2.177, 2.013 and
2.383 ms respectively (medians of ten). All six five-second idle samples,
empty and with three terminals, recorded zero CPU ticks and zero context
switches. Three-terminal RSS ranged from 3,664 to 3,736 KiB and PSS from
1,256 to 1,286 KiB. These are short samples with no power measurement.

## Holding a shortcut at the edge

After reaching the leftmost column a key may stay down for several seconds.
Check that the manager stops scheduling work even when repeat and scrolling
animations are enabled. Use the [private River prerequisites](testing.md)
and US XKB data.

```sh
cargo build --release --locked
cargo build --release --locked --example test-keyboard
python3 -B scripts/measure.py --held-key
```

This starts three centered terminals and holds Super+H with a 150 ms
delay, 25 Hz repeat and 180 ms motion. The harness checks that focus
reaches the first terminal, waits for motion to settle and samples the
manager for five seconds after a further 500 ms. It releases the key
only after reading the counters. Wadi tracing is on for this test.

On 2026-12-21, three trials with a75445d, release Rust 1.100.1 and the
same River 0.5.2 headless setup each recorded three navigation actions.
Two moved focus and the third reached the limit. The trials recorded
21, 23 and 23 motion samples. All three 5.001 s intervals had zero CPU
ticks at 100 Hz and zero voluntary or involuntary context switches.
RSS ranged from 4,212 to 4,268 KiB and PSS from 1,716 to 1,772 KiB.
These short, traced samples measure Wadi alone. They cannot establish
system wake-up frequency or battery life.

## Allocation profile

Use the [Heaptrack commands](#allocations) with `layout` to repeat the
original measurement with identical window construction at both scales.

On 2026-12-19 using the same machine and Rust version, the 1× and 4×
workloads evaluated 41,943,040 and 167,772,160 slots respectively across
all batches. Both recorded **2,669 allocation calls** and peak heap usage
of 189.99K as reported by Heaptrack. Of those calls, 2,657 had
`Workspace::insert` in the stack. This includes allocating rows and growing
the column vector for 2,632 windows. One of the remaining allocations
reads the scale environment variable. There was no observed increase in
allocations from adding more navigation and arrangement steps. This result
covers the pure layout workload only.

Heaptrack reported 544 bytes outstanding at exit in Rust's
`std::sys::pal::unix::stack_overflow::thread_info::set_current_info` in both
runs. The same stack appeared when profiling `wadi --check-config examples/init.lua`
on 46536dc, which recorded 784 allocation calls and peak heap of 119.01K.
These short-lived process profiles cannot establish long-session memory
behavior. Do not compare timings recorded under the profiler with bare runs.

## Reload traffic

In a single-seat headless River 0.5.2 session, replacing the body of the
Super+B callback with the same 46 key combinations and two pointer buttons
sent 144 binding requests on 9255673. The trace showed a destroy, create
and enable per binding. With binding reuse, the same change sent zero.
Adding one shortcut sent two requests and removing a shortcut and a pointer
binding sent two. The harness checks these counts with
`WAYLAND_DEBUG=client` on its private Wadi process and exercises the new
callbacks. This measures request counts, independent of observed latency.

## Repeated reloads and sudden client loss

On 2026-12-20 with f61d04f, River 0.5.2, two headless pixman outputs,
WADI_TRACE enabled and the solid-color xdg-shell fixture, run

```sh
cargo build --release --locked --examples
cargo build --release --locked
python3 -B scripts/stress.py --client xdg --cycles 100 --windows 24 --exit-mode mixed
```

The run finished 2,400 client lifecycles and 1,000 reload attempts in
70.47 seconds. Each cycle included six valid configurations and four
deliberately malformed files. Wadi had six open file descriptors at all
100 cycle boundaries. RSS rose from 4,500 KiB after cycle 1 to 4,536 KiB
after cycle 22 and stayed there through cycle 100. PSS was 1,802 KiB at
the first boundary and 1,838 KiB at the last.

River reported six configure timeouts and warned of possible imperfect
frames. There were no observed Wadi exits or failed test assertions. This
checks short-run resource behavior under client and configuration churn.
It leaves ordinary application shutdown, physical presentation and memory
retention over a full workday open for longer trials.
