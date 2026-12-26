"""Check fractional scales on two heads, one rotated, pixel by pixel."""
import time

import heads

HEADER = len(b"P6\n800 600\n255\n")
FOCUSED = bytes.fromhex("70cac0")


def pattern(width, height):
    """The window of test-scale.rs. Each pixel stores its own position."""
    return [b"".join(bytes((x & 255, y & 255, x >> 8 | (y >> 8) << 3)) for x in range(width))
            for y in range(height)]


def upright(data, port):
    """Rows as a viewer of the head sees them."""
    rows = [data[2400 * y:2400 * (y + 1)] for y in range(600)]
    if port == 0:
        return rows
    # Its panel receives the scene turned by 90 degrees counter-clockwise.
    return [b"".join(rows[y][3 * x:3 * x + 3] for y in range(599, -1, -1)) for x in range(800)]


def find(rows, expected):
    """Where every pixel of the buffer is, allowing one level of rounding."""
    for top, row in enumerate(rows[:len(rows) - len(expected) + 1]):
        # Black, then one level more red per pixel, starts every buffer.
        start = row.find(expected[0][:36])
        if start >= 0 and start % 3 == 0:
            fits = all(close(got[start:start + len(want)], want)
                       for got, want in zip(rows[top:], expected))
            return (start // 3, top) if fits else None
    return None


def close(got, want):
    return got == want or (len(got) == len(want) and all(
        abs(a - b) <= 1 for a, b in zip(got, want)))


def exercise(address, control, qmp, logs):
    def host():
        return control("snapshot").split("APP ")[0]

    def client():
        text = control("snapshot").split("APP 4\n")[1].split("LOCKER")[0]
        return text.splitlines()

    def until(label, ready, seconds=6):
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            if result := ready():
                return result
            time.sleep(.05)
        raise RuntimeError(f"missing guest evidence for {label}")

    def capture(port):
        path = logs / f"scale-{port}.ppm"
        qmp("screendump", device="lab", head=port, filename=str(path))
        return path.read_bytes()[HEADER:]

    def press(*codes):
        for down, order in ((True, codes), (False, codes[::-1])):
            for code in order:
                qmp("input-send-event", events=[dict(type="key", data=dict(
                    key=dict(type="qcode", data=code), down=down))])
                time.sleep(.02)

    def reload(name):
        before = host().count("configuration reloaded")
        control("scale-" + name)
        press("meta_l", "shift", "r")
        until("reload", lambda: host().count("configuration reloaded") > before)

    def shown(port, scale):
        def ready():
            lines = [s.split() for s in client() if s.startswith("window painted")]
            if not lines or int(lines[-1][5]) != scale:
                return None
            rows = upright(capture(port), port)
            size = tuple(map(int, lines[-1][2:4]))
            at = find(rows, pattern(*size))
            return at and (rows, at, size)
        rows, (x, y), (w, h) = until(f"exact pixels at {scale} on head {port}", ready)
        thick = (2 * 2 * scale + 120) // 240
        middle = rows[y + h // 2]
        for edge in (middle[3 * (x - thick):3 * x], middle[3 * (x + w):3 * (x + w + thick)]):
            if not close(edge, FOCUSED * thick):
                raise RuntimeError(f"wrong border at {scale} on head {port}: {edge.hex()}")
        return rows, (x - thick, y - thick, w + 2 * thick, h + 2 * thick)

    def rounded(port, scale):
        """Round corners change only the corners, or nothing without a GPU."""
        plain, (x, y, w, h) = shown(port, scale)
        reload("round")
        radius = 20 * scale // 120
        # Read this again each time, since the log comes with the first frame.
        def drawn():
            square = "visual effects need a GPU" in host()
            rows = upright(capture(port), port)
            changed = [(i, j) for j in range(len(rows)) if rows[j] != plain[j]
                       for i in range(len(rows[j]) // 3)
                       if rows[j][3 * i:3 * i + 3] != plain[j][3 * i:3 * i + 3]]
            return (rows, changed, square) if bool(changed) != square else None
        rows, changed, square = until(f"round corners on head {port}", drawn)
        # The other window beside it is round too.
        for i, j in (c for c in changed if x <= c[0] < x + w):
            if min(i - x, x + w - 1 - i) not in range(radius) or min(j - y, y + h - 1 - j) not in range(radius):
                raise RuntimeError(f"changed outside a corner on head {port}: {i} {j}")
        behind = plain[1][3:6]
        for i, j in ((x, y), (x + w - 1, y), (x, y + h - 1), (x + w - 1, y + h - 1)):
            if (rows[j][3 * i:3 * i + 3] == behind) == square:
                raise RuntimeError(f"wrong corner on head {port}: {i} {j}")
        heads.screenshot(control, port, lambda: capture(port))
        reload("mixed")
        until("square corners again", lambda: upright(capture(port), port) == plain)

    def faded(port, scale):
        """The window beside this one has no focus. Nothing fades without a GPU."""
        plain, (x, y, w, h) = shown(port, scale)
        reload("faded")
        behind = plain[1][3:6]
        spots = [(x + w // 2, y + h // 2, .8)]
        if port == 0:
            spots.append((x // 2, 300, .5))

        def drawn():
            rows = upright(capture(port), port)
            if "visual effects need a GPU" in host():
                return rows == plain
            for i, j, part in spots:
                old, new = plain[j][3 * i:3 * i + 3], rows[j][3 * i:3 * i + 3]
                if any(abs(n - part * o - (1 - part) * b) > 2 for n, o, b in zip(new, old, behind)):
                    return False
            return True
        if "visual effects need a GPU" in host():
            time.sleep(.3)  # The first frame after the reload looks the same.
        until(f"faded windows on head {port}", drawn)
        heads.screenshot(control, port, lambda: capture(port))
        reload("mixed")
        until("opaque windows again", lambda: upright(capture(port), port) == plain)

    def shaded(port, scale):
        """A shadow is darker below the window than above it, or missing without a GPU."""
        plain, (x, y, w, h) = shown(port, scale)
        reload("shaded")
        soft, behind = (24 * scale + 60) // 120, plain[1][3:6]

        def part(row):
            # The middle of a side, so only the distance from it counts.
            off = (y - row - .5 + soft // 4) if row < y else (row + .5 - y - h - soft // 4)
            t = min(max((off + soft) / (2 * soft), 0), 1)
            return t * t * (3 - 2 * t)
        spots = [row for row in (y - 6, y - 1, y + h, y + h + 5) if 0 <= row < len(plain)]
        if len(spots) < 3:
            raise RuntimeError(f"no room for a shadow on head {port}")
        i = x + w // 2

        def drawn():
            rows = upright(capture(port), port)
            if "visual effects need a GPU" in host():
                return rows == plain
            if any(rows[j][3 * x:3 * (x + w)] != plain[j][3 * x:3 * (x + w)] for j in range(y, y + h)):
                return False
            return all(abs(rows[j][3 * i + c] - behind[c] * part(j)) <= 1.5 for j in spots for c in range(3))
        if "visual effects need a GPU" in host():
            time.sleep(.3)  # The first frame after the reload looks the same.
        until(f"shadows on head {port}", drawn)
        heads.screenshot(control, port, lambda: capture(port))
        reload("mixed")
        until("no shadows again", lambda: upright(capture(port), port) == plain)

    heads.connector(address, 1, True)
    until("two heads", lambda: "outputs 1400x800" in host())
    control("scale-client")
    shown(0, 120)
    reload("mixed")
    shown(0, 192)
    for port in (0, 1):
        heads.screenshot(control, port, lambda: capture(port))
    press("meta_l", "shift", "o")
    shown(1, 150)
    rounded(1, 150)
    faded(1, 150)
    shaded(1, 150)
    press("meta_l", "shift", "o")
    rounded(0, 192)
    faded(0, 192)
    shaded(0, 192)
    before = len(client())
    press("meta_l", "shift", "o")
    shown(1, 150)
    if any("at 192" in line for line in client()[before:]):
        raise RuntimeError("a wasted frame at the old scale")

    # The window returns to the other scale when its head disappears.
    unplugged = host().count("outputs 800x600")
    heads.connector(address, 1, False)
    until("unplug", lambda: host().count("outputs 800x600") > unplugged)
    shown(0, 192)
    replugged = host().count("outputs 1400x800")
    heads.connector(address, 1, True)
    until("replug", lambda: host().count("outputs 1400x800") > replugged)

    control("lock")
    until("lock", lambda: "lock confirmed" in host())
    control("lock-pair")

    def covered():
        for port, color in ((0, "8721ad"), (1, "158561")):
            data = capture(port)
            want = bytes.fromhex(color)
            # Pixman blends the outermost pixel of an enlarged buffer.
            inner = b"".join(data[2400 * y + 6:2400 * y + 2394] for y in range(2, 598))
            if any(abs(edge(inner[i::3]) - want[i]) > 1 for i in range(3) for edge in (min, max)):
                return False
        return True
    until("lock surfaces over whole heads", covered)
    control("lock-end")
    time.sleep(.3)
    idle = heads.resources(control)
    time.sleep(1.5)
    heads.check_idle(idle, idle, heads.resources(control))
    reload("default")
    until("default scales", lambda: any(s == "window scale 120" or s == "window scale 240"
                                        for s in client()[-4:]))
    control("scale-stop")
