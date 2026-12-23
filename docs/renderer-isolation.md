# P03 · Renderer and parent isolation

The large CPU gap in [S13](nested-evaluation.md) and [P01](workloads.md)
was measured with software GLES. [P02](attribution.md) located most of
that execution in Mesa llvmpipe threads. This experiment changes Wadi's
renderer selection while holding the headless parent constant, then
compares equivalent direct clients.

## Reproduction

Base `6fe4ee1`, same machine and tool versions as P01. The additional
GPU case uses the AMD Radeon 890M via the render-only node. It requires
an accessible `/dev/dri/renderD128` supporting a private headless GLES2
Sway renderer. There is no physical output, login or seat change.

```sh
set -e
cargo build --locked --release
cargo build --locked --release --examples
cargo build --locked --release --features nested-fixture --bin wadi-nested
timeout 420s python3 -B scripts/isolation.py --gpu-parent > isolation.jsonl
python3 -B scripts/isolation.py --report isolation.jsonl > isolation.csv
for run in 1 2 3
do
    WADI_BENCH_ENGINE=1 WADI_BENCH_PAIR=1 cargo bench --locked --bench scrolling
done
cargo build --locked --release --features nested --bin wadi-nested
```

Omit `--gpu-parent` for the Pixman-only subset. Check the actual renderer
columns before comparing costs. Automatic selection can fall back to the
same software renderer. A missing identity fails the probe. The original
benchmark and ordinary builds do not enable this diagnostic.

## Controls

Each of three rounds rotates the order of eleven fresh sessions and
reverses the second round. Each session uses a 1280 × 720 headless
desktop and two shared-memory Foot clients. Cell rounding and client
decorations are disabled. The setup checks the visible colors, horizontal
positions and area of the two 621 × 696 terminals. Earlier probes showed
a 26-pixel title bar on nested and three pixels of cell rounding. Those
runs were excluded. Terminal padding can keep its background color
during a clear, so the changing row must include at least 610 pixels
of the new color. Client size is checked separately.

Nine full-terminal background changes and nine alternating focus changes
run at 140 ms intervals per session, after checking each direction.
No screenshots run in the timed interval. Check the final result and
reset outside it. Focus uses the private keyboard fixture for River,
the input pipe for nested and a private socket command for direct Sway.
The latter checks Sway's tree. River and nested check the highlighted
border. Focus routes and decoration work differ, so the closest direct
comparison is terminal updates. Intermediate states can coalesce.
Submission counts show how many swaps followed the nine inputs.

[Run data](isolation.csv) preserves actual parent and host identities
and CPU milliseconds per input. Linux task schedstat deltas for threads
alive across both boundaries give finer resolution than process ticks.
CPU excludes the test driver, command clients, Foot and GPU execution.
The nested task snapshots also bracket two fixture counter requests.
These add observation work even though the fixed input interval excludes
them. The stack sum includes the parent, Wadi and any worker. The llvmpipe
column is a subset. Short-lived threads can escape the snapshots. The
raw JSON also retains process ticks and accessible PSS. Sway's PSS was
unavailable. These are CPU service costs. No physical latency, GPU time,
energy or frame deadline was measured.

### Identifying the context

Sway and River log their active renderer. For Wadi, the fixture observes
Smithay 0.7.1's EGL and GLES initialization events only around winit
startup. The host reports EGL 1.5 and OpenGL ES 3.2 Mesa 26.3.1-arch1.3.
The Pixman parent yielded llvmpipe (LLVM 23.1.5, 256 bits) with both
forced software and automatic selection. The GLES parent identified
AMD Radeon 890M Graphics. With this same parent the software override
yielded llvmpipe and automatic selection yielded Radeon 890M (radeonsi).
An initial GLES parent probe logged EGL_BAD_ALLOC during device enumeration
and continued to a working, identified context. Every measured session
checks renderer identity and client pixels independently.

The fixture names the already locked MIT-licensed tracing-core 0.1.37
directly. This adds no package or version change to Cargo.lock and
avoids unsafe calls into GL. The [RustSec tree](https://github.com/RustSec/advisory-db/tree/29d9e4e844651b31bd6068413007e75158cdb6e4)
had no crate entry for tracing-core at review. Check the event format
again on Smithay upgrades. There is no production subscriber.

## Results

Median combined CPU milliseconds per input with the range of the three
runs in parentheses. There were 27 inputs of each kind per configuration,
594 inputs total. The largest delay relative to a scheduled input was
0.97 ms. For every nested configuration nine updates produced nine
submissions. Nine focus changes produced 18 submissions except for one
software embedded run under GLES with 17.

| Parent | Client path | Terminal update | Focus change |
|---|---|---:|---:|
| River Pixman | Wadi | 0.411 (0.346–0.413) | 1.962 (1.516–2.017) |
| Sway Pixman | Direct | 0.343 (0.334–0.359) | 0.690 (0.669–0.789) |
| Sway Pixman | Embedded forced software | 38.995 (38.964–41.247) | 102.397 (101.703–106.657) |
| Sway Pixman | Embedded auto, software fallback | 37.062 (37.010–41.563) | 106.024 (105.549–106.108) |
| Sway Pixman | IPC forced software | 38.722 (36.534–39.203) | 103.057 (101.755–107.259) |
| Sway Pixman | IPC auto, software fallback | 38.129 (36.048–39.599) | 104.263 (102.893–104.421) |
| Sway GLES | Direct | 1.152 (1.108–1.286) | 0.642 (0.629–0.662) |
| Sway GLES | Embedded forced software | 37.372 (36.581–38.432) | 100.661 (98.804–103.113) |
| Sway GLES | Embedded auto, Radeon | 1.433 (1.430–2.030) | 2.057 (2.017–2.210) |
| Sway GLES | IPC forced software | 38.268 (36.877–40.681) | 104.581 (102.158–104.834) |
| Sway GLES | IPC auto, Radeon | 1.538 (1.453–1.692) | 2.170 (2.063–2.368) |

Holding the GLES parent fixed, per-round software to Radeon ratios
for focus were 45.5–50.1× embedded and 44.2–50.8× IPC. For updates
they were 18.4–26.8× and 24.0–25.4×. This isolates the biggest CPU
cost to the software rendering path, including its different buffer
exchange with the parent. It cannot separate shader execution from
copies and synchronization inside that path.

For accelerated IPC focus, component medians were 0.353 ms in Sway,
1.780 ms in the host and 0.063 ms in the worker. With the same parent
and software Wadi they were 0.682, 103.847 and 0.068 ms. Independent
medians need not add to the median total. Direct GLES Sway updates
cost 1.152 ms versus 1.433 ms through accelerated embedded Wadi. The
difference includes changes to parent composition. It is no universal
nesting penalty. These data cannot predict the cost of a physical session.

### Engine replay

The existing scrolling bench now accepts an opt-in pair of half-width
columns at 1280 × 720 with the same margins, border and gap. It checks
geometry and focus before timing. Each process discarded one warmup
batch and measured nine batches of 524,288 alternating navigations. The
three engine process medians were 152, 152 and 153 ns per step, with
individual batches from 151 to 157 ns. A direct layout control measured
73 ns (73–74). The original 8 to 2048 column cases also passed. This
is a hot loop without protocol work, clients or frames. It supports
the thread evidence that rewriting the policy engine has little
justification for this gap.

## Recommendation after P03

1. **P05 first.** Trace the two swaps per focus change. Distinguish
   decoration redraws from real client repaints before coalescing work.
   Verify focus and callbacks with the accelerated and software paths.
2. **P04 next.** Count changed and repainted pixels for those same frames.
   Compare region work against full redraw with pixel equality checks.
   Preserve lock and output-loss fallback behavior.
3. **P06 next.** Measure input-to-submit stages on verified GPU runs.
   The CPU results cannot answer whether the extra scheduling boundary
   raises tail latency. Trustworthy lock presentation remains a separate
   safety prerequisite.
4. **P07 targeted.** Repeat churn and retention checks with verified
   renderer identity. The software path maps substantial LLVM and heap
   memory. Establish growth before changing resource ownership.
5. **P08 defer optimization.** Worker CPU is measurable but small.
   Keep recovery and pressure tests. Reopen transport tuning if profiling
   shows substantial queue delay or a repeatable tail regression.

Keep the River reference and both nested modes. A drawing bypass or a
second production renderer would add complexity without improving this
first attribution. No hardware session or P04–P08 implementation is
part of the experiment.
