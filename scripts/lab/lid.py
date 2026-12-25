"""Close and open the lid of the guest, alone and with a second display."""
import time

import console
import heads
import lock

BLACK, WINDOW = lock.BLACK, lock.WINDOW


def exercise(address, mode, control, qmp, logs):
    def host():
        return control("snapshot").split("APP ")[0]

    def said(text):
        return host().count(text)

    def until(label, ready, seconds=5):
        try:
            console.until(label, ready, seconds)
        except RuntimeError:
            print(host()[-1500:], lit(), flush=True)
            raise

    def lit():
        rows = [line.split() for line in control("lit").splitlines() if line.startswith("LIT ")]
        return tuple(row[2:] == ["enabled", "On"] for row in sorted(rows))

    def shows(*want):
        until(f"displays {want}", lambda: lit() == want)

    def windows(port):
        path = logs / f"head-{port}.ppm"
        qmp("screendump", device="lab", head=port, filename=str(path))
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

    def locked(count):
        until(f"lock {count}", lambda: said("lock confirmed") == count)
        if said("lock requested") != count or windows(0):
            raise RuntimeError("wrong lock")

    def unlock(port):
        control("away-end")
        until("windows after unlock", lambda: windows(port))

    def layout(size):
        """The last word of the host about its displays."""
        lines = [line for line in host().splitlines() if line.startswith("outputs ")]
        return lines[-1] == f"outputs {size}"

    def switch(number, word):
        seen = said(word)
        console.chord(qmp, number)
        until(word, lambda: said(word) == seen + 1)

    # The lid was closed before Wadi started, and nobody has touched anything.
    shows(False, False)
    control("lid-open")
    until("windows", lambda: windows(0))
    control("away-false-false-sh")
    reload("on")
    shows(True, False)

    # Alone. The screen locks and goes dark at once, and costs nothing then.
    control("lid-close")
    shows(False, False)
    locked(1)
    idle = heads.resources(control)
    time.sleep(1)
    heads.check_idle(idle, idle, heads.resources(control))
    control("lid-open")
    shows(True, False)
    if windows(0):
        raise RuntimeError("opening the lid unlocked the screen")
    unlock(0)
    # The computer can wake up closed. A key still leads out of the dark.
    control("lid-close")
    locked(2)
    # Opened and closed at once, it goes dark again.
    control("lid-blink")
    time.sleep(.5)
    shows(False, False)
    control("helper-S")
    until("an answer", lambda: "heard G" in control("helper-log"))
    control("helper-W")
    until("the end of a sleep", lambda: "said W" in control("helper-log"))
    time.sleep(.3)
    shows(False, False)
    press("a")
    shows(True, False)
    control("lid-open")
    unlock(0)
    control("lid-quick")
    # Four changes at once may count as one or as none.
    time.sleep(.5)
    shows(True, False)
    count = said("lock requested")
    if count != 2:
        locked(count)
        unlock(0)

    # With another display, the windows move there and nothing locks.
    heads.connector(address, 1, True)
    until("two displays", lambda: layout("1400x800"))
    for _ in range(2):
        control("lid-close")
        until("one display", lambda: layout("600x800"))
        shows(False, True)
        until("windows on the other display", lambda: windows(1))
        control("lid-open")
        until("both displays", lambda: layout("1400x800"))
        shows(True, True)
        # They stay there, as after any display that returns, see decision 0002.
        time.sleep(.2)
        if not windows(1) or windows(0):
            raise RuntimeError("windows moved when the lid opened")
    control("lid-quick")
    time.sleep(.5)
    shows(True, True)
    if said("lock requested") != count:
        raise RuntimeError("locked although another display was on")

    # Closing the lid is no reason to light a dark display.
    press("f2")
    shows(False, False)
    control("lid-close")
    until("one display", lambda: layout("600x800"))
    time.sleep(.3)
    shows(False, False)
    press("a")
    shows(False, True)
    control("lid-open")
    until("both displays", lambda: layout("1400x800"))
    shows(True, True)

    # The other display leaves a closed computer, and returns.
    control("lid-close")
    shows(False, True)
    heads.connector(address, 1, False)
    until("the panel alone", lambda: layout("800x600"))
    count += 1
    locked(count)
    shows(False, False)
    lines = host().splitlines()
    last = max(i for i, line in enumerate(lines) if line == "outputs 800x600")
    if lines[last:].index("display 0 off") > lines[last:].index("lock requested"):
        raise RuntimeError("the panel came back lit under a closed lid")
    heads.connector(address, 1, True)
    until("the other display", lambda: layout("600x800"))
    shows(False, True)
    if windows(1):
        raise RuntimeError("a new display shows a locked window")
    unlock(1)
    control("lid-open")
    until("both displays", lambda: layout("1400x800"))

    # The lid moves while another console is active. This is also how a lid
    # that is closed at the start looks, because every device is opened anew.
    switch(2, "seat inactive")
    control("lid-close")
    switch(1, "seat active")
    until("a closed lid after the return", lambda: layout("600x800"))
    shows(False, True)
    switch(2, "seat inactive")
    switch(1, "seat active")
    time.sleep(.3)
    shows(False, True)
    if not layout("600x800"):
        raise RuntimeError("the panel came back under a closed lid")
    switch(2, "seat inactive")
    control("lid-open")
    switch(1, "seat active")
    until("an open lid after the return", lambda: layout("1400x800"))
    shows(True, True)

    if mode == "ipc":
        control("fail-worker")
        until("worker replacement", lambda: "restoring the window manager" in host())

    # Turned off, the lid does nothing. The setting applies at once.
    control("lid-close")
    until("one display", lambda: layout("600x800"))
    reload("nolid")
    until("both displays", lambda: layout("1400x800"))
    control("lid-open")
    heads.connector(address, 1, False)
    until("the panel alone", lambda: layout("800x600"))
    control("lid-close")
    time.sleep(.5)
    shows(True, False)
    if said("lock requested") != count or not windows(0):
        raise RuntimeError("the lid acts although it is turned off")
    print("lid:", count, "locks", flush=True)
