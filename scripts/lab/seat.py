"""QMP events and checks for the private three-client guest only."""
import time


def focused(lines, *, fresh=False):
    focus = [s for s in lines if s.startswith("focus ") or s == "blur"]
    return bool(focus) and (focus[-1] == "focus 0" if fresh else focus[-1] != "blur")


def resize(lines):
    sizes = [s.split() for s in lines if s.startswith("size ")]
    widths = [int(s[1]) for s in sizes if s[-1] == "true"]
    return bool(widths) and sizes[-1][-1] == "true" and widths[-1] > widths[0]


def events(apps):
    return [[s for s in app if s.startswith(("key ", "button ", "enter "))] for app in apps]


def check_tap(before, after, recipient):
    # A window that moves under a still pointer may report "enter" meanwhile.
    def input_events(apps):
        return [[s for s in app if not s.startswith("enter ")] for app in events(apps)]

    expected = input_events(before)
    expected[recipient].extend(["key Pressed", "key Released"])
    if input_events(after) != expected:
        raise RuntimeError("unexpected keyboard recipient, release or repeat")


def exercise(control, command, logs):
    def wait(label, ready):
        deadline = time.monotonic() + 4
        while True:
            snapshot = control("snapshot")
            host, *parts = snapshot.split("APP ")
            apps = [part.splitlines()[1:] for part in parts]
            if len(apps) == 3 and ready(host, apps):
                return apps
            if time.monotonic() >= deadline:
                raise RuntimeError(f"missing guest evidence for {label}")
            time.sleep(.05)

    def send(kind, **data):
        command("input-send-event", events=[dict(type=kind, data=data)])

    def key(code, down):
        send("key", key=dict(type="qcode", data=code), down=down)

    def tap(code):
        key(code, True)
        key(code, False)

    def verify_key(index):
        before = wait("clean focus", lambda _, a: focused(a[index]) and
                      [s for s in a[index] if s.startswith("held ")][-1:] == ["held false"])
        tap("a")
        after = wait("key release", lambda _, a: a[index].count("key Released") >
                     before[index].count("key Released"))
        check_tap(before, after, index)

    def point(x, y):
        for axis, value in (("x", x), ("y", y)):
            send("abs", axis=axis, value=value)

    def button(name, down):
        send("btn", button=name, down=down)

    wait("repeat configuration", lambda _, a: all("repeat 25 400" in app for app in a))
    verify_key(2)
    command("screendump", filename=str(logs / "apps.ppm"))
    point(8000, 16000)
    button("left", True)
    button("left", False)
    wait("pointer focus", lambda _, a: "button Released" in a[1] and focused(a[1]))
    verify_key(1)

    key("meta_l", True)
    button("right", True)
    point(12500, 18000)
    wait("resize", lambda _, a: resize(a[1]))
    control("pause")
    paused = wait("cancel resize", lambda h, a: "seat inactive" in h and
                  not any(map(focused, a)) and [s for s in a[1] if s.startswith("size ")][-1].endswith(" false") and "blur" in a[1])
    button("right", False)
    key("meta_l", False)
    tap("a")
    point(24000, 16000)
    button("left", True)
    button("left", False)
    time.sleep(.5)  # Longer than the advertised repeat delay.
    quiet = wait("inactivity", lambda h, _: "seat inactive" in h)
    if events(quiet) != events(paused):
        raise RuntimeError("input leaked while inactive")
    control("resume")
    wait("reactivation", lambda h, a: h.count("seat active") == 2 and focused(a[1], fresh=True))
    verify_key(1)

    key("meta_l", True)
    tap("h")
    key("meta_l", False)
    verify_key(0)
    key("meta_l", True)
    key("shift", True)
    tap("r")
    key("shift", False)
    key("meta_l", False)
    wait("policy reload", lambda h, _: "configuration reloaded" in h)
    verify_key(0)

    for count, device in enumerate(("keyboard", "tablet"), 2):
        control("detach-" + device)
        wait("device loss", lambda h, a: h.count("seat inactive") == count and not any(map(focused, a)))
        control("attach")
        control("resume")
        wait("device reconnect", lambda h, a: h.count("seat active") == count + 1 and focused(a[0], fresh=True))
        verify_key(0)
    # Focus and the resized column return with the replacement.
    def width(app):
        return [s.split()[1] for s in app if s.startswith("size ")][-1]

    widths = list(map(width, wait("focus before failure", lambda _, a: focused(a[0]))))
    if len(set(widths)) < 2:
        raise RuntimeError(f"no resized column to restore: {widths}")
    control("fail-worker")
    after = wait("worker replacement", lambda h, a: "management failed" in h and
                 focused(a[0], fresh=True))
    if list(map(width, after)) != widths:
        raise RuntimeError(f"arrangement lost: {widths}, {list(map(width, after))}")
    verify_key(0)
