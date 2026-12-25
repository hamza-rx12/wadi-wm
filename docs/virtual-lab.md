# H00 · Disposable Arch display lab

**Verified on 24 December 2026.** Two cold boots passed on this
x86-64 KVM host. The lab tests deployment, virtual display pixels,
independent control and rollback. Wadi ran its version command inside
the guest. The guest graphics probe drew the pattern. The later
[H01 probe](direct-output.md) adds Wadi-driven virtual KMS. The
[H02 probe](virtual-input.md) adds guest keyboard and tablet tests.
[C04](gpu-output.md) adds an optional 3D GPU and needs a newly built base.

## Repeat the test

From the Wadi checkout, use a host shell with access to `/dev/kvm`.
The sandbox may hide this device. The host returned KVM API version 12.
QEMU 11.1.3, qemu-img and Arch's virtio-gpu and virtio-gpu-pci modules
were installed. The test needs a C compiler with EGL and GLES2 headers,
Python 3.11 or newer, e2fsprogs and a locked Rust release build. It does
not need libvirt, a graphical QEMU window or a host network service.

```sh
set -eu
cargo build --release --locked
python3 -B scripts/lab/test_lab.py
base="$HOME/.cache/wadi-lab/arch-7.3.6-h00"
logs=$(mktemp -d)
timeout -k 15s 180s python3 -B scripts/lab/run.py "$base" "$logs/results"
grep -a 'LAB ' "$logs/results/"*/serial.log
```

Use a new results path each time. Both launches write their own
`serial.log`, `qemu.log`, `pattern.ppm` and `blank.ppm`. On failure
inspect those files and the runner's exit status. For a normal exit,
QMP quits the private guest and the runner waits for QEMU. On errors
the runner kills and reaps only its own child. Temporary sockets,
artifact disk and overlay share a private directory in /tmp. A forced
external kill of the entire runner can bypass cleanup.

## Build a fresh base

The [builder](../scripts/lab/build.py) creates a minimal Arch test
appliance with systemd PID 1 and one dedicated serial service. It has
no full login environment, package manager, personal configuration,
River, Foot or configured logind session. Add guest components as later
tests require them. This profile boots the stock Arch kernel directly.
It requires built-in virtio PCI, virtio block and ext4 support.

```sh
python3 -B scripts/lab/build.py "$HOME/.cache/wadi-lab/arch-7.3.6-h00"
```

Use an absent destination outside Git. For a second build choose a
different directory. No root, host mounts or downloads are required.
The recipe pins `7.3.6-arch1-2` and uses installed Arch files from
`/usr` with their shared libraries. It trusts local pacman metadata
and checks each selected source against the installed package's mtree
SHA-256. Missing or mismatched files stop the build. The manifest
records package versions and kernel and disk digests. Retain the
working cache when the host kernel updates. Revalidate a new kernel's
drivers and boot requirements before changing the pin. Filesystem
UUIDs and build times can vary across fresh builds.

## Isolation and control

[QEMU direct boot](https://www.qemu.org/docs/master/system/linuxboot.html)
uses four vCPUs, 4 GiB RAM, no NIC and a single 800×600
[2D virtio GPU](https://www.qemu.org/docs/master/system/devices/virtio/virtio-gpu.html).
There is no device passthrough, shared home, inherited graphical
session or public control listener. The [runner](../scripts/lab/run.py)
binds private serial and [QMP](https://www.qemu.org/docs/master/interop/qemu-qmp-ref.html)
Unix sockets before resuming the guest. A new [qcow2 overlay](https://www.qemu.org/docs/master/system/images.html)
backs each run with the same read-only 24 GiB virtual base. The base
occupied about 297 MiB plus a 17 MiB kernel in this build.

The guest receives only the Wadi release binary, a compiled
[pattern probe](../scripts/lab/pattern.c) and checksums on a separate
32 MiB read-only disk. It verifies both artifacts and the runner checks
the Wadi digest and version. The probe uses Mesa GLES offscreen and
copies pixels to guest fbdev. It assumes a tightly packed 32-bit
framebuffer. The [service](../scripts/lab/guest.sh) accepts only fixed
test commands. Never execute the guest script or probe on the host.

## Evidence and limits

Both final launches used Arch Linux 7.3.6, systemd 262.2, Mesa 26.3.1
and llvmpipe (LLVM 23.1.5). The individual runs took 3.81 and 3.65 s
including artifact preparation and cleanup, excluding base verification.

- Guest modetest reported virtio_gpu and connected Virtual-1. QMP
  captured 480,000 matching pixels per frame, red left and blue right,
  then entirely black. This tests the guest display path only.
- The guest detached its own virtual GPU. With card0 and fb0 gone,
  serial control terminated a disposable sleep process and confirmed
  its exit. QMP paused the VM, confirmed paused state and quit while
  guest execution was stopped.
- The first run wrote a persistent marker on its overlay. The next
  boot found no marker. Both verified the same pristine base before
  boot and the final digest matched after exit. QEMU exited cleanly
  and each scratch directory disappeared.
- An early build omitted systemd-executor and froze during startup.
  Including the verified helper fixed both boots. The guest kernel
  reported disabling RDSEED32. The lab makes no CPU feature or
  hardware reliability claim. Offline tests cover changed images,
  failed probe cleanup, serial failure and asynchronous QMP events.

An H02 regression run found an intermittent 8×16 black rectangle
at the framebuffer origin in the H00 pattern. Its dimensions and
position suggest a console cursor. The runner now passes
[`vt.global_cursor_default=0`](https://docs.kernel.org/admin-guide/kernel-parameters.html)
to the guest kernel only. Six subsequent H00 boots and two H01 boots
passed the unchanged full-image comparisons.

Virtual completion cannot certify physical scanout, lock safety, power or device recovery. The
[physical prerequisites](hardware-readiness.md) still apply.
