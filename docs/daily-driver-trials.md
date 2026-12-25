# H05 · Daily-driver trials

**Defer standalone adoption. Keep River as the reference.** The direct
backend still requires a disposable QEMU guest and cannot protect a
locked session. This assessment covers virtual KMS recovery, private
headless application tests and nested performance. No physical session,
power setting, login configuration or user profile changed.

## Decision and outstanding evidence

| Severity | Risk | Evidence needed before adoption |
|---|---|---|
| Blocking | Direct lock protection is unavailable. A paused head can retain normal pixels. | Prove [presentation identity and opaque coverage](decisions/0005-backend-presentation.md) across every plane, head, reconnect and reset. Verify locker death, fallback and authorized unlock. |
| Blocking | The guest retains DRM ownership. A real seat can revoke devices or lose completions. | On an explicitly designated disposable machine, rehearse independent recovery, then test acquisition, release, VT switching, input loss and reacquisition, display power cycles, suspend and resume. |
| High | Virtual rotation and integer scaling do not exercise physical timing or real monitor density. | Test mixed DPI and refresh, unplug during work, all heads absent, reconnection and hardware cursor behavior. Verify actual input recipients and windows after each transition. |
| High | A short application run cannot establish all-day reliability. Worker recovery can discard layout history and only restarts automatically once. | Retest client crashes, menus, dialogs, clipboard and worker failure across a full workday with non-sensitive data. Track PSS and descriptors over multiple independent runs. |
| Open measurement | No end-to-end latency, dropped-frame, energy or battery verdict is available. | Use the controlled hardware plan below. Record renderer selection to catch silent software fallback. |

The [hardware gates](hardware-readiness.md#before-touching-a-display)
still apply. An interactive alternative today is [nested Smithay](running.md#nested-smithay).
For an isolated TTY with a compositor that owns physical devices, see
[River from a TTY](running.md#river-from-a-tty). That path was checked
headlessly only.

## Guest recovery and rollback

On 24 December 2026 UTC, three repetitions of the [H04 profile](virtual-resume.md)
completed six cold boots. The checkout was `0c21777` with H04 runtime
`fc1ef0e`. The changes in this H05 commit affect measurement scripts,
tests and documentation only. Use the same Arch 7.3.6-arch1-2 guest,
KVM, QEMU 11.1.3, virtio GPU, two scanouts and Pixman. Follow the
[private display setup](virtual-outputs.md#repeat-the-test) first.

```bash
set -eu
run=$(mktemp -d)
base="$HOME/.cache/wadi-lab/arch-7.3.6-h02"
cargo build --release --locked
cargo build --release --locked --examples
cargo build --release --locked --features direct-input --bin wadi-nested
for i in 1 2 3; do
    timeout -k 10s 155s python3 -B scripts/lab/run.py --resume "$base" "$run/guest-$i"
done
grep -h '^SAMPLE ' "$run"/guest-*/*/serial.log
timeout -k 5s 100s python3 -B scripts/headless.py
```

| Guest mode | Boot-to-cleanup seconds in run order | Median (range) | Host RSS change in pages | Host + worker FDs |
|---|---|---|---|---|
| IPC | 18.69, 18.50, 18.79 | 18.69 (18.50–18.79) | −8, −16, 0 | 39 + 4 |
| Embedded | 15.61, 15.85, 15.44 | 15.61 (15.44–15.85) | +51, 0, +38 | 35 |

Each pair used IPC first. These durations include boot, serial snapshots,
deliberate waits, teardown and an extra worker failure in IPC. Use them
for planning the rehearsal only. The three repeated pauses per boot
kept process identities and descriptors stable after any planned worker
replacement. The sampled worker RSS did not change. Two final samples
600 ms apart showed no CPU tick change. These are guest RSS readings,
separate from host PSS below.

Across the six boots, all 33 seat pauses and 18 QMP stop/continue
cycles completed. Four clients survived zero outputs. A held flip
drained before a fresh purple repaint and a single callback. No
inactive test key leaked. Each IPC run rejected stale focus after
unplug and recovered one killed worker. No manual rescue was needed.

**Return to River in the lab.** Let the runner finish, or interrupt
it and retain the logs. It reaps its private VM and bus and discards
the overlay. All three pairs confirmed a pristine base. The last
command above started a fresh headless River and Wadi, then verified
client actions, reload rollback and recovery. This returns to the
reference in a new session. It cannot migrate guest clients or recover
a physical seat. The guest appliance has no River login.

## Matched private workloads

Runs on 25 December 2026 UTC used x86-64 Linux 7.3.6-17-omarchy,
River 0.5.2, Sway 1.12, Mesa 26.3.1 and Foot 1.28.0. Use the
[P12 setup](sustained.md#reproduce), including render-only access for
the private GLES2 parent. Run one stack at a time. The fixture and
ordinary builds share an executable path. The first session's temporary
directory disappeared before comparison results could be inspected.
Only the repeated series below contributes host measurements.

```bash
set -eu
run=$(mktemp -d target/h05-XXXXXXXX)
cargo build --release --locked
cargo build --release --locked --examples
cargo build --release --locked --features nested-fixture --bin wadi-nested
for mode in river ipc embedded; do
    timeout -k 10s 550s python3 -B scripts/sustained.py --mode "$mode" \
        >"$run/$mode.jsonl" 2>"$run/$mode.log"
done
python3 -B scripts/sustained_report.py "$run"/{river,ipc,embedded}.jsonl
python3 -B scripts/sustained_report.py --observations "$run"/{river,ipc,embedded}.jsonl
```

Each persistent release stack uses native scrolling on a private
1280×720 display. Three windows each contain nine terminal repaints
and five each of focus, interactive resize, scrolling, dragging and
client churn. Repeat with screenshot observation, reversing order in
the middle window. Use the uncaptured pass for CPU and counters.
Nested-only output and animation phases stay outside the common mix.
The nested fixture also reloads Rust floating, Lua floating and scrolling,
checks a private lock cover and replaces the IPC worker under cover
once per renderer.

CPU includes user and system time for River and Wadi, or Sway, Wadi
and the current IPC worker if present. It excludes clients and sampler.
At 100 Hz a tick changes the 34-action average by about 0.29 ms.
The parent and renderer differ between River and nested runs. Treat
these as whole-stack observations. PSS sums accessible processes,
with inaccessible Sway RSS recorded separately. Descriptor counts
cover Wadi processes only. The idle sample starts 600 ms after clients
exit and lasts three seconds. Fixture wake counts are event-loop
dispatch returns adjusted for the metrics query. System-wide wakeups
and River redraw counters are unavailable.

### Results

Values run left to right in time. CPU and swaps cover the 34 common
actions per window. Screen times are the range of the three window
statistics in ms.

| Stack | CPU ms/action | Swaps | Median | p95 | Settled MiB | FDs |
|---|---|---|---|---|---|---|
| River + Wadi (Pixman) | 1.47 / 0.88 / 1.47 | unavailable | 26–27 | 29–30 | 11.0 throughout | 6 |
| IPC Radeon | 2.06 / 2.35 / 2.65 | 59 / 59 / 59 | 28–29 | 30–32 | 41.6 / 42.0 / 42.1 | 30+4 |
| Embedded Radeon | 1.76 / 1.76 / 1.18 | 60 / 59 / 60 | 28 | 30–33 | 41.2 / 41.3 / 41.3 | 26 |
| IPC software | 71.47 / 73.24 / 79.41 | 59 / 59 / 59 | 31 | 49–50 | 92.7 / 97.0 / 98.4 | 32+4 |
| Embedded software | 77.65 / 65.59 / 67.06 | 59 / 59 / 59 | 30–33 | 32–51 | 92.3 / 95.8 / 97.1 | 28 |

All 510 common and 120 nested-only observations matched. Every settled
sample recorded zero CPU ticks, zero redraws and zero idle swaps, with
constant descriptors. IPC returned from its event loop once in each
three-second idle sample and embedded never did. That single wake is
unexplained. Software PSS again rose about 5 MiB from first to last.

The pooled focus, scroll and resize timings have 15 samples per phase, so
their p95 and p99 are both the maximum. That was 28–32 ms on River and
Radeon and 46–51 ms on llvmpipe. These are screenshot times. They include
capture and polling and say nothing about photons, dropped frames or
hardware input.

### Real applications and fixtures

Each trial ran once in a private session unless noted.

| Trial | Command | Result |
|---|---|---|
| Chromium windows and native picker, three runs | `scripts/browser.py` | Passed |
| GTK dialogs, Wayland and X11 under River | `scripts/toolkits.py`, `--xwayland`, `--xwayland-control` | Passed. The known X11 errors at GTK shutdown also appear in the control. |
| River reference, before and after the other trials | `scripts/headless.py --keyboard --pointer --shell --xdg`, then `scripts/headless.py` | Passed |
| Clipboard, dialogs, outputs, locking and covers in both nested modes | `scripts/nested.py --mode MODE --PROFILE` | Passed |
| Ordinary build withholds locking in both modes | `scripts/nested.py --mode MODE --lock-unavailable` | Passed |
| 16 xdg clients, 10 cycles of mixed termination | `scripts/stress.py --client xdg --cycles 10 --windows 16 --exit-mode mixed` | Passed, 160 clients and 100 reloads |
| 16 Foot clients, 25 cycles of mixed termination | `scripts/stress.py --cycles 25 --windows 16 --exit-mode mixed` | **Failed** after 22 complete cycles |

The failure is a Foot client that attached a buffer before a new configure
while terminating. Its trace matches the [known intermittent error](testing.md#stress-and-shutdown-diagnostics),
which also occurs under Sway without Wadi. Wadi kept running and reached
zero windows. Keep the check strict.

## Controlled hardware plan

Nothing in this section has run. Use a designated disposable machine that
meets the [hardware gates](hardware-readiness.md#before-touching-a-display).

1. Fix brightness, refresh rate, GPU, power profile, clients and workload.
   Record them with the revision and the renderer actually selected.
2. Measure idle and active energy over at least three runs per stack.
   Report sample counts, median and spread. Do not infer battery life
   from a short sample.
3. Measure input-to-presentation p50, p95 and p99 for focus, scrolling and
   interactive resize, with missed frames under load. Collect enough
   samples for the tail to differ from the maximum.
4. Track PSS and descriptors over a full working day with non-sensitive data.
