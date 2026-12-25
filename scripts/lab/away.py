"""Leave the guest alone until it locks and goes dark by itself."""
import time

import console
import heads
import lock
import seat

PURPLE, WINDOW = lock.PURPLE, lock.WINDOW


def exercise(mode, control, qmp, logs):
    def host():
        return control("snapshot").split("APP ")[0]

    def said(text):
        return host().count(text)

    def marks(word):
        return control("away-log").replace("LAB ACK", "").split().count(word)

    def until(label, ready, seconds=5):
        try:
            console.until(label, ready, seconds)
        except RuntimeError:
            print(host()[-1500:], control("away-log"), flush=True)
            raise

    def lit():
        rows = [line.split() for line in control("lit").splitlines() if line.startswith("LIT ")]
        return any(row[2:] == ["enabled", "On"] for row in rows)

    def screen():
        path = logs / "head-0.ppm"
        qmp("screendump", device="lab", head=0, filename=str(path))
        return path.read_bytes()

    def windows():
        return WINDOW * 4 in screen()

    def press(*keys):
        for down in (True, False):
            for code in keys if down else reversed(keys):
                qmp("input-send-event", events=[dict(type="key", data=dict(
                    key=dict(type="qcode", data=code), down=down))])
                time.sleep(.02)

    def configure(lock_after, dark_after, program="sh"):
        control(f"away-{lock_after}-{dark_after}-{program}")
        seen = said("configuration reloaded")
        press("meta_l", "shift", "r")
        until("reload", lambda: said("configuration reloaded") > seen)
        return time.monotonic()

    def confirmed(count):
        until(f"lock {count}", lambda: said("lock confirmed") == count)
        if windows():
            raise RuntimeError("a window shows on the locked screen")

    def unlock():
        control("away-end")
        until("windows after unlock", windows)
        time.sleep(.2)

    until("windows", windows)
    # Nothing is installed in this guest, and defaults say so once.
    if said("so Wadi cannot lock") != 1:
        raise RuntimeError("no word about the missing lock program")

    # Lock after two seconds, dark one second later, a program after three.
    # Only the last of them knows that the user was already away.
    start = configure(2, 1)
    time.sleep(1.2)
    if marks("start"):
        raise RuntimeError("locked too early")
    confirmed(1)
    took = time.monotonic() - start
    time.sleep(.4)
    if not lit():
        raise RuntimeError("dark without its own time after the lock")
    until("dark after the lock", lambda: not lit())
    until("a program behind the lock", lambda: marks("idle") == 1)
    if not 1.8 < took < 3.5:
        raise RuntimeError(f"locked after {took:.1f} s")
    time.sleep(.3)
    idle = heads.resources(control)
    time.sleep(3)
    heads.check_idle(idle, idle, heads.resources(control))
    if (marks("start"), marks("idle")) != (1, 1):
        raise RuntimeError("a time without input was handled twice")

    # Input brings the lock screen back, and the times start over.
    press("a")
    until("light", lit)
    control("lock-show")
    until("the lock screen", lambda: PURPLE * 400 in screen())
    until("dark once more", lambda: not lit())
    until("the program once more", lambda: marks("idle") == 2)
    press("a")
    until("light once more", lit)
    unlock()

    # Shortcuts, also from Lua. A second press finds the first lock.
    configure("false", "false")
    for count, code in ((2, "f1"), (3, "f3")):
        press(code)
        confirmed(count)
        press("f1")
        time.sleep(.2)
        if marks("start") != count:
            raise RuntimeError("two lock programs at once")
        press("f2")
        until("dark by a shortcut while locked", lambda: not lit())
        press("a")
        until("light after the shortcut", lit)
        unlock()
    press("f2")
    until("dark by a shortcut", lambda: not lit())
    press("a")
    until("light", lit)

    # The lock program dies. Another one takes over behind the same lock.
    press("f1")
    confirmed(4)
    control("away-kill")
    confirmed(5)
    # A key press renews the attempts. Now it cannot start. Give up soon, and try again for whoever is there.
    press("a")
    control("away-break")
    begun = marks("start")
    control("away-kill")
    until("three attempts", lambda: marks("start") == begun + 3)
    time.sleep(.5)
    if marks("start") != begun + 3 or windows():
        raise RuntimeError("a broken lock program loops or uncovers the screen")
    control("away-repair")
    press("a")
    confirmed(6)
    unlock()

    # Never lock with a program that is not there.
    configure(1, "false", "/run/absent")
    until("a refusal", lambda: said("not locking") == 1)
    press("f1")
    until("another refusal", lambda: said("not locking") >= 2)
    if said("lock requested") != 6 or not windows():
        raise RuntimeError("locked without a way back")

    # A visible inhibitor holds every time back until it is released.
    configure("false", "false")
    control("idle")
    until("the new window", lambda: "configured" in control("idle-log"))
    control("idle-inhibit")
    time.sleep(.3)
    before = said("lock requested")
    configure(1, 1)
    count = marks("idle")
    time.sleep(4)
    if said("lock requested") != before or marks("idle") != count or not lit():
        raise RuntimeError("an inhibitor did not hold the times back")
    control("idle-release")
    released = time.monotonic()
    confirmed(before + 1)
    if time.monotonic() - released < .8:
        raise RuntimeError("time under an inhibitor counted as idle")
    press("a")
    until("light", lit)
    unlock()

    # The times belong to the host. A crash or another console keeps them.
    if mode == "ipc":
        control("fail-worker")
        until("worker replacement", lambda: "restoring the window manager" in host())
    count = said("lock confirmed")
    confirmed(count + 1)
    until("dark after a crash", lambda: not lit())
    press("a")
    until("light", lit)
    unlock()
    active = said("seat active")
    console.chord(qmp, 2)
    until("release", lambda: said("seat inactive") == active)
    until("a lock behind another console", lambda: said("lock requested") == count + 2)
    console.chord(qmp, 1)
    until("return", lambda: said("seat active") == active + 1)
    confirmed(count + 2)
    press("a")
    until("light", lit)
    unlock()
    configure("false", "false")
    print("away: locked after", round(took, 2), "s", flush=True)
