# H03 · Virtual connector removal and recovery

**Guest verified on 24 December 2026. Physical acceptance remains open.**
QEMU 11.1.3 exposed two independent virtio_gpu scanouts. The guest
received DRM hotplug events when either disappeared, including removal
of the last connected output. No personal display, login session or
persistent output profile was involved.

## Repeat the test

Use the [H02 image and prerequisites](virtual-input.md#reproduce).
The image is unchanged. The host needs dbus-daemon, busctl and QEMU's
D-Bus display backend. Check `qemu-system-x86_64 -display help`.
On this Arch machine the only installed backend was `none`. The
following optional setup supplied the matching D-Bus module and its
OpenGL module dependency in a temporary directory. Rendering stays
on Pixman with QEMU GL disabled.

```bash
set -eu
modules=$(mktemp -d)
for ui in dbus opengl; do
    read -r url hash < <(pacman -Sp --print-format '%l %h' "qemu-ui-$ui")
    curl --fail -sSL "$url" -o "$modules/$ui.pkg"
    echo "$hash  $modules/$ui.pkg" | sha256sum -c -
    bsdtar -C "$modules" -xf "$modules/$ui.pkg" "usr/lib/qemu/ui-$ui.so"
done
export QEMU_MODULE_DIR="$modules/usr/lib/qemu"
qemu-system-x86_64 -display help
```

Use the same package version as qemu-common. Stop if the checksum
fails or `dbus` is unavailable. The temporary modules are needed only
by the test runner. Use a fresh result directory for each run.

```sh
set -eu
cargo build --release --locked
cargo build --release --locked --example test-xdg
cargo test --locked --features direct-input --bin wadi-nested
cargo build --release --locked --features direct-input --bin wadi-nested
python3 -B scripts/lab/test_lab.py
logs=$(mktemp -d)
timeout -k 10s 155s python3 -B scripts/lab/run.py --outputs \
    "$HOME/.cache/wadi-lab/arch-7.3.6-h02" "$logs/results"
```

Boot 1 uses IPC and boot 2 uses the embedded policy. Each launches its
own temporary D-Bus daemon. The [harness](../scripts/lab/heads.py)
addresses only that bus and the guest's private QMP socket.
[SetUIInfo](https://www.qemu.org/docs/master/interop/dbus-display.html)
sets the dimensions on the selected console.
[QEMU virtio-gpu](https://github.com/qemu/qemu/blob/master/hw/display/virtio-gpu-base.c)
uses zero dimensions to disconnect the scanout and notifies the guest.
The preflight confirmed connected and disconnected states via guest
sysfs. No host device passes through to the guest.

## Guest evidence

Arch 7.3.6-arch1-2, x86-64 KVM, one virtio-gpu-pci device with
`max_outputs=2`, atomic KMS, linear XRGB8888 and Smithay 0.7.1 Pixman.
The mode rates below are nominal. The mixed scales and rotation are
explicit lab choices. They do not measure monitor density.

| Port | Connector / encoder / CRTC | Raw mode | Scale / rotation | Logical area |
|---|---|---|---|---|
| Virtual-1 | 41 / 42 / 40 | 800×600 at 75 Hz | 1× / normal | 800×600 at (−800, 0) |
| Virtual-2 | 49 / 50 / 48 | 800×600 at 75 Hz | 2× / 90° | 300×400 at (0, 0) |

Both boots passed the following checks.

- Three SHM clients mapped on the first output. Super+Shift+O moved
  the focused client to the newly connected head. QMP captures on
  each head checked client fill, exposed background, border width and
  clipping. The rotated, scaled output has a 600×800 oriented viewport.
- The focused client requested fullscreen on its current output.
  The test checked blue coverage across the scanout, allowing Pixman's
  filtered outside texels. Initial trials exposed that ordinary nested
  mode does not support this request. The guest path keeps the policy
  slot separate, suppresses other windows on that head and leaves
  fullscreen on focus or output loss. It rejects expansion with panels.
  Repeating the same request still produced a fresh 300×400 configure.
- The harness held DRM event dispatch before removal of the fullscreen
  head. The host recorded an outstanding submission at removal and
  drained the late completion after dispatch resumed. This delays
  processing in software. It does not simulate a stalled GPU.
- With only Virtual-2 connected, the pointer entered the client near
  (61, 115) logical pixels. An early test aimed outside the clipped
  client. The corrected test checks the coordinates and requires an
  active resize grab before disconnecting the last output.
- At zero outputs the three windows had no placement, keyboard focus
  or grab. A fourth client configured and mapped while parked.
  Reconnection restored focus to client 4. All four IDs occurred once
  in the inventory and policy targets. Two were placed on the visible
  workspace and two remained hidden. The final image confirmed the
  visible pair and their focus borders.
- In IPC mode the harness stopped the private worker during an output
  focus request, disconnected the target and verified the transaction
  was still outstanding. After continuation the old reply could not
  restore that target or steal focus. Embedded decisions are synchronous.
- Both boots closed all four clients, released the host socket, passed
  the H00 pattern and blank checks and preserved the base image.
  Serial snapshots are cumulative. The seven H03 PPM files per boot
  use selected pixel checks and coverage counts, not exact whole-image
  comparison for every transition.

## Design and limits

The [card](../src/direct/kms.rs) requires the existing guest guards and
a dedicated encoder and CRTC per connected port. A disconnected port
has no current encoder, so discovery checks possible routing instead.
The [output loop](../src/direct/heads.rs) listens to kernel DRM events
through udev. It shares the [nested output lifecycle](nested.md#virtual-outputs)
and maps tablet and render positions through the same projections.

Each head owns two buffers, at most one outstanding flip and its own
deadline. A busy head retains its last submitted hit-test geometry.
Removal cancels grabs and removes membership and stale placements.
Unfinished callbacks return to their live surface for a future frame.
A retired controller cannot be reused until its old flip drains.
The three-second timeout fails the lab if completion is lost. Idle
operation has no periodic connector poll. A dirty scene may still
redraw both heads. No efficiency or independent refresh measurement
was attempted.

The optional udev 0.9.3 binding keeps notification handling in the
blocking event loop without project-local FFI. It adds io-lifetimes
1.0.11 and libudev-sys 0.1.4 on Linux, plus ten target-specific lock
entries. All three Linux packages offer MIT terms. The RustSec database
review found no entries for those names. A timed poll would introduce
idle work. The default River build excludes this dependency.

Direct session locking remains unavailable. Only the isolated nested
fixture exercises lock hotplug. Physical disconnect, real mixed DPI,
different refresh rates, multi-GPU routing and device resets still need
[separate hardware authorization and recovery](hardware-readiness.md).
To roll back, omit the lab feature and unset QEMU_MODULE_DIR in the
test shell. The runner reaps its private guest and bus on failure.

## Regression review

The locked default, direct, direct-input, nested and nested-fixture
builds passed formatting, Clippy with warnings denied, tests, rustdoc
and release builds. The combined feature check, examples, four
configurations, nine workload tests, eleven offline lab tests and shell
syntax checks passed. Release-only benchmarks stayed ignored.

The original H00, H01 and H02 profiles each passed two boots. The
isolated River suite passed with a temporary checksum-verified
wlr-randr. Both nested modes passed xdg, input, outputs, covers,
private locking, pacing, damage, clipboard, panels, reload and ordinary
lock-unavailable checks. Sway warned about missing swaybg. The
[virtual output matrix](nested.md#virtual-outputs) also covered the
floating policies. The direct guest used native scrolling throughout.
