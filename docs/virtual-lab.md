# H00 · Virtual lab plan

**Inspection only, 24 December 2026.** No VM, guest image or host
configuration was created. The proposed lab gives Wadi a Linux guest
with its own virtual display controller. The host desktop continues
running. [Physical trials](hardware-readiness.md) remain separately gated.

## Host findings

- Omarchy x86-64, Ryzen AI 9 HX 370, AMD-V, 24 logical CPUs.
  Both KVM modules were loaded. The host account had read/write access
  to `/dev/kvm` and a read-only `KVM_GET_API_VERSION` query returned 12.
  The Codex sandbox hid the device nodes. Check on the host before
  diagnosing a permissions problem.
- Approximately 21 GiB available of 30 GiB RAM and 504 GiB free on the
  workspace filesystem at inspection. Proposed starting budget is four
  vCPUs, 4 GiB guest RAM and a 24 GiB sparse virtual disk. Keep the base
  and overlays on disk outside the repository and monitor actual growth.
- The Radeon render node was accessible. No guest acceleration was
  tested. Start with the [2D virtio GPU](https://www.qemu.org/docs/master/system/devices/virtio/virtio-gpu.html)
  and software rendering. Later evaluate VirGL with headless EGL if the
  guest needs acceleration. Never pass through the physical GPU.
- The installed QEMU user-mode emulator cannot boot a guest OS.
  The system emulator, image tool and virtual display modules were
  absent. The Omarchy repository metadata resolved the following set
  in a print-only transaction. Recheck installed capabilities after setup.

```sh
omarchy pkg add qemu-system-x86 qemu-img qemu-hw-display-virtio-gpu qemu-hw-display-virtio-gpu-pci
```

The existing `socat` and `timeout` utilities can support private control
and deadlines. Direct QEMU invocation avoids a libvirt service or GUI
requirement. No KVM group or device permission changes are indicated.

## Proposed verification sequence

1. Check the installed QEMU version, KVM accelerator and
   `virtio-gpu-pci` device. Pin and verify a Linux guest with virtio
   DRM, a serial console and software rendering support. Record the
   image identity, kernel and build requirements.
2. Boot a disposable [qcow2 overlay](https://www.qemu.org/docs/master/system/images.html)
   on a pristine base. Disable guest networking by default. Deliver only
   the selected build and test files on a read-only artifact disk.
   Verify the build identity inside the guest. No shared home or host
   desktop sockets.
3. Keep serial and QEMU Machine Protocol (QMP) sockets in a private
   per-run directory. Use serial for commands and logs. Use QMP for
   virtual display captures and independent VM control. Verify guest
   display output with a known pattern before implementing Wadi DRM.
4. Stop a disposable guest test process over serial with graphics
   unavailable. Rehearse terminating the isolated VM through QMP if the
   guest stops responding. Bound waits and preserve failure logs.
   Check cleanup, then repeat from a fresh overlay and verify the base
   remains unchanged.

H00 passes only after two clean launches and a recovery demonstration.
Virtual display pixels cannot verify physical scanout or safe locking.
H01–H05 must record guest and physical results separately. Physical
suspend requires a dedicated disposable machine.
