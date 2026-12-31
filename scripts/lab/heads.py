"""Control only the virtual consoles of one offline QEMU guest."""
from contextlib import contextmanager
import subprocess
import time

import seat
import vnc


@contextmanager
def display(tmp):
    address = f"unix:path={tmp}/display"
    with subprocess.Popen(["dbus-daemon", "--session", "--nofork", "--print-address",
                           "--address=" + address], stdout=subprocess.PIPE,
                          env={"PATH": "/usr/bin", "HOME": str(tmp), "XDG_RUNTIME_DIR": str(tmp)}) as bus:
        try:
            if not bus.stdout.readline().decode().startswith(address + ","):
                raise RuntimeError("private display bus failed")
            yield address
        finally:
            bus.terminate()
            bus.wait(timeout=5)


def connector(address, port, connected):
    width, height = (800, 600) if connected else (0, 0)
    if not isinstance(address, str):
        vnc.resize(address[port], width, height)
        return
    subprocess.run(["busctl", "--address=" + address, "call", "org.qemu",
                    f"/org/qemu/Display1/Console_{port}", "org.qemu.Display1.Console",
                    "SetUIInfo", "qqiiuu", "200", "150", str(800 * port), "0",
                    str(width), str(height)], check=True, timeout=4)


def fnv(data):
    value = 0x811c9dc5
    for byte in data:
        value = (value ^ byte) * 0x01000193 & 0xffffffff
    return f"{value:08x}"


def screenshot(control, port, panel, cursor=False, seconds=4):
    """A client's screenshot must hold exactly the bytes that the panel shows."""
    deadline = time.monotonic() + seconds
    while True:
        report = control(f"shot-{port}" + "-cursor" * cursor)
        if f"hash {fnv(panel())}" in report.splitlines():
            return
        if time.monotonic() > deadline:
            raise RuntimeError(f"screenshot differs from head {port}: {report}")


def pixels_match(name, ppm):
    """Check upright and rotated clip edges, border scale and exposed background."""
    header = b"P6\n800 600\n255\n"
    if not ppm.startswith(header) or len(ppm) != len(header) + 800 * 600 * 3:
        return False
    bg, blue, active, idle = (bytes.fromhex(c) for c in ("0c0f14", "2266aa", "70cac0", "404650"))
    if name == "full":
        # Pixman filters the outermost texel at 2x.
        return ppm.count(blue) >= 798 * 598 and all(
            bytes([bg[0] + up]) + bg[1:] not in ppm for up in (0, 1)) and active not in ppm
    if name in ("right", "rotated"):
        points = [(155, 150, bg), (156, 150, active), (159, 150, active),
                  (161, 150, blue), (638, 150, blue), (640, 150, active),
                  (644, 150, bg), (400, 19, bg), (400, 20, active),
                  (400, 25, blue), (400, 285, blue), (400, 286, active),
                  (400, 290, bg)]
    else:
        first = active if name == "survivor" else idle
        second = idle if name == "left" else active
        points = [(39, 300, bg), (40, 300, first), (42, 300, blue),
                  (361, 300, blue), (362, 300, first), (364, 300, bg)]
        if name == "survivor":
            points.append((500, 300, bg))
        else:
            fill = bytes.fromhex("8844dd") if name.startswith("resume-") else blue
            points.extend([(435, 300, second), (437, 300, fill), (759, 300, bg)])
    if name in ("right", "rotated"):
        points = [(799 - x, 599 - y, color) for x, y, color in points]
    for x, y, color in points:
        start = len(header) + 3 * (800 * y + x)
        # GLES rounds a color to the nearest level and Pixman rounds down.
        if any(abs(a - b) > 1 for a, b in zip(ppm[start:start+3], color)):
            return False
    return True


def exercise(address, mode, control, qmp, logs, resume=False, console=False):
    failures = 0
    inspected = 0

    # The last log read. Reading it takes 0.2 s, and a held worker has to
    # answer in time. The lab allows 20 s instead of 2 s.
    seen = ""

    def activate(active):
        nonlocal seen
        marker = "seat active" if active else "seat inactive"
        previous = (seen or control("snapshot")).count(marker)
        control("resume" if active else "pause")
        for _ in range(40):
            seen = control("snapshot")
            if seen.count(marker) == previous + 1:
                return
            time.sleep(.02)
        raise RuntimeError(f"missing {marker}")

    def state(mask, count=3, *, busy=False, drag=False, pending=False):
        nonlocal inspected, seen
        deadline = time.monotonic() + 3
        latest = ""
        while time.monotonic() < deadline:
            control("inspect")
            time.sleep(.04)
            text = seen = control("snapshot")
            if text.count("management failed") != failures:
                raise RuntimeError("unexpected worker failure")
            states = [s for s in text.splitlines() if s.startswith("state ")]
            if len(states) <= inspected:
                continue
            inspected = len(states)
            latest = states[-1]
            _, ports, clients, placed, focus, waiting, grabbed, flipping = latest.split()
            if (int(ports) == mask and int(clients) == count and
                    (waiting == "true") == busy and (grabbed == "true") == drag and
                    (pending is None or (flipping == "true") == pending)):
                if not busy and not mask and (placed != "0" or focus != "0"):
                    raise RuntimeError("stale placement or focus")
                return text
        # Tell a missed event from a virtual cable that never changed.
        seen = [s for s in control("connectors").splitlines() if s.startswith("CONNECTOR")]
        raise RuntimeError(f"missing topology {mask} with {count} clients, last {latest}, {seen}")

    def key(code, down):
        qmp("input-send-event", events=[dict(type="key", data=dict(
            key=dict(type="qcode", data=code), down=down))])

    def shortcut(code, shift=False):
        key("meta_l", True)
        if shift:
            key("shift", True)
        key(code, True)
        key(code, False)
        if shift:
            key("shift", False)
        key("meta_l", False)

    def capture(name, port):
        path = logs / (name + ".ppm")
        for _ in range(25):
            qmp("screendump", device="lab", head=port, filename=str(path))
            if pixels_match(name, path.read_bytes()):
                return
            time.sleep(.08)
        raise RuntimeError(f"unexpected {mode} pixels in {path}")

    state(1)
    connector(address, 1, True)
    state(3)
    shortcut("o", shift=True)
    capture("left", 0)
    capture("right", 1)
    control("fullscreen")
    capture("full", 1)
    control("fullscreen")
    for _ in range(12):
        if control("snapshot").split("APP 3")[-1].count("size 300 400 false") >= 2:
            break
        time.sleep(.05)
    else:
        raise RuntimeError("missing configure on repeated fullscreen request")
    control("hold-flips")
    state(3, pending=True)
    connector(address, 1, False)
    text = state(1, pending=True)
    if "retire 1 pending=true" not in text:
        raise RuntimeError("removal missed pending flip")
    control("release-flips")
    if "drained 1" not in state(1):
        raise RuntimeError("lost completion for retired head")
    # Fullscreen moves with its window. Leaving it restores the policy's place.
    capture("full", 0)
    control("normal")
    capture("survivor", 0)
    connector(address, 1, True)
    state(3)
    connector(address, 0, False)
    state(2)
    capture("rotated", 1)
    for axis, value in (("x", 8000), ("y", 16000)):
        qmp("input-send-event", events=[dict(type="abs", data=dict(axis=axis, value=value))])
    # Two devices have no common order. Events queued during one draw are
    # read device by device, so keep a human distance between them.
    time.sleep(.05)
    key("meta_l", True)
    time.sleep(.05)
    qmp("input-send-event", events=[dict(type="btn", data=dict(button="right", down=True))])
    snapshot = state(2, drag=True)
    enters = [line.split() for line in snapshot.splitlines() if line.startswith("enter parent ")]
    if not enters or abs(float(enters[-1][2]) - 61) > 1 or abs(float(enters[-1][3]) - 115) > 1:
        raise RuntimeError("incorrect pointer mapping on rotated head")
    if resume:
        activate(False)
        paused = state(2)
        if paused.split("state ")[-1].split()[3] != "0":
            raise RuntimeError("drag retained keyboard focus")
    connector(address, 1, False)
    if not resume:
        state(0)
    qmp("input-send-event", events=[dict(type="btn", data=dict(button="right", down=False))])
    key("meta_l", False)
    if resume:
        activate(True)
        state(0)
    control("extra")
    state(0, 4)
    connector(address, 0, True)
    state(1, 4)
    capture("restored", 0)
    connector(address, 1, True)
    state(3, 4)
    if mode == "ipc":
        control("hold-worker")
        shortcut("o")
        state(3, 4, busy=True, pending=None)
    if resume:
        activate(False)
    connector(address, 1, False)
    if resume:
        activate(True)
    if mode == "ipc":
        state(1, 4, busy=True, pending=None)
        control("release-worker")
    final = state(1, 4)
    states = [line for line in final.splitlines() if line.startswith("state ")]
    if states[-1] != "state 1 4 2 4 false false false":
        raise RuntimeError("unexpected workspace placement or focus after reconnect")
    capture("final", 0)
    if not resume:
        return

    def clients():
        return [part.splitlines()[1:] for part in control("snapshot").split("APP ")[1:]]

    def verify_input():
        before = clients()
        if len(before) != 4 or not seat.focused(before[3], fresh=True):
            raise RuntimeError("missing fresh client 4 focus")
        key("a", True)
        key("a", False)
        for _ in range(40):
            time.sleep(.02)
            after = clients()
            if after[3].count("key Released") > before[3].count("key Released"):
                seat.check_tap(before, after, 3)
                return
        raise RuntimeError("no key after resume")

    if mode == "ipc":
        activate(False)
        control("fail-worker")
        for _ in range(40):
            if "management failed" in control("snapshot"):
                break
            time.sleep(.03)
        failures += 1
        state(1, 4)
        activate(True)
        state(1, 4)
        verify_input()

    baseline = resources(control)
    if len(baseline) != (2 if mode == "ipc" else 1):
        raise RuntimeError("unexpected process count")
    for cycle in range(3):
        if cycle == 0:
            control("hold-flips")
            state(1, 4, pending=True)
        activate(False)
        quiet = clients()
        key("a", True)
        key("a", False)
        if cycle == 0:
            # Longer than the active flip timeout. No guest power change.
            control("repaint")
            time.sleep(3.2)
            if console:
                # The text console replaced every Wadi pixel.
                path = logs / "console.ppm"
                qmp("screendump", device="lab", head=0, filename=str(path))
                if bytes.fromhex("2266aa") * 8 in path.read_bytes():
                    raise RuntimeError("Wadi still covers the other console")
            else:
                capture("paused", 0)
            if "frame" in clients()[3]:
                raise RuntimeError("frame delivered while paused")
        qmp("stop")
        if qmp("query-status")["status"] != "paused":
            raise RuntimeError("VM still running")
        qmp("cont")
        if qmp("query-status")["status"] != "running":
            raise RuntimeError("VM did not continue")
        if seat.events(clients()) != seat.events(quiet):
            raise RuntimeError("inactive input reached a client")
        activate(True)
        if cycle == 0:
            state(1, 4, pending=True)
            control("release-flips")
        state(1, 4)
        verify_input()
        capture(f"resume-{cycle}", 0)
        if clients()[3].count("frame") != 1:
            raise RuntimeError("missing or repeated frame after resume")
        if cycle == 0 and "drained 0" not in control("snapshot"):
            raise RuntimeError("missing late pre-pause flip")
    state(1, 4)
    time.sleep(.2)
    first = resources(control)
    time.sleep(.6)
    last = resources(control)
    check_idle(baseline, first, last)


def resources(control):
    rows = [line.split()[1:] for line in control("resources").splitlines()
            if line.startswith("SAMPLE ")]
    return {int(pid): (int(fds), int(ticks), int(rss)) for pid, fds, ticks, rss in rows}


def check_idle(baseline, first, last):
    if not baseline or baseline.keys() != first.keys() or first.keys() != last.keys():
        raise RuntimeError("unexpected process replacement")
    for pid, (fds, ticks, _) in last.items():
        if fds != baseline[pid][0] or (fds, ticks) != first[pid][:2]:
            raise RuntimeError(f"descriptor drift or busy process {pid}: {baseline}, {first}, {last}")
