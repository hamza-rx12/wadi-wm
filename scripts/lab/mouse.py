"""Drive a relative mouse across both guest heads and compare its pixels."""
import time

import heads

HEADER = b"P6\n800 600\n255\n"
RED = bytes.fromhex("f01414")


def physical(port, rect):
    """Map a reported rectangle to the captured console."""
    x, y, w, h = rect
    if port == 0:
        return rect
    # The second head is 600x800 on a panel rotated by 90 degrees.
    x -= 800
    return y, 600 - x - w, h, w


def differing(before, after):
    """Bounds of every pixel that changed between two captures."""
    a, b = before[len(HEADER):], after[len(HEADER):]
    if a == b:
        return None
    xs, ys = [], []
    for y in range(600):
        row = slice(2400 * y, 2400 * (y + 1))
        if a[row] != b[row]:
            ys.append(y)
            hits = [x for x in range(800) if a[row][3*x:3*x+3] != b[row][3*x:3*x+3]]
            xs += [hits[0], hits[-1]]
    return min(xs), min(ys), max(xs) - min(xs) + 1, max(ys) - min(ys) + 1


def inside(inner, outer):
    return (inner[0] >= outer[0] and inner[1] >= outer[1] and
            inner[0] + inner[2] <= outer[0] + outer[2] and
            inner[1] + inner[3] <= outer[1] + outer[3])


def exercise(address, mode, control, qmp, logs):
    def text():
        return control("snapshot")

    def apps():
        return [part.splitlines()[1:] for part in text().replace("LAB ACK", "").split("APP ")[1:]]

    def look():
        """Return drag state, pointer and submitted cursor rectangles."""
        lines = control("look").splitlines()
        state = next(s for s in lines if s.startswith("state ")).split()
        shots = [tuple(map(int, s.split()[1:])) for s in lines if s.startswith("cursor ")]
        at = [tuple(map(float, s.split()[1:])) for s in lines if s.startswith("pointer ")]
        return state[6] == "true", at[0] if at else None, shots

    def until(label, ready):
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            result = ready()
            if result:
                return result
            time.sleep(.04)
        raise RuntimeError(f"missing guest evidence for {label}: {look()}")

    def rel(x, y):
        qmp("input-send-event", events=[
            dict(type="rel", data=dict(axis=axis, value=value))
            for axis, value in (("x", x), ("y", y)) if value])

    def button(name, down):
        qmp("input-send-event", events=[dict(type="btn", data=dict(button=name, down=down))])

    def logo(down):
        qmp("input-send-event", events=[dict(type="key", data=dict(
            key=dict(type="qcode", data="meta_l"), down=down))])

    def goto(x, y):
        """libinput accelerates deltas, so steer by the reported position."""
        for _ in range(300):
            _, (px, py), _ = look()
            dx, dy = x - px, y - py
            if abs(dx) <= 2 and abs(dy) <= 2:
                return px, py
            step = lambda d: 0 if abs(d) <= 2 else max(-120, min(120, round(d / 3) or (1 if d > 0 else -1)))
            rel(step(dx), step(dy))
        raise RuntimeError(f"cannot reach {x},{y} from {px},{py}")

    def capture(port, name):
        path = logs / (name + ".ppm")
        last = None
        # Wait for two equal captures. The console lags behind a flip.
        for _ in range(25):
            qmp("screendump", device="lab", head=port, filename=str(path))
            data = path.read_bytes()
            if data == last:
                return data
            last = data
            time.sleep(.08)
        raise RuntimeError("guest screen never settled")

    def visible(port, name, blank):
        """The capture must differ from the blank scene only under the cursor."""
        _, at, shots = look()
        ids = sorted({s[0] for s in shots})
        shot = next((s[1:] for s in shots if (s[1] >= 800) == (port == 1)), None)
        if not shot:
            raise RuntimeError(f"no cursor on head {port}: {at} {shots} {ids}")
        area = differing(blank, capture(port, name))
        if not area or not inside(area, physical(port, shot)):
            raise RuntimeError(f"{name}: changed {area}, reported {physical(port, shot)}")

    def clicks(index):
        return apps()[index].count("button Pressed")

    heads.connector(address, 1, True)
    until("two heads", lambda: "outputs 1400x800" in text())
    # Put the third window on the second head, as the output profile does.
    logo(True)
    for down in (True, False):
        for code in (("shift", "o") if down else ("o", "shift")):
            qmp("input-send-event", events=[dict(type="key", data=dict(
                key=dict(type="qcode", data=code), down=down))])
    logo(False)
    time.sleep(.4)
    blank = [capture(port, f"blank-{port}") for port in (0, 1)]
    if look()[1:] != (None, []):
        raise RuntimeError("cursor shown before any motion")

    rel(1, 0)
    until("first motion", lambda: look()[2])
    goto(-700, 550)
    visible(0, "mouse-left", blank[0])
    goto(200, 380)
    visible(1, "mouse-right", blank[1])
    if differing(blank[0], capture(0, "left-behind")):
        raise RuntimeError("cursor left a trail on the first head")

    # Both heads reach y=0..399. Only the first continues below that.
    for _ in range(30):
        rel(0, 400)
    if look()[1][1] < 399:
        raise RuntimeError("bottom edge not reached")
    for _ in range(40):
        rel(400, 400)
        _, (x, y), _ = look()
        if not ((-800 <= x < 0 and 0 <= y < 600) or (0 <= x < 300 and 0 <= y < 400)):
            raise RuntimeError(f"pointer outside both heads: {x},{y}")

    goto(75, 200)
    before = [clicks(i) for i in range(3)]
    button("left", True)
    button("left", False)
    until("click on second head", lambda: clicks(2) == before[2] + 1)
    if [clicks(i) for i in range(2)] != before[:2]:
        raise RuntimeError("click reached another window")

    # Client image at 2x with hotspot 5,7, then hidden, then a named shape.
    control("cursor-red")
    until("client cursor", lambda: (s := look()[2]) and s[0][3:] == (40, 40))
    x, y = look()[1]
    shot = look()[2][0][1:]
    if abs(shot[0] - (800 + 2 * x - 10)) > 1 or abs(shot[1] - (2 * y - 14)) > 1:
        raise RuntimeError(f"hotspot misplaced: {shot} at {x},{y}")
    data = capture(1, "client-cursor")
    # Pixman filters the outermost texel at 2x.
    if data[len(HEADER):].count(RED) < 38 * 38:
        raise RuntimeError("client cursor missing from the panel")
    panel = lambda name: lambda: capture(1, name)[len(HEADER):]
    heads.screenshot(control, 1, panel("shot-cursor"), cursor=True)
    try:
        heads.screenshot(control, 1, panel("shot-plain"), seconds=.5)
    except RuntimeError:
        pass
    else:
        raise RuntimeError("the cursor shows without being asked for")
    control("cursor-hide")
    until("hidden cursor", lambda: not look()[2])
    if capture(1, "hidden").count(RED) > 4:
        raise RuntimeError("hidden cursor still visible")
    heads.screenshot(control, 1, panel("shot-hidden"))
    control("cursor-text")
    until("named cursor", lambda: look()[2])

    # Fullscreen ends hover. The cursor stays, and a still mouse can click.
    for action in ("fullscreen", "normal"):
        place, pressed = look()[1], clicks(2)
        control(action)
        time.sleep(.3)
        if look()[1] != place or not look()[2]:
            raise RuntimeError(f"cursor lost after {action}: {look()}")
        button("left", True)
        button("left", False)
        until("click without motion", lambda: clicks(2) == pressed + 1)

    # Relative drags, then a pause that interrupts one.
    logo(True)
    button("right", True)
    until("drag", lambda: look()[0])
    rel(-30, -20)
    button("right", False)
    until("drag end", lambda: not look()[0])
    button("right", True)
    until("second drag", lambda: look()[0])
    place = look()[1]
    control("pause")
    until("pause", lambda: "seat inactive" in text())
    if look() != (False, None, []):
        raise RuntimeError("paused seat kept a drag or cursor")
    button("right", False)
    logo(False)
    control("resume")
    until("restored cursor", lambda: look()[2])
    if look()[1] != place or look()[0]:
        raise RuntimeError(f"cursor moved during a pause: {place} {look()}")

    # Losing the head under the cursor moves it to the remaining one.
    heads.connector(address, 1, False)
    until("cursor on survivor", lambda: (s := look()[2]) and all(v[1] < 800 for v in s))
    x, y = look()[1]
    if not (-800 <= x < 0 and 0 <= y < 600):
        raise RuntimeError(f"stranded pointer {x},{y}")
    heads.connector(address, 1, True)
    until("second head again", lambda: text().count("outputs 1400x800") == 2)

    resumed = text().count("seat active")
    control("detach-mouse")
    until("mouse loss", lambda: text().count("seat inactive") == 2)
    control("attach")
    control("resume")
    until("mouse return", lambda: text().count("seat active") == resumed + 1 and look()[2])

    def ticks():
        return sum(sample[1] for sample in heads.resources(control).values())

    def cost(seconds=6):
        """CPU milliseconds per second of 250 Hz motion, in 10 ms ticks."""
        first, start = ticks(), time.monotonic()
        for i in range(250 * seconds):
            rel(6 if i % 20 < 10 else -6, 0)
            time.sleep(max(0, start + (i + 1) / 250 - time.monotonic()))
        elapsed = time.monotonic() - start
        used = (ticks() - first) * 10 / elapsed
        # Every step is accelerated by its timing, so the pointer has wandered.
        # On a busy computer it can even leave the window.
        goto(-730, 190)
        return used

    # A client that leaves takes its image with it.
    goto(-730, 190)
    until("hover", lambda: apps()[2][-1].startswith("enter parent"))
    # An image too dense to draw is ignored. It must not end the session.
    control("cursor-dense")
    time.sleep(.3)
    look()

    # Hidden motion only delivers events. It is the cost without a cursor.
    control("cursor-hide")
    until("hidden for measurement", lambda: not look()[2])
    hidden = cost()
    control("cursor-text")
    until("shown for measurement", lambda: look()[2])
    print(f"CPU per second of 250 Hz motion: hidden {hidden:.0f} ms, "
          f"visible {cost():.0f} ms", flush=True)
    control("cursor-red")
    until("red on first head", lambda: capture(0, "red")[len(HEADER):].count(RED) >= 400)
    control("close3")
    until("no stale cursor", lambda: capture(0, "closed")[len(HEADER):].count(RED) < 4)
    if not look()[2]:
        raise RuntimeError("cursor vanished with its client")

    goto(-300, 560)
    rel(1, 0)
    # Do not charge that motion to the idle period.
    time.sleep(.3)
    idle = heads.resources(control)
    time.sleep(1)
    after = heads.resources(control)
    if {p: v[:2] for p, v in idle.items()} != {p: v[:2] for p, v in after.items()}:
        raise RuntimeError(f"a still mouse used CPU: {idle} {after}")

    drag(address, control, capture, look, until, goto, button)
    if mode == "ipc":
        place = look()[1]
        control("fail-worker")
        until("worker replacement", lambda: "management failed" in text())
        until("cursor after recovery", lambda: look()[2])
        if look()[1] != place:
            raise RuntimeError(f"recovery moved the cursor: {place} {look()}")


def drag(address, control, capture, look, until, goto, button):
    """An app drags its data over both heads, with a picture at the pointer."""
    window, picture = bytes.fromhex("c814c8"), bytes.fromhex("14c8c8")
    log = lambda: control("drag-log").splitlines()

    def painted(port, name, color):
        data = capture(port, name)[len(HEADER):]
        return sum(data[i:i + 3] == color for i in range(0, len(data), 3))

    def pick_up():
        """Press on the window and start a drag, which stays on the first head."""
        pressed, entered = log().count("pointer press"), sum("drag enter" in s for s in log())
        goto(*middle)
        button("left", True)
        until("press", lambda: log().count("pointer press") > pressed)
        for order in ("source_3", "icon_40_30_14c8c8", "drag"):
            control("drag-" + order)
        until("drag start", lambda: sum("drag enter" in s for s in log()) > entered)

    def held(size):
        return lambda: any(s[3:] == size for s in look()[2])

    goto(-700, 550)
    button("left", True)
    button("left", False)
    control("drag-on")
    until("drag app", lambda: painted(0, "drag-app", window) > 20000)
    data = capture(0, "drag-app")[len(HEADER):]
    spots = [i // 3 for i in range(0, len(data), 3) if data[i:i + 3] == window]
    xs, ys = [i % 800 for i in spots], [i // 800 for i in spots]
    middle = (min(xs) + max(xs)) // 2 - 800, (min(ys) + max(ys)) // 2
    pick_up()
    until("picture", held((40, 30)))
    # The cursor covers a part of it.
    if painted(0, "drag-left", picture) < 40 * 30 * .6:
        raise RuntimeError("the picture of the drag is missing")
    goto(75, 200)
    until("picture at 2x", held((80, 60)))
    if painted(1, "drag-right", picture) < 78 * 58 * .6 or painted(0, "drag-behind", picture):
        raise RuntimeError("the picture did not move to the second head")
    # Another console ends it, and the app hears that nothing was dropped.
    control("pause")
    until("cancelled drag", lambda: log().count("source cancelled") == 1)
    button("left", False)
    control("resume")
    until("cursor after the drag", lambda: look()[2])
    if held((80, 60))() or painted(1, "drag-over", picture):
        raise RuntimeError("the picture outlived its drag")
    # Nothing of the picture or of the cursor stays where it was.
    pick_up()
    control("drag-shift_60_-90_40_30_14c8c8")  # Beside the cursor.
    goto(-120, 560)
    goto(-650, 520)
    button("left", False)
    until("drop on nothing", lambda: log().count("source cancelled") == 2)
    left = capture(0, "drag-trail")
    control("pause")
    control("resume")
    until("cursor after a full repaint", lambda: look()[2])
    trail = differing(left, capture(0, "drag-repainted"))
    if trail:
        raise RuntimeError(f"the drag left pixels behind: {trail}")
    # So does losing the head below it.
    pick_up()
    goto(75, 200)
    heads.connector(address, 1, False)
    until("drag lost with its head", lambda: log().count("source cancelled") == 3)
    button("left", False)
    # A whole one works afterwards.
    pick_up()
    control("drag-accept_text/plain")
    control("drag-want_1_1")
    until("answer", lambda: "offer action copy" in log())
    button("left", False)
    until("drop", lambda: "drag drop" in log())
    control("drag-read")
    control("drag-finish")
    until("end of the drag", lambda: log().count("source finished") == 1 and "read [dragged]" in log())
    control("drag-off")
