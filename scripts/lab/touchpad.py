"""Move real fingers on a virtual touchpad, through the kernel and libinput."""
import re
import time

import console
import heads


def exercise(control, qmp, logs):
    report = open(logs / "touchpad.log", "w", buffering=1)

    def apps():
        text = control("snapshot").split("LOCKER")[0]
        return [part.replace("LAB ACK", "").splitlines()[1:] for part in text.split("APP ")[1:]]

    def heard():
        return [line for app in apps() for line in app
                if line.startswith(("swipe", "pinch", "hold", "scroll", "button"))]

    def until(label, ready, seconds=5):
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            result = ready()
            if result:
                return result
            time.sleep(.04)
        raise RuntimeError(f"missing guest evidence for {label}: {heard()} {marks()}")

    def marks():
        return control("media-marks").replace("LAB ACK", "").split()

    def pad(action):
        """Return what the apps heard because of one gesture."""
        before = len(heard())
        control("pad-" + action.replace(" ", "_"))
        time.sleep(.25)
        new = heard()[before:]
        print(action, "->", new, file=report)
        return new

    def clicks(action):
        return pad(action).count("button Pressed")

    def chord(*keys):
        for down in (True, False):
            for code in keys if down else reversed(keys):
                qmp("input-send-event", events=[dict(type="key", data=dict(
                    key=dict(type="qcode", data=code), down=down))])

    def reload():
        seen = control("snapshot").count("configuration reloaded")
        chord("meta_l", "shift", "r")
        until("reload", lambda: control("snapshot").count("configuration reloaded") > seen)

    def focused():
        """The app whose last keyboard event was gaining the focus."""
        def last(app):
            return next((s for s in reversed(app) if s.startswith(("focus", "blur"))), "")
        return [i for i, app in enumerate(apps()) if last(app).startswith("focus")]

    def scrolled(events):
        found = [line.split() for line in events if line.startswith("scroll")]
        if len(found) != 1:
            raise RuntimeError(f"expected one scroll: {events}")
        return float(found[0][2]), found[0][3] == "true"

    def point():
        # Windows are 320x240 in a row of columns. Aim at the focused one.
        for x in range(2000, 32000, 3000):
            qmp("input-send-event", events=[dict(type="abs", data=dict(axis=axis, value=value))
                                            for axis, value in (("x", x), ("y", 16384))])
            time.sleep(.05)
            if any([s for s in app if s.startswith(("enter", "leave"))][-1:] and
                   [s for s in app if s.startswith(("enter", "leave"))][-1].startswith("enter")
                   for app in apps()):
                return
        raise RuntimeError("no window under the pointer")

    point()
    control("pad-on")
    time.sleep(.3)

    # Without settings, only tapping differs from libinput, and every gesture belongs to the app.
    down, inverted = scrolled(pad("move 2 0 20 300"))
    if down <= 0 or inverted:
        raise RuntimeError(f"unexpected default scrolling {down} {inverted}")
    distances = {}
    for mm in (10, 20, 40):
        events = pad(f"move 3 0 {-mm} 300")
        ends = [line.split() for line in events if line.startswith("swipe end false")]
        if "swipe begin 3" not in events or len(ends) != 1 or float(ends[0][4]) >= 0:
            raise RuntimeError(f"swipe missing in the app: {events}")
        distances[mm] = float(ends[0][4])
    print("app distance by millimetres", distances, file=report)
    events = pad("pinch 30 300")
    scale = re.search(r"pinch end false ([0-9.]+)", " ".join(events))
    if "pinch begin 2" not in events or not scale or float(scale[1]) < 1.5:
        raise RuntimeError(f"pinch missing in the app: {events}")
    events = pad("rest 3 600")
    if events[:2] != ["hold begin 3", "hold end false"]:
        raise RuntimeError(f"hold missing in the app: {events}")
    if clicks("tap") != 1:
        raise RuntimeError("tapping is off by default")

    # A reload applies to the connected touchpad.
    control("pad-config")
    reload()
    up, inverted = scrolled(pad("move 2 0 20 300"))
    if not inverted or not 1.8 * down < -up < 2.2 * down:
        raise RuntimeError(f"settings not applied: {down} {up} {inverted}")
    if clicks("tap"):
        raise RuntimeError("tapping stayed on")
    for action, want in (("move 3 0 -25 250", ["up"]), ("move 3 0 25 250", ["up", "down"])):
        if [line for line in pad(action) if line.startswith("swipe")]:
            raise RuntimeError("a bound swipe reached an app")
        until(action, lambda: marks() == want)
    start = focused()
    pad("move 3 40 0 400")
    left = until("focus to the left", lambda: focused() != start and focused())
    pad("move 3 -40 0 400")
    until("focus to the right", lambda: focused() != left)
    if "swipe begin 4" not in pad("move 4 0 -25 250"):
        raise RuntimeError("a free swipe never reached the app")

    # One that is plugged in later gets the same settings.
    control("pad-off")
    control("pad-on")
    time.sleep(.3)
    again, inverted = scrolled(pad("move 2 0 20 300"))
    if not inverted or not .8 * up > again > 1.2 * up:
        raise RuntimeError(f"settings lost on hotplug: {up} {again}")

    # So does one that returns with the console, which reopens every device.
    seen = control("snapshot").count("seat active")
    console.chord(qmp, 2)
    until("console 2", lambda: control("snapshot").count("seat inactive") >= seen)
    pad("move 3 0 -25 250")
    console.chord(qmp, 1)
    until("console 1", lambda: control("snapshot").count("seat active") == seen + 1)
    time.sleep(.3)
    if marks() != ["up", "down"]:
        raise RuntimeError("a swipe ran on another console")
    point()
    again, inverted = scrolled(pad("move 2 0 20 300"))
    if not inverted or not .8 * up > again > 1.2 * up:
        raise RuntimeError(f"settings lost on another console: {up} {again}")

    # Nothing bound runs behind the lock.
    control("lock")
    until("lock", lambda: "lock confirmed" in control("snapshot"))
    for action in ("move 3 0 -25 250", "move 3 40 0 400"):
        if pad(action):
            raise RuntimeError("a locked swipe reached an app")
    control("lock-end")
    if marks() != ["up", "down"]:
        raise RuntimeError("a swipe ran while locked")
    pad("move 3 0 -25 250")
    until("a swipe after the lock", lambda: marks() == ["up", "down", "up"])

    # Taking the defaults back undoes every setting.
    control("pad-default")
    reload()
    again, inverted = scrolled(pad("move 2 0 20 300"))
    if inverted or not .8 * down < again < 1.2 * down or clicks("tap") != 1:
        raise RuntimeError(f"defaults not restored: {down} {again}")
    time.sleep(.5)
    first = heads.resources(control)
    time.sleep(1.5)
    heads.check_idle(first, first, heads.resources(control))
    control("pad-off")
    print("touchpad:", distances, down, up, flush=True)
