# Nested host review through S13

**Defer the physical experiment.** Keep River as the reference.
Both nested modes are useful for private testing. The main blocker is lock
confirmation. The host can observe an opaque submission and another parent
redraw, but cannot prove when the parent stops displaying old content.
The tests below also leave missed frames, real input latency and physical
output changes unresolved. This review grants no daily-use or safety claim.

## Reproduction

Use the repository root, the locked toolchain dependencies and the
[River test prerequisites](testing.md) including wlr-randr. The nested
fixtures need Sway, software Mesa, grim, wayland-info and Foot with OSC 52
support. Use Linux with readable process counters. All displays, config
directories, input devices and clipboard contents are disposable. Run
the benchmark alone. Its order rotates each round.

```sh
set -e
cargo build --release --locked
cargo build --release --locked --examples
cargo build --release --locked --features nested-fixture --bin wadi-nested
for mode in ipc embedded
do
    for scenario in input xdg clipboard panels locking outputs pacing
    do
        timeout 105s python3 -B scripts/nested.py --mode "$mode" --"$scenario"
    done
done
timeout 260s python3 -B scripts/headless.py --outputs --keyboard --pointer --shell --xdg --clipboard
timeout 300s python3 -B scripts/compare-nested.py
cargo build --release --locked --features nested --bin wadi-nested
```

## Evidence by criterion

The flags identify individual [nested fixtures](../scripts/nested.py).
The last column refers to the [private River suite](../scripts/headless.py).
River composites its clients directly. Its tests exercise the shared policy
and comparable outcomes, with different protocol ownership.

| Criterion | Embedded and IPC | River or remaining gap |
|---|---|---|
| Direct calls and process isolation | [Manager test](../src/nested/wm/mod.rs) checks no embedded transport before and after recovery. Every session checks zero children for embedded or one verified worker for IPC. | River uses its manager protocol. No nested WM transport involved. |
| Default scrolling and both floating policies | `--input` passed three Foot clients, clip, reverse navigation, recipient, close, independent exit and configured 32-pixel movement in Rust and Lua | Both floating profiles passed overlap, focus, snap, unplug and handoff. Scrolling passed workspace transfer and clipping. |
| Same policy files and reload | `--input` includes `--reload`. Both use examples/floating-rust.lua and examples/floating.lua with their local modules. A setting edit retained live positions, invalid selection rolled back and editing the copied Lua code moved the third client 15 pixels. | Policy selection, settings, module changes, failed reload and recovery passed. No cross-host pixel identity assumed. |
| Pointer, drag and resize | `--input` passed grab interruption, overlap, clipped hit testing, exit while grabbed and 256 motions without policy calls | `--pointer` passed move, resize, mid-drag close and interrupted resize. |
| Failure containment | `--input` passed stop and manual recovery in both modes. IPC additionally passed 128 queued actions, 256 coalesced deltas, disconnection, timeout and recovery with survivors. | Handoff and native recovery passed. Embedded code shares the host process and cannot survive an abort. |
| xdg negotiation | `--xdg` passed all three policies, parent loss, menu grabs, reposition, remapping and superseded configure | `--xdg` passed hints, actual sizes, dialog focus and fullscreen. Nested client fullscreen and toolkit coverage remain open. |
| Clipboard | `--clipboard` passed replacement, 16 repeats, 512 KiB delayed read, concurrent resize, FD baseline and source exit | `--clipboard` passed the same payloads, repeated paste, resize during transfer and source exit. |
| Layer shell | `--panels` passed mapping, reservation, resize, keyboard modes, exit and crash for all policies | `--shell` passed exclusive zone and focus. |
| Lock | `--locking` passed black before content, shortcut suppression, normal unlock and black on locker exit. IPC also lost its worker while locked. | `--shell` passed lock, restart, reload and unlock. No proof of physical blanking. |
| Changing outputs | `--outputs` passed negative origin, integer scale, rotation, drag unplug, zero outputs, reconnect and locked hotplug. IPC also lost the last output mid-request. | `--outputs` passed rotation, scaling, fullscreen unplug, reconnect and zero-output launch. Both topologies are synthetic. |
| Settling | `--pacing` passed. Twelve pixel updates produced twelve swaps and no policy calls in each mode. Two-second idle and settled windows had zero redraws, swaps and CPU ticks. | See the separate three-terminal workload below. |

For fault reproduction run the indicated flag alone with the fixture build.
In IPC mode `--input` deliberately stalls and disconnects the private worker.
Queue exhaustion, EOF and timeout diagnostics are expected during those
steps. A surviving client must accept input after recovery. In `--locking`
the second locker dies and the host remains black until teardown. A
missing swaybg warning affects the parent wallpaper only.

During fixture development, running a separate wtype invocation per key
stalled a River paste loop at 112 of 120 expected bytes in one run. To
investigate, replace the persistent paste command in the private River
clipboard test with a wtype Ctrl+Shift+V invocation per paste. The current
test keeps the same keyboard and keymap throughout. The cause of the
intermittent loss with device churn remains unresolved.

## Controlled release comparison

The [measurement script](../scripts/compare-nested.py) ran on an AMD Ryzen
AI 9 HX 370, Omarchy Linux 7.3.6-17, Rust 1.97.1, River 0.5.2, Sway 1.12,
Mesa 26.3.1, Foot 1.28.0 and grim 1.5.0. One private 1280 × 720 headless
output used pixman. The nested host additionally used software EGL/GLES
inside Sway. Three fresh sessions per stack ran sequentially with a
rotating start order. All used default scrolling and three differently
colored Foot clients running sleep. No motion effects or user config.

After settling, each run recorded two seconds idle. Active work repeated
Super+H, H, L, L with Super on each key 18 times, then performed 18
back-and-forth 96-pixel moves during a Super+right-button resize. Each
observation was followed by 40 ms of rest. The harness checks the focused
border next to the intended terminal, the departing terminal disappearing
on a scroll, and the target shrinking and returning to its original width.
A missing result fails the run after two seconds. Counts include drag
setup and release, a 100 ms wait after button down and 200 ms to settle.

CPU sums user and system ticks at 100 Hz across River plus Wadi, or Sway
plus the host and any worker. One fully occupied core is 100%. Foot, test
devices, Python and grim are outside the totals, though capturing a frame
costs compositor work. Process PSS comes from smaps_rollup at each phase
end. Reading Sway's rollup failed with EACCES on this system. Its RSS
appears separately and includes shared pages. Do not add that RSS to PSS.
Full nested PSS requires the same command on a system exposing Sway's
rollup to the test process.

Wakes count returns from the nested host event loop, subtracting one
for the query. Timed waits count dispatches with a deadline, including
those interrupted by replies. Neither counts kernel wakeups across the
stack. Those were unavailable, as were River and parent redraw counters
and missed frames for all stacks. A redraw without a swap is not evidence
of a missed frame. CPU figures give no energy measurement.

### Resource results

Each entry gives the median and the minimum–maximum across three runs.
All nine two-second idle samples measured zero CPU ticks. Both nested
modes also recorded zero idle wakes, timed waits, redraws and swaps.

| Stack | Active seconds | Active CPU % | Idle PSS MiB | End PSS MiB | Excluded Sway RSS MiB, both phases |
|---|---|---|---|---|---|
| River + Wadi | 7.82 (7.75–7.86) | 8.82 (8.52–9.54) | 14.10 (14.03–14.25) | 15.63 (15.57–15.80) | — |
| Embedded | 10.94 (10.51–11.17) | 139.56 (126.59–142.86) | 96.45 (94.60–96.59) | 99.70 (98.55–100.23) | 32.10 (32.07–32.25) |
| IPC | 10.91 (10.33–10.97) | 140.04 (124.35–141.41) | 96.42 (96.22–97.18) | 100.20 (99.99–100.97) | 32.12 (32.11–32.23) |

| Active host | Wakes | Timed waits | Redraws | Swaps |
|---|---|---|---|---|
| Embedded | 874 (873–876) | 0 (0–0) | 238 (238–241) | 236 (236–239) |
| IPC | 1125 (1123–1132) | 254 (254–256) | 238 (238–240) | 236 (236–238) |

### Input to observed pixels

Python's monotonic clock starts immediately before the virtual keyboard
or pointer command on River, or the fixture pipe write on nested. It ends
after reading the first matching grim screenshot of River or the **Sway
parent**. This includes transport, virtual device round trips on River,
capture process startup, copying and polling. It gives no exact timestamp
for nested submission, parent presentation or physical scanout. Each latency row
pools 108 samples across the three sessions. Percentiles use nearest rank.
The p99 is the second slowest sample and is sensitive to scheduling.

| Stack | Action | Median ms | p95 ms | p99 ms | Range ms |
|---|---|---:|---:|---:|---:|
| River + Wadi | Focus | 29.69 | 33.10 | 33.90 | 25.68–37.85 |
| River + Wadi | Scroll | 29.44 | 32.39 | 33.41 | 25.22–34.42 |
| River + Wadi | Resize | 28.27 | 31.72 | 32.94 | 13.98–33.50 |
| Embedded | Focus | 54.14 | 81.74 | 85.01 | 42.83–85.06 |
| Embedded | Scroll | 55.56 | 82.00 | 85.58 | 42.12–86.09 |
| Embedded | Resize | 64.93 | 88.83 | 100.30 | 28.89–109.90 |
| IPC | Focus | 55.33 | 79.87 | 95.06 | 39.50–95.26 |
| IPC | Scroll | 55.23 | 81.40 | 94.30 | 43.31–95.15 |
| IPC | Resize | 63.99 | 75.77 | 81.69 | 24.06–89.16 |

The nested stacks consumed much more active CPU and memory, and took
longer to show changes in captures. Both pay for a second compositor and
software GLES. This experiment cannot assign that difference to the WM
engine. IPC had more event loop returns with similar swap totals. Three
runs with overlapping CPU ranges give little basis for choosing between
modes on speed alone.

## Before reconsidering hardware

- Establish trustworthy presentation feedback and verify lock blanking
  across every head, including a locker creating and retiring multiple
  covers. Repeat `--locking` and `--outputs` as regression checks.
- Profile active redraws and collect presentation timestamps, frame
  deadlines and scheduler wakeups with suitable instrumentation. Repeat
  the comparison and extend the idle and client churn trials. The current
  fixtures cannot establish missed frames or long-session reliability.
- Review the remaining [nested protocol limits](nested.md), including
  shared-memory clients, fullscreen and integer-scale virtual heads.
  Keep physical output, session recovery and input testing for a separately
  authorized experiment. No installed session or default changed here.
