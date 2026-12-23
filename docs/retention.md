# P07 · Memory and descriptor lifetime

Start at `a8c05aa` with the resource probe in this change. Use the
[P03 release environment](renderer-isolation.md). Run each command
separately, with six cycles per mode.

```sh
timeout 200s python3 -B scripts/retention.py > software.csv
timeout 200s python3 -B scripts/retention.py --gpu-parent > radeon.csv
```

The [checkpoints](retention.csv) include before and after samples. To repeat
the initial measurement with the probe, omit the close-on-exec call and
the new renderer descriptor assertion in a disposable copy. Each cycle opens
three Foot clients, resizes, switches virtual topology four times, reloads
Rust floating, Lua floating and scrolling, replaces management, closes all
clients and settles for 600 ms. Final idle adds three seconds. Logs must
confirm every reload. IPC replacement verifies a different child PID.
The initial run completed all rows before the session resumed. The post-fix
run repeats the assertions.

All memory columns are KiB. VmHWM is the process RSS high water mark.
RssShmem overlaps RSS. PSS buckets use smaps mappings named heap, Mesa,
Gallium, radeonsi or LLVM, unnamed anonymous pages and the remainder.
These cannot distinguish individual textures, heap objects, Lua memory,
allocator slack, client buffers or device memory. Host resource counts
are repeated on worker rows. Shown and spare are host placement vector
capacities. Sway PSS is restricted and omitted. Foot and Sway are outside
the host totals. Concurrent builds can affect shared-page accounting.

## Recovery finding

On llvmpipe an IPC worker started with four descriptors but every replacement
had six. Inspecting the private child's fd links identified /dev/udmabuf
and a deleted lp_dma_buf memfd. The initial worker starts before EGL.
Recovery starts with the renderer live. These handles could retain storage
until worker exit. Mark descriptors above stderr close-on-exec immediately
before spawn. Command installs the worker socket on stdin. Host descriptors
stay open. This is best effort for existing descriptors. A concurrent
foreign open between marking and spawn can still race it. This process
boundary is not a sandbox.

The optional MIT close_fds 0.3.2 helper uses existing cfg-if and libc.
Linux uses close_range with CLOEXEC when supported, with a fallback.
The safe multithreaded API avoids raw descriptor ownership and unsafe
pre-exec code. No default-build dependency or frame work. OSV returned
no known advisory for this version at review. Recheck before upgrades,
especially the platform-specific syscall fallback. The regression test
marks a deliberately inheritable file and verifies it remains usable.
The live check examines actual worker links after renderer startup.

## Results

Post-fix host PSS in KiB. Three is the median across six cycles.

| Renderer | Mode | Fresh | Three | Settled 1–6 | Peak RSS |
|---|---|---:|---:|---|---:|
| Software | Embedded | 86054 | 111757 | 99697, 105933, 111147, 111145, 111145, 97200 | 193724 |
| Software | IPC | 84984 | 99983 | 97383, 93423, 99334, 94695, 92843, 93139 | 181640 |
| Radeon | Embedded | 38550 | 43072 | 39853, 39853, 39853, 39857, 39857, 39858 | 130188 |
| Radeon | IPC | 37474 | 41728 | 38524, 38531, 38573, 38597, 38544, 38576 | 127184 |

Add the IPC worker at each corresponding checkpoint. Its three-client
median PSS was 1619 KiB on software and 1678 on Radeon. Post-fix
worker fds stayed at four on both. Host descriptors returned to their
initial counts. Both placement vectors retained four slots and all
tracked client counts returned to zero. Software heap PSS fluctuated
and fell again. The short run shows residual memory without establishing
a continuing leak or a long-term bound. Keep caches intact. The native
binding and Rust floating configuration tests verify that both optional
VM fields are absent without callbacks. The memory samples cannot time
allocator release. Use the input and pacing suites for recovery and
callback regressions and the final review for matched latency and CPU.
