"""Run the guest like the console of a real computer, without its harness."""
import time

import console
import heads
import lock

WINDOW = lock.WINDOW


def exercise(address, mode, control, qmp, logs, installed=False):
    def host():
        return control("snapshot").split("APP ")[0]

    def until(label, ready, seconds=5):
        try:
            console.until(label, ready, seconds)
        except RuntimeError:
            print(host()[-2500:], flush=True)
            raise

    def layout(size):
        lines = [line for line in host().splitlines() if line.startswith("outputs ")]
        return bool(lines) and lines[-1] == f"outputs {size}"

    def windows(port):
        path = logs / f"head-{port}.ppm"
        qmp("screendump", device="lab", head=port, filename=str(path))
        return path.read_bytes().count(WINDOW * 4)

    def press(*keys):
        for down in (True, False):
            for code in keys if down else reversed(keys):
                qmp("input-send-event", events=[dict(type="key", data=dict(
                    key=dict(type="qcode", data=code), down=down))])
                time.sleep(.02)

    until("one display", lambda: layout("800x600"))
    until("windows", lambda: windows(0))
    if "direct virtio_gpu" in host():
        raise RuntimeError("this used the ports of the harness")
    # Displays keep their place, whichever leaves first.
    heads.connector(address, 1, True)
    until("two displays", lambda: layout("1600x600"))
    press("meta_l", "shift", "o")
    until("a window on the second display", lambda: windows(1))
    heads.connector(address, 0, False)
    until("the second display", lambda: layout("800x600"))
    until("windows there", lambda: windows(1))
    heads.connector(address, 0, True)
    until("both displays", lambda: layout("1600x600"))
    heads.connector(address, 1, False)
    until("the first display", lambda: layout("800x600"))
    until("windows back", lambda: windows(0))
    # The configuration names the display like the kernel does.
    before = windows(0)
    control("tty-scale")
    press("meta_l", "shift", "r")
    until("the new scale", lambda: "Virtual-1" not in host() and windows(0) not in (0, before))
    for _ in range(2):
        left = host().count("seat inactive")
        console.chord(qmp, 2)
        until("release", lambda: host().count("seat inactive") == left + 1)
        console.chord(qmp, 1)
        until("return", lambda: host().count("seat active") == left + 2)
        until("windows after the return", lambda: windows(0))
    idle = heads.resources(control)
    time.sleep(1)
    heads.check_idle(idle, idle, heads.resources(control))
    if mode == "ipc":
        # A slow answer arrives after the lock. It must not open the console.
        control("hold-worker")
        press("meta_l", "f9")
        control("lock")
        until("a lock", lambda: "lock confirmed" in host())
        control("release-worker")
        time.sleep(.5)
        if "SAMPLE" not in control("resources"):
            raise RuntimeError("a late answer ended a locked session")
        control("lock-end")
        until("windows after the lock", lambda: windows(0))
        # No window manager is left now, so the host itself knows the way out.
    # The shortcut is the normal way out.
    press("meta_l", "shift", "esc")
    control("tty-gone")
    # The trial script ends a run by its time limit, and a hung one by force.
    for kind, word in (("time", "The time is over."), ("hung", "had to be killed.")):
        report = control(f"tty-{kind}")
        if word not in report:
            raise RuntimeError(f"wrong end of a trial: {report}")
    control("tty-killed")
    for number in (2, 1):
        for _ in range(4):
            console.chord(qmp, number)
            time.sleep(.2)
            if f"CONSOLE tty{number} " in control("console"):
                break
        else:
            raise RuntimeError("the console is stuck after the trials")
    if installed:
        # The packaged command, with a setup that ships with Wadi.
        control("session")
        # The last line of the start. Earlier keys would go nowhere.
        until("the installed session", lambda: "WAYLAND_DISPLAY=" in control("session-log"), 30)
        until("its seat", lambda: "seat active" in control("session-log"), 30)
        press("meta_l", "shift", "esc")
        report = control("session-end")
        if "setup" in report or "error" in report.lower():
            raise RuntimeError(f"the installed session complained: {report}")
        if "OPEN SHELL" not in control("session-said"):
            raise RuntimeError("a normal end did not return to the shell")
        control("session-broken")
        until("a reason", lambda: "Press Enter to log out." in control("session-said"))
        # Neither of these may open the shell below.
        press("ctrl", "c")
        press("ctrl", "z")
        press("ret")
        control("session-over")
        report = control("session-said")
        if "Wadi ended with status 127" not in report or "missing/wadi-nested" not in report:
            raise RuntimeError(f"a failed start was not explained: {report}")
        if "OPEN SHELL" in report:
            raise RuntimeError("a failed session left an open shell")
        beside(control, until, press)
    print("tty: displays, scale, consoles, exit and both time limits", flush=True)


def beside(control, until, press):
    """Another desktop runs, or a login screen starts the session."""
    def started():
        # A busy computer may start a renderer for longer than usual.
        until("a session", lambda: "WAYLAND_DISPLAY=" in control("session-log")
              and "seat active" in control("session-log"), 30)

    def stopped(private):
        press("meta_l", "shift", "esc")
        report = control("session-end")
        if ("PRIVATE BUS" in report) != private:
            raise RuntimeError(f"expected private={private}: {report}")

    said = lambda word, times=1: control("session-said").count(word) >= times
    # It asks until it gets an answer it knows.
    control("session-beside")
    until("a question", lambda: said("Your choice"))
    press("x")
    press("ret")
    until("the question again", lambda: said("Your choice", 2))
    press("p")
    press("ret")
    started()
    stopped(private=True)
    control("session-beside")
    until("a question", lambda: said("Your choice"))
    press("ret")
    started()
    stopped(private=False)
    control("session-beside")
    until("a question", lambda: said("Your choice"))
    press("q")
    press("ret")
    control("session-over")
    # Neither of these asks.
    for how, private in (("private", True), ("screen", False)):
        control(f"session-{how}")
        started()
        stopped(private)
        if said("Your choice"):
            raise RuntimeError(f"session-{how} asked a question")
    control("session-screen-broken")
    control("session-over")
    if not said("Wadi ended with status 127") or said("Press Enter"):
        raise RuntimeError(f"a login screen would hang: {control('session-said')}")
