# H02 · Keyboard, pointer and activation in the Arch guest

**Virtual checks passed on 24 December 2026. Physical input and session
switching remain unverified.** This lab uses a virtual keyboard and an
absolute pointing device. It does not open a host input device or change
a login session. River remains the default. See [H03](virtual-outputs.md)
for the two-head profile using this image.

## Reproduce

Follow the [H00 prerequisites](virtual-lab.md#repeat-the-test) and
[H01 graphics setup](direct-output.md#reproduce). This profile also
needs the installed Arch libinput, udev, XKB data and virtio_input
module for the pinned kernel. Build a new image once. Previous images
still run their original probes.

```sh
set -eu
base="$HOME/.cache/wadi-lab/arch-7.3.6-h02"
# Skip the next line if the H02 base already exists.
python3 -B scripts/lab/build.py "$base"
cargo build --locked --release
cargo build --locked --release --example test-xdg
cargo build --locked --release --features direct-input --bin wadi-nested
cargo test --locked --features direct-input --bin wadi-nested
python3 -B scripts/lab/test_lab.py
logs=$(mktemp -d)
timeout -k 10s 160s python3 -B scripts/lab/run.py --input "$base" "$logs/results"
```

Build the feature immediately before the test. Ordinary nested builds
use the same executable name. Only the guest service passes
`--virtual-input`. The runner sends fixed test events through its own
[QMP socket](https://www.qemu.org/docs/master/interop/qemu-qmp-ref.html).
The three test clients report focus, key and button transitions,
modifier presence and geometry. They omit key values. Snapshots in
`serial.log` are cumulative. Each boot also saves `apps.ppm` for
inspection. The H00 framebuffer comparisons run after host exit.

## Results

Both cold boots used Arch 7.3.6-arch1-2, libinput 1.32.0, XKB data 2.49,
QEMU/KVM, one 800×600 virtio GPU and Pixman. The guest used the default
scrolling IPC worker. Each boot passed the following sequence.

| Exercise | Evidence |
|---|---|
| Three native clients | The third received a key pair. An absolute motion and left click selected the second. Super+H later selected the first. Each probe checked all three recipients. |
| Interrupt resize | Super+right drag changed the second client's requested width from 381 to 491. Deactivation cleared keyboard focus and ended the resizing state. The fixed-size client kept its own buffer size. |
| Release while inactive | The guest released the held modifier and button, typed, moved and clicked. No client received the tested input over 500 ms. Fresh focus carried zero held keys and no depressed modifiers. The next tap delivered exactly one press and release. |
| Repeat | All clients received 25 Hz and 400 ms delay. The probe checks for duplicate delivery and stale state. It does not implement toolkit text repeat. |
| Reload | Super+Shift+R reloaded defaults and the first client still received input. |
| Device loss | Unbinding the guest keyboard and tablet drivers separately suspended the seat. Each rebind plus explicit resume restored clean focus and delivery. This exercises driver removal on virtual devices. |
| Worker loss | Terminating the private IPC worker produced a management failure. Automatic recovery retained the three clients and delivered input to the third. |
| Lock and exit | Each client rejected any advertised session-lock global. All clients exited before the host. The socket directory disappeared and both overlays were discarded. |

During development a host-first exit broke client pipes. The service now
waits for each client before requesting exit. An initial focus check
also treated Super held during ordinary navigation as stale. The probe
requires an empty key array specifically on reactivation. A normal
keyboard focus transfer can carry held keys under
[wl_keyboard.enter](https://wayland.app/protocols/wayland#wl_keyboard).

## Ownership and limits

The [guest adapter](../src/direct/lab.rs) shares the [H01 KMS
guard](../src/direct/kms.rs). It accepts exactly one QEMU Virtio
Keyboard and one QEMU Virtio Tablet bound to virtio_input. The
[libinput path context](https://wayland.freedesktop.org/libinput/doc/latest/api/group__base.html)
opens only those paths. A calloop source translates events into the same
Smithay seat, keyboard filtering, pointer grabs and typed policy actions
used by Winit. No input stream crosses the worker boundary.

The serial service supplies test activation. Losing either device or
pausing clears focus, deferred input, keys and grabs. The host drops
the input source and its descriptors. An explicit resume rediscovers
both devices and creates a fresh context. Duplicate presses and releases
without a matching press are ignored. The guest retains its dedicated
DRM device through an input pause. [H04](virtual-resume.md) also stops
submissions and rescans outputs before reactivation. A real session provider must
handle device revocation, VT changes and reacquisition.

The [shared scene](../src/nested/render.rs) preserves placement,
clipping and panel order. Winit keeps its damage history. Since
[C02](cursor.md#drawing-cost) the guest repaints only what each buffer
missed. It retires submitted surface-tree callbacks on the matching flip. This is a correctness test with no latency or power claim.
Lock confirmation remains [unavailable](decisions/0005-backend-presentation.md).

Smithay 0.7.1's optional backend_libinput adds MIT-licensed input 0.9.1
and input-sys 1.19.0, using the installed libinput library. This reuses
Smithay event translation and avoids custom evdev processing. A RustSec
database check found no entries under those two crate names. System
library maintenance remains separate. The [Pixman dependency
caveat](direct-output.md#dependency-review) still applies.

For rollback omit the feature and rebuild the ordinary nested host or
use the default River build. On test failure the runner reaps its own
QEMU child independently of the worker and graphics. No physical retry
command exists. Physical comparison with three clients, hardware device
loss and real session switching require a session provider and the
[authorized target and recovery rehearsal](hardware-readiness.md#before-touching-a-display).

## Regression review

Both nested modes passed xdg, input, outputs, covers, private locking,
pacing, damage, clipboard, panels and reload. The input suite used three
Foot clients for focus, resize, close and recovery. Its separate pointer
check covered 256 motions, grab ownership and focus interruption. The
guest used three SHM clients and interrupted a resize by closing the
seat. These exercise related behavior with different clients. Neither
provides a physical comparison. Both ordinary nested modes withheld
locking. The headless Sway background helper was absent.

The full headless River run passed using a temporary checksum-verified
wlr-randr. The default, direct, direct-input, nested and nested-fixture
builds passed locked checks, tests, rustdoc and release builds. Release
benchmarks stayed ignored. The combined feature check, four example
configs, nine workload tests, nine offline lab tests and shell syntax
checks passed. See the [H00 cursor regression](virtual-lab.md) for the
earlier pixel failure and reruns.
