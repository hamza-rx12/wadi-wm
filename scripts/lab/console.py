"""Take the seat from Wadi with real console switches inside the guest."""
import time

import heads


def chord(qmp, number):
    keys = ("ctrl", "alt", f"f{number}")
    for down in (True, False):
        for code in keys if down else reversed(keys):
            qmp("input-send-event", events=[dict(type="key", data=dict(
                key=dict(type="qcode", data=code), down=down))])
            # The console driver and Wadi read the keyboard separately.
            time.sleep(.02)


def switching(control, qmp):
    """Replace the scripted pause and resume of the older profiles."""
    def act(action):
        if action not in ("pause", "resume"):
            return control(action)
        chord(qmp, 2 if action == "pause" else 1)
        return ""
    return act


def lose(mode, control, qmp):
    """End the host or the seat manager, then use the consoles again."""
    action = "kill-host" if mode == "ipc" else "kill-seat"
    control(action)
    if action == "kill-seat":
        control("restart-seat")
    # The seat manager needs about 100 ms to restore the keyboard.
    time.sleep(.3)
    for number in (2, 1, 3):
        for _ in range(4):
            chord(qmp, number)
            time.sleep(.2)
            seen = control("console")
            if f"CONSOLE tty{number} " in seen:
                break
        else:
            raise RuntimeError(f"console stuck after {action}: {seen}")
    print(f"{action}: consoles usable", flush=True)


def exercise(address, mode, control, qmp, logs):
    heads.exercise(address, mode, switching(control, qmp), qmp, logs, resume=True, console=True)
    control("fullscreen")
    # The first round also creates what the renderer keeps afterwards.
    warm, last = busy(control, qmp), busy(control, qmp)
    control("normal")
    for pid, (fds, _, _) in warm.items():
        if abs(last[pid][0] - fds) > 1:
            raise RuntimeError(f"descriptor drift: {warm} {last}")
    print("switches during an animation:", warm, last, flush=True)
    replug(control, qmp)
    away(control, qmp)


def until(label, ready, seconds=5):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if ready():
            return
        time.sleep(.05)
    raise RuntimeError(f"missing guest evidence for {label}")


def animated(control, done):
    """The end of an animation. A busy computer may need long, but not stand still."""
    steps, since = None, time.monotonic()
    while (text := control("snapshot")).count("animated") == done:
        now, seen = time.monotonic(), text.count("animation ")
        if seen != steps:
            steps, since = seen, now
        elif now - since > 15:
            raise RuntimeError(f"an animation stands still after {steps} steps")
        time.sleep(.05)


def busy(control, qmp):
    """Switch while an application draws without a pause."""
    def seen(text):
        return control("snapshot").count(text)

    done, active, inactive = map(seen, ("animated", "seat active", "seat inactive"))
    control("animate")
    for i in range(5):
        # Uneven gaps, so the switch meets a frame in different stages.
        time.sleep(.05 + .037 * (i % 5))
        chord(qmp, 2)
        until("release", lambda: seen("seat inactive") == inactive + i + 1)
        if i == 3:
            time.sleep(.5)
            first = heads.resources(control)
            time.sleep(1.5)
            heads.check_idle(first, first, heads.resources(control))
        chord(qmp, 1)
        until("return", lambda: seen("seat active") == active + i + 1)
    animated(control, done)
    time.sleep(.5)
    return heads.resources(control)


def away(control, qmp):
    """Real keys, pointer motion and a returned console end an idle time."""
    def report():
        # Serial replies can split anywhere, so compare whole lines.
        return [line.split() for line in control("idle-log").splitlines()
                if line.startswith(("user ", "input "))]

    def state(want):
        def ready():
            last = {name: what for name, what, _ in report()}
            return last == dict(user=want, input=want)
        until(f"{want} timers", ready)

    def key():
        for down in (True, False):
            qmp("input-send-event", events=[dict(type="key", data=dict(
                key=dict(type="qcode", data="shift"), down=down))])

    def move():
        qmp("input-send-event", events=[dict(type="abs", data=dict(axis="x", value=9000))])

    control("idle")
    state("idled")
    for act in (key, move):
        act()
        state("resumed")
        state("idled")
    # Away on another console counts as away, whatever happens there.
    chord(qmp, 2)
    time.sleep(.3)
    state("idled")
    before = report()
    key()
    time.sleep(.2)
    if report() != before:
        raise RuntimeError("input on another console reached the idle timers")
    chord(qmp, 1)
    state("resumed")
    state("idled")


def replug(control, qmp):
    """A pointer may leave and return without interrupting the session."""
    pauses = control("snapshot").count("seat inactive")
    control("detach-tablet")
    control("attach")
    time.sleep(.3)
    for value in (6000, 20000):
        for axis in ("x", "y"):
            qmp("input-send-event", events=[dict(type="abs", data=dict(axis=axis, value=value))])
        time.sleep(.1)
        spot = [line for line in control("look").splitlines() if line.startswith("pointer ")]
        if value == 6000:
            first = spot
    if not spot or spot == first:
        raise RuntimeError(f"returned pointer does not move: {first} {spot}")
    if control("snapshot").count("seat inactive") != pauses:
        raise RuntimeError("losing a pointer paused the session")
