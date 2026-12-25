"""Share GPU buffers inside the guest and compare what a frame costs."""
import time

import heads

GREEN, ORANGE, BLUE = (bytes.fromhex(c) for c in ("33aa55", "cc5533", "2266aa"))
# The column Wadi gives this window on a 800x600 screen.
WINDOW = 381 * 576
FRAMES = 600


def exercise(mode, control, qmp, logs, boot):
    # Only a hardware renderer may offer GPU buffers to clients.
    hardware = " GLES " in boot and "software GLES" not in boot

    def until(label, ready, seconds=5):
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            if ready():
                return
            time.sleep(.05)
        raise RuntimeError(f"missing guest evidence for {label}")

    def pixels(name, color, count):
        path = logs / (name + ".ppm")

        def ready():
            qmp("screendump", device="lab", head=0, filename=str(path))
            return path.read_bytes().count(color) == count
        until(name, ready)

    def ticks():
        return sum(sample[1] for sample in heads.resources(control).values())

    def cost(action, app):
        done = control("snapshot").count("animated")
        before, start = ticks(), time.monotonic()
        control(action)
        until(action, lambda: control("snapshot").count("animated") > done, 40)
        spent, seconds = ticks() - before, time.monotonic() - start
        print(f"{mode} {app}: {10 * spent / FRAMES:.2f} ms CPU per full-screen frame, "
              f"{FRAMES / seconds:.0f} frames/s", flush=True)

    control("fullscreen")
    pixels("shm", BLUE, 800 * 600)
    cost("animate", "shared memory")
    control("normal")
    if not hardware:
        control("gpu-absent")
        return
    control("gpu")
    pixels("gpu", GREEN, WINDOW)
    control("gpu-repaint")
    pixels("gpu-repaint", ORANGE, WINDOW)
    # A refused buffer is one client's problem, even when it is fatal there.
    control("gpu-broken")
    pixels("gpu-survivor", ORANGE, WINDOW)
    counts = []
    for name in ("gpu-once", "gpu-many", "gpu-more"):
        # An even number of repaints, so the color ends where it began.
        for _ in range(2 if name == "gpu-once" else 20):
            control("gpu-repaint")
        pixels(name, ORANGE, WINDOW)
        time.sleep(.5)
        counts.append(heads.resources(control))
    print(mode, "descriptors", [[v[0] for v in c.values()] for c in counts], flush=True)
    # Which buffers are still on screen moves the count by one. A leak of one
    # per repaint would add twenty each time.
    for pid, first in counts[0].items():
        if any(abs(count[pid][0] - first[0]) > 1 for count in counts):
            raise RuntimeError(f"descriptor drift in process {pid}: {counts}")
    time.sleep(1)
    heads.check_idle(counts[-1], counts[-1], heads.resources(control))
    control("gpu-fullscreen")
    pixels("gpu-full", ORANGE, 800 * 600)
    cost("gpu-animate", "GPU buffer")
