"""Tell the guest that it is about to sleep, and when it must not be idle."""
import time

import console
import heads
import lock
import seat

WINDOW = lock.WINDOW


def exercise(address, mode, control, qmp, logs):
    def host():
        return control("snapshot").split("APP ")[0]

    def said(text):
        return host().count(text)

    def helper(line):
        return control("helper-log").replace("LAB ACK", "").splitlines().count(line)

    def until(label, ready, seconds=5):
        try:
            console.until(label, ready, seconds)
        except RuntimeError:
            print(host()[-1500:], control("helper-log"), flush=True)
            raise

    def lit():
        rows = [line.split() for line in control("lit").splitlines() if line.startswith("LIT ")]
        return any(row[2:] == ["enabled", "On"] for row in rows)

    def windows():
        path = logs / "head-0.ppm"
        qmp("screendump", device="lab", head=0, filename=str(path))
        return WINDOW * 4 in path.read_bytes()

    def press(*keys):
        for down in (True, False):
            for code in keys if down else reversed(keys):
                qmp("input-send-event", events=[dict(type="key", data=dict(
                    key=dict(type="qcode", data=code), down=down))])
                time.sleep(.02)

    def reload(kind):
        control(f"sleep-{kind}")
        seen = said("configuration reloaded")
        press("meta_l", "shift", "r")
        until("reload", lambda: said("configuration reloaded") > seen)

    def go(count):
        until(f"answer {count}", lambda: helper("heard G") == count)

    def woke():
        """Only once the host was told. An unlock before that locks again."""
        told = helper("said W")
        control("helper-W")
        until("the end of a sleep", lambda: helper("said W") == told + 1)

    def confirmed(count):
        until(f"lock {count}", lambda: said("lock confirmed") == count)
        if windows():
            raise RuntimeError("a window shows on the locked screen")

    def unlock():
        control("away-end")
        until("windows after unlock", windows)
        time.sleep(.2)

    until("windows", windows)
    until("the helper", lambda: helper("start") == 1)
    # The defaults find no lock program here. Sleep goes on, with a warning.
    control("helper-S")
    go(1)
    if said("sleeps without a lock") != 1:
        raise RuntimeError("no warning about an unlocked sleep")
    woke()

    # The answer has to wait for the proof that nothing is visible.
    control("away-false-false-sh")
    reload("on")
    control("hold-flips")
    time.sleep(.1)
    control("helper-S")
    until("a lock request", lambda: said("lock requested") == 1)
    time.sleep(.5)
    if helper("heard G") != 1 or said("lock confirmed"):
        raise RuntimeError("let the computer sleep before the lock")
    control("release-flips")
    confirmed(1)
    go(2)
    # Waking up is activity. It lights the display and leaves the lock.
    press("f2")
    until("dark", lambda: not lit())
    woke()
    until("light after waking", lit)
    # Already locked, so the next sleep has nothing to wait for.
    control("helper-S")
    go(3)
    if said("lock requested") != 1:
        raise RuntimeError("locked a locked screen")
    # An unlock before the computer slept is followed by one more lock.
    control("away-end")
    confirmed(2)
    unlock()
    time.sleep(.5)
    if said("lock requested") != 2 or not windows():
        raise RuntimeError("nobody can unlock while a sleep is announced")
    woke()

    # A sleep that was called off gets no answer.
    control("hold-flips")
    time.sleep(.1)
    control("helper-S")
    until("a lock request", lambda: said("lock requested") == 3)
    woke()
    time.sleep(.1)
    control("release-flips")
    confirmed(3)
    time.sleep(.3)
    if helper("heard G") != 3:
        raise RuntimeError("answered a sleep that was called off")
    unlock()

    # The program dies before the proof and cannot start again. The screen is
    # black, and nobody is left to wait for.
    control("hold-flips")
    time.sleep(.1)
    control("helper-S")
    until("a lock request", lambda: said("lock requested") == 4)
    control("away-break")
    control("away-kill")
    go(4)
    control("release-flips")
    time.sleep(.3)
    if said("lock confirmed") != 3 or windows():
        raise RuntimeError("a dead lock program confirmed or uncovered the screen")
    woke()
    control("away-repair")
    press("a")
    until("a new lock program", lambda: said("lock requested") == 5)
    confirmed(4)
    unlock()

    # From another console nothing can be proven, and nothing shows either.
    active = said("seat active")
    console.chord(qmp, 2)
    until("release", lambda: said("seat inactive") == active)
    control("helper-S")
    go(5)
    if said("lock requested") != 6 or said("lock confirmed") != 4:
        raise RuntimeError("no lock behind another console")
    woke()
    console.chord(qmp, 1)
    until("return", lambda: said("seat active") == active + 1)
    confirmed(5)
    unlock()

    # A closed lid can take the only display away first.
    heads.connector(address, 0, False)
    until("no display", lambda: "outputs 0x0" in host())
    control("helper-S")
    go(6)
    if said("lock requested") != 7:
        raise RuntimeError("no lock without a display")
    woke()
    heads.connector(address, 0, True)
    confirmed(6)
    unlock()

    # A broken lock program cannot keep the computer awake forever.
    reload("absent")
    control("helper-S")
    go(7)
    woke()
    reload("off")
    control("helper-S")
    go(8)
    woke()
    if said("lock requested") != 7 or said("sleeps without a lock") != 2:
        raise RuntimeError("wrong word about sleeping without a lock")
    # Nothing to do for the helper ends it. A later wish starts a new one, and
    # reloads never count as failures.
    for count in (2, 3, 4, 5):
        reload("none")
        until("the end of the helper", lambda: helper("end") == count - 1)
        if count % 2:
            time.sleep(1)
        reload("on")
        until("a helper on demand", lambda: helper("start") == count)

    # Programs on the bus hold idle time back, but not behind a lock.
    control("helper-I")
    time.sleep(.2)
    reload("idle")
    time.sleep(2)
    if said("lock requested") != 7:
        raise RuntimeError("locked although a program asked to stay awake")
    control("helper-R")
    released = time.monotonic()
    confirmed(7)
    if time.monotonic() - released < .8:
        raise RuntimeError("time under a request counted as idle")
    # A request does not keep the lock screen lit.
    control("helper-I")
    until("dark under a request", lambda: not lit())
    press("a")
    unlock()

    # What a dead helper said ends with it. A new one starts, up to a limit.
    time.sleep(1.5)
    if said("lock requested") != 8:
        raise RuntimeError("locked under a request after unlock")
    # From another console, a request does not count.
    active = said("seat active")
    console.chord(qmp, 2)
    until("a lock from another console", lambda: said("lock requested") == 9)
    console.chord(qmp, 1)
    until("return", lambda: said("seat active") == active + 1)
    confirmed(8)
    press("a")
    unlock()
    control("helper-crash")
    until("a new helper", lambda: helper("start") == 6)
    confirmed(9)
    press("a")
    unlock()
    reload("on")
    idle = heads.resources(control)
    time.sleep(1.5)
    heads.check_idle(idle, idle, heads.resources(control))
    if mode == "ipc":
        control("fail-worker")
        until("worker replacement", lambda: "restoring the window manager" in host())
    control("helper-S")
    confirmed(10)
    go(9)
    woke()
    unlock()
    for count in (7, 8):
        control("helper-crash")
        until("another helper", lambda: helper("start") == count)
    control("helper-crash")
    until("an end to it", lambda: said("keeps failing") == 1)
    time.sleep(.3)
    if helper("start") != 8:
        raise RuntimeError("the helper starts without a limit")
    if not lit() or not windows():
        raise RuntimeError("a failing helper disturbed the session")

    print("sleep:", helper("heard G"), "answers", flush=True)
