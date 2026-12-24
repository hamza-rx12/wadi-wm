# H01 · One virtual DRM/KMS output

**Guest verified on 24 December 2026. Physical output unverified.** The
optional `wadi-direct` host displayed a native Wayland client on the
[Arch lab's](virtual-lab.md) dedicated virtual GPU. River remains the
default. This experiment has no physical launch path, input, lock
protocol, shell process or policy worker. It only accepts one test
toplevel at the origin. Use harmless content. The later
[H02 experiment](virtual-input.md) shares its KMS code with the
multi-client host. [H03](virtual-outputs.md) added connector discovery
for newly connected heads without a current encoder.

## Reproduce

Use the [H00 prerequisites and image recipe](virtual-lab.md#build-a-fresh-base)
with Pixman development files on the build host. Build a **new** base
once for the updated serial service and mkfifo. The original H00 image
still works with the ordinary probe. No package installation inside the
guest is needed.

```sh
set -eu
base="$HOME/.cache/wadi-lab/arch-7.3.6-h01"
# Skip this line if this H01 base already exists.
python3 -B scripts/lab/build.py "$base"
cargo build --release --locked
cargo build --release --locked --features direct --bin wadi-direct
cargo build --release --locked --example test-xdg
cargo test --locked --features direct --bin wadi-direct
python3 -B scripts/lab/test_lab.py
logs=$(mktemp -d)
timeout -k 15s 200s python3 -B scripts/lab/run.py --direct "$base" "$logs/results"
grep -aE 'direct virtio|ResourceBusy|flip callbacks|LAB RELEASED' "$logs/results/"*/serial.log
```

The runner uses private serial and QMP sockets, no network or device
passthrough, a read-only checksummed payload and one overlay per boot.
The privileged service runs only in the disposable guest. It starts
`wadi-direct --virtual-lab` there. Do not launch the binary on the host.

## Observations

Two cold boots of Arch 7.3.6-arch1-2 under x86-64 QEMU 11.1.3 with KVM
each ran the host twice. The guest reported one connected Virtual-1 on
virtio_gpu, connector 41, encoder 42 and CRTC 40. The backend selected
the advertised preferred 800×600 mode (nominal 75 Hz) from 26 modes.
There was no live mode change or physical timing measurement.

Each launch rejected a second host with EBUSY while the first retained
control. The first host used **Pixman** and linear XRGB8888 buffers.
The separate H00 EGL probe used llvmpipe (LLVM 23.1.5, 256 bits) after
both hosts exited. Each QMP capture below matched the complete 800×600
RGB image, including black outside the 320×240 client.

| Operation | Pixels | Frame callbacks on completion |
|---|---|---|
| Initial commit | No capture | 0 |
| Configure and map | Blue #2266aa | 1 |
| Repaint | Purple #8844dd | 1 |
| Unmap | All black | 0 |
| Fresh configure and remap | Purple #8844dd | 1 |
| Close client | All black | 0 |

All four runs followed this order. The client exited before the test
host. Its exit left the host running. The service checked host exit and
socket directory removal, then relaunched on the same device. Both
boots also passed the pattern, blanking, display removal, serial
recovery and QMP exit checks. The base digest stayed unchanged.

During development the PCI driver link reported virtio-pci while the DRM
driver reported virtio_gpu. The guard now checks each at its own layer.
A second launch once read a stale log. Each launch now has fresh logs
and a serial handshake. The runner rejects old H00 services early.

## Ownership and failure boundaries

- [Acquisition](../src/direct/kms.rs) checks the lab kernel marker,
  QEMU vendor and virtio PCI binding before opening guest card0. It
  checks the DRM driver and requires master ownership, one connected
  connector with a dedicated compatible controller and atomic KMS. These checks
  prevent accidental use. Isolation comes from the VM. The single
  service owns the device for its lifetime. There is no VT switching
  or seat broker. A real session needs a provider such as libseat with
  pause, resume and revocation handling.
- The [host](../src/direct/main.rs) blocks in poll when idle. It clears
  and redraws the full back buffer, waits for rendering and submits one
  primary plane. Two dumb buffers alternate with one flip outstanding.
  Only callbacks captured at submission retire with the selected
  controller's flip. Duplicate, wrong-controller and unsolicited flips
  fail the run. A pending flip has a three-second deadline.
  [DRM events](https://docs.kernel.org/gpu/drm-uapi.html) and sampled
  pixels cannot prove continuous coverage, identity across resets or
  [safe lock confirmation](decisions/0005-backend-presentation.md).
- The [minimal frontend](../src/direct/shell.rs) uses SHM and xdg-shell.
  Both Smithay hosts [reset role state](../src/xdg.rs) after unmap so
  remapping requires a new initial configure. See the
  [xdg_toplevel lifecycle](https://wayland.app/protocols/xdg-shell#xdg_toplevel).
- The guest service sends `q` on a dedicated pipe. EOF also requests
  exit. The host drains a pending flip, drops the surface and buffers
  and releases the device through Smithay. Restoration is best effort.
  On failure the runner can terminate its own QEMU process independently
  of guest graphics. Discard the overlay and retry from the base.
  Omit `--direct` for H00 or build normally for River. Neither stopping
  the River manager nor closing a client requests session shutdown.

## Dependency review

Smithay 0.7.1 uses wayland_frontend with backend_drm and renderer_pixman
for this feature. Winit and desktop stay with the nested host. Pixman
avoids a guest EGL/GBM rendering stack for this small test at the cost of
CPU composition and full-frame writes. No performance or power conclusion
follows. The eight new locked packages are drm, drm-ffi, drm-sys,
linux-raw-sys, bytemuck_derive, pixman, pixman-sys and paste. Each offers
MIT terms. A RustSec database check of those names found one notice,
[unmaintained paste](https://rustsec.org/advisories/RUSTSEC-2024-0436.html),
a build-time macro dependency of pixman 0.2.1. Recheck the bindings
and system Pixman before expanding use. The default build excludes them.

**Physical acceptance remains open.** No physical connector, input,
device loss during presentation, suspend or recovery was tested.
Follow the [preflight and emergency return procedure](hardware-readiness.md#before-touching-a-display)
before any separately authorized live work. Never adapt the guest's
privileged service into a login session.

## Regression checks

The locked default, nested, nested-fixture and direct builds passed
formatting, Clippy with warnings denied, tests, rustdoc and release
builds. Release-only benchmark tests stayed ignored. All features also
compiled together. Examples, four sample configurations, the workload
tests, six offline lab tests and both shell syntax checks passed.

The original H00 image still passed two boots. The full isolated
River suite passed after extracting checksum-verified wlr-randr 0.5.0
into temporary storage for the missing command. Both IPC and embedded
nested fixtures passed xdg, input, outputs, covers, locking, pacing,
damage, clipboard, panels and reload. Both ordinary nested modes
withheld locking. The headless Sway parent warned about missing swaybg.
No wallpaper was required by the tests.
