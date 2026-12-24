# H04 · Guest pause and resume

**Guest lifecycle verified on 24 December 2026. Physical suspend remains open.**
The [H03 guest](virtual-outputs.md) kept its DRM file and controller
assignments across explicit seat pauses. QEMU also stopped and continued
the virtual CPUs. Neither operation exercised guest sleep, host sleep,
display power management, DRM revocation or a driver reset. The direct
host keeps locking unavailable. Its last image can remain visible while
paused. Use only disposable test content.

## Reproduce

Use the [H03 prerequisites and temporary QEMU modules](virtual-outputs.md#repeat-the-test).
The same offline Arch image works. Run from the repository root.

```sh
set -eu
cargo build --release --locked
cargo build --release --locked --example test-xdg
cargo test --locked --features direct-input --bin wadi-nested
cargo build --release --locked --features direct-input --bin wadi-nested
python3 -B scripts/lab/test_lab.py
logs=$(mktemp -d)
timeout -k 10s 155s python3 -B scripts/lab/run.py --resume \
    "$HOME/.cache/wadi-lab/arch-7.3.6-h02" "$logs/results"
grep '^SAMPLE ' "$logs"/results/*/serial.log
```

Compare `paused.ppm` with `resume-0.ppm` in each boot directory. The
right client changes from blue to purple. A static screenshot could
otherwise pass even if the host never submitted another frame. The
[probe](../scripts/lab/heads.py) checks selected pixels, the active
border and exactly one frame callback after reactivation. Snapshots
repeat earlier log lines. Read the last snapshot for event counts.

## Lifecycle and failure boundaries

The [adapter](../src/direct/lab.rs) drops the libinput source, clears
focus, deferred keys, pressed state, grabs and hit-test geometry, and
stops drawing. The host still services clients, worker deadlines and
readable DRM events. It defers topology changes until a fresh connector
scan before reactivating input. An unchanged output keeps its identity.
The host opens a fresh input context and repaints each surviving head.

The [output loop](../src/direct/heads.rs) returns outstanding callbacks
to their live surfaces in request order. The old flip continues to reserve
its controller. Its event can only drain that reservation. The next
submission waits for it, even when the connector survives. A missing
completion fails the session after a fresh three-second active deadline.
There is no periodic redraw or connector poll while paused. The worker's
two-second IPC deadline remains independent of the flip deadline.

This assumes the same uninterrupted DRM event stream and at most one
flip outstanding per controller. A new file or a reset that can lose or
duplicate completions requires [separate proof](decisions/0005-backend-presentation.md).
Automatic IPC recovery rebuilds default scrolling from live clients and
can lose private workspace history. It runs once.

## Two cold boots

QEMU 11.1.3 with KVM, Arch 7.3.6-arch1-2, two virtio-gpu scanouts,
Pixman and the virtual keyboard and tablet from H02. The final IPC
run took 19.52 s and embedded took 16.05 s including boot and cleanup.
These times include deliberate waits and serial logging.

- Each boot paused mid-resize on the rotated head, disconnected the
  last output and released the button and modifier while inactive.
  Three clients survived without placement or focus. A fourth mapped
  while parked. Reconnection restored focus to client 4.
- A second pause removed another head. In IPC mode the worker was
  stopped with a focus request outstanding. The obsolete reply did
  not restore the removed head. Both modes placed two of four clients
  and retained focus on client 4.
- IPC had one additional pause during which the worker was killed.
  Native recovery kept four clients, placed all four on the remaining
  workspace and delivered the next key pair only to client 4.
- Each boot then ran three more seat pauses, each with a QMP stop,
  paused-state check, continue and running-state check. That makes six
  seat cycles for IPC and five for embedded. The first repeated cycle
  held flip dispatch for over 3.2 s while the guest was running and
  requested the purple repaint while inactive. The old flip drained
  after resume. Inactive taps reached no client. Every active tap
  reached only client 4 with a fresh keyboard focus.
- Both boots passed teardown, H00 pixel checks and base integrity.
  Neither needed manual recovery. H01, H02 and H03 each passed two
  additional regression boots.

## Resource samples

The guest sampled PID, open descriptors, cumulative user plus system
CPU ticks and resident pages from procfs before the three repeated
cycles and twice afterward, 600 ms apart. The IPC baseline follows
the intentional replacement. Only host and worker are sampled.

| Process | FDs before → after | Resident pages before → after | Final two CPU samples |
|---|---|---|---|
| IPC host | 39 → 39 | 3325 → 3341 | 14 → 14 |
| Replacement worker | 4 → 4 | 1968 → 1968 | 0 → 0 |
| Embedded host | 35 → 35 | 3310 → 3337 | 12 → 12 |

The first color-change run grew from 41 to 42 host descriptors. The
test client created a new SHM pool for every paint and ignored buffer
release. Destroying each spent buffer on release removed that drift
without relaxing the comparison. The short idle window cannot exclude
sub-tick work or establish long-term memory stability.

## Recovery and rollback

On failure, interrupt the bounded runner, keep the serial and QEMU logs
and retry with a fresh result directory. The runner reaps the private
VM and bus and discards the overlay. No session or power configuration
changes are needed. Unset QEMU_MODULE_DIR if set for this test and
rebuild the ordinary nested binary after fixture runs. The default
River binary excludes the lab. Physical testing still requires the
[dedicated machine and independent recovery procedure](hardware-readiness.md).

## Private lock check

Build the fixture and run the [nested lock probe](nested.md#private-session-lock)
in each mode. The activation commands here go to the private Wadi fixture
inside headless Sway. No guest DRM or physical display participates.

```sh
set -eu
cargo build --release --locked --examples
cargo build --release --locked --features nested-fixture --bin wadi-nested
for mode in ipc embedded; do
    timeout 90s python3 -B scripts/nested.py --mode "$mode" --locking
done
cargo build --release --locked --features nested --bin wadi-nested
```

With the purple cover visible, the test deactivates the seat, sends a
key and checks that the locker received nothing and the cover remained
opaque. After reactivation the locker receives the key. The normal
application receives neither that key nor a click until unlock. This
checks input isolation and sampled parent pixels. Direct lock protection
through a driver reset remains unverified.

## Regression review

Formatting, warning-denied Clippy and rustdoc, workspace tests and
release builds passed for default, direct-input, nested and nested-fixture.
The all-feature check, release examples, both example configuration
checks, nine workload tests, thirteen offline lab tests and shell syntax
checks passed. The H01 direct binary also built in release mode.

The headless River suite passed with outputs, keyboard, pointer, shell
and xdg enabled. The nested suites passed locking, covers, outputs,
xdg, input and ordinary lock-unavailable checks in both modes. The first
sandboxed Sway launch could not open its private socket. The isolated
headless rerun succeeded outside the sandbox with a missing swaybg
warning. No personal Wayland socket or display was used.
