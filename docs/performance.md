# Performance baseline

Run in the repository root on Linux.

```sh
cargo bench --locked --bench layout
cargo bench --locked --bench scrolling
```

Sections that name River, `scripts/measure.py` or `scripts/stress.py` are from before 1 January 2027.
The local tag `river-final` has what they describe.

The layout harness uses one warm-up batch and nine measured batches of
1,048,576 / column count steps. Each step navigates, reversing at an edge,
arranges a 1920×1080 workspace and computes a frame for every slot assuming
the requested content size was accepted. No protocol dispatch, clients,
animation or output rendering are timed. Compare like workloads and repeat
on the same CPU and power profile before drawing conclusions.

See the [fixed-cadence private workloads](workloads.md) for nested and River comparisons.

## R17 River evaluation

Measurements on 2026-12-22 compare R02 `ae4fe33` from a clean git archive with
R16 `fdcf787` for the unchanged native benchmarks. The new dispatch
benchmark landed at `89b5cbe`. The final Lua conversion changes and
release measurements use `4eb5894`.

AMD Ryzen AI 9 HX 370, Linux 7.3.6-17-omarchy x86_64, Rust 1.97.1,
optimized bench and release profiles. CPU 2, quiet platform profile,
powersave governor, energy preference power, 2 GHz ceiling, discharging
at sampled boundaries. Frequency, temperature and other work were
uncontrolled. No media, physical display or energy measurement.

### Native comparison

From the current checkout run the following in Bash. The archive keeps
the pre-engine build separate without changing branches.

```sh
unset WADI_BENCH_ENGINE WADI_BENCH_SCALE CARGO_TARGET_DIR
base=$(mktemp -d)
git archive ae4fe33 | tar -x -C "$base"
(cd "$base" && cargo test --release --locked --test scrolling_replay)
for run in 1 2 3 4 5; do
  (cd "$base" && taskset -c 2 cargo bench --locked --bench scrolling)
  taskset -c 2 cargo bench --locked --bench layout
  taskset -c 2 cargo bench --locked --bench scrolling
  WADI_BENCH_ENGINE=1 taskset -c 2 cargo bench --locked --bench scrolling
done
```

Median of five process medians in ns/step with their min–max. Each
process discarded one warmup and timed nine batches of 1,048,576 slot
visits per size. The [original workload](#compare-the-same-workload-across-revisions)
and verifications are unchanged. The last engine process overlapped a
profiler probe on CPU 2. I replaced that entire run with an isolated
repeat. The excluded medians were 386, 5,597, 37,149 and 63,997 ns.

| Columns | R02 direct | Current direct | Current engine | Original layout with frames |
|---:|---:|---:|---:|---:|
| 8 | 234 (230–237) | 230 (228–240) | 385 (380–400) | 272 (270–277) |
| 64 | 1,621 (1,604–1,624) | 1,622 (1,611–1,703) | 2,179 (2,146–2,281) | 1,946 (1,921–1,974) |
| 512 | 12,651 (12,463–12,718) | 12,776 (12,493–13,837) | 16,429 (16,204–16,648) | 14,970 (14,959–15,132) |
| 2,048 | 50,828 (49,944–51,481) | 50,516 (49,653–52,474) | 64,591 (63,647–65,562) | 60,302 (59,733–61,998) |

Direct medians differed from R02 by less than 2%. The engine added
155, 557, 3,653 and 14,075 ns over current direct scrolling, about
67%, 34%, 29% and 28%. This remains an open cost. The engine medians
were within 2% of [R07](#r07-engine-comparison). Reviewing the ordered
path showed that it already reuses proposal buffers. It still checks
target IDs, output areas, geometry and focus, raises the selected ID
and reads back every slot. The measurements combine these operations.
Removing validation would change the contract. The layout column uses
different navigation and frame work and cannot isolate validation.

### Dispatch through the River adapter

The release benchmark lives in the
binary's tests to keep host internals private. It creates River's real
`State` without proxies, verifies the direct Super+H/L mappings and queues
one action at a time. `apply_actions` converts it to a semantic event.
`Active::push` translates it for the chosen policy. `finish` proposes,
validates and commits. The timed loop consumes focus, output, stack and
target slices through `black_box`. It excludes configuration, setup,
Wayland transport, input parsing, client negotiation and presentation.

Three live IDs open in order on one 1920×1080 output, border 2. Repeat
left, left, right, right from ID 3. Accepted focus must be 2, 1, 2, 3
with bottom-first stacks 132, 321, 312, 123. Both floating policies must
return the same 320×200 rectangles at offsets 40, 80 and 120 on both
axes. Scrolling must show 945×1060 columns at stride 955. The untimed
preflight checks each slot, work area, ID and stacking decision.

```sh
cargo test --release --locked --bin wadi dispatch_contract -- --nocapture
cargo test --release --locked --bin wadi policy_entries_on_redraw_and_navigation -- --nocapture
bin=$(cargo test --release --locked --bin wadi --no-run --message-format=json |
  python3 -c 'import json,sys;print(next(a["executable"] for a in map(json.loads,sys.stdin) if a.get("executable")))')
unset WADI_BENCH_SCALE
for run in 1 2 3 4 5; do
  for name in scrolling floating_rust floating; do
    WADI_POLICY=$name taskset -c 2 "$bin" --ignored --exact river::evaluation::dispatch_benchmark --nocapture
  done
done
```

Each process discarded one 2,048-step warmup and measured nine more
2,048-step batches. Values are the median and range of five process
medians in ns/step. The call columns describe one untimed four-step pass.

| Policy | Before | After | Changed updates / proposals | Lua entries |
|---|---:|---:|---:|---:|
| Scrolling | 208 (207–222) | 209 (207–212) | 4 / 4 | 0 |
| Rust floating | 303 (301–407) | 299 (297–310) | 4 / 4 | 0 |
| Lua floating | 112,553 (112,352–113,360) | 97,361 (95,929–98,186) | 4 / 4 | 8 |

The preflight counts clean-to-dirty navigation updates and complete
target buffer swaps. This inference relies on one event per batch and
complete ordered proposals. Each policy kept its target buffer through
256 clean redraws with zero Lua entries. A separate counted replay
instrumented native and Lua handlers directly and recorded 64 updates
and 64 proposals on 64 moves, zero of each on 256 redraws. The binary
test counts Lua budget installations after setup, including config
callbacks if entered. The test-only counter increment remains in timed
Lua calls. Formatting, checks and reporting are outside timing.

### Steady allocation estimates

Heaptrack was unavailable. I used the installed gperftools 2.19.3 heap
profiler in separate runs. For the dispatch executable above run

```sh
profiles=$(mktemp -d)
for name in scrolling floating_rust floating; do
  for scale in 1 4; do
    prefix="$profiles/$name-$scale"
    env HEAP_PROFILE_ALLOCATION_INTERVAL=10000000000 HEAP_PROFILE_INUSE_INTERVAL=10000000000 \
      LD_PRELOAD=libtcmalloc.so HEAPPROFILE="$prefix" WADI_POLICY=$name WADI_BENCH_SCALE=$scale \
      "$bin" --ignored --exact river::evaluation::dispatch_benchmark --nocapture
    head -1 "$prefix.0001.heap"
  done
done
```

For the native workloads use the [binary lookup](#allocations) in each
checkout. Run the following once per binary, setting `name` to a unique
label. Set `WADI_BENCH_ENGINE=1` only for the engine run (`WADI_BENCH_LISTED=1` adds
the interface through which the compositor calls it) and unset it
otherwise.

```sh
for scale in 1 4; do
  prefix="$profiles/$name-$scale"
  env LD_PRELOAD=libtcmalloc.so HEAPPROFILE="$prefix" WADI_BENCH_SCALE=$scale "$bin"
  head -1 "$prefix.0001.heap"
done
```

Use the cumulative count and bytes in brackets from the exit profile.
One pair per workload. These are whole-process totals including setup.
Scaling increases warmup and measured work but keeps the fixture and
preflight fixed. For dispatch divide differences by 61,440 extra steps.
The native sweeps add 125,829,120 slot visits across four sizes.

| Workload | Calls 1× | Calls 4× | Additional calls per step |
|---|---:|---:|---:|
| Original layout | 2,668 | 2,668 | 0 |
| R02 direct | 2,672 | 2,672 | 0 |
| Current direct | 2,672 | 2,672 | 0 |
| Engine scrolling | 2,781 | 2,781 | 0 |
| Queued scrolling | 656 | 656 | 0 |
| Queued Rust floating | 1,967 | 1,967 | 0 |
| Queued Lua floating before | 5,808,774 | 23,221,325 | 283.4 |
| Queued Lua floating after | 3,350,399 | 13,389,695 | 163.4 |

The profiler replaces the process allocator. Stacks included Rust heap
growth and the vendored Lua allocator via mlua. It does not measure stack
storage, direct mappings outside the allocator, compositor memory or
client processes. Counts depend on allocator and build. Zero growth is
evidence against recurring allocations on these specific paths. Ignore timings collected under profiling.

The initial stacks showed repeated owned decimal strings, external Lua
strings and table iterator key copies. Formatting IDs in a 20-byte stack
buffer, borrowing key bytes once and traversing raw fields with mlua's
`for_each` reduced allocation calls by 42% and median Lua dispatch time
by 13.5%. Cumulative bytes per additional Lua step fell from about 11,510
to 9,080. This measures allocation traffic, not retained memory. Fresh
snapshot and result tables still allocate on every changed Lua batch.
The three-client Lua result is about 326 times the Rust floating time.
Large inventories, slow trusted callbacks and long-term GC behavior remain
open. Keep scrolling as the default and recovery policy.

### Paired River process measurements

Build the locked release binary in each checkout. With `base` as above,
run from the current checkout. The measurement script is identical at
both revisions.

```sh
for run in 1 2 3; do
  (cd "$base" && timeout 90s python3 -B scripts/measure.py)
  timeout 90s python3 -B scripts/measure.py
done
```

Unpinned, default scrolling, no user configuration, River 0.5.2 with
pixman, two headless 1280×720 outputs, Foot 1.28.0 and wtype 0.4.
Each startup value is the median of ten process launches to the
first managed render trace. Each run uses a separate 100-key pass per
trace mode with three terminals, no discarded keys. Timing cells show
median / p95. Internal timestamps end at queuing finish requests before
flush. Launch times also include wtype startup and verbose trace I/O.

| Revision and run | Startup ms | Dispatch to manage finish µs | Dispatch to render finish µs | Launch to render trace ms |
|---|---:|---:|---:|---:|
| R02 1 | 2.433 | 9.738 / 39.534 | 1,887 / 3,550 | 6.506 / 9.030 |
| R17 1 | 2.354 | 12.053 / 28.814 | 1,854 / 3,171 | 5.877 / 8.764 |
| R02 2 | 2.177 | 8.576 / 36.708 | 1,832 / 4,792 | 6.227 / 8.989 |
| R17 2 | 2.335 | 9.483 / 31.008 | 2,229 / 4,328 | 5.517 / 8.721 |
| R02 3 | 2.128 | 8.406 / 36.388 | 2,324 / 4,526 | 6.886 / 10.261 |
| R17 3 | 2.162 | 12.678 / 50.354 | 2,236 / 4,301 | 6.727 / 9.463 |

Median manage time across the three medians rose from 8.576 to 12.053 µs
and median render time from 1.887 to 2.229 ms. This remains open. The
management path also reconciles seat focus, stacking, client proposals
and protocol requests. The 209 ns isolated scrolling result excludes that
work. The time to render includes waiting for River and clients. Three
runs with overlapping ranges cannot isolate a single cause or determine
input-to-photon latency. Keep the live and isolated results separate.

After 500 ms settling, all twelve untraced 5.001–5.003 s idle samples
recorded zero Wadi CPU ticks at 100 Hz and zero voluntary and involuntary
switches. Here RSS and proportional set size (PSS) are for Wadi alone
as a Wayland client. They exclude River and Foot. Medians and ranges
are in KiB.

| Workload | R02 RSS | R17 RSS | R02 PSS | R17 PSS |
|---|---:|---:|---:|---:|
| Empty | 3,768 (3,716–3,864) | 4,104 (4,096–4,192) | 1,376 (1,332–1,387) | 1,704 (1,660–1,713) |
| Three terminals | 3,780 (3,728–3,880) | 4,116 (4,108–4,204) | 1,386 (1,341–1,400) | 1,713 (1,669–1,723) |

The median PSS difference was 327 KiB with three clients and 328 KiB when empty.
In three extra pairs on private River I sampled `/proc/PID/smaps` 750 ms
after each untraced empty launch. Summing PSS for mappings whose path
equaled the Wadi executable gave 1,136 (1,124–1,172) vs 1,456
(1,384–1,488) KiB. Mappings without a file path had a median of 112 KiB
in both. GNU `size` reported text growing from 1,605,658 to 1,913,706
bytes. The evidence points primarily to more resident executable pages.
The footprint increase remains real. These short trials cannot establish
leak freedom, physical idle power or battery life. Earlier [R02 samples](#private-river-measurements)
are historical process measurements under their own conditions.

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
Use the private session prerequisites.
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

## Nested frame pacing

Run from the repository root with the [private fixture tools](nested.md).
The counters compile only with the fixture feature. Restore the ordinary
binary after testing.

```sh
cargo build --release --locked --examples
cargo build --release --locked --features nested-fixture --bin wadi-nested
python3 -B scripts/nested.py --pacing
python3 -B scripts/nested.py --pacing --mode embedded
cargo build --release --locked --features nested --bin wadi-nested
```

One sequential run on an AMD Ryzen AI 9 HX 370, Linux 7.3.6-17-omarchy,
Rust 1.97.1, Sway 1.12 headless pixman at 1280 × 720 and software EGL.
The Lua floating policy managed a static shared-memory client. The client
requested a callback per repaint. The fixture waited for each callback,
then checked the clipped 316 × 196 purple region. A 400 ms linear move
advanced 32 pixels. A reverse move was interrupted after about 140 ms
and returned to the previous endpoint. Resize used native scrolling and
Super+Equal with three Foot clients in a fresh session.

| Mode and phase | s | Wakes | Timed waits | Redraws | Swaps | Updates | Proposals | Lua | CPU ticks |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| IPC idle | 2.000 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| IPC pixels | 0.488 | 35 | 0 | 12 | 12 | 0 | 0 | 0 | 11 |
| IPC motion | 0.617 | 49 | 4 | 27 | 27 | 1 | 1 | 2 | 24 |
| IPC interrupt | 0.779 | 80 | 8 | 37 | 36 | 2 | 2 | 4 | 27 |
| IPC settled | 2.000 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| IPC resize | 0.396 | 11 | 3 | 2 | 2 | 1 | 1 | 0 | 11 |
| Embedded idle | 2.000 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| Embedded pixels | 0.487 | 35 | 0 | 12 | 12 | 0 | 0 | 0 | 13 |
| Embedded motion | 0.617 | 49 | 0 | 27 | 27 | 1 | 1 | 2 | 24 |
| Embedded interrupt | 0.777 | 73 | 0 | 37 | 36 | 2 | 2 | 4 | 27 |
| Embedded settled | 2.000 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| Embedded resize | 0.389 | 8 | 0 | 2 | 2 | 1 | 1 | 0 | 11 |

Wakes count calloop dispatch returns less one fixture observation. Timed
waits count dispatches with a deadline, including early returns while the
same worker reply is outstanding. Redraw opportunities can skip a swap.
Updates and proposals count actual policy calls. Lua counts policy VM
entries. CPU sums host and worker user and system ticks at 100 Hz from
/proc, excluding clients and Sway. Durations include deliberate waits
and screenshot checks. Sampling is coarse and boundary events may spill
into the next interval. Neither static interval produced periodic work.
These are synthetic tests without a video player, physical scanout
timestamps or an input latency measurement.

## Panel updates

`python3 -B scripts/panel_cost.py OLD_BUILD` compares two fixture builds in private
hosts on the GPU. This run of 27 December 2026 used five rounds with
`--frames 180 --ticks 5`, on an AMD Strix GPU, GLES, at 1280x720, with two terminals
below a bar of 1280x30. Before is `8f147c2`, after is `48b49c7`. Medians per frame,
CPU of the host process without the IPC worker:

| Workload | Engine | Repainted pixels | GPU | CPU |
|---|---|---:|---:|---:|
| Bar changes every frame | Embedded | 921,600 → 38,400 | 224 → 103 µs | 755 → 801 µs |
| Bar changes every frame | IPC | 921,600 → 38,400 | 227 → 106 µs | 760 → 818 µs |
| Bar changes once per second | Embedded | 921,600 → 38,400 | 1449 → 1434 µs | 1665 → 1758 µs |
| Bar changes once per second | IPC | 921,600 → 38,400 | 1336 → 1328 µs | 1868 → 1586 µs |
| Launcher over the whole screen | Embedded | 921,600 → 921,600 | 295 → 307 µs | 833 → 889 µs |
| Launcher over the whole screen | IPC | 921,600 → 921,600 | 306 → 301 µs | 853 → 860 µs |

A bar that changes every frame takes about half the GPU time. Its CPU time did not
drop: the medians are 6–8% higher, but runs of one case differ by far more, from
460 to 889 µs. Once per second shows no gain in time. Each such frame takes several
times longer than in a steady stream, probably because the GPU sleeps in between, and
that hides the area. Energy, the larger laptop display and direct output were not measured.

The damage that a client reports could make a launcher over the whole screen cheaper
while it is typed into. The bar suggests a limit of about 0.2 ms of GPU time per
frame at this size. That is too little for a task of its own until a measurement on the
laptop's display says otherwise.

## The engine as a crate

A01 moved the engine into a crate of its own. Without link-time optimization, Rust inlines
a function of another crate only if it is generic, marked `#[inline]`, or very small without a
call of its own. So the move alone made every bench slower. Ten small functions carry the
mark now, chosen by measurement.

Median of seven runs on 1 January 2027, in millions of processor cycles for the whole program:

| Bench | Before | Without marks | Now | Before, once more |
|---|---:|---:|---:|---:|
| `layout`, with frames | 2,562 | +46.7% | +1.5% | 0.0% |
| `scrolling`, called directly | 2,861 | +13.5% | −5.8% | +0.1% |
| `scrolling`, through the engine | 3,906 | +18.4% | +0.8% | +0.1% |
| The same with two windows | 1,795 | +19.4% | −1.4% | −0.2% |

Before is `2ca54fa`, without marks is `b17dc20` and now is `d55ad99`. The last column is the
old build a second time. In another series it differed from itself by 2.5% in `layout`, and
the same new program measured 1.0% less than the old one instead of 1.5% more. So only direct
scrolling changed by more than the noise. It also matters where the code lies in memory: with
every function aligned to 64 bytes, old and new `layout` differ by 0.2%.

The builds ran in turn on one processor of an AMD Ryzen AI 9 HX 370, with rustc 1.97.1. The laptop
was in its quiet profile with a ceiling of 2 GHz. Cycles in user space are compared, as
`perf stat -e cycles:u` counts them, because times of one build varied by up to 12%. The rows
are `cargo bench --bench layout`, then `--bench scrolling` alone, with `WADI_BENCH_ENGINE=1`,
and with `WADI_BENCH_PAIR=1` as well.

Two costs remain that no bench covers. A one-off program saved and restored 20 windows.
Saving takes about 0.21 µs instead of 0.14, once per batch of events. Restoring takes 8 to 18%
longer, and only when a window manager starts again after a failure. Input latency, power and
frames on a display were not measured. What the host asks for every window it draws,
`Slot::frame`, is part of the first bench.
