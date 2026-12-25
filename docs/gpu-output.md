# C04 · Drawing on the GPU

**Verified on 25 December 2026** in the disposable guest and in private
nested sessions. No physical display was used.

The direct host draws with GLES into GBM buffers when it finds a real GPU.
Clients can hand Wadi the buffers they drew on the GPU, without a copy
through the CPU. This applies to the nested host too.

## Choosing the renderer

`--renderer=auto|gles|pixman` goes with `--virtual-input` or
`--virtual-lab`. The default is `auto`.

- `auto` uses GLES only on a hardware GPU. Without one it uses Pixman and
  prints why. Software GLES cost several times more CPU than Pixman.
- `gles` forces GLES, even in software, and fails if it cannot start.
- `pixman` forces drawing on the CPU.

The `direct virtio_gpu` line in the log names the renderer and format.

## How it works

- [painter.rs](../src/direct/painter.rs) owns the renderer and buffers.
  Both renderers share the scene, damage and one-flip rules.
- At startup it draws into a small trial buffer, so a driver that cannot
  do this falls back to Pixman before any client connects.
- The kernel gets the GPU's fence with each flip, so Wadi does not wait
  for drawing to finish. It waits only when no fence can be exported.
- [dmabuf.rs](../src/nested/dmabuf.rs) offers `linux-dmabuf` with the
  formats this renderer can import. It offers nothing with Pixman, software
  GLES or no render node. Those clients keep using shared memory.
- Smithay's multi-GPU helper creates the EGL context behind a safe
  interface, so drawing needs no unsafe code. Wadi uses one GPU.

## Repeat the tests

The nested test needs a render node and runs in a private headless Sway:

```sh
cargo build --release --locked --features direct-input,nested-fixture --bins
cargo build --release --locked --examples
cargo build --release --locked --features direct --example test-dmabuf
python3 -B scripts/nested.py --mode ipc --dmabuf /dev/dri/renderD128
python3 -B scripts/nested.py --mode embedded --dmabuf /dev/dri/renderD128
```

The guest needs a base built by the current `scripts/lab/build.py`. Older
bases lack GBM. `--gpu` gives the guest a 3D GPU and needs QEMU's OpenGL,
egl-headless and virtio-gpu-gl modules with virglrenderer. If they are
unpacked rather than installed, set `QEMU_MODULE_DIR` and `LD_LIBRARY_PATH`.

```sh
base="$HOME/.cache/wadi-lab/arch-7.3.6-c04"
logs=$(mktemp -d)
python3 -B scripts/lab/run.py --buffers --gpu /dev/dri/renderD128 "$base" "$logs/gles"
python3 -B scripts/lab/run.py --buffers --renderer pixman "$base" "$logs/pixman"
```

`--gpu` also works with the other profiles. QEMU cannot take a
screendump of a 3D console, so the runner reads the pixels over a private
VNC socket. The runner kills this QEMU after pausing the guest, because its
3D cleanup crashed inside the host's Mesa on a normal quit.

## Results

- The direct, input, outputs, resume and mouse profiles passed with Pixman
  and with GLES on the 3D guest. The last three ran in both engine modes.
- A client's GPU buffer showed the exact pixels in the guest and on a
  Radeon in the nested host, also after resize and fullscreen. The Radeon
  used a compressed layout with two planes.
- A client offering ordinary memory as a GPU buffer was refused, then
  disconnected when it insisted. The other client's window did not change.
- Kitty and vkcube used GPU buffers in the nested host, in IPC mode.
- Descriptors stayed within one across 42 repaints in the guest. After
  that the host used no CPU for a second.

GLES exposed one drawing bug. Damage from one head could reach the other,
and GLES moves such a rectangle inside its target. This left a gray strip
beside a window. Damage is now cut to each head, with a unit test.

### CPU cost

Host and worker CPU for 600 frames of a full-screen 800×600 animation.
Ranges cover every run made, some beside another VM. Single values are one
run. Runs vary too much to compare the two engine modes.

| ms CPU per frame | IPC | Embedded |
|---|---|---|
| Pixman, shared memory | 1.07–1.80 | 1.40–1.45 |
| GLES on the 3D guest, shared memory | 2.75–3.77 | 2.55–2.95 |
| GLES on the 3D guest, GPU buffer | 0.88–1.10 | 0.63 |
| Software GLES, shared memory | 9.98–10.32 | 10.48 |

Moving the mouse at 250 Hz cost 90–102 ms of CPU per second with GLES and
32–37 with Pixman. Small repaints are cheap to draw, so the fixed cost of
each GPU frame dominates. Host resident memory was about 55 MiB with GLES
and 15 MiB with Pixman, mostly the graphics driver.

The guest's GPU commands pass through virtualization, which adds CPU cost a
real driver does not have. The work QEMU does for them is not counted. Do
not read these as laptop figures. Power, physical hardware and a matched
River comparison were not measured.

## Limits

- Wadi does not wait for a client's own GPU work before drawing. A slow
  client can delay a frame. Explicit sync is not offered.
- After startup, a failed allocation or a GPU reset ends the session.
- There is no direct scanout, hardware cursor plane or second GPU.
- These GPU tests do not run in CI, which has no GPU.
