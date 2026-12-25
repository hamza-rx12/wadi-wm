"""Switch both guest heads off and on, and compare the kernel's own report."""
import time

import console
import heads
import lock
import seat

BLACK, PURPLE, WINDOW = lock.BLACK, lock.PURPLE, lock.WINDOW


def exercise(address, mode, control, qmp, logs):
    def host():
        return control("snapshot").split("APP ")[0]

    def apps():
        text = control("snapshot").split("LOCKER")[0]
        return [part.splitlines()[1:] for part in text.split("APP ")[1:]]

    until = console.until

    def lit():
        """Whether the kernel drives each connector."""
        rows = [line.split() for line in control("lit").splitlines() if line.startswith("LIT ")]
        return tuple(row[2:] == ["enabled", "On"] for row in sorted(rows))

    def shows(*want):
        until(f"displays {want}", lambda: lit() == want)

    def events():
        return [line.split()[1:] for line in control("power-log").splitlines()
                if line.startswith("power ")]

    def said(index, what):
        until(f"{what} for {index}", lambda: [e[1] for e in events() if e[0] == str(index)][-1:] == [what])

    def switch(*steps):
        for index, what in steps:
            control(f"power-{index}-{what}")

    def dark():
        switch((0, "off"), (1, "off"))
        shows(False, False)

    def screen(port):
        path = logs / f"head-{port}.ppm"
        qmp("screendump", device="lab", head=port, filename=str(path))
        return path.read_bytes()

    def key(code, down):
        qmp("input-send-event", events=[dict(type="key", data=dict(
            key=dict(type="qcode", data=code), down=down))])
        time.sleep(.02)

    def move(x):
        qmp("input-send-event", events=[dict(type="abs", data=dict(axis="x", value=x))])

    def quiet(seconds=1):
        time.sleep(.2)
        idle = heads.resources(control)
        time.sleep(seconds)
        heads.check_idle(idle, idle, heads.resources(control))

    def taps():
        return sum(app.count("key Released") for app in apps())

    heads.connector(address, 1, True)
    until("two heads", lambda: "outputs 1400x800" in host())
    move(4500)
    until("windows", lambda: WINDOW * 4 in screen(0))
    until("focus", lambda: any(map(seat.focused, apps())))
    shows(True, True)
    control("power")
    if events() != [["0", "On"], ["1", "On"]]:
        raise RuntimeError(f"unexpected first report: {events()}")
    before = [screen(0), screen(1)]

    # A shortcut may switch the displays off, so its release must not undo it.
    key("shift", True)
    dark()
    said(0, "Off"), said(1, "Off")
    key("shift", False)
    quiet()
    shows(False, False)
    key("shift", True)
    shows(True, True)
    key("shift", False)
    said(0, "On"), said(1, "On")
    until("the same picture", lambda: [screen(0), screen(1)] == before)

    # Motion wakes too. With one display on, the other stays as it is.
    dark()
    move(4600)
    shows(True, True)
    switch((1, "off"))
    shows(True, False)
    move(4700)
    key("shift", True)
    key("shift", False)
    time.sleep(.3)
    shows(True, False)
    switch((1, "on"))
    shows(True, True)

    # An animated app stops when nobody can see it, at any stage of a frame.
    done = control("snapshot").count("animated")
    control("animate")
    for i in range(4):
        time.sleep(.2 + .037 * i)
        dark()
        if i == 0:
            quiet()
        key("shift", True)
        key("shift", False)
        shows(True, True)
    until("animation end", lambda: control("snapshot").count("animated") == done + 1, 30)
    # Off and on again before the frame in flight has finished.
    control("hold-flips")
    time.sleep(.1)
    switch((0, "off"), (1, "off"))
    time.sleep(.2)
    if lit() != (True, True):
        raise RuntimeError("switched off under a frame in flight")
    control("release-flips")
    shows(False, False)
    switch((0, "on"), (1, "on"), (0, "off"), (0, "on"))
    shows(True, True)

    # A lock needs no light. The first picture afterwards is the lock's.
    confirmed = lambda: host().count("lock confirmed")
    dark()
    control("lock")
    until("a lock in the dark", lambda: confirmed() == 1)
    shows(False, False)
    held = seat.events(apps())
    key("a", True)
    key("a", False)
    shows(True, True)

    def covered(color):
        for port in (0, 1):
            if WINDOW * 4 in screen(port):
                raise RuntimeError(f"a window shows on locked head {port}")
        return color * 400 in screen(0) and color * 400 in screen(1)

    until("a black lock", lambda: covered(BLACK))
    control("lock-show")
    until("the lock screen", lambda: covered(PURPLE))
    dark()
    control("lock-clear")
    move(4800)
    shows(True, True)
    until("a black lock again", lambda: covered(BLACK))
    if seat.events(apps()) != held:
        raise RuntimeError("input reached a window under the lock")
    control("lock-end")
    until("windows after unlock", lambda: WINDOW * 4 in screen(0))

    # A lock that begins with one display dark still needs the other's frame.
    switch((1, "off"))
    shows(True, False)
    control("lock")
    until("a lock with one display", lambda: confirmed() == 2)
    if "dark 0" not in host().split("lock requested")[-1].split("lock confirmed")[0]:
        raise RuntimeError("confirmed without a black frame")
    switch((1, "on"))
    shows(True, True)
    control("lock-end")
    until("windows again", lambda: WINDOW * 4 in screen(0))

    # The program that locks may ask once and then only wait for the answer.
    dark()
    time.sleep(.3)
    switch((0, "lock"))
    until("an answer in the dark", lambda: "Locked" in control("power-log"))
    if confirmed() != 3:
        raise RuntimeError("answered without a confirmation")
    switch((0, "unlock"))
    move(4850)
    shows(True, True)
    until("windows once more", lambda: WINDOW * 4 in screen(0))

    # Coming back from another console is input like any other.
    dark()
    active = host().count("seat active")
    console.chord(qmp, 2)
    until("release", lambda: host().count("seat inactive") == active)
    console.chord(qmp, 1)
    until("return", lambda: host().count("seat active") == active + 1)
    move(4900)
    shows(True, True)
    until("windows after return", lambda: WINDOW * 4 in screen(0))

    # A display that leaves while dark returns lit, and its control is over.
    switch((1, "off"))
    shows(True, False)
    heads.connector(address, 1, False)
    said(1, "failed")
    heads.connector(address, 1, True)
    until("replug", lambda: host().count("outputs 1400x800") >= 2)
    shows(True, True)
    switch((1, "off"))
    time.sleep(.2)
    shows(True, True)

    # The program is gone and everything is dark. Input is the way out.
    control("power-end")
    control("power")
    dark()
    control("power-end")
    if mode == "ipc":
        control("fail-worker")
        until("worker replacement", lambda: "management failed" in host())
    quiet()
    shows(False, False)
    released = taps()
    key("a", True)
    key("a", False)
    shows(True, True)
    until("windows at last", lambda: WINDOW * 4 in screen(0))
    until("a working keyboard", lambda: taps() == released + 1)
