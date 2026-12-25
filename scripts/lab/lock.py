"""Lock both guest heads and look for anything that should be hidden."""
import time

import console
import heads
import seat

HEADER = len(b"P6\n800 600\n255\n")
PIXELS = 800 * 600
CURSOR = 48 * 48
BLACK, PURPLE, GREEN, WINDOW = (bytes.fromhex(c) for c in ("000000", "8721ad", "158561", "2266aa"))


def exercise(address, mode, control, qmp, logs):
    def host():
        return control("snapshot").split("APP ")[0]

    def apps():
        text = control("snapshot").split("LOCKER")[0]
        return [part.splitlines()[1:] for part in text.split("APP ")[1:]]

    def locker():
        return control("snapshot").split("LOCKER")[1]

    def until(label, ready, seconds=5):
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            if ready():
                return
            time.sleep(.04)
        raise RuntimeError(f"missing guest evidence for {label}")

    def screen(port):
        path = logs / f"head-{port}.ppm"
        qmp("screendump", device="lab", head=port, filename=str(path))
        return path.read_bytes()[HEADER:]

    def solid(port, color):
        # GLES rounds by one level. Pixman blends the outermost pixel of a
        # surface at scale 2 with the black behind it.
        data = screen(port)
        inner = b"".join(data[2400 * y + 3:2400 * y + 2397] for y in range(1, 599))
        # The lock screen has a cursor. Leave room for one, no larger.
        return len(data) == 3 * PIXELS and all(
            sum(inner[i::3].translate(bytes(abs(v - color[i]) > 1 for v in range(256)))) <= CURSOR
            for i in range(3))

    def hidden():
        for port in (0, 1):
            if WINDOW * 4 in screen(port):
                raise RuntimeError(f"a window shows on locked head {port}")

    def both(label, left, right):
        def ready():
            hidden()
            return solid(0, left) and solid(1, right)
        until(label, ready)

    def key(code, down):
        qmp("input-send-event", events=[dict(type="key", data=dict(
            key=dict(type="qcode", data=code), down=down))])
        time.sleep(.02)

    def press(*codes):
        for code in codes:
            key(code, True)
        for code in reversed(codes):
            key(code, False)

    def click():
        # The middle of a window on the first head.
        for axis, value in (("x", 4500), ("y", 9000)):
            qmp("input-send-event", events=[dict(type="abs", data=dict(axis=axis, value=value))])
        for down in (True, False):
            qmp("input-send-event", events=[dict(type="btn", data=dict(button="left", down=down))])

    def confirmed():
        return host().count("lock confirmed")

    def lock(expected):
        control("lock")
        until("confirmation", lambda: confirmed() == expected)
        # Each head must finish its own black frame before the confirmation.
        last = host().split("lock requested")[-1].split("lock confirmed")[0]
        if not all(f"dark {port}" in last for port in ports):
            raise RuntimeError(f"confirmed too early: {last}")

    ports = (0, 1)
    heads.connector(address, 1, True)
    until("two heads", lambda: "outputs 1400x800" in host())
    until("windows", lambda: WINDOW * 4 in screen(0))
    until("focus", lambda: any(map(seat.focused, apps())))

    def marks():
        lines = control("media-marks").splitlines()
        return lines.count("up"), lines.count("mute")

    def held(seconds):
        """Programs that one long press of volume up starts."""
        started = marks()[0]
        key("volumeup", True)
        time.sleep(seconds)
        key("volumeup", False)
        time.sleep(.2)
        return marks()[0] - started

    control("media-keys")
    press("meta_l", "shift", "r")
    until("reload", lambda: "configuration reloaded" in host())
    if held(.05) != 1 or held(1) < 3:
        raise RuntimeError(f"volume key did not repeat: {marks()}")
    press("audiomute")
    until("mute", lambda: marks()[1] == 1)

    # Frames from before the lock are still on their way to both heads.
    control("hold-flips")
    time.sleep(.2)
    control("lock")
    time.sleep(.5)
    if confirmed() or "ready" in locker():
        raise RuntimeError("confirmed without a finished frame")
    control("release-flips")
    until("first confirmation", lambda: confirmed() == 1)
    both("blank heads", BLACK, BLACK)
    before = seat.events(apps())
    press("a")
    control("lock-pair")
    both("lock surfaces", PURPLE, GREEN)

    press("a")
    control("lock-pump")
    until("locker key", lambda: "key 30" in locker())
    click()
    press("meta_l", "shift", "o")
    press("meta_l", "q")
    if held(1) < 3:
        raise RuntimeError(f"volume key did not work while locked: {marks()}")
    press("audiomute")
    press("meta_l", "ctrl", "shift", "esc")
    if mode == "ipc":
        control("fail-worker")
        until("worker replacement", lambda: "management failed" in host())
    both("lock after shortcuts", PURPLE, GREEN)
    if seat.events(apps()) != before:
        raise RuntimeError("input reached a window under the lock")

    # A head that returns has no lock surface yet. It must stay black.
    heads.connector(address, 1, False)
    until("unplug", lambda: host().count("outputs 800x600") >= 2)
    heads.connector(address, 1, True)
    until("replug", lambda: host().count("outputs 1400x800") >= 2)
    both("returned head", PURPLE, BLACK)
    control("lock-clear")
    control("lock-show")
    both("new surfaces", PURPLE, PURPLE)

    active = host().count("seat active")
    console.chord(qmp, 2)
    until("release", lambda: host().count("seat inactive") == active)
    if marks()[1] != 1:
        raise RuntimeError("an ordinary shortcut ran under the lock")
    console.chord(qmp, 1)
    until("return", lambda: host().count("seat active") == active + 1)
    both("lock after a console switch", PURPLE, PURPLE)

    # Let the pointer and the cursor settle before measuring.
    time.sleep(.3)
    idle = heads.resources(control)
    time.sleep(1.5)
    heads.check_idle(idle, idle, heads.resources(control))

    control("lock-kill")
    both("dead locker", BLACK, BLACK)
    # A leaked shortcut would replace the worker, or leave the windows behind
    # on another workspace after the unlock.
    processes = heads.resources(control).keys()
    press("a")
    press("meta_l", "ctrl", "shift", "esc")
    time.sleep(.3)
    press("meta_l", "2")
    both("still locked", BLACK, BLACK)
    if heads.resources(control).keys() != processes:
        raise RuntimeError("a shortcut replaced the window manager under the lock")
    if seat.events(apps()) != before:
        raise RuntimeError("input reached a window after the locker died")

    lock(2)
    both("takeover", BLACK, BLACK)
    control("lock-show")
    both("takeover surfaces", PURPLE, PURPLE)
    control("lock-end")
    until("windows after unlock", lambda: WINDOW * 4 in screen(0))
    taps = [app.count("key Released") for app in apps()]
    until("focus after unlock", lambda: any(map(seat.focused, apps())))
    press("a")
    until("window key", lambda: sum(a.count("key Released") for a in apps()) == sum(taps) + 1)
    # The same click that vanished under the lock has a window to reach.
    presses = sum(len(e) for e in seat.events(apps()))
    click()
    until("window click", lambda: any(
        s.startswith("button ") for e in seat.events(apps()) for s in e)
        and sum(len(e) for e in seat.events(apps())) > presses)

    # Nothing can be proven while another console is in front.
    active = host().count("seat active")
    key("volumeup", True)
    time.sleep(.6)
    console.chord(qmp, 2)
    until("second release", lambda: host().count("seat inactive") == active)
    quiet = marks()
    time.sleep(.4)
    if marks() != quiet:
        raise RuntimeError("a held key repeats while another console is in front")
    key("volumeup", False)
    control("lock")
    time.sleep(.5)
    if confirmed() != 2:
        raise RuntimeError("confirmed while another console was in front")
    console.chord(qmp, 1)
    until("confirmation after return", lambda: confirmed() == 3)
    control("lock-end")
    until("windows again", lambda: WINDOW * 4 in screen(0))

    # Nor without any display.
    for port in (0, 1):
        heads.connector(address, port, False)
    until("no heads", lambda: "outputs 0x0" in host())
    control("lock")
    time.sleep(.5)
    if confirmed() != 3:
        raise RuntimeError("confirmed without a display")
    heads.connector(address, 0, True)
    until("confirmation on a new head", lambda: confirmed() == 4)
    if not solid(0, BLACK):
        raise RuntimeError("new head shows more than the lock")
    control("lock-end")
    until("windows on the new head", lambda: WINDOW * 4 in screen(0))

    # A program may draw before the confirmation, like swaylock. It is shown
    # and gets the keyboard once the lock is proven, without another event.
    control("hold-flips")
    time.sleep(.1)
    control("lock-early")
    time.sleep(.4)
    if confirmed() != 4:
        raise RuntimeError("confirmed without a finished frame")
    control("release-flips")
    until("an early lock", lambda: confirmed() == 5)
    until("early surfaces", lambda: solid(0, PURPLE))
    press("a")
    control("lock-pump")
    until("a key for the early program", lambda: "key 30" in locker())
    control("lock-end")
    until("windows at last", lambda: WINDOW * 4 in screen(0))
