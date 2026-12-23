# P09 · Nested performance review

**Defer H01.** River remains the reference. The software path is still
expensive. Accelerated rendering merits more private testing. Speed does
not answer the two independent lock questions below.

## Evidence and reproduction

Compare `688552e` (P03, before the fixes) and `3cf5d39` (P08).
Use separate clean copies of the revisions and the same Linux environment
as [P03](renderer-isolation.md), including Foot, grim, headless Sway,
River and wlr-randr. The [original evaluation](nested-evaluation.md)
records S13 at `e09e3be`. P01 added the fixed-cadence harness. The
comparison here uses the same S13 sequence and P01 inputs on both sides.
Run serially in each checkout after building the default release and
examples. The nested fixture has input and counters enabled. Detailed
tracing is off. The ordinary idle check uses the P09 script.

```sh
set -e
cargo build --release --locked
cargo build --release --locked --examples
cargo build --release --locked --features nested-fixture --bin wadi-nested
timeout 300s python3 -B scripts/compare-nested.py > comparison.txt
timeout 580s python3 -B scripts/workloads.py --modes river ipc embedded > phases.jsonl
python3 -B scripts/workloads.py --summary phases.jsonl > phases.csv
```

Run the final private regression suite separately. The controls target
only disposable sockets. A missing optional swaybg produced startup
warnings. The parent uses no wallpaper.

```sh
set -e
for mode in ipc embedded
do
    for scenario in input reload xdg clipboard panels locking outputs damage pacing
    do
        timeout 125s python3 -B scripts/nested.py --mode "$mode" --"$scenario"
    done
done
timeout 260s python3 -B scripts/headless.py --outputs --keyboard --pointer --shell --xdg --clipboard
cargo build --release --locked --features nested --bin wadi-nested
timeout 175s python3 -B scripts/idle.py
```

## Matched software replay

Three runs per stack and revision, 108 actions per run. The final revision
ran first. An earlier baseline overlapped diagnostics and was discarded.
The [S13 summaries](performance-s13.txt) preserve min–max ranges and
capture latency distributions including p95 and p99. CPU is percent of
one core, summed over the desktop processes including the actual IPC
worker. Accessible PSS omits Sway, whose RSS is separate. River counters
unavailable in the harness are left blank.

| Stack | Active CPU % | PSS MiB | Host wakes | Redraws / swaps |
|---|---:|---:|---:|---:|
| River + Wadi | 7.13 → 6.79 | 16.03 → 15.92 | | |
| Embedded | 141.30 → 141.18 | 101.05 → 101.22 | 877 → 874 | 238 / 236 both |
| IPC | 141.33 → 138.41 | 100.34 → 101.54 | 1131 → 1141 | 238 / 236 both |

Three-run medians. The workload waits for captures and then pauses,
so duration varies. Median focus observation rose from 51.91 to
52.53 ms embedded and 52.53 to 53.05 ms IPC. IPC resize rose from
59.66 to 60.66 ms while embedded fell from 60.41 to 59.17 ms.
IPC also used 1.20 MiB more accessible PSS and ten more host wakes.
These small differences on one machine do not establish a general
improvement or a persistent regression. The renderer experiment remains
the stronger evidence for high software CPU.

The [fixed-cadence results](performance-workloads.csv) cover 168 phases
per revision. Both completed all 456 observed slots. Empty and static
nested phases recorded zero redraws and zero policy calls. Pixel updates
also made zero policy calls. Capture-free CPU ms per input changed from
116 to 114 embedded and stayed at 114 IPC for focus. Pixel updates rose
from 37.8 to 38.9 embedded and 37.8 to 40.0 IPC. Scroll rose by 2 ms in
each. Resize fell by 2 ms in each. At 100 Hz process accounting these
short phases resolve only coarse differences. Capture-free phases check
endpoints and aggregate counts. Slot success is not a refresh deadline.

## Final verification

Both modes passed the nine private scenarios above, including all three
policies, invalid reload rollback, worker overload, stall, disconnect,
stale client retirement, lock isolation and repeated client churn.
The full River suite passed with a temporary checksum-verified wlr-randr
0.5.0 helper. No personal desktop was used. The locked formatting,
Clippy, test, documentation, release, examples and four profile checks
passed on the P08 code. P09 adds only documentation and the Python idle
check. The ignored release worker replay passed separately three times.

The ordinary release ran three static Foot clients for 60 seconds per
mode. Host and worker threads recorded zero CPU ticks and zero context
switches in both runs. Accessible PSS stayed at 97.54 MiB embedded and
97.88 MiB IPC. This single idle interval excludes Sway and client work.

## What changed

| Evidence | Decision |
|---|---|
| [P01](workloads.md), [P02](attribution.md), [P03](renderer-isolation.md) | Keep the capture-free control and report the renderer. Software GLES dominates the original private CPU profile. |
| [P05](submissions.md) `fe80d50` | Keep separate swaps for client updates following a focus change. No fixed swap quota. |
| [P04](repaint.md) `e173c98` | Keep bounded border drawing. On 30 qualifying focus changes per mode, software repaint dropped from 52.92 to 26.78 MP including subsequent client updates. Default Foot had no reduction. |
| [P06](frame-latency.md) `a8c05aa` | Preserve event-driven pacing. Median accelerated first swap was 0.89–1.26 ms. No trustworthy scanout time or missed-frame count is available. |
| [P07](retention.md) `f79e0d4` | Keep renderer handles out of recovered workers. Six cycles found no increasing live surface count. Device memory and longer-term retention remain unknown. |
| [P08](worker.md) `3cf5d39` | Keep the real worker and bounded queue. Paired decisions agreed across scrolling, Rust floating and Lua floating. |

## Hardware prerequisites

1. **Lock presentation.** A successful EGL swap and a later redraw
   opportunity cannot prove the last unlocked frame disappeared. Require
   trustworthy completion evidence for every active head before confirming
   the lock. Preserve the opaque fallback while waiting or on failure.
2. **Cover loss.** The virtual heads share one parent framebuffer. The
   hotplug fixture exercises a surviving cover beside a black region,
   removal and reconnect. It cannot establish independent presentation,
   simultaneous cover replacement, or safety on physical unplug. Verify
   each cover's lifecycle independently, including locker death and loss
   of one cover while another remains live.

A separate authorization would be needed to test seat and device access,
physical hotplug, refresh and scanout, suspend and resume, recovery to a
working session and actual power use. No energy or daily-readiness claim.
To roll back the performance changes, build `688552e` in a separate
checkout for private comparisons. Keep the existing River session and
configuration. No installed session files changed.
