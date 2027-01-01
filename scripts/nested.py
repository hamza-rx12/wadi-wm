"""Exercise the nested host entirely inside a disposable headless Sway."""
from contextlib import contextmanager, ExitStack, suppress
import argparse
import fcntl
import json
import struct
import re
import shutil
import signal
import socket as socketlib
import os
from pathlib import Path
from types import SimpleNamespace
import subprocess
import tempfile
import termios
import time


def until(probe):
    deadline = time.monotonic() + 6
    while time.monotonic() < deadline:
        result = probe()
        if result:
            return result
        time.sleep(0.04)
    raise RuntimeError(f"timeout waiting for {probe}")


@contextmanager
def run(env, *cmd, stdout=None, stderr=None):
    with subprocess.Popen(cmd, env=env, stdin=subprocess.PIPE, stdout=stdout, stderr=stderr) as proc:
        try:
            yield proc
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    raise


def listens(path):
    """Whether a program accepts connections there. The socket exists before that."""
    with socketlib.socket(socketlib.AF_UNIX) as client:
        return path.is_socket() and client.connect_ex(str(path)) == 0


def screenshot(env):
    ppm = subprocess.check_output(["grim", "-t", "ppm", "-"], env=env, timeout=3)
    header, size, depth, data = ppm.split(b"\n", 3)
    assert (header, size, depth) == (b"P6", b"1280 720", b"255")
    return data


PANEL = b"/wadi/target/release/wadi-panel"


def panels_of(host):
    """The programs that show a mistake, at most one."""
    return [pid for pid, line in children(host).items() if line[0] == PANEL]


def workers(host):
    """One process with a worker, and none when it is embedded."""
    own = Path(f"/proc/{host.pid}/cmdline").read_bytes().split(b"\0")

    def named():
        # A program that just starts still has our name or none, and one that
        # has just ended has none until the host notices.
        found = children(host)
        return [found] if all(line not in ([b""], own) for line in found.values()) else None

    # A panel shows a mistake in a configuration, and can leave at any moment.
    found = {pid: line for pid, line in until(named)[0].items() if line[0] != PANEL}
    assert all(b"--internal-worker" in line for line in found.values()), found
    return list(found)


@contextmanager
def session(root, outer, *extra, stderr=None, binary="target/release/wadi-nested"):
    log = root / "host"
    mode = outer.get("TEST_MODE")
    flags = [f"--wm-mode={mode}"] if mode else []
    with log.open("wb") as out, run(outer, binary, *flags, *extra, stdout=out, stderr=stderr) as host:
        address = until(lambda: log.read_text().strip())
        assert address.startswith("WAYLAND_DISPLAY=/tmp/wadi-")
        socket = Path(address.split("=", 1)[1])
        assert socket.is_socket() and str(socket) != outer["WAYLAND_DISPLAY"]
        assert socket.parent.stat().st_mode & 0o777 == 0o700
        inner = dict(outer, WAYLAND_DISPLAY=str(socket), WADI_TEST_SOCKET=str(socket),
                     XDG_RUNTIME_DIR=str(socket.parent))
        # The configuration may have started programs already, and the worker of
        # a broken plugin is being replaced.
        engines = []

        def started():
            engines[:] = [pid for pid, line in children(host).items() if b"--internal-worker" in line]
            return len(engines) == (0 if mode == "embedded" else 1)

        until(started)
        # Its window starts small. The outer display then gives it the whole screen.
        until(lambda: screenshot(dict(outer, PATH=os.environ["PATH"]))[-3:] != bytes(3))
        if "WADI_NESTED_FIXTURE" in outer:
            until(lambda: calm(root, host))  # The configuration is in use from now on.
        yield host, inner
        ticks = lambda: sum(map(int, Path(f"/proc/{host.pid}/stat").read_text().split()[13:15]))
        ended = ticks()

        def rests_after_exit():
            before = ticks()
            time.sleep(0.3)
            return ticks() == before

        # Closing the last windows can take a while, but not much work.
        until(rests_after_exit)
        assert ticks() - ended < 100, ("host still busy after exit", ticks() - ended)
        host.terminate()
        assert host.wait(timeout=3) == 0
        assert not socket.parent.exists()
        assert all(not Path(f"/proc/{pid}").exists() for pid in engines)


def lifecycle(root, outer):
    with session(root, outer) as (_, inner):
        blue = bytes.fromhex("2266aa")
        trace = root / "xdg"
        with trace.open("wb") as events, run(
            inner, "target/release/examples/test-xdg", "--frame", stdout=events
        ) as client:
            until(lambda: trace.read_text().splitlines() == ["configured", "frame"])
            until(lambda: screenshot(outer).count(blue) == 320 * 240)
            client.stdin.close()
            assert client.wait(timeout=3) == 0
        until(lambda: blue not in screenshot(outer))
        print("PASS private socket, configure, frame, 320x240 pixels, disconnect and shutdown")


COLORS = ("aa1122", "22bb33", "3344cc")


def packet(host, op, a, b=0):
    """Give the host one input. It has handled it before it reads anything later of an app."""
    host.stdin.write(struct.pack("<BHH", op, a, b))
    host.stdin.flush()
    deadline = time.monotonic() + 6
    while any(fcntl.ioctl(host.stdin, termios.FIONREAD, bytes(4))) and host.poll() is None:
        assert time.monotonic() < deadline, "the host does not read its input"
        time.sleep(.0002)


def chord(host, *keys):
    for code in keys:
        packet(host, 0, code, 1)
    for code in reversed(keys):
        packet(host, 0, code)


def widths(outer):
    data = screenshot(outer)
    row = data[1280*350*3:1280*351*3]
    return [row.count(bytes.fromhex(c)) for c in COLORS]


def negotiation(root, outer):
    trace = root / "delayed"
    blue = bytes.fromhex("2266aa")
    with session(root, outer) as (host, inner), trace.open("wb") as events, run(
        inner, "target/release/examples/test-xdg", "--frame", stdout=events
    ) as client:
        packet(host, 1, 1)
        until(lambda: screenshot(outer).count(blue) == 320 * 240)
        client.stdin.write(b"hold\n")
        client.stdin.flush()
        until(lambda: "armed" in trace.read_text())
        chord(host, 125, 13)
        until(lambda: "holding 685x696" in trace.read_text())
        assert screenshot(outer).count(blue) == 320 * 240
        chord(host, 125, 12)
        until(lambda: "holding 621x696" in trace.read_text())
        client.stdin.write(b"resume\n")
        client.stdin.flush()
        until(lambda: screenshot(outer).count(blue) == 621 * 696)
        client.stdin.write(b"hold\n")
        client.stdin.flush()
        until(lambda: trace.read_text().count("armed") == 2)
        chord(host, 125, 12)
        until(lambda: "holding 557x696" in trace.read_text())
        until(lambda: screenshot(outer).count(blue) == 557 * 696)
        check_repaint(root, outer, host, held=True)
        client.stdin.close()
        assert client.wait(timeout=3) == 0
        print("PASS delayed and superseded configure, actual size and oversized clip")


@contextmanager
def trio(root, outer, mouse=False):
    with session(root, outer) as (host, inner), ExitStack() as stack:
        packet(host, 1, 1)
        prefix = "mouse" if mouse else "keys"
        logs = [root / f"{prefix}-{i}" for i in range(3)]
        for log in logs:
            log.write_bytes(b"")
        clients = []
        setup = r'stty raw -echo && printf "\033[?1003h\033[?1006h"' if mouse else "stty -echo"
        for i, color in enumerate(COLORS):
            clients.append(stack.enter_context(run(
                inner, "foot", "-d", "error", "-o", f"colors-dark.background={color}",
                "timeout", "45", "sh", "-c", setup + ' && exec cat > "$1"',
                "record", logs[i])))
            until(lambda: logs[i].exists() and widths(outer)[i] > 560)
        yield host, logs, clients


def terminals(root, outer):
    with trio(root, outer) as (host, logs, clients):
        assert len(workers(host)) == (0 if outer.get("TEST_MODE") == "embedded" else 1)
        until(lambda: widths(outer)[0] == 0)
        chord(host, 30)
        chord(host, 28)
        until(lambda: logs[2].read_bytes() == b"a\n")
        chord(host, 125, 35)  # Super+H
        chord(host, 125, 35)
        until(lambda: widths(outer)[2] == 0)
        chord(host, 48)
        chord(host, 28)
        until(lambda: logs[0].read_bytes() == b"b\n")
        chord(host, 125, 38)  # Super+L
        chord(host, 125, 13)  # Super+Equal
        until(lambda: widths(outer)[1] > 660 and 450 < widths(outer)[0] < 590)
        chord(host, 46)
        chord(host, 28)
        until(lambda: logs[1].read_bytes() == b"c\n")
        chord(host, 125, 16)  # Super+Q
        until(lambda: clients[1].poll() is not None and widths(outer)[1] == 0)
        clients[0].terminate()
        clients[0].wait(timeout=3)
        until(lambda: widths(outer)[0] == 0 and widths(outer)[2] > 560)
        chord(host, 32)
        chord(host, 28)
        until(lambda: logs[2].read_bytes() == b"a\nd\n")
        chord(host, 125, 42, 1)  # Stop management only
        chord(host, 125, 16)
        time.sleep(0.2)
        assert host.poll() is None and clients[2].poll() is None and widths(outer)[2] > 560
        until(lambda: status(root, host)[-1] == 0 and not workers(host))
        chord(host, 125, 29, 42, 1)
        until(lambda: status(root, host)[1:] == (0, 0, 1, 1))
        assert len(workers(host)) == (0 if outer.get("TEST_MODE") == "embedded" else 1)
        chord(host, 18)
        chord(host, 28)
        until(lambda: logs[2].read_bytes() == b"a\nd\ne\n")
        print("PASS three Foot clients, reverse, clip, resize, focus, close, independent exit, stop and recovery")


def pointer(root, outer):
    left, right = 0x110, 0x111
    with trio(root, outer, mouse=True) as (host, logs, clients):
        def counts():
            path = root / "host"
            before = len(path.read_text().splitlines())
            packet(host, 4, 0)
            until(lambda: len(path.read_text().splitlines()) > before)
            return tuple(map(int, path.read_text().splitlines()[-1].split()[1:]))

        def motion(x, y=350):
            packet(host, 2, x, y)

        def button(code, pressed):
            packet(host, 3, code, pressed)

        def drag(code, start, end, release=True):
            motion(*start)
            packet(host, 0, 125, 1)
            button(code, True)
            motion(*end)
            if release:
                button(code, False)
            packet(host, 0, 125)

        def span(index):
            data = screenshot(outer)[1280*350*3:1280*351*3]
            rgb = bytes.fromhex(COLORS[index])
            return data.find(rgb) // 3, data.count(rgb)

        def click(x, index):
            until(lambda: calm(root, host))  # It lands on what is drawn there.
            seen = [log.read_bytes().count(b"\x1b[<0;") for log in logs]
            motion(x)
            button(left, True)
            button(left, False)
            seen[index] += 2  # SGR reports both press and release
            until(lambda: [log.read_bytes().count(b"\x1b[<0;") for log in logs] == seen)

        until(lambda: widths(outer)[0] == 0 and calm(root, host))
        baseline = counts()[0]
        for x in range(0, 1280, 5):
            motion(x)
        assert counts()[0] == baseline
        until(lambda: all(b"\x1b[<35;" in log.read_bytes() for log in logs[1:]))
        assert not logs[0].read_bytes()
        click(200, 1)
        chord(host, 30)
        until(lambda: b"a" in logs[1].read_bytes())
        assert b"a" not in logs[2].read_bytes()

        # An ordinary press keeps its recipient while crossing into the next tile.
        motion(200)
        button(left, True)
        motion(950)
        button(left, False)
        until(lambda: logs[1].read_bytes().count(b"\x1b[<0;") == 4)
        assert b"\x1b[<0;" not in logs[2].read_bytes()
        click(950, 2)
        chord(host, 125, 13)
        until(lambda: 450 < widths(outer)[1] < 590)
        click(2, 1)
        chord(host, 48)
        until(lambda: b"b" in logs[1].read_bytes())
        # Restore the pair, then detach the right terminal across the left.
        click(950, 2)
        chord(host, 125, 11)
        until(lambda: calm(root, host) and widths(outer)[2] in range(610, 622))
        old_x, old_width = span(2)
        drag(left, (950, 350), (650, 350))
        until(lambda: span(2) == (old_x - 300, old_width))
        # Focus a visible tile, then click the overlapping float's border.
        # It takes focus without delivering the click to either terminal.
        click(200, 0)
        before = [log.read_bytes().count(b"\x1b[<0;") for log in logs]
        until(lambda: span(2)[0] > old_x - 300)  # raised tile covers the left edge
        motion(old_x - 300 + old_width)
        button(left, True)
        button(left, False)
        chord(host, 46)
        until(lambda: b"c" in logs[2].read_bytes())
        assert before == [log.read_bytes().count(b"\x1b[<0;") for log in logs]
        click(450, 2)
        drag(right, (800, 500), (650, 400))
        until(lambda: calm(root, host) and 440 < widths(outer)[2] < 490)
        settled = span(2)
        time.sleep(0.2)
        released = counts()
        motion(1200)
        time.sleep(0.2)
        assert counts()[0] == released[0] and span(2) == settled
        drag(left, (500, 350), (570, 350), release=False)
        until(lambda: span(2)[0] == settled[0] + 70)
        packet(host, 1, 0)
        packet(host, 1, 1)
        motion(900)
        button(left, False)
        time.sleep(0.2)
        assert span(2)[0] == settled[0] + 70
        # A workspace switch also invalidates a live grab, even while the
        # outer seat stays active. A late release must not reach the client.
        drag(left, (500, 350), (520, 350), release=False)
        until(lambda: span(2)[0] == settled[0] + 90)
        chord(host, 125, 3)
        until(lambda: widths(outer) == [0, 0, 0])
        motion(950)
        button(left, False)
        chord(host, 125, 2)
        until(lambda: span(2)[0] == settled[0] + 90)
        drag(right, (600, 400), (630, 420), release=False)
        until(lambda: span(2)[1] > settled[1] + 10)
        clients[2].terminate()
        clients[2].wait(timeout=3)
        until(lambda: widths(outer)[2] == 0)
        motion(300)
        button(right, False)
        click(300, 0)
        rest(root, host)
        idle = counts()
        time.sleep(0.3)
        assert counts() == idle
        print("PASS 256 motions with zero policy calls, grab recipients, clipped edge, overlap, move, resize, focus interruption, grabbed exit and idle")


def query(root, host, op, expected):
    path = root / "host"
    before = len(path.read_text().splitlines())
    packet(host, op, 0)
    until(lambda: len(path.read_text().splitlines()) > before)
    label, *data = path.read_text().splitlines()[-1].split()
    assert label == expected
    return tuple(map(int, data))


def check_repaint(root, outer, host, held=False):
    """Compare a settled incremental frame with a fresh full draw of the same scene.

    An app can hold back its new size on purpose, and then it is never calm.
    """
    until(lambda: held or calm(root, host))
    before = query(root, host, 6, "metrics")[3]
    pixels = screenshot(outer)
    packet(host, 10, 0)
    until(lambda: query(root, host, 6, "metrics")[3] > before)
    assert screenshot(outer) == pixels, "full repaint changed settled pixels"


def status(root, host):
    return query(root, host, 5, "wm")


def calm(root, host):
    """Whether the picture is final at this moment.

    The window manager has answered, no saved file waits to be looked at, every
    window in sight has drawn the size it got last, and Wadi has shown that. Two
    equal pictures in a row prove less, since an app on a busy computer can take
    longer than that. What an app draws by itself is not known here. After a
    reload it also means that the new settings are in use, since the worker logs
    one before its answer arrives.
    """
    return query(root, host, 22, "waiting") == (0,)


def rest(root, host):
    """Wait until nothing happened for a while. A busy computer draws late."""
    last, since = None, 0

    def still():
        nonlocal last, since
        # Without the wakes, since each of these questions is one.
        now = query(root, host, 6, "metrics")[1:]
        if now != last:
            last, since = now, time.monotonic()
        return time.monotonic() - since > .3
    until(still)


def sync(app, log):
    """Wait until test-xdg has seen everything that the host sent it so far."""
    before = log.read_text().count("synced")
    app.stdin.write(b"sync\n")
    app.stdin.flush()
    until(lambda: log.read_text().count("synced") > before)


@contextmanager
def measure(root, host, name, *, idle=False, actions=0):
    pids = [host.pid, *workers(host)]
    if idle:
        drawn = query(root, host, 6, "metrics")[2]
        rest(root, host)
        drawn = query(root, host, 6, "metrics")[2] - drawn
        assert drawn < 60, f"{drawn} frames before it came to rest"

    def snapshot():
        counters = query(root, host, 6, "metrics")
        ticks = sum(sum(map(int, Path(f"/proc/{pid}/stat").read_text().split()[13:15]))
                    for pid in pids)
        return (*counters, ticks)

    before = snapshot()
    start = time.monotonic()
    yield
    elapsed = time.monotonic() - start
    values = [b - a for a, b in zip(before, snapshot())]
    values[0] -= 1  # Exclude the wake for the observation itself.
    print(name, f"{elapsed:.3f}s", *values)
    _, _, redraws, swaps, events, updates, proposals, lua, _ = values
    assert events == updates == proposals == actions
    if not actions:
        assert lua == 0
    if idle:
        assert values[1:4] == [0, 0, 0]
    elif name == "pixels":
        assert swaps == 12
    elif name in ("motion", "interrupt"):
        # 400 ms are 24 frames. A slow computer draws fewer, never more.
        assert 2 < swaps <= redraws < 20 + 20 * actions and lua == actions * 2
    else:
        assert swaps > 0


def small(root, name):
    """An example configuration with windows of 320 x 200, whatever the screen."""
    source = Path(f"examples/{name}.lua").read_text()
    line = "wm.snap_distance = 12\n"
    assert source.count(line) == 1
    folder = root / "small"
    if not folder.exists():
        shutil.copytree("share/wadi/plugins", folder / "plugins")
    path = folder / f"{name}.lua"
    path.write_text(source.replace(line, line + """
wm.natural_size = false
wm.default_width = { pixels = 320 }
wm.default_height = { pixels = 200 }
"""))
    return path


def pacing(root, outer):
    print("phase seconds wakes timed_waits redraws swaps events updates proposals lua ticks",
          os.sysconf("SC_CLK_TCK"), "Hz")
    config = small(root, "floating")
    config.write_text(config.read_text()
                      + '\nwadi.animation{enabled=true,duration=400,easing="linear"}\n')
    trace = root / "frames"
    with session(root, outer, "--config", config) as (host, inner), trace.open("wb") as out, run(
        inner, "target/release/examples/test-xdg", "--frame", stdout=out
    ) as client:
        packet(host, 1, 1)
        until(lambda: trace.read_text().count("frame") == 1)
        with measure(root, host, "idle", idle=True):
            time.sleep(2)
        with measure(root, host, "pixels"):
            for i in range(12):
                client.stdin.write(b"repaint\n")
                client.stdin.flush()
                until(lambda: trace.read_text().count("frame") == i + 2)

        def left():
            data = screenshot(outer)
            purple = bytes.fromhex("8844dd")
            assert data.count(purple) == 316 * 196, data.count(purple)
            return data.find(purple) // 3 % 1280

        start = left()
        with measure(root, host, "motion", actions=1):
            chord(host, 125, 42, 38)
            until(lambda: calm(root, host))
            assert left() == start + 32
        with measure(root, host, "interrupt", actions=2):
            chord(host, 125, 42, 35)
            until(lambda: start < left() < start + 32)
            chord(host, 125, 42, 38)
            until(lambda: calm(root, host))
            assert left() == start + 32
        with measure(root, host, "settled", idle=True):
            time.sleep(2)
    with trio(root, outer) as (host, _, _):
        rest(root, host)
        with measure(root, host, "resize", actions=1):
            chord(host, 125, 13)
            until(lambda: widths(outer)[2] > 660 and calm(root, host))


def damage(root, outer):
    import random

    # Hold both activation configures so a later client repaint cannot
    # hide an incorrect border. Compare each focus state before releasing.
    with session(root, outer) as (host, inner), ExitStack() as stack:
        packet(host, 1, 1)
        for i in range(2):
            path = root / f"held-{i}"
            client = stack.enter_context(run(inner, "target/release/examples/test-xdg",
                                            "--frame", stdout=stack.enter_context(path.open("wb"))))
            until(lambda: "frame" in path.read_text())
            client.stdin.write(b"hold\n")
            client.stdin.flush()
            until(lambda: "armed" in path.read_text())
        for key in (35, 38, 35, 38):
            swaps = query(root, host, 6, "metrics")[3]
            chord(host, 125, key)
            until(lambda: query(root, host, 6, "metrics")[3] > swaps)
            check_repaint(root, outer, host, held=True)
        print("PASS border pixels while both clients withhold activation commits")

    rng = random.Random(732)
    with trio(root, outer) as (host, _, _):
        for _ in range(24):
            chord(host, 125, rng.choice((35, 38, 12, 13)))
            until(lambda: status(root, host)[1:] == (0, 0, 3, 1) and calm(root, host))
            rest(root, host)  # Foot draws its cursor anew for the focus.
            check_repaint(root, outer, host)
        print("PASS 24 incremental/full RGB comparisons for focus, scrolling and resize")


def kill(pid):
    """End a verified worker of ours, even one that is stopped."""
    fd = os.pidfd_open(pid)
    try:
        assert b"--internal-worker" in Path(f"/proc/{pid}/cmdline").read_bytes()
        signal.pidfd_send_signal(fd, signal.SIGKILL)
    finally:
        os.close(fd)


def replaced(root, host, pid):
    """Wait until another worker does the work of this one.

    The host can notice a dead worker late, and it has no shortcuts until the
    next one answers.
    """
    until(lambda: not Path(f"/proc/{pid}").exists())
    until(lambda: status(root, host)[-1] and calm(root, host))


def crash(root, host):
    pid, = workers(host)
    kill(pid)
    replaced(root, host, pid)


def restore(root, outer):
    ipc = outer.get("TEST_MODE") != "embedded"
    errors = root / "errors"
    # A plugin command that fails, and a plugin that fails on every window.
    for name, old, new in [
        ("faulty", 'if name == "bring_to_front" then', 'if name == "bring_to_front" then error("planted")'),
        ("hopeless", 'if kind == "open" then', 'if kind == "open" then error("planted")')]:
        shutil.copytree("share/wadi/plugins", root / name / "plugins")
        policy = root / name / "plugins/floating/init.lua"
        text = policy.read_text()
        assert text.count(old) == 1
        policy.write_text(text.replace(old, new))
        shutil.copy("examples/floating.lua", root / name / "init.lua")

    @contextmanager
    def desk(config, count=3, **options):
        with errors.open("wb") as err, session(root, outer, "--config", config, stderr=err, **options) as (host, inner), \
             ExitStack() as stack:
            packet(host, 1, 1)
            packet(host, 7, 1)  # Two monitors.

            def add(i):
                clients.append(stack.enter_context(run(
                    inner, "foot", "-d", "error", "-o", f"colors-dark.background={COLORS[i]}",
                    "--window-size-pixels", "384x400", "sleep", "60")))
                until(lambda: idle() and status(root, host)[3] == len(clients))
                until(lambda: bytes.fromhex(COLORS[i]) in screenshot(outer))

            idle = lambda: calm(root, host)
            clients = []
            for i in range(count):
                add(i)
            yield host, clients, add, idle

    def still():
        """The picture once nothing draws any more, also no text cursor."""
        rest(root, host)
        return screenshot(outer)

    keys = {
        # Resize, stack, float, and move one window to another workspace.
        "init": [(125, 35), (125, 12), (125, 26), (125, 42, 57), (125, 38)],
        "floating-rust": [(125, 42, 38), (125, 42, 38)],
        "floating": [(125, 42, 38), (125, 42, 38)],
    }
    if ipc:
        for name, chords in keys.items():
            with desk(f"examples/{name}.lua") as (host, clients, add, idle):
                plain = still()
                for chord_ in chords:
                    chord(host, *chord_)
                    until(idle)
                before = still()
                assert before != plain
                crash(root, host)
                assert still() == before, name
                # The user's shortcuts still work and change the layout.
                chord(host, *chords[0])
                until(idle)
                if name != "init":
                    assert still() != before
                assert "restoring the window manager" in errors.read_text()
                assert "fresh arrangement" not in errors.read_text()
        print("PASS each window manager returns after SIGKILL with the same picture")

        # A package update replaces the file of a running session.
        binary = root / "wadi-nested"
        for how in ("replaced", "removed"):
            shutil.copy("target/release/wadi-nested", binary)
            with desk("examples/floating.lua", 1, binary=binary) as (host, clients, add, idle):
                before = still()
                binary.unlink()
                if how == "replaced":
                    binary.write_text("another version")
                crash(root, host)
                assert still() == before, how
            binary.unlink(missing_ok=True)
        print("PASS the window manager returns after an update of the program")

        for name in keys:
            with desk(f"examples/{name}.lua") as (host, clients, add, idle):
                still()
                until(idle)
                shot = still()
                # foot may draw a title bar, so aim below it.
                x, y, _, _ = bounds(shot, bytes.fromhex(COLORS[2]))
                y += 30
                packet(host, 2, x + 30, y + 30)
                packet(host, 0, 125, 1)
                packet(host, 3, 0x110, 1)
                packet(host, 2, x + 60, y + 50)
                until(idle)
                moved = until(lambda: (s := still()) != shot and s)
                crash(root, host)
                packet(host, 2, x + 120, y + 90)
                packet(host, 3, 0x110)
                packet(host, 0, 125)
                packet(host, 2, x + 60, y + 50)
                until(idle)
                assert still() == moved, name
        print("PASS a drag ends where the crash left it, without a stuck button")

        with desk("examples/floating.lua", 2) as (host, clients, add, idle):
            before = still()
            pid, = workers(host)
            fd = os.pidfd_open(pid)
            signal.pidfd_send_signal(fd, signal.SIGSTOP)
            os.close(fd)
            clients[0].terminate()
            clients[0].wait(timeout=3)
            until(lambda: status(root, host)[3] == 1)
            chord(host, 125, 42, 38)  # Lost with the worker that never saw it.
            kill(pid)
            replaced(root, host, pid)
            after = still()
            assert bytes.fromhex(COLORS[0]) not in after
            second = bytes.fromhex(COLORS[1])
            # The terminal may draw its text cursor differently.
            assert bounds(after, second) == bounds(before, second)
            clients.pop(0)
            add(2)
        print("PASS windows that closed during the outage are gone, the rest stay in place")

        with desk("examples/floating.lua", 1) as (host, clients, add, idle):
            seen = set()
            for _ in range(2):
                pid, = workers(host)
                seen.add(pid)
                kill(pid)
                replaced(root, host, pid)
            pid, = workers(host)
            seen.add(pid)
            kill(pid)
            until(lambda: not Path(f"/proc/{pid}").exists() and status(root, host)[-1] == 0)
            time.sleep(0.5)
            assert not workers(host) and len(seen) == 3
            assert clients[0].poll() is None
            text = errors.read_text()
            assert [text.count(s) for s in ("restoring the", "using default", "stopped, press")] == [1, 1, 1], text
            chord(host, 125, 29, 42, 1)
            until(lambda: status(root, host)[1:] == (0, 0, 1, 1))
        print("PASS a crash loop ends after two restarts and waits for the shortcut")

    with desk(root / "faulty/init.lua") as (host, clients, add, idle):
        chord(host, 125, 42, 38)
        until(idle)
        before = still()
        chord(host, 125, 57)
        until(lambda: "restoring the" in errors.read_text() and idle() and status(root, host)[-1])
        assert still() == before
        chord(host, 125, 42, 38)
        until(idle)
        until(lambda: still() != before)
    # Each load is followed by a look at its files, since one can have changed
    # meanwhile. That look must not end the defaults. Only a save can be the fix.
    for name in ("one", "two"):
        setup = root / f"faulty/setups/{name}/init.lua"
        setup.parent.mkdir(parents=True)
        setup.write_text("local w = require('wadi')\nw.use(w.plugin('floating'))\n"
                         "w.bind('Super+Space', w.focus_left)\n")
    policy = root / "faulty/plugins/floating/init.lua"
    line = 'elseif kind == "navigate" then'
    assert policy.read_text().count(line) == 1
    policy.write_text(policy.read_text().replace(line, line + ' error("planted")'))
    config = root / "faulty/switch.lua"
    config.write_text("local w = require('wadi')\nw.setup('one')\nw.bind('Super+F2', w.switch_setup('two'))\n")
    with desk(config, 1) as (host, clients, add, idle):
        chord(host, 125, 57)
        until(lambda: "restoring the" in errors.read_text() and idle() and status(root, host)[-1])
        # That look comes 75 ms after the load. Both shortcuts arrive at once, so
        # that a slow test cannot be too late for it. Another setup still knows a
        # shortcut of Wadi, but not one of a plugin.
        keys = [(125, 1), (60, 1), (60, 0), (57, 1), (57, 0), (125, 0)]
        host.stdin.write(b"".join(struct.pack("<BHH", 0, *key) for key in keys))
        host.stdin.flush()
        until(lambda: "using default scrolling" in errors.read_text())
        rest(root, host)
        assert errors.read_text().count("configuration reloaded") == 1, errors.read_text()
        config.touch()
        until(lambda: errors.read_text().count("configuration reloaded") == 2)
    with desk(root / "hopeless/init.lua", 1) as (host, clients, add, idle):
        until(lambda: status(root, host)[-1] and widths(outer)[0] > 200)
        text = errors.read_text()
        assert (text.count("restoring the"), text.count("using default"), text.count("stopped, press")) == (1, 1, 0), text
        time.sleep(0.4)
        assert errors.read_text() == text
    print("PASS a failing plugin command changes nothing, a plugin that always fails ends in scrolling")


def canvas(root, outer):
    """A window manager that knows only the engine, see crates/engine/tests/canvas."""
    colors = [bytes.fromhex(c) for c in COLORS]
    errors = root / "errors"
    config = root / "canvas.lua"
    left, down, up, right = ((125, code) for code in (35, 36, 37, 38))

    @contextmanager
    def desk(more=""):
        config.write_text(f"local w = require('wadi') local wm = w.plugin('canvas') w.use(wm) {more}")
        with errors.open("wb") as err, \
             session(root, outer, "--config", config, stderr=err) as (host, inner), \
             ExitStack() as stack:
            packet(host, 1, 1)
            for i, color in enumerate(COLORS):
                # They outlive the check, however slow it is.
                apps.append(stack.enter_context(run(
                    inner, "foot", "-d", "error", "-o", f"colors-dark.background={color}",
                    "--window-size-pixels", "384x400", "sleep", "300")))
                until(lambda: status(root, host)[3] == i + 1 and calm(root, host))
                until(lambda: colors[i] in screenshot(outer))
            yield host
        apps.clear()

    def still(host):
        rest(root, host)
        return screenshot(outer)

    def press(host, *keys):
        chord(host, *keys)
        until(lambda: calm(root, host))
        return still(host)

    def corners(shot):
        """A window hides parts of those below it, but here never their left and top edges."""
        return [box and box[:2] for box in (bounds(shot, color) for color in colors)]

    def moved(by, places):
        return [(x + by[0], y + by[1]) for x, y in places]

    def scrolls(host):
        """Scrolling gives every window the whole height."""
        shot = still(host)
        heights = [box[3] for box in (bounds(shot, color) for color in colors) if box]
        assert heights and min(heights) > 600, heights

    apps = []
    with desk() as host:
        shot = still(host)
        first = corners(shot)
        # Foot keeps the size it chose, below a title bar of its own.
        assert first[0][0] in range(40, 52) and bounds(shot, colors[2])[2] in range(370, 385), first
        assert first[1:] == [moved((40 * i, 40 * i), first[:1])[0] for i in (1, 2)], first
        # The windows stay where they are, and the view moves over them.
        assert corners(press(host, *left)) == moved((200, 0), first)
        assert corners(press(host, *up)) == moved((200, 200), first)
        press(host, *right)
        assert press(host, *down) == shot
        print("PASS windows open near the corner of a canvas, and four keys move the view")

        for _ in range(4):
            away = press(host, *right)
        assert corners(away) == [None] * 3
        # Nobody can see the last window, so this must not close it.
        press(host, 125, 16)
        for _ in range(4):
            back = press(host, *left)
        assert back == shot and all(app.poll() is None for app in apps)
        print("PASS a window out of sight has no focus until the view returns")

        x, y = first[0]
        packet(host, 2, x + 10, y + 100)
        packet(host, 0, 125, 1)
        packet(host, 3, 0x110, 1)
        packet(host, 2, x + 60, y + 90)
        packet(host, 2, x + 310, y + 160)
        packet(host, 3, 0x110)
        packet(host, 0, 125)
        until(lambda: calm(root, host))
        dropped = still(host)
        assert corners(dropped) == moved((300, 60), first[:1]) + first[1:], (first, corners(dropped))
        beside = press(host, *left)
        assert corners(beside) == moved((200, 0), corners(dropped))

        # A reload keeps the canvas and everything on it.
        chord(host, 125, 42, 19)
        until(lambda: "configuration reloaded" in errors.read_text() and calm(root, host))
        assert still(host) == beside
        print("PASS the mouse moves one window of a canvas, and a reload moves none")
        if outer.get("TEST_MODE") != "embedded":
            crash(root, host)
            assert still(host) == beside
            assert press(host, *right) == dropped
            text = errors.read_text()
            assert "restoring the window manager" in text and "fresh arrangement" not in text, text
            print("PASS a canvas returns after SIGKILL with the same picture")
        # In sight, the same key closes the window that the mouse chose.
        chord(host, 125, 16)
        until(lambda: apps[0].poll() is not None)
        assert all(app.poll() is None for app in apps[1:])

    with desk("wm.trap = true") as host:
        press(host, *left)
        before = press(host, *down)
        chord(host, *up)
        until(lambda: "restoring the" in errors.read_text() and status(root, host)[-1] and calm(root, host))
        assert still(host) == before
        # It still works, until it fails once more.
        assert corners(press(host, *left)) == moved((200, 0), corners(before))
        assert press(host, *right) == before
        chord(host, *up)
        until(lambda: "using default" in errors.read_text() and status(root, host)[-1] and calm(root, host))
        scrolls(host)
        # The key that failed is harmless now.
        press(host, *up)
        text = errors.read_text()
        assert [text.count(s) for s in ("fell into its trap", "restoring the", "using default", "stopped, press")] == [2, 1, 1, 0], text
        assert "fresh arrangement" not in text and all(app.poll() is None for app in apps), text
        print("PASS a canvas that fails returns with the same picture, and after two failures scrolling starts")

    with desk("nonsense(") as host:
        assert "using the defaults" in errors.read_text(), errors.read_text()
        scrolls(host)
    print("PASS the defaults for a broken configuration are not the canvas")


BLUE, ORANGE, BAR = (bytes.fromhex(c) for c in ("2266aa", "e08723", "ca5e18"))


def bounds(data, color):
    """The box around a color in a 1280 x 720 picture, and its pixel count."""
    rows = [y for y in range(720) if color in data[1280*y*3:1280*(y+1)*3]]
    if not rows:
        return None
    spans = [data[1280*y*3:1280*(y+1)*3] for y in rows]
    def ends(row):
        pixels = [x for x in range(1280) if row[3*x:3*x+3] == color]
        return pixels[0], pixels[-1]
    left, right = ends(spans[len(spans) // 2])
    return left, rows[0], right - left + 1, rows[-1] - rows[0] + 1


@contextmanager
def window(root, outer, *flags, name="window", **options):
    """One client that reports its input and follows its configured size."""
    log = root / name
    with session(root, outer, *flags, **options) as (host, inner), log.open("wb") as out, run(
            inner, "target/release/examples/test-xdg", "--seat", stdout=out) as client:
        packet(host, 1, 1)
        until(lambda: "configured" in log.read_text())

        def tell(command):
            client.stdin.write((command + "\n").encode())
            client.stdin.flush()

        def size():
            return [s for s in log.read_text().splitlines() if s.startswith("size ")][-1]

        tell("follow")
        yield host, inner, client, log, tell, size


def scripts(root, outer):
    """What a configuration in Lua does to real windows."""
    errors = root / "errors"
    folder = root / "my setup"  # A path can have spaces.
    folder.mkdir()
    config = folder / "init.lua"
    red, green = (bytes.fromhex(c) for c in COLORS[:2])
    head = "local w = require('wadi')\n"

    @contextmanager
    def desk(text, **options):
        """A window that tells its exact size, and a function to open terminals."""
        config.write_text(head + text)
        with errors.open("wb") as err, ExitStack() as stack, window(
                root, outer, "--config", config, stderr=options.pop("stderr", err)) as (host, inner, client, _, tell, size):
            def add(color, *flags):
                app = stack.enter_context(run(
                    inner, "foot", "-d", "error", "-o", f"colors-dark.background={color.hex()}", *flags, "sleep", "300"))
                until(lambda: color in screenshot(outer) and calm(root, host))
                return app

            def press(*keys):
                chord(host, *keys)
                until(lambda: calm(root, host))

            def says(text, *keys):
                """Press a shortcut that leads to this message."""
                before = errors.read_text().count(text)
                chord(host, *keys)
                until(lambda: errors.read_text().count(text) > before and calm(root, host))

            until(lambda: calm(root, host))
            yield SimpleNamespace(host=host, client=client, size=size, add=add, press=press, says=says, tell=tell)

    def box(color):
        return bounds(screenshot(outer), color)

    def chosen(d, color):
        """Only the window with the focus fills the screen."""
        d.press(125, 33)
        found = box(color)
        d.press(125, 33)
        return found is not None and found[2] > 1250

    reload = (125, 42, 19)
    with desk("""
w.rule { app_id = "wadi-test", floating = true, workspace = 3, width = 0.5 }
w.rule { app_id = "wadi-test", title = "Summary", height_px = 300 }
""") as d:
        ruled = d.add(red, "-a", "wadi-test", "-T", "Summary")
        x, y, width, height = box(red)
        assert width in range(616, 637) and height in range(265, 297), (width, height)
        assert abs(2 * x + width - 1280) < 24 and box(BLUE) is None
        # A rule is only for opening. What the user does later stays.
        d.press(125, 42, 3)
        d.says("configuration reloaded", *reload)
        assert box(red)
        d.press(125, 4)
        assert box(red) is None
        d.press(125, 3)
        assert box(red)
        d.press(125, 16)
        until(lambda: ruled.poll() is not None)
        d.press(125, 2)
        assert box(BLUE)
    print("PASS rules choose the workspace, layer and size of a window by app and title, once")

    with desk("""
local first, opened, closed
w.on("focus_changed", function(window) if window then first = first or window.id end end)
w.on("window_open", function(window) if window.app_id == "wadi-event" then opened = window.id end end)
w.on("window_close", function(window) closed = window.id == opened; w.close_window() end)
w.bind("Super+T", function() w.focus_window(first) end)
w.bind("Super+U", function() w.focus_window(opened) end)
w.bind("Super+N", function() if closed then w.spawn("/dev/null/closed") end end)
""") as d:
        observed = d.add(red, "-a", "wadi-event")
        d.press(125, 20)
        assert chosen(d, BLUE)
        d.press(125, 22)
        assert chosen(d, red)
        # An observer may not act. Nothing else closes.
        d.says("window_close observer failed", 125, 16)
        until(lambda: observed.poll() is not None)
        d.press(125, 22)  # The window of this ID is gone.
        assert chosen(d, BLUE) and d.client.poll() is None
        d.says("/dev/null/closed", 125, 49)
    print("PASS observers hear of windows, a shortcut focuses one by its ID, and an old ID does nothing")

    (folder / "keys.lua").write_text("return 'Super+U'")
    source = """
w.auto_reload(false)
w.layout { column_width_px = 500 }
w.bind(require('keys'), function() w.focus_left() end)
w.bind('Super+M', function() w.column_width_px(400) w.widen() w.widen() end)
w.bind('Super+Z', function() w.focus_right() w.close_window() end)
w.bind('Super+Y', function() w.close_window() error('oops') end)
w.bind('Super+N', function() w.spawn('/dev/null/wadi-test-command', 'secret-sentinel') end)
w.bind('Super+B', function()
    w.close_window()
    while true do pcall(function() while true do end end) end
end)
"""
    with desk(source) as d:
        right = d.add(red)
        assert d.size() == "size 496 696 false", d.size()
        d.press(125, 22)
        sizes = (root / "window").read_text().count("size ")
        d.press(125, 50)
        # Both steps count from what the first one set, and the app hears only of the end.
        assert d.size() == "size 524 696 false", d.size()
        assert (root / "window").read_text().count("size ") == sizes + 1
        d.press(125, 11)
        assert d.size() == "size 496 696 false", d.size()
        # To close a window, the user must have seen that it has the focus.
        d.press(125, 44)
        assert chosen(d, red)
        d.press(125, 22)
        d.says("callback failed", 125, 21)
        d.says("Lua instruction budget exceeded", 125, 48)
        d.says("/dev/null/wadi-test-command", 125, 49)
        assert "secret-sentinel" not in errors.read_text()
        assert d.client.poll() is None and right.poll() is None and chosen(d, BLUE)
        # Reading this one would wait for a writer forever.
        (folder / "keys.lua").unlink()
        os.mkfifo(folder / "keys.lua")
        d.press(125, 38)
        d.says("expected a regular file", *reload)
        d.press(125, 22)
        assert chosen(d, BLUE)
        assert "restoring the" not in errors.read_text()
        (folder / "keys.lua").unlink()
    print("PASS a callback acts as one step, its mistakes close nothing, and a module must be a file")

    example = Path("examples/arrows.lua").read_text()
    alt, ctrl, shift, west, east, north, south = 56, 29, 42, 105, 106, 103, 108
    with desk(example) as d:
        d.add(red)
        d.press(125, ctrl, west)
        for keys, want in (((27,), "621 341"), ((shift, 13), "621 405"), ((26,), "621 696"), ((19,), "748 696"), ((shift, 19), "557 696"),
                           ((shift, 19), "1256 696"), ((19,), "557 696"), ((11,), "621 696")):
            d.press(125, *keys)
            assert d.size() == f"size {want} false", (keys, d.size())
        for _ in range(2):  # Below the last workspace there is nothing more.
            d.press(125, ctrl, south)
            assert box(BLUE) is None and box(red) is None
        d.press(125, ctrl, north)
        assert box(BLUE) and box(red)
        d.press(125, ctrl, shift, south)
        assert box(BLUE) and not box(red)
        d.press(125, ctrl, shift, north)
        assert box(BLUE) and box(red)

        packet(d.host, 7, 4)  # Two displays beside each other.
        until(lambda: calm(root, d.host))

        def sides(color):
            data = screenshot(outer)
            rows = [data[1280*y*3:1280*(y+1)*3] for y in range(720)]
            return [any(color in row[:1920] for row in rows), any(color in row[1920:] for row in rows)]

        assert chosen(d, BLUE) or sides(BLUE) == [True, False]
        # A window goes alone. A workspace takes both with it.
        for keys, other in (((alt, shift), [True, False]), ((alt, ctrl, shift), [False, True])):
            d.press(125, *keys, east)
            assert sides(BLUE) == [False, True] and sides(red) == other, (keys, sides(BLUE), sides(red))
            d.press(125, *keys, west)
            assert sides(BLUE) == [True, False] and not sides(red)[1], keys
        d.press(125, alt, east)
        d.press(125, 16)  # Nothing is there to close.
        d.press(125, alt, west)
        assert d.client.poll() is None
        d.press(125, 16)
        assert d.client.wait(timeout=3) == 0
    print("PASS the arrow example: widths, stacks, workspaces, and both ways to another display")

    with desk("""
w.layout { center_focused_column = true }
w.animation { enabled = true, duration = 2000, easing = "linear" }
""") as d:
        d.add(red)
        end = box(red)[0]
        packet(d.host, 2, 600, 350)
        packet(d.host, 0, 125, 1)
        for _ in range(8):
            packet(d.host, 0, 35, 1)
            packet(d.host, 0, 35)
            # Blue comes from the left. Its right edge has passed the pointer once it is whole.
            if until(lambda: (b := box(BLUE)) and b[0] > 20 and b)[0] < 200:
                break
            # This picture came too late to press in the middle of the scroll.
            until(lambda: calm(root, d.host))
            packet(d.host, 0, 38, 1)
            packet(d.host, 0, 38)
            until(lambda: calm(root, d.host))
        packet(d.host, 3, 0x110, 1)
        until(lambda: calm(root, d.host))
        x, y, *_ = box(BLUE)
        assert 20 < x < end, (x, end)
        packet(d.host, 2, 700, 355)
        until(lambda: calm(root, d.host))
        assert box(BLUE)[:2] == (x + 100, y + 5), (x, y, box(BLUE))
        packet(d.host, 3, 0x110)
        packet(d.host, 0, 125)
    print("PASS the mouse holds a window where it is drawn in the middle of a scroll")

    with desk("""
w.layout { center_focused_column = true }
w.animation { enabled = true, duration = 2000, easing = "linear" }
""") as d:
        d.press(125, 42, 57)  # Float it.
        packet(d.host, 2, 640, 350)
        for _ in range(8):
            start, y, width, height = box(BLUE)
            chord(d.host, 125, 42, 38)
            if until(lambda: (b := box(BLUE)) and b[0] > start + 2 and b)[0] < start + 20:
                break
            until(lambda: calm(root, d.host))
        packet(d.host, 0, 125, 1)
        packet(d.host, 3, 0x111, 1)
        until(lambda: calm(root, d.host))
        x = box(BLUE)[0]
        assert start < x < start + 32, (start, x)
        packet(d.host, 2, 680, 370)
        until(lambda: calm(root, d.host))
        assert box(BLUE) == (x, y, width + 40, height + 20), (x, y, width, height, box(BLUE))
        packet(d.host, 3, 0x111)
        packet(d.host, 0, 125)
    print("PASS a key moves a floating window, and the mouse resizes it where it is drawn on the way")

    with desk("w.layout { center_focused_column = true }") as d:
        d.add(red)
        d.press(125, 35)
        assert box(red)[2] in range(300, 330)  # Only half of it is in sight.
        packet(d.host, 2, 1150, 350)
        packet(d.host, 0, 125, 1)
        packet(d.host, 3, 0x110, 1)
        lefts = []
        for x in (1110, 1070, 1030):
            packet(d.host, 2, x, 350)
            until(lambda: calm(root, d.host))
            left, _, width, _ = box(red)
            lefts.append(left)
            # It comes inside the screen, and the first 40 pixels of the mouse already count.
            assert left + width in range(x + 120, x + 131), (x, left, width)
        assert lefts == [lefts[0], lefts[0] - 40, lefts[0] - 80]
        packet(d.host, 3, 0x110)
        packet(d.host, 0, 125)
    print("PASS a window half outside the screen follows the mouse from the first pixel on")

    with open("/dev/full", "wb") as full, desk("broken(", stderr=full) as d:
        d.press(125, 16)
        assert d.client.wait(timeout=3) == 0
    with open("/dev/full", "wb") as full, desk("w.auto_reload(false)", stderr=full) as d:
        other = d.add(red)
        config.write_text(head + "w.layout { gaps = -2 }")
        d.press(*reload)
        d.press(125, 35)
        d.press(125, 16)
        assert d.client.wait(timeout=3) == 0
        assert other.poll() is None and box(red)
    print("PASS a full disk for messages stops neither a broken start, a failed reload nor a shortcut")


def crowd(root, outer):
    """Many apps that open at once, and all die while the configuration reloads."""
    config, errors = root / "crowd.lua", root / "errors"
    source = "local w = require('wadi')\nw.auto_reload(false)\nw.bind('Super+B', function() w.focus_left() end)\n"
    config.write_text(source)
    red = bytes.fromhex(COLORS[0])
    with errors.open("wb") as err, session(root, outer, "--config", config, stderr=err) as (host, inner):
        packet(host, 1, 1)
        files = lambda: len(list(Path(f"/proc/{host.pid}/fd").iterdir()))
        windows = lambda: query(root, host, 12, "resources")[:5]

        def serve():
            with run(inner, "foot", "-d", "error", "-o", f"colors-dark.background={red.hex()}", "sleep", "60") as app:
                until(lambda: bounds(screenshot(outer), red) and calm(root, host))
                chord(host, 125, 16)
                app.wait(timeout=3)

        serve()
        rest(root, host)
        before = files()
        for good in (True, False, True):
            with ExitStack() as stack:
                apps = [stack.enter_context(run(inner, *(
                    ("target/release/examples/test-xdg",) if i % 3 else
                    ("foot", "-d", "error", "-o", "workers=1", "sleep", "60")), stdout=subprocess.DEVNULL))
                    for i in range(24)]
                until(lambda: windows()[0] == 24 and calm(root, host))
                picture = screenshot(outer)
                narrow = [35] * 23 + [48] + [38] * 23 + [12] * 6
                for key in narrow:
                    chord(host, 125, key)
                until(lambda: calm(root, host))
                assert screenshot(outer) != picture
                keys = [13] * 6 + [51] * 5 + [52] * 2 + narrow
                for key in keys:
                    chord(host, 125, key)
                until(lambda: calm(root, host))
                assert windows()[0] == 24 and [app.poll() for app in apps] == [None] * 24
                for key in keys:  # Wadi still works on these when the apps end.
                    chord(host, 125, key)
                config.write_text(source if good else "not valid!")
                chord(host, 125, 42, 19)
                for i, app in enumerate(apps):
                    app.send_signal(signal.SIGKILL if i % 2 else signal.SIGTERM)
                # The signal ended them, and no protocol error before it. Foot has its own way to end.
                assert all(app.wait(timeout=5) == -(signal.SIGKILL if i % 2 else signal.SIGTERM)
                           for i, app in enumerate(apps) if i % 3 or i % 2)
                # Nothing of them stays behind. A mistake brings Wadi's own panel.
                until(lambda: windows() == (0, 0, 0, 0, 0 if good else 1) and calm(root, host))
            serve()  # The next app is served as usual.
        until(lambda: files() <= before)
        text = errors.read_text()
        assert text.count("configuration reloaded") == 2 and "restoring the" not in text, text
    print("PASS 24 apps open at once and die together during a reload, three times, and leave nothing behind")


def gtk(root, outer):
    """A dialog of GTK 3, as a Wayland app and as an X11 app."""
    config, log = root / "gtk.lua", root / "typed"
    config.write_text("""local w = require('wadi')
w.x11(true)
w.rule { title = "Wadi test parent", width_px = 640 }
w.rule { has_parent = true, width_px = 400, height_px = 260 }
""")
    red, green = (bytes.fromhex(c) for c in COLORS[:2])
    with session(root, outer, "--config", config) as (host, inner):
        packet(host, 1, 1)
        # On another computer, :0 could be a real desktop.
        lock = Path("/tmp/.X0-lock")
        until(lambda: lock.exists() and lock.read_text().strip())
        assert int(lock.read_text()) == host.pid
        for backend in ("wayland", "x11"):
            env = dict(inner, DISPLAY=":0", GDK_BACKEND=backend, GSETTINGS_BACKEND="memory", NO_AT_BRIDGE="1")

            def shows(color, *want):
                until(lambda: bounds(screenshot(outer), color) == want and calm(root, host))

            def types(code, *want):
                chord(host, code)
                until(lambda: log.read_text().splitlines() == list(want))

            with log.open("wb") as out, run(
                    env, "python3", "-B", "scripts/gtk_app.py", stdout=out) as app:
                shows(red, 12, 12, 636, 696)
                chord(host, 125, 12)
                shows(red, 12, 12, 572, 696)
                types(28, "parent Return")
                shows(green, 442, 232, 396, 256)
                types(30, "parent Return", "dialog a")
                chord(host, 125, 16)
                until(lambda: green not in screenshot(outer) and calm(root, host))
                shows(red, 12, 12, 572, 696)
                types(30, "parent Return", "dialog a", "parent a")
                chord(host, 125, 16)
                assert app.wait(timeout=3) == 0
            print(f"PASS GTK 3 on {backend}: rules, resize, a dialog with the keyboard, and the parent after it")


def chromium(root, outer):
    """A second window of a browser, and its picker, which is no window."""
    trace = root / "trace"
    page = root / "index.html"
    page.write_text("""<!doctype html>
<title>Wadi browser test</title>
<style>body { background: #6b2244 }</style>
<button autofocus onclick="window.open('child.html', 'secondary', 'popup,width=440,height=330')">Open</button>
<select><option>First</option><option>Second</option></select>
<script>
  const picker = document.querySelector('select');
  document.onkeydown = event => {
    if (event.key === 'a') {
      event.preventDefault();
      document.body.style.background = '#408464';
      picker.showPicker();
    }
  };
  picker.onchange = () => {
    if (picker.selectedIndex === 1) document.body.style.background = '#d06c32';
  };
</script>
""")
    (root / "child.html").write_text("""<!doctype html>
<title>Wadi second window</title>
<style>body { background: #164bb2 }</style>
<script>
  document.onkeydown = event => {
    if (event.key === 'a') document.body.style.background = '#833ccd';
  };
</script>
""")
    with session(root, outer) as (host, inner), trace.open("wb") as err:
        packet(host, 1, 1)
        # Its own sandbox needs rights that the container does not give.
        with run(dict(inner, WAYLAND_DEBUG="client", HOME=str(root)), "chromium-browser", "--no-sandbox",
                 f"--user-data-dir={root / 'profile'}", "--ozone-platform=wayland", "--no-first-run",
                 "--no-default-browser-check", "--disable-background-networking", "--disable-gpu",
                 f"--app={page.as_uri()}", stderr=err) as app:

            def shows(color, width):
                def painted():
                    assert app.poll() is None, trace.read_text()[-2000:]
                    found = bounds(screenshot(outer), bytes.fromhex(color))
                    return found and found[2] in range(width - 8, width + 1) and calm(root, host)

                until(painted)

            shows("6b2244", 621)
            chord(host, 28)
            shows("164bb2", 621)
            chord(host, 30)
            shows("833ccd", 621)  # The new window has the keyboard.
            chord(host, 125, 16)
            shows("6b2244", 621)

            before = trace.stat().st_size
            chord(host, 30)
            shows("408464", 621)
            since = lambda: trace.read_bytes()[before:]
            until(lambda: re.search(rb"xdg_popup[#@]\d+\.configure\(", since()))
            chord(host, 108)
            chord(host, 28)
            shows("d06c32", 621)
            assert b"get_toplevel" not in since()
            chord(host, 125, 12)
            shows("d06c32", 557)
            chord(host, 125, 16)
            assert app.wait(timeout=10) == 0
    print("PASS Chromium: a second window with the keyboard, a picker that is no window, resize and close")


def fullscreen(root, outer):
    ipc = outer.get("TEST_MODE") != "embedded"
    config = root / "full.lua"
    config.write_text("""local w=require('wadi')
w.bind('Super+G', function() w.focus_left() w.toggle_fullscreen() end)
""")
    picture = lambda: screenshot(outer)
    count = lambda color: picture().count(color)

    with window(root, outer, "--config", config) as (host, inner, client, log, tell, size), ExitStack() as stack:
        idle = lambda: calm(root, host)
        assert "capabilities [3, 0, 0, 0]" in log.read_text()

        def full(expected="size 1280 720 false"):
            until(lambda: count(BLUE) == 1280 * 720)
            assert size() == expected, size()

        with probe(root, inner, "panel") as (panel, request):
            request("none")
            until(lambda: count(BAR) == 1280 * 48 and 0 < count(BLUE) < 700_000 and idle())
            normal, tiled = picture(), size()
            chord(host, 125, 33)
            full()
            # A launcher with the keyboard, then an overlay, stay visible.
            for show, hide in (("exclusive", "none"), ("overlay", "top")):
                request(show)
                until(lambda: count(BAR) == 1280 * 48 and count(BLUE) == 1280 * 672)
                packet(host, 2, 600, 20)
                request(hide)
                full()
            # A click where the hidden bar was belongs to the window.
            before = len(log.read_text())
            packet(host, 2, 601, 21)
            packet(host, 3, 0x110, 1)
            packet(host, 3, 0x110)
            until(lambda: "button Released" in log.read_text()[before:])
            packet(host, 2, 640, 400)
            chord(host, 125, 33)
            # The large picture looks the same, cut to the size of the tile.
            until(lambda: picture() == normal and idle())
            assert size() == tiled
            tell("fullscreen")
            full()
            replies = log.read_text().count("size ")
            tell("fullscreen")
            until(lambda: log.read_text().count("size ") == replies + 1)
            check_repaint(root, outer, host)
            before = query(root, host, 6, "metrics")
            time.sleep(.4)
            assert query(root, host, 6, "metrics")[2:4] == before[2:4]
            tell("restore")
            until(lambda: picture() == normal)
        until(lambda: BAR not in picture())

        # A window that stays small sits in the middle of black.
        tell("fullscreen")
        full()
        tell("letterbox")
        until(lambda: bounds(picture(), BLUE) == (540, 310, 200, 100))
        assert count(b"\0\0\0") >= 1280 * 720 - 200 * 100
        tell("letterbox")
        full()
        # Its dialog joins it. An unrelated window ends it.
        tell("dialog")
        until(lambda: count(ORANGE) > 100_000 and count(BLUE) > 100_000)
        until(idle)
        assert count(BLUE) + count(ORANGE) > 1280 * 720 * .98, (count(BLUE), count(ORANGE))
        assert size() == "size 1280 720 false"
        green = bytes.fromhex(COLORS[1])
        foot = stack.enter_context(run(inner, "foot", "-d", "error", "-o",
                                       f"colors-dark.background={COLORS[1]}", "sleep", "60"))
        until(lambda: count(green) > 100_000 and size().split()[1] not in ("1280", "0"))
        # Focus and fullscreen in one Lua function act on the new focus.
        foot.terminate()
        until(lambda: green not in picture())
    print("PASS fullscreen by key, by app, over a bar, below a launcher and overlay, small, with a dialog")

    with window(root, outer, "--config", config) as (host, inner, client, log, tell, size), ExitStack() as stack:
        idle = lambda: calm(root, host)
        half = 640 * 720
        green = bytes.fromhex(COLORS[1])
        # Acknowledging a size from before an unmap is an error, so settle.
        until(lambda: (b := bounds(picture(), BLUE)) and b[2] > 400)
        until(idle)
        before = len(log.read_text())
        tell("early")
        until(lambda: count(BLUE) == 1280 * 720)
        first = log.read_text()[before:].split("configured")[0]
        assert "size 1280 720 false" in first and "size 0 0" not in first, first
        assert "capabilities [3, 0, 0, 0]" in first, first
        stack.enter_context(run(inner, "foot", "-d", "error", "-o",
                                f"colors-dark.background={COLORS[1]}", "sleep", "60"))
        until(lambda: green in picture() and count(BLUE) < 700_000)
        until(idle)
        chord(host, 125, 34)
        until(lambda: count(BLUE) == 1280 * 720)
        chord(host, 125, 34)
        until(lambda: count(BLUE) < 700_000)

        # Two monitors. Work on one, keep the other fullscreen.
        packet(host, 7, 1)
        until(idle)
        chord(host, 125, 38)
        until(idle)
        chord(host, 125, 42, 24)  # Carry the terminal to the second monitor.
        until(lambda: (b := bounds(picture(), green)) and b[0] >= 640)
        chord(host, 125, 24)  # Focus the first again.
        until(idle)
        chord(host, 125, 33)
        until(lambda: count(BLUE) == half and size() == "size 640 720 false")
        chord(host, 125, 24)
        until(idle)
        time.sleep(.1)
        assert count(BLUE) == half and green in picture()
        if ipc:
            crash(root, host)
            assert count(BLUE) == half
        chord(host, 125, 24)
        until(idle)
        chord(host, 125, 3)
        until(lambda: BLUE not in picture())
        chord(host, 125, 2)
        until(lambda: count(BLUE) == half)
        with probe(root, inner, "lock", observer=(outer, host)) as (locker, request):
            assert BLUE not in picture()
            locker.stdin.close()
            assert locker.wait(timeout=3) == 0
        until(lambda: count(BLUE) == half)
        # The other monitor remains. The fullscreen window has the focus.
        packet(host, 7, 2)
        until(lambda: count(BLUE) == half and size() == "size 320 360 false")
        packet(host, 7, 3)
        until(lambda: BLUE not in picture())
        packet(host, 7, 0)
        until(lambda: count(BLUE) == 1280 * 720)
    print("PASS fullscreen before the first frame, from Lua, per monitor, across a crash, workspaces, lock and unplug")

    config.write_text("local w = require('wadi') w.output('nested-0', {scale=1.6}) "
                      "w.output('nested-1', {scale=1.25})\n")
    with window(root, outer, "--config", config) as (host, inner, client, log, tell, size):
        idle = lambda: calm(root, host)
        until(lambda: (b := bounds(picture(), BLUE)) and b[2] > 320 * 1.6)
        until(idle)
        before = picture()
        chord(host, 125, 33)
        until(lambda: count(BLUE) == 1280 * 720 and size() == "size 800 450 false")
        chord(host, 125, 33)
        until(lambda: picture() == before)
        packet(host, 7, 1)
        until(idle)
        chord(host, 125, 33)
        until(lambda: bounds(picture(), BLUE) == (0, 0, 640, 720) and size() == "size 400 450 false")
        chord(host, 125, 42, 24)
        until(lambda: bounds(picture(), BLUE) == (640, 0, 640, 720) and size() == "size 512 576 false")
    print("PASS fullscreen covers every pixel at 1.6 and follows its window to a 1.25 monitor")


def x11(root, outer):
    """Real X11 apps through xwayland-satellite, which nothing starts early."""
    # Another display number would hide a wrong DISPLAY.
    outer = dict(outer, DISPLAY=":77", SHELL="/bin/sh")
    config, errors, log = root / "x11.lua", root / "x11-errors", root / "x11-typed"
    lock, socket = Path("/tmp/.X0-lock"), Path("/tmp/.X11-unix/X0")
    term = lambda color: ("'xterm', '-fa', 'DejaVu Sans Mono', '-b', '0', '+sb', '-bw', '0', "
                          f"'-bg', '#{color}', '-e', 'sh', '-c'")
    record = r'stty raw -echo; printf "\033[?1000h\033[?1006h"; exec cat > "$1"'
    body = f"""
w.bind('Super+A', function() w.spawn({term(COLORS[0])}, [==[{record}]==], 'record', '{log}') end)
w.bind('Super+B', function() w.spawn('foot', '-d', 'error', '-o', 'colors-dark.background={COLORS[1]}', 'sleep', '60') end)
w.bind('Super+C', function() w.spawn('sh', '-c', 'echo "${{DISPLAY-none}}" > {root}/x11-display') end)
"""
    setting = lambda on, more="": config.write_text(
        f"local w = require('wadi')\nw.x11({str(on).lower()})\n{more}" + body)
    setting(True)
    shutil.copytree("share/wadi/plugins", root / "plugins")

    def xservers():
        # Nothing in the container collects orphans, so ignore zombies.
        stats = []
        for file in Path("/proc").glob("[0-9]*/stat"):
            with suppress(OSError):  # It can end after the listing.
                stats.append(file.read_text())
        return [s for s in stats if "(xwayland" in s.lower() and s.rsplit(") ", 1)[1][0] != "Z"]

    def servers(host):
        return [pid for pid, line in children(host).items() if b"satellite" in line[0]]

    # Without the program, only someone who wants X11 apps hears about it.
    for on in (True, False):
        setting(on)
        with errors.open("wb") as err, session(
                root, dict(outer, PATH="/nonexistent"), "--config", config, stderr=err) as (host, _):
            packet(host, 1, 1)
            until(lambda: calm(root, host))  # The setting comes with the first answer.
            time.sleep(.2)
            assert ("is not installed, so X11" in errors.read_text()) == on and not lock.exists()
    setting(True)

    with errors.open("wb") as err, session(root, outer, "--config", config, stderr=err) as (host, inner):
        packet(host, 1, 1)
        # Tools of this test, as apps of the same session.
        env = dict(inner, DISPLAY=":0")
        tool = lambda *argv, **more: subprocess.run(
            argv, env=env, check=True, timeout=5, capture_output=True, **more).stdout

        def display():
            found = root / "x11-display"
            found.unlink(missing_ok=True)
            chord(host, 125, 46)
            return until(lambda: found.exists() and found.read_text().strip())

        def reload(on, more=""):
            done = errors.read_text().count("configuration reloaded")
            setting(on, more)
            chord(host, 125, 42, 19)
            until(lambda: errors.read_text().count("configuration reloaded") > done and calm(root, host))

        until(socket.exists)
        assert display() == ":0" and not servers(host)
        assert int(lock.read_text()) == host.pid

        started = time.monotonic()
        chord(host, 125, 30)
        until(lambda: widths(outer)[0] > 560)
        print(f"first X11 window after {time.monotonic() - started:.2f} s")
        server, = servers(host)
        # A taskbar sees it like any other window.
        listed = root / "x11-listed"
        with listed.open("wb") as out, run(inner, "target/release/examples/test-windows", stdout=out) as bar:
            bar.stdin.write(b"outputs\nlist\n")
            bar.stdin.flush()
            until(lambda: "window " in listed.read_text())
            line = listed.read_text().split("window ")[-1].splitlines()[0]
            assert line.split("|")[2:] == ["XTerm", "nested-0", "-", "active"], line

        # Another setup draws title bars. That must not end the X11 apps, also
        # not those on another workspace.
        chord(host, 125, 5)
        until(lambda: widths(outer)[0] == 0)
        for more in ("w.appearance({title_bars = true}) w.use(w.plugin('floating'))\n", "",
                     "w.appearance({title_bars = true})\n", ""):
            reload(True, more)
            until(lambda: calm(root, host))
            time.sleep(.2)
            assert servers(host) == [server] and status(root, host)[3] == 1, errors.read_text()
        # Neither must a display that comes and goes.
        for plugged in (1, 0):
            packet(host, 7, plugged)
            until(lambda: calm(root, host))
            time.sleep(.2)
            assert servers(host) == [server] and status(root, host)[3] == 1, errors.read_text()
        chord(host, 125, 2)
        until(lambda: widths(outer)[0] > 560)

        until(log.exists)
        chord(host, 16)
        until(lambda: log.read_bytes() == b"a" or log.read_bytes() == b"q")
        packet(host, 2, 300, 300)
        packet(host, 3, 0x110, 1)
        packet(host, 3, 0x110, 0)
        until(lambda: b"\033[<0;" in log.read_bytes() and log.read_bytes().endswith(b"m"))
        before = widths(outer)[0]
        chord(host, 125, 13)
        until(lambda: widths(outer)[0] > before + 40)

        def paste(*argv):
            """What a clipboard tool gets, or nothing yet.

            Version 0.8.3 of xwayland-satellite can keep an answer until something
            wakes it, as docs/nested.md says. Here that is the pointer, which
            moves over an X11 window.
            """
            with run(env, *argv, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL) as tool:
                def ended():
                    for x in (301, 300):
                        packet(host, 2, x, 300)
                    return tool.poll() is not None
                until(ended)
                return tool.stdout.read()

        # X11 to Wayland, then back.
        with run(env, "xclip", "-quiet", "-i", "-selection", "clipboard", stdout=subprocess.DEVNULL,
                 stderr=subprocess.DEVNULL) as copier:
            copier.stdin.write(b"from x11")
            copier.stdin.close()
            until(lambda: paste("wl-paste", "-n") == b"from x11")
        # xwayland-satellite has to notice that end. If it comes after the next
        # copy, version 0.8.3 forgets that one, as docs/nested.md says too.
        until(lambda: paste("wl-paste", "-n") == b"")
        subprocess.run(["wl-copy", "from wayland"], env=env, check=True, timeout=5,
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        until(lambda: paste("xclip", "-o", "-selection", "clipboard") == b"from wayland")

        # The same for middle click paste.
        with run(env, "xclip", "-quiet", "-i", "-selection", "primary", stdout=subprocess.DEVNULL,
                 stderr=subprocess.DEVNULL) as copier:
            copier.stdin.write(b"x11 words")
            copier.stdin.close()
            until(lambda: paste("wl-paste", "-n", "--primary") == b"x11 words")
        subprocess.run(["wl-copy", "--primary", "wayland words"], env=env, check=True, timeout=5,
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        until(lambda: paste("xclip", "-o", "-selection", "primary") == b"wayland words")

        # A menu belongs to its window. It must not become one more column.
        plain, windows = screenshot(outer), status(root, host)
        packet(host, 0, 29, 1)
        packet(host, 3, 0x110, 1)
        until(lambda: screenshot(outer) != plain)
        time.sleep(.2)
        assert status(root, host)[3] == windows[3], (windows, status(root, host))
        packet(host, 3, 0x110, 0)
        packet(host, 0, 29)

        # Displays come and go, down to none, without a crash.
        for layout in (1, 3, 0, 2, 1, 4, 3, 0):
            packet(host, 7, layout)
            # Some of these replace a display in the same instant.
            until(lambda: calm(root, host))
            tool("xprop", "-root", "_NET_SUPPORTED")
        until(lambda: widths(outer)[0] > 560)
        assert servers(host) == [server]

        # A crash takes only X11 apps along. Its X server still takes connections
        # until it notices, and they end with it.
        chord(host, 125, 48)
        until(lambda: widths(outer)[1] > 560)
        os.kill(server, signal.SIGKILL)
        until(lambda: widths(outer)[0] == 0 and widths(outer)[1] > 560 and not xservers())
        for more in (True, False):
            chord(host, 125, 30)
            server, = until(lambda: servers(host))
            until(lambda: widths(outer)[0] > 0)
            os.kill(server, signal.SIGKILL)
            until(lambda: not xservers() and widths(outer)[0] == 0)
            until(lambda: more or "keeps ending" in errors.read_text())
        assert display() == "none" and not lock.exists() and not socket.exists()
        reload(True)
        assert display() == ":0"
        chord(host, 125, 30)
        until(lambda: widths(outer)[0] > 0)

        # One X11 app brings another forward, but not over a Wayland app.
        active = lambda: int(tool("xprop", "-root", "_NET_ACTIVE_WINDOW").split()[-1], 16)
        first = until(active)
        chord(host, 125, 30)
        second = until(lambda: (now := active()) != first and now)
        tool("wmctrl", "-i", "-a", hex(first))
        until(lambda: active() == first)
        chord(host, 125, 35)
        until(lambda: calm(root, host))
        tool("wmctrl", "-i", "-a", hex(second))
        time.sleep(.2)
        chord(host, 125, 38)
        until(lambda: active() == first)
        for _ in range(2):
            count = status(root, host)[3]
            chord(host, 125, 16)
            until(lambda: status(root, host)[3] < count and calm(root, host))
        assert widths(outer)[0] == 0

        reload(False)
        until(lambda: not servers(host) and not lock.exists())
        assert display() == "none" and widths(outer)[1] > 560
        reload(True)
        chord(host, 125, 30)
        until(lambda: widths(outer)[0] > 0)
        server, = servers(host)
    assert not lock.exists() and not socket.exists()
    until(lambda: not xservers())

    # Nothing outlives a Wadi that is killed, and the next one takes its number.
    try:
        with errors.open("wb") as err, session(root, outer, "--config", config, stderr=err) as (host, _):
            packet(host, 1, 1)
            until(socket.exists)
            chord(host, 125, 30)
            until(lambda: widths(outer)[0] > 560)
            assert len(xservers()) == 2
            host.kill()
            host.wait()
            until(lambda: not xservers())
            raise InterruptedError
    except InterruptedError:
        assert lock.exists()
    with errors.open("wb") as err, session(root, outer, "--config", config, stderr=err) as (host, _):
        until(lambda: lock.exists() and int(lock.read_text()) == host.pid)
    print("PASS X11 on demand, typing, mouse, resize, clipboard both ways, menu, crashes, off and on")


def windows(root, outer):
    """What a taskbar sees of the windows, and what it can do with them."""
    listed, xdg, tells = root / "listed", root / "xdg-windows", {}
    with session(root, outer) as (host, inner), ExitStack() as stack:
        packet(host, 1, 1)
        settled = lambda: until(lambda: calm(root, host))

        def app(*cmd, log=None):
            return stack.enter_context(run(inner, *cmd, stdout=stack.enter_context(log.open("wb")) if log else None))

        # The last character can still be incomplete.
        read = lambda log: log.read_text(errors="ignore")

        def lister(log):
            client = app("target/release/examples/test-windows", log=log)
            until(lambda: "ready" in read(log))

            def tell(*commands):
                """Every line since the first command."""
                start = len(read(log))
                for command in commands:
                    done = read(log).count("processed")
                    client.stdin.write((command + "\n").encode())
                    client.stdin.flush()
                    until(lambda: read(log).count("processed") > done)
                return [w for w in read(log)[start:].splitlines() if w != "processed"]

            tells[log] = tell
            return client, tell

        def known(log=listed):
            """The last state of each window that is not closed, by its label."""
            now = {}
            tells[log]("sync")
            for line in read(log).splitlines():
                kind, _, rest = line.partition(" ")
                assert kind not in ("late", "event"), line
                if kind == "window":
                    label, *facts = rest.split("|")
                    assert "MISSING" not in facts, line
                    now[label] = facts
                    active = [w for w, f in now.items() if "active" in f[4] and w[0] == label[0]]
                    assert len(active) <= 1, (line, "two active windows")
                elif kind == "closed":
                    del now[rest]
            return now

        def shows(expected, log=listed):
            try:
                until(lambda: known(log) == expected)
            except RuntimeError:
                raise AssertionError((known(log), expected)) from None

        window = app("target/release/examples/test-xdg", "--seat", log=xdg)

        def make(command):
            window.stdin.write((command + "\n").encode())
            window.stdin.flush()

        until(lambda: "configured" in xdg.read_text())
        settled()
        bar, tell = lister(listed)
        # A bar can learn of the windows first and of the displays later.
        assert tell("list") == ["window a1||wadi-negotiation||-|active"]
        assert tell("outputs") == ["window a1||wadi-negotiation|nested-0|-|active"]
        here = lambda title="Updated", parent="-", states="", app="wadi-negotiation", on="nested-0": [
            title, app, on, parent, states]
        make("retitle")
        shows({"a1": here(states="active")})
        # A thousand titles at once are few updates.
        count = lambda: listed.read_text().count("window ")
        before = count()
        make("flood")
        shows({"a1": here("Flood 999", states="active")})
        assert count() - before < 50, count() - before
        make("retitle")
        make("dialog")
        shows({"a1": here(), "a2": here("", "a1", "active")})
        # Closing asks the app, and the focus returns.
        tell("close a2")
        shows({"a1": here(states="active")})

        # The one that was active hears of it first. known() checks that.
        foot = ("foot", "-d", "error", "-a", "term", "-T")
        terminal = app(*foot, "One", "sleep", "60")
        term = lambda states="", on="nested-0": here("One", states=states, app="term", on=on)
        shows({"a1": here(), "a3": term("active")})
        tell("activate a1")
        shows({"a1": here(states="active"), "a3": term()})
        # Windows of a hidden workspace stay in the list of their display.
        chord(host, 125, 3)
        shows({"a1": here(), "a3": term()})
        settled()
        assert BLUE not in screenshot(outer)
        tell("activate a1")
        shows({"a1": here(states="active"), "a3": term()})
        until(lambda: BLUE in screenshot(outer))

        # Fullscreen lasts only for the window with the focus, so it gets that.
        tell("full a3")
        shows({"a1": here(), "a3": term("active,full")})
        until(lambda: BLUE not in screenshot(outer))
        tell("unfull a3")
        shows({"a1": here(), "a3": term("active")})
        tell("raise a1")
        shows({"a1": here(states="active,full"), "a3": term()})
        until(lambda: screenshot(outer).count(BLUE) == 1280 * 720)
        tell("unfull a1")
        shows({"a1": here(states="active"), "a3": term()})
        # On and off at once is off, with the focus on that window or another.
        for label in ("a1", "a3", "a1"):
            tell(f"blink {label}")
            settled()
            assert not any("full" in f[4] for f in known().values())
        tell("activate a1")
        shows({"a1": here(states="active"), "a3": term()})
        # No window manager knows these yet. A closed window ignores everything,
        # and no app hears of what is so already.
        settled()
        heard = xdg.read_text()
        assert tell("minimize a1", "maximize a1", "rectangle a1 5", "rectangle a2 -1", "unfull a1") == []
        assert xdg.read_text() == heard
        # A bar that needs more room changes nothing in the list.
        room = root / "room"
        panel = app("target/release/examples/test-bar", log=room)
        for i, size in enumerate((20, 40, 20, 60)):
            command = f"size low 0 {size} {size}" if i else "add low top tlr 0 20 20 ffca5e18 0"
            panel.stdin.write((command + "\n").encode())
            panel.stdin.flush()
            until(lambda: room.read_text().count("processed") > i)
            settled()
            assert tell("sync") == []
        panel.kill()
        panel.wait()
        settled()
        assert tell("sync") == []

        # A second list of the same program has handles of its own.
        make("dialog")
        shows({"a1": here(), "a3": term(), "a4": here("", "a1", "active")})
        tell("list 3")
        both = lambda: {f"{i}{n}": f for i in "ab" for n, f in (
            ("1", here()), ("3" if i == "a" else "2", term()),
            ("4" if i == "a" else "3", here("", i + "1", "active")))}
        shows(both())
        assert "finished" in tell("stop")
        # What it has still works, but it hears of no new window.
        tell("close b3")
        shows({"a1": here(states="active"), "b1": here(states="active"), "a3": term(), "b2": term()})
        tell("activate b2", "drop b1", "drop b2")
        until(lambda: known()["a3"] == term("active"))
        other = app(*foot, "Two", "sleep", "60")
        two = lambda states="": here("Two", states=states, app="term")
        until(lambda: known().get("a5") == two("active"))
        assert not any(w[0] == "b" for line in tell("sync") for w in line.split()[1:])
        other.terminate()
        until(lambda: "a5" not in known())

        # Older versions do not know fullscreen, or parents.
        make("dialog")
        until(lambda: known().get("a6") == here("", "a1", "active"))
        tell("full a6")
        until(lambda: known()["a6"] == here("", "a1", "active,full"))
        for version, states in ((1, "active"), (2, "active,full")):
            old_log = root / f"listed-{version}"
            old, ask = lister(old_log)
            ask("outputs", f"list {version}")
            shows({"a1": here(), "a2": term(), "a3": here("", "-", states)}, old_log)
            old.kill()
        tell("unfull a6")
        # A dialog can stand alone later, or lose its window. A new name counts.
        for command, parent in (("orphan", "-"), ("adopt", "a1")):
            make(command)
            until(lambda: known()["a6"] == here("", parent, "active"))
        make("rename")
        until(lambda: known()["a1"] == here(app="renamed"))
        make("close-parent")
        until(lambda: "a1" not in known() and known()["a6"] == here("", "-", "active"))
        tell("close a6", "sync")
        window.stdin.close()
        window.wait(timeout=3)
        window = app("target/release/examples/test-xdg", "--seat", log=xdg)
        until(lambda: "a7" in known())
        make("retitle")
        until(lambda: known()["a7"] == here(states="active"))

        # The plain list. A window that comes back is a new one.
        plain, names = lister(root / "plain")
        lines = names("names")
        assert sorted(w.split("|", 1)[1] for w in lines) == ["One|term", "Updated|wadi-negotiation"], lines
        ids = {w.split("|")[1]: w.split()[1].split("|")[0] for w in lines}
        assert len(set(ids.values())) == 2
        make("unmap")
        until(lambda: "a7" not in known())
        assert names("sync") == [f"unnamed {ids['Updated']}"]
        # Unmapping also forgets the title and the app, as xdg-shell says.
        back = lambda title="", states="": here(title, states=states, app="")
        make("map")
        until(lambda: known().get("a8") == back(states="active"))
        again = names("sync")
        assert len(again) == 1 and again[0].endswith("||") and ids["Updated"] not in again[0]
        assert names("names-stop") == ["names finished"]

        # The lock hides who is active and ignores requests, also later.
        lock = dict(observer=(outer, host))
        with probe(root, inner, "lock", **lock) as (locker, _):
            until(lambda: not any("active" in f[4] for f in known().values()))
            make("flood")
            until(lambda: known()["a8"] == back("Flood 999"))
            assert tell("activate a3", "close a3", "full a3", "unfull a8") == []
            locker.stdin.close()
            assert locker.wait(timeout=3) == 0
        make("retitle")
        until(lambda: known()["a8"] == back("Updated", "active"))
        settled()
        assert tell("sync") == [] and known()["a3"] == term()

        # A window follows its display. One without a display goes to another.
        packet(host, 7, 1)
        settled()
        chord(host, 125, 42, 24)
        # The bar has not bound this one yet, so it cannot be named.
        until(lambda: known()["a8"][2] == "")
        assert tell("outputs") == ["window a8|Updated||nested-1|-|active"]
        on = lambda: [known()[w][2] for w in ("a3", "a8")]
        assert on() == ["nested-0", "nested-1"]
        for preset, expected in ((2, "nested-1"), (3, "")):
            packet(host, 7, preset)
            until(lambda: on() == [expected] * 2)
        packet(host, 7, 0)
        settled()
        tell("outputs")
        until(lambda: on() == ["nested-0"] * 2)
        # Also windows that nobody saw at that moment.
        chord(host, 125, 3)
        settled()
        for preset, expected in ((3, ""), (0, "nested-0")):
            packet(host, 7, preset)
            settled()
            tell("outputs")
            until(lambda: on() == [expected] * 2)
        chord(host, 125, 2)
        until(lambda: known()["a8"][4] == "active")

        # A window manager that crashes takes no window from the list.
        if outer.get("TEST_MODE") != "embedded":
            before = set(known())
            start = len(listed.read_text())
            crash(root, host)
            until(lambda: any("active" in f[4] for f in known().values()))
            assert set(known()) == before and "closed" not in listed.read_text()[start:]

        # Nothing happens while nothing changes.
        with measure(root, host, "window list", idle=True):
            time.sleep(1)

        # A program that never reads loses its connection, and nobody else notices.
        stuck, _ = lister(root / "stuck")
        stuck.stdin.write(b"list\n")
        stuck.stdin.flush()
        until(lambda: "window" in (root / "stuck").read_text())
        stuck.send_signal(signal.SIGSTOP)
        for i in range(1, 200):
            make("long")
            until(lambda: known()["a8"][0].startswith(f"{i} "))
        # A title that is no text grows on its way, and must fit for everyone.
        make("garbage")
        until(lambda: known()["a8"][0].startswith("\ufffd"))
        make("retitle")
        until(lambda: known()["a8"] == back("Updated", "active"))
        stuck.stdin.write(b"sync\n")
        stuck.stdin.flush()
        stuck.send_signal(signal.SIGCONT)
        assert stuck.wait(timeout=5) != 0
        # A wrong rectangle ends only its own program.
        wrong, _ = lister(root / "wrong")
        wrong.stdin.write(b"list\nrectangle a1 -1\n")
        wrong.stdin.flush()
        assert wrong.wait(timeout=5) != 0
        bar.kill()
        make("retitle")
        terminal.terminate()
        until(lambda: status(root, host)[3] == 1)
    if outer.get("TEST_MODE") != "embedded":
        # A display returns while no window manager runs. The next one goes on
        # where the last one was, which is a workspace without windows.
        config = root / "windows.lua"
        config.write_text("")
        with session(root, outer, "--config", config) as (host, inner), listed.open("wb") as out, run(
                inner, "foot", "-d", "error", "sleep", "60"), run(
                inner, "target/release/examples/test-windows", stdout=out) as bar:
            packet(host, 1, 1)
            until(lambda: status(root, host)[1:] == (0, 0, 1, 1))
            for last in (False, False, True):
                if last:
                    chord(host, 125, 3)
                    until(lambda: calm(root, host))
                pid, = workers(host)
                os.kill(pid, signal.SIGKILL)
                until(lambda: not Path(f"/proc/{pid}").exists())
                until(lambda: status(root, host)[1:] == (0, 0, 1, 0 if last else 1))
            time.sleep(.3)
            assert not workers(host)
            for preset in (3, 0):
                packet(host, 7, preset)
                time.sleep(.1)
            config.write_text("-- Saved\n")
            until(lambda: status(root, host)[1:] == (0, 0, 1, 1))
            bar.stdin.write(b"outputs\nlist\n")
            bar.stdin.flush()
            until(lambda: "|nested-0|" in listed.read_text())
    print("PASS window list: titles, displays, parents, focus, fullscreen, close and hidden workspaces")
    print("PASS window list: several lists, the lock, unplug, a crash, a stuck program and mistakes")


TAGS = """
-- Three tags on every display. Any of them can be shown together.
local names, shown = {"web", "chat", "mail"}, {}
return {
    descriptor = {id="tags", version=1, actions={"break"}},
    initialize = function() end,
    update = function(_, event)
        if event.kind == "command" then shown.broken = true end
        if event.kind ~= "workspace" then return event.kind == "command" end
        local key = event.output .. ":" .. event.number
        shown[key] = not shown[key]
        return true
    end,
    propose = function(view)
        local list, targets = {}, {}
        for _, o in ipairs(view.live.outputs) do
            for i, name in ipairs(names) do
                list[#list+1] = {output=o.id, number=i, name=name, shown=shown[o.id .. ":" .. i]}
            end
        end
        if shown.broken then list[1].number = 2 end
        for i, w in ipairs(view.live.windows) do targets[i] = {id=w.id, hidden=true} end
        return {targets=targets, workspaces=list, active=view.live.outputs[1] and view.live.outputs[1].id}
    end,
}
"""


PLAIN = """
-- One window at a time on the first display, and no workspaces.
local focus
return {
    descriptor = {id="plain", version=1, actions={}},
    initialize = function() end,
    update = function(_, event)
        if event.kind == "focus" then focus = event.id end
        if event.kind == "open" then focus = event.window.id end
        if event.kind == "close" and event.id == focus then focus = nil end
        return true
    end,
    propose = function(view)
        local o, targets = view.live.outputs[1], {}
        local at = o.usable
        for i, w in ipairs(view.live.windows) do
            targets[i] = {id=w.id, output=o.id, x=at.x, y=at.y, width=at.width, height=at.height, border=0}
        end
        return {targets=targets, active=o.id, focus=focus, raise_focus=true}
    end,
}
"""


@contextmanager
def spaces(root, outer, text):
    """A session with this configuration, a bar and a list of the windows."""
    listed, errors, config = root / "spaces", root / "errors", root / "init.lua"
    config.write_text(text)
    # Nothing is installed here, and without them the defaults would take over.
    for kind in ("plugins", "setups"):
        shutil.copytree(f"share/wadi/{kind}", root / kind, dirs_exist_ok=True)
    with errors.open("wb") as err, session(root, outer, "--config", config, stderr=err) as (host, inner), \
         ExitStack() as stack:
        packet(host, 1, 1)
        assert "using the defaults" not in errors.read_text(), errors.read_text()

        def client(name, log):
            app = stack.enter_context(run(inner, f"target/release/examples/{name}", stdout=stack.enter_context(log.open("wb"))))
            until(lambda: "ready" in log.read_text())

            def tell(*commands):
                """Every line since the first command."""
                start = len(log.read_text())
                for command in commands:
                    done = log.read_text().count("processed")
                    app.stdin.write((command + "\n").encode())
                    app.stdin.flush()
                    until(lambda: log.read_text().count("processed") > done)
                return [line for line in log.read_text()[start:].splitlines() if line != "processed"]

            return app, tell

        def terminal(title, color="101010"):
            app = stack.enter_context(run(inner, "foot", "-d", "error", "-o", f"colors-dark.background={color}",
                                          "-T", title, "sleep", "60"))
            until(lambda: desk.active() == title)
            return app

        def windows():
            """The label of each window, by its title, and the active one."""
            now = {}
            desk.look("sync")
            for line in (root / "listed").read_text().splitlines():
                kind, _, rest = line.partition(" ")
                if kind == "window":
                    label, title, *_, states = rest.split("|")
                    now[label] = title, "active" in states
                elif kind == "closed":
                    del now[rest]
            return {title: label for label, (title, _) in now.items()}, next((t for t, a in now.values() if a), None)

        def shows(expected, name="a"):
            """The last state of a list. Groups are in the order of their display."""
            def last():
                desk.bar("sync")
                found = [w for w in listed.read_text().splitlines() if w.startswith(f"spaces {name}")]
                return found[-1][len("spaces ?"):]
            try:
                until(lambda: last() == expected)
            except RuntimeError:
                raise AssertionError((last(), expected)) from None

        desk = SimpleNamespace(
            host=host, inner=inner, client=client, terminal=terminal, shows=shows, errors=errors, config=config,
            listed=listed, active=lambda: windows()[1], label=lambda title: windows()[0][title],
            settled=lambda: until(lambda: calm(root, host)))
        _, desk.look = client("test-windows", root / "listed")
        desk.look("list")
        desk.program, desk.bar = client("test-workspaces", listed)
        yield desk


def workspaces(root, outer):
    """What a bar sees of the workspaces, and how it switches between them."""
    with spaces(root, outer, "") as desk:
        host, inner, client, terminal, shows = desk.host, desk.inner, desk.client, desk.terminal, desk.shows
        listed, errors, config = desk.listed, desk.errors, desk.config
        active, settled, program, bar = desk.active, desk.settled, desk.program, desk.bar
        # A bar can learn of the workspaces first and of the displays later.
        assert bar("list") == ["spaces a|:1*"]
        assert bar("outputs") == ["spaces a|nested-0:1*"]
        terminal("One")
        settled()
        assert bar("sync") == [], "opening a window changed the workspaces"
        chord(host, 125, 5)
        shows("|nested-0:1,4*")
        two = terminal("Two")
        bar("go a:nested-0:1")
        shows("|nested-0:1*,4")
        assert active() == "One"
        # An empty workspace ends when the user leaves it, and stays gone.
        chord(host, 125, 7)
        shows("|nested-0:1,4,6*")
        assert active() is None
        chord(host, 125, 5)
        shows("|nested-0:1,4*")
        settled()
        assert bar("stale") == ["asked 1"] and active() == "Two"
        # Requests count once they are committed.
        assert bar("ask a:nested-0:1") == [] and active() == "Two"
        bar("commit")
        shows("|nested-0:1*,4")
        assert active() == "One"
        settled()
        assert bar("odd a:nested-0:4", "odd a:nested-0:1", "go a:nested-0:1") == []
        # Far more than the queue of the window manager holds.
        before = status(root, host)[4]
        bar("flood a:nested-0:1 a:nested-0:4")
        shows("|nested-0:1,4*")
        assert status(root, host)[4] == before and "restoring" not in errors.read_text()

        # Each display has its own, with the same numbers.
        packet(host, 7, 1)
        shows("|nested-0:1,4*|:1*")
        bar("outputs")
        shows("|nested-0:1,4*|nested-1:1*")
        bar("go a:nested-1:1")
        until(lambda: active() is None)
        three = terminal("Three")
        # Both at once, and the last one gets the focus.
        bar("go a:nested-1:1 a:nested-0:1")
        shows("|nested-0:1*,4|nested-1:1*")
        until(lambda: active() == "One")
        chord(host, 125, 24)
        until(lambda: active() == "Three")
        # An unplugged display hands over its workspaces in one step. A number
        # that is taken changes.
        settled()
        start = listed.read_text().count("spaces")
        packet(host, 7, 0)
        shows("|nested-0:1,2*,4")
        settled()
        assert listed.read_text().count("spaces") == start + 1, listed.read_text()
        until(lambda: active() == "Three")
        packet(host, 7, 3)
        shows("")
        packet(host, 7, 0)
        bar("outputs")
        shows("|nested-0:1,2*,4")
        three.terminate()
        shows("|nested-0:1,2*,4")

        # A second list of the same program has objects of its own.
        bar("list")
        shows("|nested-0:1,2*,4", "b")
        bar("drop b:nested-0:4", "go b:nested-0:1")
        for name, expected in (("a", "|nested-0:1*,4"), ("b", "|nested-0:1*")):
            shows(expected, name)
        assert bar("stop") == ["finished"]
        two.terminate()
        shows("|nested-0:1*")
        shows("|nested-0:1*", "b")
        assert not [w for w in listed.read_text().splitlines()[-3:] if w.startswith("spaces b")]
        # The first list lives on.
        program.stdin.close()
        assert program.wait(timeout=3) == 0
        listed.write_text("")
        program, desk.bar = client("test-workspaces", listed)
        bar = desk.bar
        bar("outputs", "list")
        chord(host, 125, 4)
        two = terminal("Two")
        shows("|nested-0:1,3*")

        # The lock ignores requests, also later.
        with probe(root, inner, "lock", observer=(outer, host)) as (locker, _):
            assert bar("go a:nested-0:1") == []
            locker.stdin.close()
            assert locker.wait(timeout=3) == 0
        until(lambda: active() == "Two")
        settled()
        assert bar("sync") == []

        # A window manager that crashes changes nothing in the bar.
        if outer.get("TEST_MODE") != "embedded":
            start = len(listed.read_text())
            crash(root, host)
            until(lambda: active() == "Two")
            bar("sync")
            assert "spaces" not in listed.read_text()[start:]
            bar("go a:nested-0:1")
            shows("|nested-0:1*,3")
        else:
            bar("go a:nested-0:1")
        with measure(root, host, "workspaces", idle=True):
            time.sleep(1)

        # A plugin of the user, with names and several shown at once.
        (root / "tags.lua").write_text(TAGS)
        config.write_text("local w = require('wadi'); w.use(w.lua('tags.lua')); w.bind('Super+X', w.action('break'))")
        chord(host, 125, 42, 19)
        shows("|nested-0:web,chat,mail")
        bar("go a:nested-0:web a:nested-0:mail")
        shows("|nested-0:web*,chat,mail*")
        bar("go a:nested-0:web")
        shows("|nested-0:web,chat,mail*")
        # It reports a number twice. Its replacement starts fresh. For a worker
        # this is the second failure in a row, so scrolling takes over.
        chord(host, 125, 45)
        shows("|nested-0:web,chat,mail" if outer.get("TEST_MODE") == "embedded" else "|nested-0:1*")
        assert "Workspace(OutputId(" in errors.read_text(), errors.read_text()
        # One without workspaces shows none, and scrolling has its own.
        (root / "plain.lua").write_text(TAGS.replace("workspaces=list, ", ""))
        config.write_text("local w = require('wadi'); w.use(w.lua('plain.lua'))")
        chord(host, 125, 42, 19)
        shows("|nested-0:")
        config.write_text("")
        chord(host, 125, 42, 19)
        shows("|nested-0:1*")
        program.kill()
        two.terminate()
        until(lambda: status(root, host)[3] == 1)
    print("PASS bars show workspaces, switch between them and follow displays, reloads and crashes")

    # Windows stay on their workspaces, whichever window manager takes over.
    with spaces(root, outer, "") as desk:
        host, shows, active = desk.host, desk.shows, desk.active
        (root / "one.lua").write_text(PLAIN)
        plugin = lambda name: f"local w = require('wadi'); w.use(w.plugin('{name}'))"
        managers = {"scrolling": "", "floating": plugin("floating"), "floating_rust": plugin("floating_rust"),
                    "plain": "local w = require('wadi'); w.use(w.lua('one.lua'))"}
        sees = lambda *want: until(lambda: (data := screenshot(outer)) and
                                   [bytes.fromhex(c) in data for c in COLORS[:3]] == list(want))

        def use(name):
            count = desk.errors.read_text().count("configuration reloaded")
            desk.config.write_text(managers[name])
            chord(host, 125, 42, 19)
            until(lambda: desk.errors.read_text().count("configuration reloaded") > count)
            desk.settled()

        desk.terminal("One", COLORS[0])
        chord(host, 125, 5)
        desk.terminal("Two", COLORS[1])
        packet(host, 7, 1)
        desk.settled()
        desk.bar("outputs", "list")
        shows("|nested-0:1,4*|nested-1:1*")
        desk.bar("go a:nested-1:1")
        until(lambda: active() is None)
        chord(host, 125, 7)
        desk.terminal("Three", COLORS[2])
        desk.bar("go a:nested-0:4")
        until(lambda: active() == "Two")
        everywhere = "|nested-0:1,4*|nested-1:6*"
        shows(everywhere)
        for name in ("floating", "scrolling", "floating_rust", "floating", "plain", "scrolling", "plain", "floating"):
            use(name)
            shows("|nested-0:|nested-1:" if name == "plain" else everywhere)
            assert active() == "Two", name
            if name != "plain":
                sees(False, True, True)
        # The same after a crash of the window manager.
        if outer.get("TEST_MODE") != "embedded":
            crash(root, host)
            until(lambda: active() == "Two")
            use("scrolling")
            shows(everywhere)
        # The window that has the focus brings its workspace.
        use("plain")
        desk.look(f"activate {desk.label('One')}")
        use("scrolling")
        shows("|nested-0:1*,4|nested-1:6*")
        assert active() == "One"
        sees(True, False, True)
    print("PASS windows keep their workspaces from one window manager to the next, also without any in between")

    keys = """
    for n = 1, 9 do
        w.bind("Super+" .. n, w.action("workspace_" .. n))
        w.bind("Super+Shift+" .. n, w.action("move_to_workspace_" .. n))
    end
    w.bind("Super+Shift+O", w.action("move_to_next_output"))
    w.bind("Super+Ctrl+O", w.action("move_workspace_to_next_output"))
    """
    for text in ("require('wadi').setup('floating')", f"local w = require('wadi'); w.use(w.plugin('floating_rust')) {keys}"):
        with spaces(root, outer, text) as desk:
            host, bar, shows, active = desk.host, desk.bar, desk.shows, desk.active
            red, green = map(bytes.fromhex, COLORS[:2])
            sees = lambda *want: until(lambda: (data := screenshot(outer)) and [c in data for c in (red, green)] == list(want))
            bar("outputs", "list")
            desk.terminal("One", COLORS[0])
            chord(host, 125, 4)
            shows("|nested-0:1,3*")
            sees(False, False)
            desk.terminal("Two", COLORS[1])
            sees(False, True)
            bar("go a:nested-0:1")
            shows("|nested-0:1*,3")
            assert active() == "One"
            sees(True, False)
            # It takes its window along, and an empty workspace ends.
            chord(host, 125, 42, 4)
            shows("|nested-0:3*")
            assert active() == "One"
            sees(True, True)
            # A window that the user chooses elsewhere brings its workspace.
            chord(host, 125, 2)
            shows("|nested-0:1*,3")
            sees(False, False)
            desk.look(f"activate {desk.label('Two')}")
            shows("|nested-0:3*")
            assert active() == "Two"

            packet(host, 7, 1)
            bar("outputs")
            shows("|nested-0:3*|nested-1:1*")
            chord(host, 125, 42, 24)
            until(lambda: active() == "Two")
            half = lambda data: b"".join(data[y*1280*3:(y*1280 + 640)*3] for y in range(0, 720, 7))
            until(lambda: green in (data := screenshot(outer)) and green not in half(data))
            # The whole workspace follows, and its number is free there.
            bar("go a:nested-0:3")
            until(lambda: active() == "One")
            chord(host, 125, 29, 24)
            shows("|nested-0:3*|nested-1:1,3*")
            packet(host, 7, 0)
            shows("|nested-0:1,3*")
            assert active() == "One"

            # The window that is being moved goes out of sight.
            x, y, *_ = bounds(until(lambda: red in (data := screenshot(outer)) and data), red)
            packet(host, 2, x + 60, y + 60)
            packet(host, 0, 125, 1)
            packet(host, 3, 0x110, 1)
            packet(host, 2, x + 90, y + 90)
            desk.settled()
            bar("go a:nested-0:1")
            shows("|nested-0:1*,3")
            packet(host, 2, x + 200, y + 200)
            packet(host, 3, 0x110)
            packet(host, 0, 125)
            sees(False, True)
            assert "management failed" not in desk.errors.read_text(), desk.errors.read_text()
            if outer.get("TEST_MODE") != "embedded":
                desk.settled()
                before, start = screenshot(outer), len(desk.listed.read_text())
                crash(root, host)
                until(lambda: active() == "Two")
                assert screenshot(outer) == before and "spaces" not in desk.listed.read_text()[start:]
                bar("go a:nested-0:3")
                shows("|nested-0:1,3*")
                assert active() == "One" and "fresh arrangement" not in desk.errors.read_text()
    print("PASS both floating window managers have workspaces on every display, also after a crash")


MAXIMIZE = """local w = require('wadi')
w.use(w.plugin('%s'))
w.layout({border = 4})
w.appearance({corner_radius = 16, shadow_size = 30, shadow_opacity = .8})
w.bind('Super+M', w.action('toggle_maximized'))
w.bind('Super+N', w.action('minimize'))
w.bind('Super+Shift+N', w.action('restore_minimized'))
"""


def maximize(root, outer):
    """Maximize and minimize from an app, a bar, keys and the mouse."""
    for plugin in ("floating", "floating_rust"):
        with spaces(root, outer, MAXIMIZE % plugin) as desk, ExitStack() as stack:
            host, look, active = desk.host, desk.look, desk.active
            log = root / f"app-{plugin}"
            said = lambda: log.read_text()
            sizes = lambda: [line for line in said().splitlines() if line.startswith("size")]
            app = stack.enter_context(run(
                desk.inner, "target/release/examples/test-xdg", "--seat", stdout=stack.enter_context(log.open("wb"))))

            def tell(command):
                app.stdin.write((command + "\n").encode())
                app.stdin.flush()
                sync(app, log)

            def states(label="a1"):
                look("sync")
                found = [w for w in (root / "listed").read_text().splitlines() if w.startswith(f"window {label}|")]
                return found[-1].rpartition("|")[2]

            def is_now(expected, label="a1"):
                try:
                    until(lambda: states(label) == expected)
                except RuntimeError:
                    raise AssertionError((states(label), expected)) from None

            blue = lambda: screenshot(outer).count(BLUE)
            everything = 1280 * 720
            until(lambda: "configured" in said())
            offers = lambda: [line for line in said().splitlines() if line.startswith("capabilities")]
            offered = offers()
            # Fullscreen, maximize and minimize, in any order.
            assert len(offered) == 1 and sorted(json.loads(offered[0].split(" ", 1)[1])) == [0] * 9 + [2, 3, 4], offered
            tell("follow")
            until(lambda: (b := bounds(screenshot(outer), BLUE)) and b[2:] == (320, 240))
            desk.settled()
            normal = screenshot(outer)

            # From the app. No border, no round corner and no shadow.
            tell("maximize")
            is_now("maximized,active")
            until(lambda: blue() == everything)
            assert sizes()[-1] == "size 1280 720 false" and "maximized true" in said()
            # It always gets an answer, also if nothing changes.
            for command, expected in (("maximize", "size 1280 720 false"), ("unmaximize", "size 320 240 false"),
                                      ("unmaximize", "size 320 240 false")):
                desk.settled()
                before = len(sizes())
                tell(command)
                until(lambda: len(sizes()) > before)
                desk.settled()
                assert sizes()[before:] == [expected], (command, sizes()[before:])
            until(lambda: screenshot(outer) == normal)
            # A window that cannot grow so far stays as it is.
            tell("fixed")
            desk.settled()
            before = len(sizes())
            tell("maximize")
            until(lambda: len(sizes()) > before)
            desk.settled()
            assert set(sizes()[before:]) == {"size 320 240 false"} and states() == "active"
            tell("free")
            desk.settled()

            # From a bar, and below a bar that needs room.
            look("maximize a1")
            is_now("maximized,active")
            room = root / f"room-{plugin}"
            panel = stack.enter_context(run(
                desk.inner, "target/release/examples/test-bar", stdout=stack.enter_context(room.open("wb"))))
            panel.stdin.write(b"add low top tlr 0 40 40 ffca5e18 0\n")
            panel.stdin.flush()
            until(lambda: blue() == 1280 * 680)
            panel.kill()
            panel.wait()
            until(lambda: blue() == everything)
            # Fullscreen is on top of it, and ends where it was.
            tell("fullscreen")
            is_now("maximized,active,full")
            tell("restore")
            is_now("maximized,active")
            look("unmaximize a1")
            is_now("active")
            until(lambda: screenshot(outer) == normal)

            # Away and back, in every way.
            desk.terminal("Two", COLORS[0])
            is_now("")
            look("activate a1")
            is_now("active")
            both = screenshot(outer)
            for away, back in (
                (lambda: tell("minimize"), lambda: look("activate a1")),
                (lambda: look("minimize a1"), lambda: look("unminimize a1")),
                (lambda: chord(host, 125, 49), lambda: chord(host, 125, 42, 49)),
                (lambda: look("away a1"), lambda: look("back a1")),
            ):
                away()
                is_now("minimized")
                until(lambda: active() == "Two" and blue() == 0)
                back()
                is_now("active")
                until(lambda: screenshot(outer) == both)
            # A window that is there does not take the focus.
            look(f"unminimize {desk.label('Two')}")
            desk.settled()
            is_now("active")
            if outer.get("TEST_MODE") != "embedded":
                # The worker has not answered the first when the second arrives.
                desk.settled()
                pid, = workers(host)
                os.kill(pid, signal.SIGSTOP)
                look("minimize a1")
                look("unminimize a1")
                os.kill(pid, signal.SIGCONT)
                desk.settled()
                is_now("active")
            # What is maximized returns so.
            chord(host, 125, 50)
            is_now("maximized,active")
            # Its size stays known while it is away, also after fullscreen.
            tell("fullscreen")
            is_now("maximized,active,full")
            look("minimize a1")
            until(lambda: "minimized" in states())
            desk.settled()
            before = len(sizes())
            tell("restore")
            until(lambda: len(sizes()) > before)
            assert set(sizes()[before:]) == {"size 1280 720 false"}, sizes()[before:]
            look("activate a1")
            is_now("maximized,active")
            chord(host, 125, 49)
            is_now("maximized,minimized")
            if outer.get("TEST_MODE") != "embedded":
                desk.settled()
                crash(root, host)
                is_now("maximized,minimized")
            look("activate a1")
            is_now("maximized,active")
            until(lambda: blue() == everything)

            # The mouse takes it off the edges, in its old size below the pointer.
            packet(host, 2, 960, 30)
            packet(host, 0, 125, 1)
            packet(host, 3, 0x110, 1)
            packet(host, 2, 968, 36)
            desk.settled()
            assert states() == "maximized,active"
            packet(host, 2, 960, 230)
            is_now("active")
            x, y, width, height = until(lambda: (b := bounds(screenshot(outer), BLUE)) and b[2] == 320 and b)
            assert abs(x + width * 3 // 4 - 960) < 8 and abs(y + 30 - 230) < 8, (x, y, width, height)
            packet(host, 3, 0x110)
            packet(host, 0, 125)

            # A first frame already has the size.
            desk.settled()
            start = len(said())
            tell("early-maximize")
            until(lambda: "configured" in said()[start:] and blue() == everything)
            desk.settled()
            assert {line for line in said()[start:].splitlines() if line.startswith("size")} == {"size 1280 720 false"}
            assert states("a3") == "maximized,active"

            # Scrolling can do neither, so nothing offers it any more.
            desk.config.write_text("")
            chord(host, 125, 42, 19)
            until(lambda: offers()[-1] == "capabilities [3, 0, 0, 0]")
            is_now("active", "a3")
            look("minimize a3", "maximize a3")
            tell("minimize")
            before = len(sizes())
            tell("maximize")
            until(lambda: len(sizes()) > before)
            desk.settled()
            assert states("a3") == "active" and blue() < everything
            # Such a request does not take back the one before.
            look(f"activate {desk.label('Two')}")
            until(lambda: active() == "Two")
            look("away a3")
            is_now("active", "a3")
            # Only the crash above.
            crashes = 0 if outer.get("TEST_MODE") == "embedded" else 1
            assert desk.errors.read_text().count("management failed") == crashes, desk.errors.read_text()
            app.kill()
            until(lambda: status(root, host)[3] == 1)
    print("PASS maximize and minimize from apps, bars, keys and the mouse, also after a crash")


def activation(root, outer):
    """A window comes forward for a token from recent input, and only then."""
    config, given = root / "activation.lua", root / "given-token"
    config.write_text(f"""
local w = require('wadi')
w.bind('Super+A', function() w.spawn('sh', '-c', 'echo "$XDG_ACTIVATION_TOKEN" > {given}') end)
""")
    with session(root, outer, "--config", config) as (host, inner), ExitStack() as stack:
        packet(host, 1, 1)
        logs = [root / f"activation-{i}" for i in range(2)]
        apps = []
        lines = lambda i: logs[i].read_text().splitlines()
        focused = lambda i: [w for w in lines(i) if w in ("focus", "blur")][-1:] == ["focus"]
        for i, log in enumerate(logs):
            apps.append(stack.enter_context(run(
                inner, "target/release/examples/test-activation", stdout=stack.enter_context(log.open("wb")))))
            until(lambda: focused(i))

        def tell(i, line):
            apps[i].stdin.write((line + "\n").encode())
            apps[i].stdin.flush()

        def token(i, how="token"):
            before = len(lines(i))
            tell(i, how)
            return until(lambda: next((w.split()[1] for w in lines(i)[before:] if w.startswith("token ")), None))

        def ask(i, text, works):
            tell(i, "activate " + text)
            if works:
                until(lambda: focused(i) and not focused(1 - i))
            else:
                time.sleep(.15)
                assert focused(1 - i) and not focused(i), (lines(0), lines(1))

        def launched():
            given.unlink(missing_ok=True)
            chord(host, 125, 30)
            return until(lambda: given.exists() and given.read_text().strip())

        def type_in(i):
            before = lines(i).count("key")
            chord(host, 30)
            until(lambda: lines(i).count("key") >= before + 2)

        ask(0, "invented", False)
        ask(0, token(0), False)  # It lost the focus, so its input is old.
        ask(0, token(1, "forge"), False)
        # Getting the focus is no input, so this would be a way to take it back.
        ask(0, token(1), False)
        type_in(1)
        good = token(1)
        ask(0, good, True)
        chord(host, 125, 38)
        until(lambda: focused(1))
        ask(0, good, False)  # Once only.
        ask(0, launched(), True)
        # Also from another workspace, where the window is out of sight.
        chord(host, 125, 3)
        until(lambda: not focused(0) and not focused(1))
        ask(0, launched(), True)
        settled = lambda: until(lambda: calm(root, host))
        settled()

        # A press counts for the window below it, before that has the focus.
        chord(host, 125, 38)
        until(lambda: focused(1))
        settled()
        seen = lines(0).count("press")
        packet(host, 2, 300, 350)
        packet(host, 3, 0x110, 1)
        until(lambda: lines(0).count("press") > seen)
        paste = lambda: subprocess.run(["wl-paste", "-n", "--primary"], env=inner,
                                       capture_output=True, timeout=5)
        tell(0, "select")
        until(lambda: paste().stdout == b"chosen")
        until(lambda: focused(0))
        good = token(0, "press")
        packet(host, 3, 0x110, 0)
        chord(host, 125, 38)
        until(lambda: focused(1))
        ask(0, good, True)
        settled()

        # A click on the last picture of a workspace does not lead back to it.
        chord(host, 125, 3)
        packet(host, 3, 0x110, 1)
        packet(host, 3, 0x110, 0)
        time.sleep(.3)
        assert not focused(0) and not focused(1)
        ask(0, launched(), True)
        type_in(0)
        late = token(0)
        with probe(root, inner, "lock", observer=(outer, host)) as (locker, _):
            tell(1, "activate " + late)
            tell(1, "activate " + token(0))
            assert paste().returncode != 0
            time.sleep(.15)
            assert not focused(0) and not focused(1)
            locker.stdin.close()
            assert locker.wait(timeout=3) == 0
        until(lambda: focused(0) and not focused(1))
        print("PASS activation by an app, a launch and from another workspace, not by stale, forged, used or locked tokens")


class Dragger:
    """A window of scripts/test-drag.rs."""

    def __init__(self, stack, root, host, outer, inner, color, version=3):
        Dragger.count = getattr(Dragger, "count", 0) + 1
        self.log, self.host, self.outer = root / f"drag-{Dragger.count}", host, outer
        self.color, self.mark, self.root = bytes.fromhex(color), 0, root
        before = status(root, host)[3]
        self.process = stack.enter_context(run(
            inner, "target/release/examples/test-drag", color, str(version),
            stdout=stack.enter_context(self.log.open("wb"))))
        until(lambda: status(root, host)[3] == before + 1 and calm(root, host))
        until(lambda: self.color in screenshot(outer))

    def lines(self):
        """What it reported since the last reset."""
        return [line for line in self.log.read_text().splitlines()[self.mark:] if line not in ("done", "painted")]

    def reset(self):
        # Every packet before this one is handled, and its events are here.
        status(self.root, self.host)
        self.tell("sync")
        self.mark = len(self.log.read_text().splitlines())

    def tell(self, *commands):
        for command in commands:
            before = self.log.read_text().count("done\n")
            self.process.stdin.write((command + "\n").encode())
            self.process.stdin.flush()
            until(lambda: self.log.read_text().count("done\n") > before or "error" in self.log.read_text())

    def saw(self, *wanted):
        """Exactly these lines, without the numbers of positions."""
        # Smithay repeats the position when a press ends early.
        def plain():
            return [text for text in positions() if text not in ("pointer motion", "frame")]

        def positions():
            return [" ".join(w for w in line.split() if not w.replace(".", "").lstrip("-").isdigit())
                    for line in self.lines()]
        try:
            until(lambda: plain() == list(wanted))
        except RuntimeError:
            raise AssertionError((plain(), wanted)) from None
        self.mark = len(self.log.read_text().splitlines())

    def middle(self):
        until(lambda: calm(self.root, self.host))  # It may still be on its way.
        x, y, w, h = bounds(screenshot(self.outer), self.color)
        return x + w // 2, y + h // 2


def drag(root, outer):
    """Apps drag data into each other, and every way to end that leaves them usable."""
    A, B = "aa1122", "22bb33"
    offered = ["offer type text/plain", "offer type text/other"]
    errors = root / "drag-errors"
    with errors.open("wb") as err, session(root, outer, stderr=err) as (host, inner), ExitStack() as stack:
        packet(host, 1, 1)
        app = lambda color, version=3: Dragger(stack, root, host, outer, inner, color, version)
        a, b = app(A), app(B)
        move = lambda at: packet(host, 2, *at)
        press = lambda: packet(host, 3, 0x110, 1)
        release = lambda: packet(host, 3, 0x110, 0)

        def shape():
            path = root / "host"
            before = len(path.read_text().splitlines())
            packet(host, 21, 0)
            until(lambda: len(path.read_text().splitlines()) > before)
            return path.read_text().splitlines()[-1].split()[1]

        def click(who):
            """It works as usual, with no button stuck."""
            move((1, 1))
            who.reset()
            move(who.middle())
            press()
            release()
            who.saw("pointer enter", "pointer press", "pointer release")

        def right_click(who, then):
            """The other button ends as well, so the next app gets the pointer."""
            move(who.middle())
            packet(host, 3, 0x111, 1)
            packet(host, 3, 0x111, 0)
            then.reset()
            move(then.middle())
            then.saw("pointer enter")

        def hold(who):
            move((1, 1))
            who.reset()
            move(who.middle())
            press()
            who.saw("pointer enter", "pointer press")
            until(lambda: calm(root, host))

        def start(who, bits="3", *more):
            hold(who)
            who.tell(f"source {bits}", *more, "drag")
            who.saw("pointer leave", *offered, f"offer can {names(bits)}", "drag enter with")

        def over(who):
            """Until the app has answered, a drop is refused."""
            a.reset()
            move(who.middle())
            until(lambda: any(line.startswith("source action") and "none" not in line for line in a.lines()))

        def names(bits):
            return "+".join(n for i, n in enumerate(("copy", "move", "ask")) if int(bits) >> i & 1)

        # Copy from one app into the other.
        start(a)
        assert shape() == "grabbing"
        b.reset()
        b.tell("auto 1 1")
        move(b.middle())
        b.saw(*offered, "offer can copy+move", "drag enter with", "offer action copy")
        a.saw("drag leave", "source target text/plain", "source action copy")
        assert shape() == "copy"
        x, y = b.middle()
        move((x + 5, y))
        b.saw("drag motion")
        packet(host, 3, 0x111, 1)  # Another button does nothing.
        packet(host, 3, 0x111, 0)
        release()
        b.saw("drag drop", "drag leave", "pointer enter")
        a.saw("source dropped")
        assert shape() == "default"
        b.tell("read", "finish")
        b.saw("read [dragged]")
        a.saw("source send", "source finished")
        b.tell("drop-offer")
        a.saw()

        # The app below prefers to move. Keys choose something else.
        start(a)
        b.reset()
        b.tell("auto 3 2")
        move(b.middle())
        b.saw(*offered, "offer can copy+move", "drag enter with", "offer action move")
        packet(host, 0, 29, 1)
        b.saw("offer action copy")
        packet(host, 0, 29, 0)
        b.saw("offer action move")
        a.saw("drag leave", "source target text/plain", "source action move", "source action copy", "source action move")
        # Leaving takes it back, and an old offer is worth nothing.
        move((1, 1))
        b.saw("drag leave")
        a.saw("source target none", "source action none")
        b.tell("accept text/plain", "want 1 1", "finish")
        over(b)
        b.reset()
        a.reset()
        release()
        b.saw("drag drop", "drag leave", "pointer enter")
        a.saw("source dropped")
        # Another drag can start before the target has read the first one.
        start(a, "1")
        b.tell("read", "finish")
        assert "read [dragged]" in b.lines()
        a.saw("source send", "source finished")
        # Firefox and GTK add types while the drag runs already.
        a.tell("late")
        b.reset()
        move((1, 1))
        move(b.middle())
        until(lambda: "offer type text/late" in b.lines())
        # Dropped where nothing takes it.
        move((1, 1))
        a.reset()
        release()
        a.saw("source cancelled")
        right_click(a, b)
        right_click(b, a)
        click(a)
        print("PASS copy, move, keys, late answers and two drags in a row")

        # Refused: no answer, no type, no common action.
        for answer in ((), ("accept none", "want 1 1"), ("accept text/plain", "want 2 2")):
            b.tell("manual")
            start(a, "1")
            move(b.middle())
            until(lambda: any(line.startswith("drag enter") for line in b.lines()))
            b.tell(*answer)
            assert shape() == ("no-drop" if answer else "grabbing")
            a.reset()
            b.reset()
            release()
            b.saw("drag leave", "pointer enter")
            until(lambda: a.lines()[-1:] == ["source cancelled"])
            assert "source dropped" not in a.lines()
        # Into itself, and without a source only there.
        a.tell("auto 3 1")
        hold(a)
        a.tell("source 3", "drag")
        a.reset()
        release()
        a.saw("drag drop", "source dropped", "drag leave", "pointer enter")
        a.tell("read", "finish")
        a.saw("source send", "read [dragged]", "source finished")
        a.tell("manual", "no-source")
        b.reset()
        hold(a)
        a.tell("drag")
        a.saw("pointer leave", "drag enter without")
        move(b.middle())
        a.saw("drag leave")
        b.saw()
        move(a.middle())
        release()
        a.saw("drag enter without", "drag drop", "drag leave", "pointer enter")
        click(b)

        # The target asks its user, and answers after the drop.
        b.tell("auto 7 4")
        start(a, "7")
        move(b.middle())
        a.saw("drag leave", "source target text/plain", "source action ask")
        release()
        b.reset()
        a.saw("source dropped")
        b.tell("want 3 2", "read", "finish")
        a.saw("source send", "source action move", "source finished")
        start(a, "7")
        over(b)
        release()
        until(lambda: "source dropped" in a.lines())
        a.reset()
        b.tell("drop-offer")
        a.saw("source cancelled")
        print("PASS refused, own window, no source and a choice after the drop")

        # The picture follows the pointer and goes away with the drag.
        pink, gray = bytes.fromhex("ff00ff"), bytes.fromhex("808182")
        find = lambda color: (box := bounds(screenshot(outer), color)) and box[:4]
        packet(host, 17, 0)
        start(a, "1", "icon 40 30 ff00ff")
        x, y = a.middle()
        until(lambda: find(pink) == (x, y, 40, 30))
        a.tell("shift -7 -9 40 30 808182")
        until(lambda: find(gray) == (x - 7, y - 9, 40, 30))
        assert pink not in screenshot(outer)
        until(lambda: "frame" in a.lines())
        x, y = b.middle()
        move((x, y))
        until(lambda: find(gray) == (x - 7, y - 9, 40, 30))
        move((1279, 719))
        until(lambda: find(gray) == (1272, 710, 8, 10))
        over(b)
        a.tell("drop-icon")
        until(lambda: find(gray) is None)
        a.reset()
        release()
        until(lambda: "source dropped" in a.lines())
        b.tell("drop-offer")
        start(a, "1", "icon 40 30 ff00ff")
        until(lambda: find(pink))
        move((1, 1))
        release()
        until(lambda: find(pink) is None)
        a.tell("no-icon")
        print("PASS the picture of a drag, its place, edge and end")

        # Every early end cancels, and drops nothing.
        def ends(how, after=lambda: None):
            b.tell("auto 1 1")
            start(a, "1")
            move(b.middle())
            until(lambda: "source action copy" in a.lines())
            a.reset()
            b.reset()
            how()
            until(lambda: "source cancelled" in a.lines() or not a.lines() and "drop-source" in str(how.__doc__))
            until(lambda: "drag leave" in b.lines())
            assert "drag drop" not in b.lines(), b.lines()
            release()
            after()
            assert "drag drop" not in b.lines()
            until(lambda: calm(root, host))
            click(a)
            click(b)

        ends(lambda: chord(host, 1))
        ends(lambda: packet(host, 1, 0), lambda: packet(host, 1, 1))

        def gone():
            """drop-source"""
            a.tell("drop-source")
        ends(gone)
        with ExitStack() as locks:
            holder = []
            ends(lambda: holder.append(locks.enter_context(probe(root, inner, "lock", observer=(outer, host)))),
                 lambda: (holder[0][0].stdin.close(), holder[0][0].wait(timeout=3)))
        if workers(host):
            # The window manager is not part of it.
            start(a, "1")
            over(b)
            release()
            until(lambda: "source dropped" in a.lines())
            b.tell("drop-offer")
            crash(root, host)
            click(a)

        # The app below goes away, before and after the drop.
        for dropped in (False, True):
            start(a, "1")
            b.tell("auto 1 1")
            move(b.middle())
            until(lambda: "source action copy" in a.lines())
            if dropped:
                release()
                until(lambda: "source dropped" in a.lines())
            a.reset()
            b.process.kill()
            until(lambda: status(root, host)[3] == 1)
            if dropped:
                a.saw("source cancelled")
            else:
                until(lambda: a.lines()[:2] == ["source target none", "source action none"])
                release()
                until(lambda: a.lines()[-1] == "source cancelled" or "drag drop" in a.lines())
            b = app(B)
            click(a)
        # The app that drags goes away.
        b.tell("auto 1 1")
        start(a, "1")
        move(b.middle())
        until(lambda: any(line.startswith("drag enter") for line in b.lines()))
        b.reset()
        a.process.kill()
        until(lambda: "drag leave" in b.lines())
        release()
        a = app(A)
        click(b)
        click(a)
        print("PASS Escape, console, lock, source and either app gone end a drag")

        # Without a source, only its window tells that an app is gone.
        a.tell("no-source")
        hold(a)
        a.tell("drag")
        a.process.kill()
        until(lambda: status(root, host)[3] == 1)
        b.reset()
        move((1, 1))
        move(b.middle())
        until(lambda: b.lines()[-1:] == ["pointer enter"])
        release()
        a = app(A)
        click(a)

        # Older apps know no actions.
        old = app("3344cc", 2)
        a.reset()
        start(a, "3")
        old.reset()
        move(old.middle())
        old.saw(*offered, "drag enter with")
        a.saw("drag leave", "source action copy")
        release()
        old.saw("drag drop", "drag leave", "pointer enter")
        a.saw("source dropped")
        old.tell("read", "drop-offer")
        a.saw("source send", "source finished")
        a.tell("auto 3 2")
        hold(old)
        old.tell("source old", "drag")
        a.reset()
        old.reset()
        move(a.middle())
        a.saw(*offered, "offer can copy", "drag enter with", "offer action copy")
        release()
        a.tell("read", "finish")
        old.saw("drag leave", "source target text/plain", "source send")
        a.tell("manual", "drop-offer")
        old.process.terminate()
        until(lambda: status(root, host)[3] == 2)

        # GTK 3 names its latest event, which can be the new focus.
        click(b)
        hold(a)
        a.tell("source 1", "drag-focus")
        until(lambda: any(line.startswith("drag enter") for line in a.lines()))
        release()
        until(lambda: "source cancelled" in a.lines())

        # Only the press that is still held can start one.
        hold(a)
        a.tell("source 1", "drag-stale")
        a.saw("source cancelled")
        release()
        a.saw("pointer release")
        a.tell("source 1", "drag", "source 1", "drag-focus")
        a.saw("source cancelled", "source cancelled")

        # A mistake ends the app that makes it, and nothing else.
        def wrong(what, *commands, drag_to_it=False, drop=False):
            bad = app("3344cc")
            if drag_to_it:
                start(a, "3")
                move(bad.middle())
                until(lambda: any(line.startswith("drag enter") for line in bad.lines()))
                if drop:
                    bad.tell("accept text/plain", "want 7 4" if drop == "ask" else "want 1 1")
                    release()
                    until(lambda: "drag drop" in bad.lines())
            else:
                hold(bad)
            bad.tell(*commands)
            until(lambda: "error" in bad.log.read_text())
            assert what in bad.log.read_text(), (what, bad.lines())
            until(lambda: status(root, host)[3] == 2)
            release()
            click(a)

        wrong('code: 0, object_id', "source 8")
        wrong("wl_data_source", "source 1", "source-again 1")
        wrong("wl_data_source", "source 1", "select")
        wrong("wl_data_device", "drag-window")
        wrong("wl_data_device", "source 1", "drag", "drag")
        wrong("wl_data_offer", "want 8 0", drag_to_it=True)
        wrong("wl_data_offer", "want 3 3", drag_to_it=True)
        wrong("wl_data_offer", "accept text/plain", "want 1 1", "finish", drag_to_it=True)
        wrong("wl_data_offer", "accept none", "finish", drag_to_it=True, drop=True)
        click(b)
        assert "panicked" not in errors.read_text(), errors.read_text()
    print("PASS older apps, stale presses and mistakes of apps")


def mouse(root, outer):
    """A game may hold the pointer, but only while its window is in use."""
    with session(root, outer) as (host, inner), ExitStack() as stack:
        packet(host, 1, 1)
        packet(host, 17, 1)  # Keep a pointer of its own, as on a real display.
        logs = [root / f"mouse-{i}" for i in range(2)]
        apps = []
        lines = lambda i: logs[i].read_text().splitlines()
        last = lambda i, *words: next((w for w in reversed(lines(i)) if w.split()[0] in words), None)
        focused = lambda i: last(i, "focus", "blur") == "focus"
        held = lambda i: last(i, "held", "freed") == "held"
        for i, log in enumerate(logs):
            apps.append(stack.enter_context(run(
                inner, "target/release/examples/test-mouse", stdout=stack.enter_context(log.open("wb")))))
            until(lambda: focused(i))
        settle = lambda: until(lambda: calm(root, host))

        def tell(i, line):
            before = lines(i).count("done")
            apps[i].stdin.write((line + "\n").encode())
            apps[i].stdin.flush()
            until(lambda: lines(i).count("done") > before)

        def at():
            path = root / "host"
            before = len(path.read_text().splitlines())
            packet(host, 18, 0)
            until(lambda: len(path.read_text().splitlines()) > before)
            return tuple(map(float, path.read_text().splitlines()[-1].split()[1:3]))

        def local(i):
            return tuple(map(float, last(i, "enter", "motion").split()[1:]))

        def moves(i, x, y):
            """Move and return whether the app also heard of a new position."""
            count = lambda word: sum(w.split()[0] == word for w in lines(i))
            raw, moved = count("raw"), count("motion")
            packet(host, 16, x & 0xffff, y & 0xffff)
            until(lambda: count("raw") > raw)
            assert last(i, "raw") == f"raw {x} {y} {2*x} {2*y}", last(i, "raw")
            at()  # The host is done with the movement.
            return count("motion") > moved

        # The second window has the focus. Put the pointer on it.
        settle()
        packet(host, 2, 300, 350)
        until(lambda: any(last(i, "enter", "leave") not in (None, "leave") for i in (0, 1)))
        game = next(i for i in (0, 1) if last(i, "enter", "leave") not in (None, "leave"))
        other = 1 - game
        packet(host, 3, 0x110, 1)
        packet(host, 3, 0x110, 0)
        until(lambda: focused(game))
        settle()
        inside = lambda i: last(i, "enter", "leave").startswith("enter")
        assert inside(game) and moves(game, 3, 2)

        # A lock keeps the pointer in place, and raw movement goes on.
        tell(game, "lock")
        until(lambda: held(game))
        start = at()
        assert not moves(game, 500, -7) and not moves(game, -40, 9)
        packet(host, 2, 5, 5)  # An absolute position does not move it either.
        assert at() == start and inside(game)
        # The pointer continues from where the game drew its own.
        tell(game, "hint 100 50")
        tell(game, "free")
        moves(game, 1, 1)
        until(lambda: local(game) == (101, 51))

        # Aiming with a button held does not end it.
        tell(game, "lock")
        until(lambda: held(game))
        packet(host, 3, 0x110, 1)
        assert not moves(game, 5, 5)
        packet(host, 3, 0x110, 0)
        assert not moves(game, 5, 5) and held(game)

        # The window next to it takes the focus, and the pointer stays in place.
        # This must not wait for either to draw.
        for i in (0, 1):
            tell(i, "still")
        chord(host, 125, 38)
        until(lambda: focused(other) and not held(game))
        assert inside(game) and moves(game, 1, 1)
        chord(host, 125, 35)
        until(lambda: held(game))
        for i in (0, 1):
            tell(i, "paint")
        settle()

        # The window grows below the pointer. The game hears where it is only
        # after the lock, and before a click.
        was, count = local(game), len(lines(game))
        chord(host, 125, 13)
        settle()
        time.sleep(.1)
        assert held(game) and local(game) == was
        assert not any(w.split()[0] in ("enter", "motion") for w in lines(game)[count:])
        tell(game, "free")
        packet(host, 3, 0x110, 1)
        packet(host, 3, 0x110, 0)
        until(lambda: "press" in lines(game)[count:])
        assert local(game) != was, was
        assert any(w.startswith("motion") for w in lines(game)[count:][:lines(game)[count:].index("press")])

        # A window that is not in use cannot take the pointer.
        tell(other, "lock")
        assert not held(other)
        assert moves(game, 1, 1)
        tell(other, "free")

        # A shortcut moves the focus away, and that frees the pointer.
        def leaves_by(leave, back):
            until(lambda: held(game))
            leave()
            until(lambda: not held(game))
            back()

        def switch(key):
            chord(host, 125, key)

        tell(game, "lock")
        leaves_by(lambda: switch(3), lambda: switch(2))
        # It comes back with the window, as the app asked for that.
        until(lambda: focused(game) or focused(other))
        settle()
        if not focused(game):
            chord(host, 125, 36 if game else 37)
        until(lambda: held(game))
        with probe(root, inner, "lock", observer=(outer, host)) as (locker, _):
            until(lambda: not held(game))
            locker.stdin.close()
            assert locker.wait(timeout=3) == 0
        until(lambda: held(game))
        tell(game, "free")

        # Once is once.
        tell(game, "lock-once")
        until(lambda: held(game))
        switch(3)
        until(lambda: not held(game))
        switch(2)
        until(lambda: focused(game))
        settle()
        time.sleep(.1)
        assert not held(game)
        tell(game, "free")

        # A confined pointer reaches every edge and slides along it.
        tell(game, "confine")
        until(lambda: held(game))
        for x, y in ((-3000, 0), (0, -3000), (3000, 0), (0, 3000)):
            moves(game, x, y)
            assert inside(game), (x, y, lines(game)[-6:])
        x, y = local(game)
        assert 318 < x < 320 and 238 < y < 240, (x, y)
        moves(game, -3000, 0)
        assert local(game)[0] < 1 and abs(local(game)[1] - y) < 1
        # A new region without the pointer lets go until it gets there.
        tell(game, "region 100 80 50 40")
        until(lambda: not held(game))
        moves(game, 120, 100 - int(y))
        until(lambda: held(game))
        moves(game, 300, 300)
        x, y = local(game)
        assert 149 < x < 150 and 119 < y < 120, (x, y)
        tell(game, "free")
        assert moves(game, 20, 0) and local(game)[0] > 160

        # A crash ends it too.
        packet(host, 2, 300, 350)
        until(lambda: inside(game))
        tell(game, "lock")
        until(lambda: held(game))
        apps[game].kill()
        apps[game].wait()
        settle()
        before = at()
        packet(host, 16, 30, 0)
        assert at()[0] == before[0] + 30
        print("PASS pointer lock, confinement, raw movement and every way out")


def x11_mouse(root, outer):
    """The same for X11 games, which know nothing of these protocols."""
    config, log = root / "mouse.lua", root / "x11-mouse"
    config.write_text(f"""
local w = require('wadi')
for key, how in pairs({{ A = 'aim', C = 'confine' }}) do
  w.bind('Super+' .. key, function()
    w.spawn('sh', '-c', 'exec python3 /wadi/scripts/x11-mouse.py ' .. how .. ' > {log}')
  end)
end
""")
    words = lambda: [tuple(map(int, w.split()[1:])) for w in log.read_text().splitlines()
                     if w.startswith("moved")] if log.exists() else []
    for key, aim in ((30, True), (46, False)):
        log.unlink(missing_ok=True)
        with session(root, dict(outer, DISPLAY=":77"), "--config", config) as (host, inner):
            packet(host, 1, 1)
            packet(host, 17, 1)
            until(Path("/tmp/.X11-unix/X0").exists)
            # Version 0.8.3 of xwayland-satellite can miss a window that opens
            # within milliseconds of its own start, until something wakes it.
            subprocess.run(["xprop", "-root", "WM_NAME"], env=dict(inner, DISPLAY=":0"),
                           check=True, timeout=5, stdout=subprocess.DEVNULL)
            time.sleep(.3)
            chord(host, 125, key)
            until(lambda: widths(outer)[0] > 0 and calm(root, host))
            x, y, *_ = bounds(screenshot(outer), bytes.fromhex(COLORS[0]))
            packet(host, 2, 300, 350)
            for down in (1, 0):
                packet(host, 3, 0x110, down)
            until(lambda: "grab 0" in log.read_text())

            def at():
                path = root / "host"
                before = len(path.read_text().splitlines())
                packet(host, 18, 0)
                until(lambda: len(path.read_text().splitlines()) > before)
                return tuple(map(float, path.read_text().splitlines()[-1].split()[1:3]))

            def turn():
                for _ in range(20):
                    packet(host, 16, 90, 0)
                    time.sleep(.02)

            if aim:
                # Only a pointer that Xwayland has locked follows the cursor of
                # the game, which goes back to the middle after each movement.
                # So turning goes on for far longer than the window is wide.
                middle = x + 200, y + 150
                until(lambda: at() == middle)
                before = len(words())
                turn()
                until(lambda: sum(x for x, _ in words()[before:]) > 1500 and at() == middle)
            else:
                # It stops at the edge of the window, in the middle of the
                # screen. Xwayland asks for that only after the grab.
                def stops():
                    packet(host, 2, 300, 350)
                    turn()
                    return 400 < at()[0] < 640

                until(stops)
                assert words()
    print("PASS X11 games that keep the pointer in the middle or inside their window")


def edges(root, outer):
    """Windows open in the size of the app, and the mouse resizes them by an edge."""
    folder = root / "edges"
    shutil.copytree("share/wadi/plugins", folder / "plugins")
    config, env = folder / "init.lua", root / "given-env"
    config.write_text(f"""
local w = require('wadi')
w.use(w.plugin('floating'))
w.bind('Super+A', function() w.spawn('sh', '-c', 'echo "$XCURSOR_SIZE" > {env}') end)
w.bind('Super+B', w.toggle_fullscreen)
""")
    outer = {k: v for k, v in outer.items() if k != "XCURSOR_SIZE"}
    with session(root, outer, "--config", config) as (host, inner), ExitStack() as stack:
        packet(host, 1, 1)
        packet(host, 17, 1)
        chord(host, 125, 30)
        until(lambda: env.exists() and env.read_text() == "24\n")

        def open_(color, size, *flags, cells="no"):
            return stack.enter_context(run(
                inner, "foot", "-d", "error", "-o", f"colors-dark.background={color}",
                "-o", "pad=0x0", "-o", f"resize-by-cells={cells}", "--window-size-pixels", size,
                *flags, "sleep", "60"))

        def box(color):
            """Bounds of a window that nothing covers: left, top, width, height."""
            data, pixel = screenshot(outer), bytes.fromhex(color)
            rows = [data[k:k + 3840] for k in range(0, len(data), 3840)]
            spots = [(row.find(pixel), y, row.rfind(pixel)) for y, row in enumerate(rows) if pixel in row]
            if not spots:
                return None
            left, right = min(s[0] for s in spots) // 3, max(s[2] for s in spots) // 3
            return left, spots[0][1], right + 1 - left, spots[-1][1] + 1 - spots[0][1]

        def shape(expected):
            path = root / "host"

            def told():
                before = len(path.read_text().splitlines())
                packet(host, 21, 0)
                until(lambda: len(path.read_text().splitlines()) > before)
                return path.read_text().splitlines()[-1].split()[1]
            until(lambda: told() == expected)

        # Tall, as a calculator.
        open_(COLORS[0], "300x420")
        x, y, w, h = until(lambda: box(COLORS[0]))
        until(lambda: calm(root, host))
        assert (w, h) == (300, 420), (w, h)

        # Outside, on the border, in the corners, and over the app itself.
        far, low = x + w, y + h
        for at, name in (((x - 6, y + 200), "w-resize"), ((far + 6, y + 200), "e-resize"),
                         ((x + 150, y - 6), "n-resize"), ((x + 150, low + 6), "s-resize"),
                         ((x - 1, y + 200), "w-resize"), ((x - 6, y - 6), "nw-resize"),
                         ((far + 6, y - 6), "ne-resize"), ((x - 6, low + 6), "sw-resize"),
                         ((far + 6, low + 6), "se-resize"), ((far + 6, low - 8), "se-resize"),
                         ((far + 40, low + 40), "default")):
            packet(host, 2, *at)
            shape(name)
        packet(host, 2, x + 150, y + 200)
        until(lambda: calm(root, host))

        def drag(start, by):
            packet(host, 2, *start)
            packet(host, 3, 0x110, 1)
            packet(host, 2, start[0] + by[0], start[1] + by[1])
            packet(host, 3, 0x110, 0)

        drag((far + 5, low + 5), (60, 40))
        until(lambda: box(COLORS[0]) == (x, y, 360, 460))
        # The opposite edges stay.
        drag((x - 5, y + 200), (-15, 0))
        until(lambda: box(COLORS[0]) == (x - 15, y, 375, 460))
        # A press without a movement changes nothing, and beside the window
        # there is nothing to grab.
        drag((x + 100, y - 5), (0, 0))
        drag((x + 500, y + 100), (40, 40))
        time.sleep(.2)
        assert box(COLORS[0]) == (x - 15, y, 375, 460)

        # A window of its own size on top. Its edge wins over the one below.
        open_(COLORS[1], "200x150")
        a, b, c, d = until(lambda: box(COLORS[1]))
        assert (c, d) == (200, 150)
        until(lambda: calm(root, host))
        drag((a + c + 5, b + d + 5), (30, 20))
        until(lambda: box(COLORS[1]) == (a, b, 230, 170))
        # An edge also brings its window forward.
        packet(host, 2, x + 200, y + 460 + 5)
        packet(host, 3, 0x110, 1)
        packet(host, 3, 0x110, 0)
        until(lambda: box(COLORS[1]) is None)
    with session(root, outer, "--config", config) as (host, inner), ExitStack() as stack:
        packet(host, 1, 1)
        packet(host, 17, 1)
        settled = lambda: until(lambda: calm(root, host))

        # The frame follows an app that stays smaller than its slot.
        below = open_(COLORS[0], "300x420", cells="yes")
        until(lambda: box(COLORS[0]))
        settled()
        x, y, w, h = box(COLORS[0])
        drag((x + w + 5, y + h + 5), (0, 11))
        settled()
        time.sleep(.2)
        x, y, w, h = box(COLORS[0])
        for up in (1, 9):
            packet(host, 2, x + 150, y - up)
            shape("n-resize")
        packet(host, 2, x + 150, y - 14)
        shape("default")

        # Beside a window another button belongs to the window below.
        open_(COLORS[1], "100x100")
        a, b, c, d = until(lambda: box(COLORS[1]))
        settled()
        packet(host, 2, a + c + 6, b + 50)
        for button in (0x110, 0x111):
            packet(host, 3, button, 1)
            packet(host, 3, button, 0)
            settled()
            time.sleep(.1)
            assert (box(COLORS[1]) is None) == (button == 0x111)
        below.terminate()
        until(lambda: box(COLORS[1]) == (a, b, c, d))
        settled()

        # The next display keeps its own edge.
        packet(host, 7, 1)
        settled()
        packet(host, 2, a + 50, b + 50)
        packet(host, 0, 125, 1)
        packet(host, 3, 0x110, 1)
        packet(host, 2, 635, b + 50)
        packet(host, 3, 0x110, 0)
        packet(host, 0, 125, 0)
        until(lambda: (now := box(COLORS[1])) and now[0] + now[2] == 638)
        settled()
        packet(host, 2, 639, b + 50)
        shape("e-resize")
        packet(host, 2, 643, b + 50)
        shape("default")
        packet(host, 7, 0)
        settled()

        # A fullscreen size is not a size of the app.
        open_(COLORS[2], "200x200", "--fullscreen")
        until(lambda: box(COLORS[2]) == (0, 0, 1280, 720))
        chord(host, 125, 48)
        until(lambda: (now := box(COLORS[2])) and now[2:] == (764, 500))
    print("PASS natural sizes, edge cursors and resizing by every kind of edge")


def titles(root, outer):
    """Apps leave their title bar out unless they or the user want it."""
    config, log = root / "titles.lua", root / "titles"
    setting = lambda on: config.write_text(
        f"require('wadi').appearance {{ title_bars = {str(on).lower()} }}\n")
    config.write_text("")
    errors = root / "titles-errors"
    with errors.open("wb") as err, session(root, outer, "--config", config, stderr=err) as (host, inner):
        packet(host, 1, 1)

        def swap(on):
            done = errors.read_text().count("configuration reloaded")
            setting(on)
            chord(host, 125, 42, 19)
            until(lambda: errors.read_text().count("configuration reloaded") > done and calm(root, host))

        with log.open("wb") as out, run(
                inner, "target/release/examples/test-decoration", stdout=out) as client:
            words = lambda: log.read_text().splitlines()
            modes = lambda: [w.split()[1] for w in words() if w.startswith("mode ")]

            def tell(command, *expected):
                before, seen = len(modes()), len(words())
                client.stdin.write((command + "\n").encode())
                client.stdin.flush()
                # The protocol promises an answer even if nothing changed.
                until(lambda: any(w.startswith("configure") for w in words()[seen:]))
                until(lambda: len(modes()) >= before + len(expected))
                time.sleep(.1)
                assert modes()[before:] == list(expected), (command, words())

            def reload(on, *expected):
                before = len(modes())
                swap(on)
                until(lambda: len(modes()) >= before + len(expected))
                time.sleep(.1)
                assert modes()[before:] == list(expected), (on, words())

            until(lambda: "painted" in words())
            # The answer comes with the first configure, ahead of any frame.
            assert modes() == ["ServerSide"] and words().index("mode ServerSide") < words().index("configure 1")
            assert "kde 2" in words(), words()
            tell("server")
            tell("client", "ClientSide")
            reload(True)
            tell("server")
            reload(False, "ServerSide")
            reload(True, "ClientSide")
            reload(False, "ServerSide")
            tell("client", "ClientSide")
            tell("unset", "ServerSide")
            # A new object needs an answer of its own.
            tell("again", "ClientSide", "ServerSide")
            client.stdin.write(b"unmap\n")
            client.stdin.flush()
            time.sleep(.2)
            tell("map", "ServerSide")
            if outer.get("TEST_MODE") != "embedded":
                # The defaults of a replacement do not touch the setting.
                reload(True, "ClientSide")
                for _ in range(2):
                    crash(root, host)
                    time.sleep(.3)  # A wrong change reaches the app by then.
                assert modes()[-1] == "ClientSide", words()
        swap(True)
        with log.open("wb") as out, run(
                inner, "target/release/examples/test-decoration", stdout=out):
            until(lambda: "painted" in words())
            assert modes() == ["ClientSide"] and "kde 1" in words(), words()

    # foot draws a title bar only where it has to.
    for on in (False, True):
        setting(on)
        errors = root / "foot"
        with session(root, outer, "--config", config) as (host, inner), errors.open("wb") as err, run(
                inner, "foot", "--config=/dev/null", "-o", "colors-dark.background=2266aa",
                "-o", "csd.color=ff00ff00", "-o", "csd.size=26", "sleep", "60", stderr=err):
            packet(host, 1, 1)
            until(lambda: screenshot(outer).count(BLUE) > 100_000)
            bar = lambda: screenshot(outer).count(bytes.fromhex("00ff00"))
            until(lambda: not on or bar() > 5000)
            time.sleep(.2)
            assert (bar() > 5000) == on, (on, bar())
            assert "no decoration manager" not in errors.read_text()
    print("Title bars passed")


def corners(root, outer):
    """Round corners change nothing else, and nothing at all once they are off."""
    config, errors = root / "corners.lua", root / "corners-errors"
    colors = [bytes.fromhex(c) for c in COLORS]

    def setting(radius, scale="1", border=4):
        config.write_text(f"""
local w = require('wadi')
w.layout {{ border = {border}, gaps = 20, margin = 20 }}
w.output('nested-0', {{ scale = {scale} }})
w.appearance {{ corner_radius = {radius}, focused_border = '#ff0000', inactive_border = '#ffff00' }}
w.bind('Super+B', w.toggle_fullscreen)
""")

    def terminal(inner, i):
        return run(inner, "foot", "-d", "error", "-o", f"colors-dark.background={COLORS[i]}",
                   "-o", f"colors-dark.foreground={COLORS[i]}", "sleep", "60")

    def near(got, want):
        # Blending with the background can round differently by one step.
        return len(got) == len(want) and (got == want or all(abs(a - b) <= 2 for a, b in zip(got, want)))

    def pixel(data, x, y):
        return data[3 * (1280 * y + x):][:3]

    for scale in ("1", "1.6"):
        setting(0, scale)
        with errors.open("wb") as err, session(
                root, outer, "--config", config, stderr=err) as (host, inner), ExitStack() as stack:
            packet(host, 1, 1)

            def reload(radius, border=4):
                done = errors.read_text().count("configuration reloaded")
                setting(radius, scale, border)
                chord(host, 125, 42, 19)
                until(lambda: errors.read_text().count("configuration reloaded") > done)
                settled()

            def settled():
                until(lambda: calm(root, host))
                shot = [None]

                def still():
                    old, shot[0] = shot[0], screenshot(outer)
                    return old == shot[0]
                until(still)
                return shot[0]

            def agree():
                """The screen, painted in parts, equals one complete picture."""
                until(lambda: near(grim(inner)[1], screenshot(outer)))

            stack.enter_context(terminal(inner, 0))
            until(lambda: colors[0] in screenshot(outer))
            plain = settled()
            x, y, w, h = bounds(plain, b"\xff\0\0")
            backdrop = pixel(plain, 2, 2)
            reload(24)
            round_ = settled()
            r = round(24 * float(scale))
            changed = {(i % 1280, i // 1280) for i in range(1280 * 720)
                       if plain[3 * i:3 * i + 3] != round_[3 * i:3 * i + 3]}
            assert len(changed) > r * r // 2, len(changed)
            for px, py in changed:
                assert min(px - x, x + w - 1 - px) < r and min(py - y, y + h - 1 - py) < r, (px, py)
            for px, py in ((x, y), (x + w - 1, y), (x, y + h - 1), (x + w - 1, y + h - 1)):
                assert pixel(round_, px, py) == backdrop, (px, py)
            # Every corner is a smooth arc and the mirror image of the others. The
            # terminal draws its text cursor in the first one.
            arcs = [[pixel(round_, fx(i), fy(j)) for j in range(r) for i in range(r)]
                    for fx in (lambda i: x + i, lambda i: x + w - 1 - i)
                    for fy in (lambda j: y + j, lambda j: y + h - 1 - j)]
            for arc in arcs[2:]:
                assert all(abs(a - b) <= 2 for one, two in zip(arcs[1], arc) for a, b in zip(one, two))
            assert len(set(arcs[1])) > 12, len(set(arcs[1]))
            agree()

            stack.enter_context(terminal(inner, 1))
            until(lambda: status(root, host)[3] == 2 and colors[1] in screenshot(outer))
            settled()
            agree()
            chord(host, 125, 35)  # Only the focus and its colors change.
            settled()
            agree()
            # Without a border the image itself is round, without a rim.
            reload(24, border=0)
            bare = settled()
            assert b"\xff\0\0" not in bare and b"\xff\xff\0" not in bare
            agree()
            reload(24)

            chord(host, 125, 48)
            # Square, up to the last pixel of the screen.
            until(lambda: (shot := screenshot(outer)) and {
                pixel(shot, *at) for at in ((1279, 0), (0, 719), (1279, 719))} in [{c} for c in colors])
            chord(host, 125, 48)
            until(lambda: backdrop in screenshot(outer)[:9])
            agree()
            reload(0)
            off = settled()
            reload(24)
            reload(0)
            assert settled() == off
            assert "visual effects" not in errors.read_text(), errors.read_text()
            if scale == "1":
                reload(24)
                packet(host, 7, 1)
                until(lambda: calm(root, host))
                chord(host, 125, 42, 24)  # One window on a rotated monitor at scale 2.
                settled()
                for name, area in (("nested-0", (0, 0, 640, 720)), ("nested-1", (640, 0, 640, 720))):
                    until(lambda: (shot := grim(inner, "-o", name)) and shot[0] == area[2:]
                          and near(shot[1], crop(screenshot(outer), *area)))
    # An app draws one opaque surface over another, which must not shine through
    # the edge. Its menu stays square.
    setting(0, border=0)
    log = root / "corners-menu"
    with errors.open("wb") as err, log.open("wb") as out, session(
            root, outer, "--config", config, stderr=err) as (host, inner), run(
            inner, "target/release/examples/test-scale", "cover", "popup", stdout=out):
        packet(host, 1, 1)
        until(lambda: "popup painted" in log.read_text())
        rest(root, host)
        plain = screenshot(outer)
        x, y, w, h = bounds(plain, BLUE)
        done = errors.read_text().count("configuration reloaded")
        setting(24, border=0)
        chord(host, 125, 42, 19)
        until(lambda: errors.read_text().count("configuration reloaded") > done)
        round_ = until(lambda: (shot := screenshot(outer)) != plain and shot)
        backdrop = pixel(plain, 2, 2)
        mixed = 0
        for i in range(1280 * 720):
            got = round_[3 * i:3 * i + 3]
            if got == plain[3 * i:3 * i + 3]:
                continue
            px, py = i % 1280, i // 1280
            assert min(px - x, x + w - 1 - px) < 24 and min(py - y, y + h - 1 - py) < 24, (px, py)
            part = (got[2] - backdrop[2]) / (BLUE[2] - backdrop[2])
            want = [b + part * (c - b) for b, c in zip(backdrop, BLUE)]
            assert all(abs(a - b) <= 2 for a, b in zip(got, want)), (px, py, got.hex())
            mixed += .1 < part < .9
        assert mixed > 20, mixed
    print("PASS round corners at scale 1 and 1.6, without a border, in fullscreen and on a turned monitor")


def opacity(root, outer):
    """Transparent windows show what is behind them, and their border does not fade."""
    folder, errors = root / "opacity", root / "opacity-errors"
    shutil.copytree("share/wadi/plugins", folder / "plugins")
    config = folder / "init.lua"
    colors = [bytes.fromhex(c) for c in COLORS]
    red, yellow = b"\xff\0\0", b"\xff\xff\0"

    def pixel(data, x, y):
        return data[3 * (1280 * y + x):][:3]

    def near(got, want, off=2):
        return len(got) == len(want) and (got == want or all(abs(a - b) <= off for a, b in zip(got, want)))

    def mix(top, under, part):
        return tuple(part * a + (1 - part) * b for a, b in zip(top, under))

    def setting(focused, inactive, radius=0, border=4, scale="1", floating=False):
        config.write_text(f"""
local w = require('wadi')
{"w.use(w.plugin('floating'))" if floating else "w.layout { gaps = 20, margin = 20 }"}
w.layout {{ border = {border} }}
w.output('nested-0', {{ scale = {scale} }})
w.appearance {{ focused_opacity = {focused}, inactive_opacity = {inactive}, corner_radius = {radius},
    focused_border = '#ff0000', inactive_border = '#ffff00' }}
w.bind('Super+B', w.toggle_fullscreen)
""")

    @contextmanager
    def desk(**options):
        setting(1, 1, **options)
        with errors.open("wb") as err, session(
                root, outer, "--config", config, stderr=err) as (host, inner), ExitStack() as stack:
            packet(host, 1, 1)

            def settled():
                until(lambda: calm(root, host))
                last = [None]

                def still():
                    old, last[0] = last[0], screenshot(outer)
                    return old == last[0]
                until(still)
                # Painted in parts or at once, the picture is the same.
                until(lambda: near(grim(inner)[1], screenshot(outer)))
                return last[0]

            def reload(*values, **extra):
                done = errors.read_text().count("configuration reloaded")
                setting(*values, **{**options, **extra})
                chord(host, 125, 42, 19)
                until(lambda: errors.read_text().count("configuration reloaded") > done)
                return settled()

            def terminal(i):
                stack.enter_context(run(
                    inner, "foot", "-d", "error", "-o", f"colors-dark.background={COLORS[i]}",
                    "-o", f"colors-dark.foreground={COLORS[i]}", "--window-size-pixels", "384x400", "sleep", "60"))
                until(lambda: status(root, host)[3] == i + 1 and colors[i] in screenshot(outer))
                return settled()
            yield host, inner, stack, terminal, reload, settled

    for scale in ("1", "1.6"):
        with desk(scale=scale) as (host, inner, stack, terminal, reload, settled):
            terminal(0)
            plain = terminal(1)
            backdrop = pixel(plain, 2, 2)
            middles = [(x + w // 2, y + h // 2) for x, y, w, h in (bounds(plain, c) for c in colors[:2])]
            shot = reload(.8, .5)
            for at, color, part in zip(middles, colors, (.5, .8)):
                assert near(pixel(shot, *at), mix(color, backdrop, part)), (at, pixel(shot, *at))
            for i in range(1280 * 720):
                old = plain[3 * i:3 * i + 3]
                if old in (backdrop, red, yellow):
                    assert shot[3 * i:3 * i + 3] == old, (i % 1280, i // 1280)
            chord(host, 125, 35)
            shot = settled()
            for at, color, part in zip(middles, colors, (.8, .5)):
                assert near(pixel(shot, *at), mix(color, backdrop, part)), (at, pixel(shot, *at))
            # With one opacity for both, only the borders need new pixels.
            reload(.8, .8)
            for key in (38, 35):
                chord(host, 125, key)
                shot = settled()
                for at, color in zip(middles, colors):
                    assert near(pixel(shot, *at), mix(color, backdrop, .8)), (at, pixel(shot, *at))
            chord(host, 125, 48)  # Fullscreen is opaque.
            until(lambda: pixel(screenshot(outer), 1279, 719) == colors[0])
            chord(host, 125, 48)
            until(lambda: pixel(screenshot(outer), 2, 2) == backdrop)
            chord(host, 125, 38)
            settled()
            for border in (4, 0, 30):
                for radius in (0, 24):
                    solid = reload(1, 1, radius=radius, border=border)
                    # Nothing shows between a round border and the image in it.
                    almost = reload(.999, .999, radius=radius, border=border)
                    worst = max(range(len(solid)), key=lambda i: abs(solid[i] - almost[i]))
                    assert abs(solid[worst] - almost[worst]) <= 3, (
                        scale, border, radius, worst // 3 % 1280, worst // 3840, solid[worst], almost[worst])
                    faint = reload(.5, .5, radius=radius, border=border)
                    assert near(pixel(faint, *middles[0]), mix(colors[0], backdrop, .5))
                    x, y, *_ = bounds(solid, colors[0])
                    if radius == 24 and border == 4:
                        assert pixel(faint, x - 4, y - 4) == backdrop
            # A third window pushes the first one partly off the screen.
            reload(1, 1, radius=24)
            solid = terminal(2)
            almost = reload(.999, .999, radius=24)
            assert near(solid, almost, 3)
            assert "visual effects" not in errors.read_text(), errors.read_text()

    with desk(floating=True) as (host, inner, stack, terminal, reload, settled):
        terminal(0)
        plain = terminal(1)
        backdrop = pixel(plain, 2, 2)
        shot = reload(.8, .5)
        x, y, w, h = bounds(plain, colors[1])
        lower = mix(colors[0], backdrop, .5)
        got = pixel(shot, x + 60, y + 60)
        assert near(got, mix(colors[1], lower, .8)), got

    # The surfaces of one app fade together. Its menu does not fade.
    with desk() as (host, inner, stack, terminal, reload, settled):
        log = root / "opacity-menu"
        stack.enter_context(run(inner, "target/release/examples/test-scale", "cover", "popup",
                                stdout=stack.enter_context(log.open("wb"))))
        until(lambda: "popup painted" in log.read_text())
        rest(root, host)
        plain = settled()
        backdrop = pixel(plain, 2, 2)
        shot = reload(.5, .5)
        half, menu = mix(BLUE, backdrop, .5), 0
        for i in range(1280 * 720):
            old, got = plain[3 * i:3 * i + 3], shot[3 * i:3 * i + 3]
            if old == BLUE:
                assert near(got, half), (i % 1280, i // 1280, got.hex())
            else:
                assert got == old, (i % 1280, i // 1280, got.hex())
                menu += old not in (backdrop, red)
        assert menu == 101 * 53, menu
    print("PASS opacity by focus at scale 1 and 1.6, over other windows, with round corners and stacked surfaces")


def shadows(root, outer):
    """Every pixel beside a window has the darkness of its shadow, and no window changes."""
    folder, errors = root / "shadows", root / "shadows-errors"
    shutil.copytree("share/wadi/plugins", folder / "plugins")
    config = folder / "init.lua"
    colors = [bytes.fromhex(c) for c in COLORS]
    red, yellow, paper = b"\xff\0\0", b"\xff\xff\0", bytes.fromhex("ca5e18")

    def pixel(data, x, y):
        return data[3 * (1280 * y + x):][:3]

    def near(got, want, off=2):
        return len(got) == len(want) and (got == want or all(abs(a - b) <= off for a, b in zip(got, want)))

    def shade(at, rect, soft, radius, opacity):
        """The formula of the shader, for one pixel and one window."""
        x, y, w, h = rect
        radius = min(radius + soft, w // 2, h // 2)
        qx = abs(at[0] + .5 - x - w / 2) - w / 2 + radius
        qy = abs(at[1] + .5 - y - soft // 4 - h / 2) - h / 2 + radius
        d = (max(qx, 0) ** 2 + max(qy, 0) ** 2) ** .5 + min(max(qx, qy), 0) - radius
        t = min(max((d + soft) / (2 * soft), 0), 1)
        return opacity * (1 - t * t * (3 - 2 * t))

    def setting(size, radius=0, border=4, scale="1", floating=False, alpha=1):
        config.write_text(f"""
local w = require('wadi')
{"w.use(w.plugin('floating'))" if floating else "w.layout { gaps = 8, margin = 8 }"}
w.layout {{ border = {border} }}
w.output('nested-0', {{ scale = {scale} }})
w.appearance {{ shadow_size = {size}, shadow_opacity = 0.8, corner_radius = {radius}, focused_opacity = {alpha},
    inactive_opacity = {alpha}, focused_border = '#ff0000', inactive_border = '#ffff00' }}
w.bind('Super+B', w.toggle_fullscreen)
""")

    @contextmanager
    def desk(**options):
        setting(0, **options)
        with errors.open("wb") as err, session(
                root, outer, "--config", config, stderr=err) as (host, inner), probe(
                root, inner, "wallpaper"), ExitStack() as stack:
            packet(host, 1, 1)

            def settled():
                until(lambda: calm(root, host))
                last = [None]

                def still():
                    old, last[0] = last[0], screenshot(outer)
                    return old == last[0]
                until(still)
                # Painted in parts or at once, the picture is the same.
                until(lambda: near(grim(inner)[1], screenshot(outer)))
                return last[0]

            def reload(size, **extra):
                done = errors.read_text().count("configuration reloaded")
                setting(size, **{**options, **extra})
                chord(host, 125, 42, 19)
                until(lambda: errors.read_text().count("configuration reloaded") > done)
                return settled()

            def terminal(i):
                stack.enter_context(run(
                    inner, "foot", "-d", "error", "-o", f"colors-dark.background={COLORS[i]}",
                    "-o", f"colors-dark.foreground={COLORS[i]}", "--window-size-pixels", "384x400", "sleep", "60"))
                until(lambda: status(root, host)[3] == i + 1 and colors[i] in screenshot(outer))
                return settled()
            yield host, inner, stack, terminal, reload, settled

    for scale in ("1", "1.6"):
        with desk(scale=scale) as (host, inner, stack, terminal, reload, settled):
            terminal(0)
            soft, edge = (round(v * float(scale)) for v in (24, 4))
            plain = terminal(1)
            # Side by side, only the wallpaper gets darker, by both shadows.
            for radius in (0, 24):
                plain = reload(0, radius=radius)
                frames = []
                for color in colors[:2]:
                    x, y, w, h = bounds(plain, color)
                    frames.append((x - edge, y - edge, w + 2 * edge, h + 2 * edge))
                dark = reload(24, radius=radius)
                darkest = 255
                pixels = zip(struct.iter_unpack("3s", plain), struct.iter_unpack("3s", dark), strict=True)
                for i, ((old,), (got,)) in enumerate(pixels):
                    if old == paper:
                        part = 1
                        for frame in frames:
                            part *= 1 - shade((i % 1280, i // 1280), frame, soft, round(radius * float(scale)), .8)
                        assert near(got, [v * part for v in paper]), (
                            scale, radius, i % 1280, i // 1280, got.hex(), part)
                        darkest = min(darkest, got[0])
                    elif old != got and old in (red, yellow, *colors):
                        assert near(got, old), (scale, radius, i % 1280, i // 1280, got.hex())
                assert darkest < 130, darkest
            assert reload(0, radius=24) == plain
            # The first window leaves the screen, and its shadow stays at the edge.
            terminal(2)
            lone = reload(0)
            dark = reload(24)
            assert colors[0] not in lone, "the first window is still visible"
            x, y, w, h = bounds(lone, colors[1])
            got = pixel(dark, 0, y + h // 2)
            one = 1 - shade((0, y + h // 2), (x - edge, y - edge, w + 2 * edge, h + 2 * edge), soft, 0, .8)
            assert got[0] < paper[0] * one - 20, (got.hex(), one)
            chord(host, 125, 48)  # A fullscreen window has none.
            # Its text cursor has another color.
            until(lambda: (shot := screenshot(outer)).count(colors[2]) > 1280 * 720 - 1000 and {
                pixel(shot, *at) for at in ((1279, 0), (0, 719), (1279, 719))} == {colors[2]})
            chord(host, 125, 48)
            until(lambda: near(screenshot(outer), dark))
            # Scrolling, opening and closing with shadows leaves none behind.
            chord(host, 125, 35)
            chord(host, 125, 35)
            until(lambda: colors[0] in screenshot(outer))
            settled()
            stack.enter_context(run(inner, "foot", "-d", "error", "sleep", "60"))
            until(lambda: status(root, host)[3] == 4)
            settled()
            chord(host, 125, 16)
            until(lambda: status(root, host)[3] == 3)
            settled()
            assert "visual effects" not in errors.read_text(), errors.read_text()

    # A window above another one darkens it, but never what shows through itself.
    with desk(floating=True) as (host, inner, stack, terminal, reload, settled):
        bx, by, bw, bh = bounds(terminal(0), colors[0])
        plain = terminal(1)
        x, y, w, h = (v + o for v, o in zip(bounds(plain, colors[1]), (-4, -4, 8, 8)))
        dark = reload(24)
        spot = next((px, y + h // 2) for px in (x - 3, x + w + 2) if pixel(plain, px, y + h // 2) == colors[0])
        want = [v * (1 - shade(spot, (x, y, w, h), 24, 0, .8)) for v in colors[0]]
        assert near(pixel(dark, *spot), want), (spot, pixel(dark, *spot).hex(), want)
        # Beside the lower window its own shadow may show through.
        for border, radius in ((4, 0), (4, 24), (0, 24)):
            bare = reload(0, alpha=.5, border=border, radius=radius)
            dark = reload(24, alpha=.5, border=border, radius=radius)
            assert bare != dark
            seen = 0
            # Without a border the windows lie a little differently.
            for py in range(max(y, by) + 12, min(y + h, by + bh) - 12):
                left, right = max(x, bx) + 12, min(x + w, bx + bw) - 12
                seen += max(right - left, 0)
                row = slice(3 * (1280 * py + left), 3 * (1280 * py + right))
                if bare[row] == dark[row]:
                    continue
                for px in range(left, right):
                    edges_ = min(px - x, x + w - 1 - px) < 28 and min(py - y, y + h - 1 - py) < 28
                    assert edges_ or near(pixel(bare, px, py), pixel(dark, px, py)), (border, radius, px, py)
            assert seen > 20_000, seen
        # The upper window is dragged off the lower one, painted in parts.
        dark = reload(24)
        packet(host, 2, x + w // 2, y + h // 2)
        packet(host, 0, 125, 1)
        packet(host, 3, 0x110, 1)
        for step in range(1, 9):
            packet(host, 2, x + w // 2 + 40 * step, y + h // 2 + 10 * step)
            settled()
        packet(host, 3, 0x110)
        packet(host, 0, 125)
        assert bounds(settled(), colors[1])[0] > x + 300
    print("PASS shadows beside, below and through windows at scale 1 and 1.6")


def blur(root, outer):
    """A sharp edge behind a transparent window becomes a smooth one, made only once."""
    from math import erf
    folder, errors = root / "blur", root / "blur-errors"
    shutil.copytree("share/wadi/plugins", folder / "plugins")
    config = folder / "init.lua"
    colors = [bytes.fromhex(c) for c in COLORS]
    left, right = bytes.fromhex("ca5e18"), bytes.fromhex("1890ca")

    def pixel(data, x, y):
        return data[3 * (1280 * y + x):][:3]

    def near(got, want, off=2):
        return len(got) == len(want) and (got == want or all(abs(a - b) <= off for a, b in zip(got, want)))

    def mix(top, under, part):
        return [part * a + (1 - part) * b for a, b in zip(top, under)]

    def smooth(at, edge, reach):
        """The colors around an edge, blurred, in the middle of a pixel."""
        return mix(right, left, (1 + erf((at + .5 - edge) * 2.5 / reach / 2 ** .5)) / 2)

    def setting(size, alpha=.5, radius=0, border=4, scale="1", floating=False, margin=20):
        config.write_text(f"""
local w = require('wadi')
{"w.use(w.plugin('floating'))" if floating else f"w.layout {{ gaps = 20, margin = {margin} }}"}
w.layout {{ border = {border} }}
w.output('nested-0', {{ scale = {scale} }})
w.appearance {{ blur_size = {size}, corner_radius = {radius}, focused_opacity = {alpha}, inactive_opacity = {alpha},
    focused_border = '#ff0000', inactive_border = '#ffff00' }}
""")

    @contextmanager
    def desk(**options):
        setting(0, **options)
        with errors.open("wb") as err, session(
                root, outer, "--config", config, stderr=err) as (host, inner), probe(
                root, inner, "wallpaper", str(round(640 / float(options.get("scale", 1))))) as (paper, request), ExitStack() as stack:
            packet(host, 1, 1)
            made = lambda: query(root, host, 12, "resources")[8]

            def settled():
                until(lambda: calm(root, host))
                last = [None]

                def still():
                    old, last[0] = last[0], screenshot(outer)
                    return old == last[0]
                until(still)
                # Painted in parts or at once, the picture is the same.
                until(lambda: near(grim(inner)[1], screenshot(outer)))
                return last[0]

            def reload(*size, **extra):
                done = errors.read_text().count("configuration reloaded")
                setting(*size, **{**options, **extra})
                chord(host, 125, 42, 19)
                until(lambda: errors.read_text().count("configuration reloaded") > done)
                return settled()

            def terminal(i, *program):
                stack.enter_context(run(
                    inner, "foot", "-d", "error", "-o", f"colors-dark.background={COLORS[i]}",
                    "-o", f"colors-dark.foreground={COLORS[i]}", "--window-size-pixels", "384x400",
                    *(program or ("sleep", "60"))))
                until(lambda: status(root, host)[3] == i + 1)
                return settled()
            yield host, inner, terminal, reload, settled, made, request

    for scale in ("1", "1.6"):
        with desk(scale=scale) as (host, inner, terminal, reload, settled, made, request):
            terminal(0)
            chord(host, 125, 33)  # One window as wide as the screen, over the edge.
            sharp = settled()
            chord(host, 125, 33)
            solid = reload(0, alpha=1)
            assert made() == 0
            x, y, w, h = bounds(solid, colors[0])
            reach = round(24 * float(scale))
            soft = reload(24)
            assert made() == 1, made()
            row = y + h // 2
            for px in range(x + 2, x + w - 2):
                want = mix(colors[0], smooth(px, 640, reach), .5)
                assert near(pixel(soft, px, row), want, 4), (scale, px, pixel(soft, px, row).hex(), want)
            clear = reload(0)
            for i in range(1280 * 720):
                inside = x <= i % 1280 < x + w and y <= i // 1280 < y + h
                assert inside or soft[3 * i:3 * i + 3] == clear[3 * i:3 * i + 3], (i % 1280, i // 1280)
            assert reload(0, alpha=1) == solid
            # Round corners show nothing beyond their arc.
            for border in (4, 0):
                clear = reload(0, radius=24, border=border)
                soft = reload(24, radius=24, border=border)
                for i in range(1280 * 720):
                    if clear[3 * i:3 * i + 3] in (left, right, b"\xff\0\0"):
                        assert near(soft[3 * i:3 * i + 3], clear[3 * i:3 * i + 3]), (border, i % 1280, i // 1280)
            # At the edge of the screen no color comes from the other side.
            solid = reload(24, border=0, margin=0, alpha=1)
            first = bounds(solid, colors[0])[0]
            assert first == 0 or scale != "1" and first < 4, first
            soft = reload(24, border=0, margin=0)
            for px in range(first, first + 3):
                assert near(pixel(soft, px, row), mix(colors[0], left, .5)), (px, pixel(soft, px, row).hex())
            # New windows, scrolling, focus and typing reuse the picture.
            reload(24)
            before = made()
            terminal(1, "sh", "-c", "for i in $(seq 20); do printf x; sleep .05; done; sleep 60")
            terminal(2)
            for key in (35, 35, 38, 38):
                chord(host, 125, key)
                time.sleep(.1)
            with run(inner, "foot", "-d", "error", "sleep", "60"):
                until(lambda: status(root, host)[3] == 4)
            until(lambda: status(root, host)[3] == 3)
            settled()
            assert made() == before, (made(), before)
            # The wallpaper commits again, and once more for the answer. Two
            # pictures, or one if both come in the same frame.
            request("demand")
            until(lambda: made() != before)
            settled()
            assert made() <= before + 2, (made(), before)
            # A floating window above a tile, on a rotated monitor at scale 2.
            packet(host, 7, 1)
            until(lambda: calm(root, host))
            for keys in ((125, 42, 24), (125, 24), (125, 42, 24), (125, 42, 57)):
                chord(host, *keys)
                until(lambda: calm(root, host))
            until(lambda: (shot := screenshot(outer)) and len({pixel(shot, px, 360) for px in range(640, 1280)}) > 8)
            for name, area in (("nested-0", (0, 0, 640, 720)), ("nested-1", (640, 0, 640, 720))):
                until(lambda: (shot := grim(inner, "-o", name)) and shot[0] == area[2:]
                      and near(shot[1], crop(screenshot(outer), *area)))
            assert "visual effects" not in errors.read_text(), errors.read_text()

    # A floating window blurs the window below it, and again when that changes.
    with desk(floating=True) as (host, inner, terminal, reload, settled, made, request):
        change = root / "blur-change"
        lower = (r'while [ ! -e "$1" ]; do sleep .05; done; printf "\033]11;#ffffff\a"; exec sleep 60', "x", str(change))
        reload(0, alpha=1)
        x, y, w, h = bounds(terminal(0, "sh", "-c", *lower), colors[0])
        solid = terminal(1)
        ux, uy, uw, uh = bounds(solid, colors[1])
        assert x < ux < x + w < ux + uw, "the upper window must cover an edge of the lower one"
        before = made()
        sharp = reload(0)
        soft = reload(24)
        assert made() > before
        edge, row = x + w + 4, max(y, uy) + 150
        spot = lambda shot, px: pixel(shot, px, row)
        # Far from the edge there is one color, and near it a smooth change.
        def step(shot):
            line = [spot(shot, px) for px in range(edge - 40, edge + 30)]
            return max(abs(a - b) for one, two in zip(line, line[1:]) for a, b in zip(one, two))
        assert step(soft) < 6 and step(sharp) > 20, (step(soft), step(sharp))
        before = made()
        chord(host, 30)
        settled()
        assert made() == before
        # The lower window changes, and what is kept equals a fresh picture.
        old = spot(settled(), x + w - 60)
        change.touch()
        until(lambda: made() > before)
        until(lambda: spot(screenshot(outer), x + w - 60) != old)
        kept = settled()
        reload(0)
        assert near(reload(24), kept)
        # Moving it needs new pictures, and leaves no trace of the old place.
        packet(host, 2, ux + uw // 2, uy + uh // 2)
        packet(host, 0, 125, 1)
        packet(host, 3, 0x110, 1)
        for step in range(1, 6):
            packet(host, 2, ux + uw // 2 + 37 * step, uy + uh // 2 + 11 * step)
            settled()
        packet(host, 3, 0x110)
        packet(host, 0, 125)
        settled()
        assert made() > before
        before = made()
        request("demand")
        until(lambda: made() > before)
        assert "visual effects" not in errors.read_text(), errors.read_text()
    print("PASS blur of the desktop and of lower windows at scale 1 and 1.6, made only when needed")


def setups(root, outer):
    """A shortcut switches the whole configuration and keeps every window."""
    folder = root / "setups-test"
    started = root / "setup-programs"

    def write(name, text):
        path = folder / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(f"local wadi = require('wadi')\n{text}\n")

    def border(name, color, more=""):
        write(f"setups/{name}/init.lua",
              f"wadi.appearance {{ focused_border = '#{color}' }}\n{more}\n"
              f"wadi.autostart {{ 'sh', '-c', 'echo {name} >>{started}' }}")

    shortcuts = "".join(
        f"wadi.bind('Super+F{i}', wadi.switch_setup('{name}'))\n"
        for i, name in enumerate(("one", "two", "floating"), 1))
    F1, F2, F3, RELOAD = (125, 59), (125, 60), (125, 61), (125, 42, 19)
    border("one", "ff0000", "wadi.layout { border = 1 }")
    border("two", "00ff00")
    border("floating", "0000ff", "wadi.use(wadi.plugin('floating_rust'))")
    write("local/init.lua", "wadi.layout { border = 6 }")
    write("init.lua", "wadi.setup('one')\n" + shortcuts)
    errors = root / "setups-errors"
    with errors.open("wb") as err, session(
            root, outer, "--config", folder / "init.lua", stderr=err) as (host, inner), run(
            inner, "foot", "-d", "error", "-o", f"colors-dark.background={COLORS[0]}",
            "sleep", "60") as client:
        packet(host, 1, 1)
        count = lambda color: screenshot(outer).count(bytes.fromhex(color))
        text = errors.read_text

        def press(keys, *said):
            # Wadi writes one message in several pieces.
            start = len(text())
            chord(host, *keys)
            until(lambda: all(words in text()[start:] for words in said) and calm(root, host))
            assert client.poll() is None

        def shows(color):
            # Six pixels from local/, not the one of the first setup.
            until(lambda: count(color) > 5000)

        shows("ff0000")
        press(F2, "reloaded, setup two")
        shows("00ff00")
        press(RELOAD, "reloaded, setup two")
        shows("00ff00")
        # Another window manager takes over the same window, and gives it back.
        press(F3, "reloaded, setup floating")
        shows("0000ff")
        press(F2, "reloaded, setup two")
        shows("00ff00")

        # A broken setup changes nothing.
        border("one", "ff0000", "wadi.layout { gap = 1 }")
        press(F1, "keeping previous configuration", "setups/one/init.lua:3")
        shows("00ff00")
        press(RELOAD, "reloaded, setup two")
        border("one", "ff0000", "wadi.layout { border = 1 }")

        if outer.get("TEST_MODE") != "embedded":
            crash(root, host)
            shows("00ff00")
            press(RELOAD, "reloaded, setup two")
            # The defaults forget a switch, since the setup may be to blame.
            for _ in range(8):
                crash(root, host)
                if "using default scrolling" in text():
                    break
            shows("70cac0")
            # They reload with Super+Shift+R as well.
            press(RELOAD, "reloaded, setup one")
            shows("ff0000")
            press(F2, "reloaded, setup two")
            shows("00ff00")

        # Naming another setup in the file ends the switch.
        write("init.lua", "wadi.setup('floating')\n" + shortcuts)
        press(RELOAD, "reloaded, setup floating")
        shows("0000ff")
        press(F1, "reloaded, setup one")
        shows("ff0000")
        # Only the login starts programs.
        assert started.read_text() == "one\n"
    print("Setups passed")


def grim(env, *args):
    """Size and pixels of a screenshot taken inside a session."""
    ppm = subprocess.check_output(["grim", "-t", "ppm", *args, "-"], env=env, timeout=5)
    _, size, _, data = ppm.split(b"\n", 3)
    return tuple(map(int, size.split())), data


def crop(data, x, y, w, h):
    return b"".join(data[3*(1280*row+x):3*(1280*row+x+w)] for row in range(y, y + h))


def alike(got, want):
    # The parent rounds the background down. GLES rounds it to the nearest.
    return len(got) == len(want) and (got == want or got.replace(
        bytes.fromhex("0d0f14"), bytes.fromhex("0c0f14")) == want)


def capture(root, outer):
    config = root / "capture.lua"
    base = "local w = require('wadi')\n"
    colors = [bytes.fromhex(c) for c in COLORS]

    def terminal(inner, i):
        return run(inner, "foot", "-d", "error", "-o", f"colors-dark.background={COLORS[i]}",
                   "-o", f"colors-dark.foreground={COLORS[i]}", "sleep", "60")

    for scale in ("1", "1.6"):
        config.write_text(base + f"w.output('nested-0', {{scale={scale}}})\n")
        with session(root, outer, "--config", config) as (host, inner), ExitStack() as stack:
            packet(host, 1, 1)
            for i in range(2):
                stack.enter_context(terminal(inner, i))
                until(lambda: status(root, host)[1:4] == (0, 0, i + 1) and colors[i] in screenshot(outer))
            until(lambda: alike(grim(inner)[1], screenshot(outer)))
            size, data = grim(inner, "-g", "100,50 200x100")
            factor = float(scale)
            x, y, w, h = (round(v * factor) for v in (100, 50, 200, 100))
            assert size == (w, h) and alike(data, crop(screenshot(outer), x, y, w, h))
            if scale != "1":
                continue
            packet(host, 7, 1)
            until(lambda: calm(root, host))
            chord(host, 125, 42, 24)  # One window on each monitor.
            until(lambda: (b := bounds(screenshot(outer), colors[1])) and b[0] >= 640)
            # The second one is rotated and has scale 2.
            for name, area in (("nested-0", (0, 0, 640, 720)), ("nested-1", (640, 0, 640, 720))):
                until(lambda: (shot := grim(inner, "-o", name)) and shot[0] == area[2:]
                      and alike(shot[1], crop(screenshot(outer), *area)))
    print("PASS screenshots equal the screen at scale 1 and 1.6, for a region and on a rotated monitor")

    with window(root, outer) as (host, inner, client, log, tell, size):
        until(lambda: (b := bounds(screenshot(outer), BLUE)) and b[2] > 400)
        until(lambda: calm(root, host))
        x, y, *_ = bounds(screenshot(outer), BLUE)
        packet(host, 2, x + 100, y + 100)
        until(lambda: "enter parent" in log.read_text())
        shade = bytes.fromhex("f01414")
        tell("cursor-red")
        red = until(lambda: screenshot(outer).count(shade))
        assert red == 400 and grim(inner, "-c")[1].count(shade) == red
        assert grim(inner)[1].count(shade) == 0

        # Copying must not open a window, so fullscreen and focus survive.
        chord(host, 125, 33)
        until(lambda: size() == "size 1280 720 false")
        until(lambda: calm(root, host))
        focus = log.read_text().count("blur")
        image = subprocess.check_output(["grim", "-"], env=inner, timeout=5)
        subprocess.run(["wl-copy", "-t", "image/png"], input=image, env=inner, check=True,
                       timeout=5, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        paste = lambda: subprocess.run(["wl-paste", "-n"], env=inner, capture_output=True, timeout=5)
        assert paste().stdout == image and len(image) > 1000
        assert status(root, host)[3] == 1 and size() == "size 1280 720 false"
        with probe(root, inner, "lock", observer=(outer, host)) as (locker, request):
            assert paste().returncode != 0
            assert not any(grim(inner)[1])
            locker.stdin.close()
            assert locker.wait(timeout=3) == 0
        assert paste().stdout == image
        assert log.read_text().count("blur") == focus + 1  # Only for the lock.
        # A window can replace what a tool copied, and the tool's owner exits.
        subprocess.run(["wl-copy", "--clear"], env=inner, check=True, timeout=5)
        assert paste().returncode != 0
    print("PASS the cursor on request, a copied screenshot without a window, nothing while locked")

    with window(root, outer) as (host, inner, client, log, tell, size), ExitStack() as stack:
        errors = root / "capture-errors"

        def tool(name):
            path = root / f"capture-{name}"
            out, err = (stack.enter_context(open(p, "wb")) for p in (path, errors))
            process = stack.enter_context(run(inner, "target/release/examples/test-capture",
                                              stdout=out, stderr=err))
            until(lambda: "done" in path.read_text())

            def ask(command):
                process.stdin.write((command + "\n").encode())
                process.stdin.flush()
            return process, path.read_text, ask

        settled = lambda: calm(root, host)
        until(lambda: (b := bounds(screenshot(outer), BLUE)) and b[2] > 400)
        until(settled)
        process, text, ask = tool("stream")
        last = lambda: [s for s in text().splitlines() if not s.startswith("hash")][-1]
        ask("capture")
        until(lambda: "ready 921600" in text())
        # The next frame waits for a change and costs nothing until then.
        ask("capture")
        time.sleep(.2)
        before = query(root, host, 6, "metrics")
        time.sleep(.5)
        assert query(root, host, 6, "metrics")[2:4] == before[2:4] and text().count("ready") == 1
        packet(host, 2, 640, 360)
        time.sleep(.2)
        assert text().count("ready") == 1, "a cursor that is not captured woke a stream"
        tell("repaint")
        until(lambda: text().count("ready") == 2)
        # A frame that waits when the screen locks shows the lock, not windows.
        ask("capture")
        with probe(root, inner, "lock", observer=(outer, host)) as (locker, request):
            until(lambda: last() == "ready 0")
            locker.stdin.close()
            assert locker.wait(timeout=3) == 0
        ask("capture")
        until(lambda: last() == "ready 921600")
        ask("small")
        until(lambda: "failed Value(BufferConstraints)" in text())
        # A dropped frame and a dropped session leave nothing behind.
        ask("capture")
        ask("drop-frame")
        ask("capture")
        packet(host, 7, 1)
        until(lambda: "size 640 720" in text())
        until(lambda: "failed Value(BufferConstraints)" in text().split("size 640 720")[-1])
        ask("capture")
        until(lambda: "ready 460800" in text())
        process, text, ask = tool("second")
        ask("output-1")
        until(lambda: "size 720 640" in text())
        ask("capture")
        until(lambda: last() == "ready 460800" and "transform _90" in text())
        ask("capture")
        time.sleep(.2)  # Let it wait before its output changes.
        packet(host, 7, 4)  # Rotate back. The old buffer no longer fits.
        until(lambda: text().count("size 640 720") == 2)
        ask("capture")
        until(lambda: last().startswith("ready"))
        ask("capture")
        time.sleep(.2)  # Let it wait before its output changes.
        packet(host, 7, 3)
        until(lambda: "stopped" in text())
        until(lambda: "failed Value(Stopped)" in text())
        packet(host, 7, 0)
        until(settled)

        for bad, message in (("empty", "no buffer"), ("damage", "invalid damage"), ("again", "already sent"),
                             ("duplicate", "already exists"), ("bad-option", "unknown capture option"),
                             ("truncate", "")):
            process, text, ask = tool(bad)
            if bad == "again":
                ask("capture")
                until(lambda: "ready" in text())
            ask(bad)
            until(lambda: process.poll() is not None)
            assert message in errors.read_text(), (bad, errors.read_text())
            assert host.poll() is None
        # Leaving while a frame waits.
        process, text, ask = tool("leaver")
        ask("capture")
        until(lambda: "ready" in text())
        ask("capture")
        ask("drop-session")
        process.kill()
        process.wait()
        tell("repaint")
        until(lambda: alike(grim(inner)[1], screenshot(outer)))
    print("PASS waiting frames, locks, resized and removed monitors, and misuse that harms only its client")


def client_drags(root, outer):
    picture = lambda: screenshot(outer)
    box = lambda: bounds(picture(), BLUE)
    for policy in ("init", "floating-rust", "floating"):
        with window(root, outer, "--config", f"examples/{policy}.lua") as (host, inner, client, log, tell, size):
            idle = lambda: calm(root, host)
            until(box)
            if policy == "init":
                chord(host, 125, 42, 57)  # Float it.
                until(lambda: (b := box()) and b[1] > 100)
                until(idle)
            time.sleep(.1)
            x, y, w, h = until(box)
            since = lambda n: log.read_text()[n:]

            def press(at=(20, 20)):
                n = len(log.read_text())
                packet(host, 2, x + at[0], y + at[1])
                packet(host, 3, 0x110, 1)
                until(lambda: "button Pressed" in since(n))
                until(idle)
                return n

            def ask(command, sync="restore"):
                tell(command)
                # A reply to a later request proves that this one was read.
                n = log.read_text().count("size ")
                tell(sync)
                until(lambda: log.read_text().count("size ") > n)

            # Refused: no press, an old serial, a second button.
            packet(host, 2, x + 20, y + 20)
            ask("move")
            packet(host, 2, x + 60, y + 60)
            until(idle)
            n = press()
            ask("stale-move")
            packet(host, 2, x + 50, y + 40)
            packet(host, 3, 0x110)
            until(lambda: "button Released" in since(n))
            n = press()
            packet(host, 3, 0x111, 1)
            until(lambda: since(n).count("button Pressed") == 2)
            ask("move")
            packet(host, 2, x + 50, y + 40)
            packet(host, 3, 0x111)
            packet(host, 3, 0x110)
            until(lambda: since(n).count("button Released") == 2)
            until(idle)
            assert box() == (x, y, w, h)

            # Accepted: the window follows from the point of the press.
            n = press()
            ask("move")
            until(lambda: "leave" in since(n))
            packet(host, 2, x + 70, y + 60)
            until(lambda: box() == (x + 50, y + 40, w, h))
            packet(host, 3, 0x111, 1)
            packet(host, 3, 0x111)
            packet(host, 3, 0x110)
            until(idle)
            until(lambda: "enter parent 70" not in since(n) and "enter parent 20 20" in since(n))
            assert "button Released" not in since(n)
            packet(host, 2, x + 200, y + 100)
            until(idle)
            x, y = x + 50, y + 40
            assert box() == (x, y, w, h)
            n = press()
            packet(host, 3, 0x110)
            until(lambda: "button Released" in since(n))

            if policy == "init":
                n = press()
                ask("resize-top-left")
                packet(host, 2, x - 10, y - 5)
                until(lambda: box() == (x - 30, y - 25, w + 30, h + 25))
                assert size().endswith("true")
                packet(host, 3, 0x110)
                until(lambda: size() == f"size {w + 30} {h + 25} false")
                x, y, w, h = box()
                n = press()
                ask("resize-right")
                packet(host, 2, x + 60, y + 90)
                until(lambda: box() == (x, y, w + 40, h))
                packet(host, 3, 0x110)
                until(idle)
                chord(host, 125, 33)
                until(lambda: picture().count(BLUE) == 1280 * 720)
                x, y = 0, 0
                n = press()
                ask("move", "fullscreen")
                packet(host, 2, 90, 90)
                packet(host, 3, 0x110)
                until(lambda: "button Released" in since(n))
                chord(host, 125, 33)
                x, y, w, h = until(lambda: (b := box()) and b[2] < 1280 and b)
            n = press()
            ask("move")
            until(lambda: "leave" in since(n))
            client.kill()
            until(lambda: BLUE not in picture() and status(root, host)[3] == 0)
            packet(host, 3, 0x110)
            again = root / "again"
            with again.open("wb") as out, run(
                    inner, "target/release/examples/test-xdg", "--seat", stdout=out):
                x, y, *_ = until(box)
                until(idle)
                packet(host, 2, x + 30, y + 30)
                packet(host, 3, 0x110, 1)
                packet(host, 3, 0x110)
                until(lambda: "button Released" in again.read_text())
        print(f"PASS {policy}: an app moves its window only during its own press, and nothing sticks")


def delayed(root, outer):
    """Stop only the verified test child. The parent display gets no input."""
    with session(root, outer) as (host, inner):
        packet(host, 1, 1)
        blue, purple = bytes.fromhex("2266aa"), bytes.fromhex("8844dd")
        trace = root / "slow"
        with trace.open("wb") as log, run(
            inner, "target/release/examples/test-xdg", "--frame", stdout=log
        ) as client:
            until(lambda: screenshot(outer).count(blue) == 320 * 240)
            until(lambda: status(root, host)[1:] == (0, 0, 1, 1) and calm(root, host))
            pid, = workers(host)
            fd = os.pidfd_open(pid)
            try:
                signal.pidfd_send_signal(fd, signal.SIGSTOP)
                until(lambda: Path(f"/proc/{pid}/stat").read_text().split()[2] == "T")
                chord(host, 125, 13)
                packet(host, 2, 300, 350)
                packet(host, 0, 125, 1)
                packet(host, 3, 0x110, 1)
                for x in range(301, 557):
                    packet(host, 2, x, 350)
                packet(host, 3, 0x110, 0)
                packet(host, 0, 125)
                seq, queued, busy, mapped, managed = status(root, host)
                assert (queued, busy, mapped, managed) == (3, 1, 1, 1)
                client.stdin.write(b"repaint\n")
                client.stdin.flush()
                until(lambda: trace.read_text().count("frame") == 2)
                until(lambda: screenshot(outer).count(purple) == 320 * 240)
                client.stdin.close()
                assert client.wait(timeout=3) == 0
                until(lambda: purple not in screenshot(outer))
                assert status(root, host) == (seq, 4, 1, 0, 1)
            finally:
                signal.pidfd_send_signal(fd, signal.SIGCONT)
                os.close(fd)
        until(lambda: status(root, host) == (seq + 4, 0, 0, 0, 1))
        assert purple not in screenshot(outer)
        print(f"PASS delayed worker {pid}, seq {seq}..{seq+4}, 256 deltas coalesced, repaint and retirement before reply")
        with run(inner, "foot", "-d", "error", "-o", f"colors-dark.background={COLORS[0]}",
                 "sleep", "45") as client:
            until(lambda: widths(outer)[0] > 560)
            assert workers(host) == [pid]
            fd = os.pidfd_open(pid)
            try:
                signal.pidfd_send_signal(fd, signal.SIGKILL)
            finally:
                os.close(fd)
            until(lambda: status(root, host) == (1, 0, 0, 1, 1) and
                  not Path(f"/proc/{pid}").exists())
            # The second quick failure gives default scrolling, a third stops.
            pid, = workers(host)
            kill(pid)
            until(lambda: status(root, host) == (1, 0, 0, 1, 1) and
                  not Path(f"/proc/{pid}").exists())
            pid, = workers(host)
            fd = os.pidfd_open(pid)
            try:
                signal.pidfd_send_signal(fd, signal.SIGSTOP)
                until(lambda: Path(f"/proc/{pid}/stat").read_text().split()[2] == "T")
                chord(host, 125, 13)
                until(lambda: status(root, host)[2] == 1)
                until(lambda: status(root, host)[-1] == 0 and not workers(host))
                time.sleep(0.25)
                assert not workers(host)
            finally:
                os.close(fd)
            assert client.poll() is None and widths(outer)[0] > 560
            chord(host, 125, 29, 42, 1)
            until(lambda: status(root, host)[1:] == (0, 0, 1, 1) and len(workers(host)) == 1)
            assert pid not in workers(host)
            chord(host, 125, 13)
            until(lambda: widths(outer)[0] > 660)
            pid, = workers(host)
            fd = os.pidfd_open(pid)
            try:
                signal.pidfd_send_signal(fd, signal.SIGSTOP)
                until(lambda: Path(f"/proc/{pid}/stat").read_text().split()[2] == "T")
                chord(host, 125, 12)
                assert status(root, host)[2] == 1
                chord(host, 125, 29, 42, 1)
                until(lambda: status(root, host)[1:] == (0, 0, 1, 1) and
                      not Path(f"/proc/{pid}").exists())
                until(lambda: 560 < widths(outer)[0] < 630)
            finally:
                os.close(fd)
            print("PASS disconnected and stalled workers, retained client, manual recovery in fixed IPC mode")


def stop_callback(root, outer):
    config = root / "stop.lua"
    config.write_text("local w=require('wadi'); w.bind('Super+B', function() w.stop() end)")
    with session(root, outer, "--config", config) as (host, inner):
        packet(host, 1, 1)
        with run(inner, "foot", "-d", "error", "-o", f"colors-dark.background={COLORS[0]}",
                 "sleep", "45") as client:
            until(lambda: widths(outer)[0] > 560)
            chord(host, 125, 48)
            until(lambda: status(root, host)[-1] == 0 and not workers(host))
            assert client.poll() is None and widths(outer)[0] > 560
            chord(host, 125, 29, 42, 1)
            until(lambda: status(root, host)[1:] == (0, 0, 1, 1))
            chord(host, 125, 13)
            until(lambda: widths(outer)[0] > 660)
            print("PASS Lua stop retained client and independent recovery restored input")


def pressure(root, outer):
    with trio(root, outer) as (host, logs, clients):
        until(lambda: status(root, host)[1:] == (0, 0, 3, 1))
        pid, = workers(host)
        fd = os.pidfd_open(pid)
        try:
            signal.pidfd_send_signal(fd, signal.SIGSTOP)
            until(lambda: Path(f"/proc/{pid}/stat").read_text().split()[2] == "T")
            packet(host, 0, 125, 1)
            for _ in range(129):
                chord(host, 35)
            assert status(root, host)[1:3] == (128, 1)
            chord(host, 35)
            packet(host, 0, 125)
            clients[2].terminate()
            clients[2].wait(timeout=3)
            until(lambda: status(root, host)[1:] == (0, 0, 2, 1) and
                  not Path(f"/proc/{pid}").exists())
            until(lambda: widths(outer)[2] == 0 and min(widths(outer)[:2]) > 560)
            chord(host, 30)
            chord(host, 28)
            until(lambda: logs[1].read_bytes().endswith(b"a\n"))
            assert len(workers(host)) == 1
            print("PASS 128 queued actions, bounded fallback, concurrent close and surviving input")
        finally:
            os.close(fd)


def floating(root, outer, profile):
    with session(root, outer, "--config", f"examples/{profile}.lua") as (host, inner):
        packet(host, 1, 1)
        with run(inner, "foot", "-d", "error", "-o", f"colors-dark.background={COLORS[0]}",
                 "sleep", "45"):
            def left():
                data = screenshot(outer)
                return data[1280*140*3:1280*141*3].find(bytes.fromhex(COLORS[0])) // 3
            until(lambda: left() in range(42, 52) and calm(root, host))
            start = left()
            chord(host, 125, 42, 38)
            until(lambda: left() == start + 32)
            chord(host, 125, 42, 35)
            until(lambda: left() == start)
            # Foot opens at 700 x 500, less its title bar. Super and the
            # right button drag its corner.
            def size():
                box = bounds(screenshot(outer), bytes.fromhex(COLORS[0]))
                return box and box[2:]
            near = lambda *want: (s := size()) and all(abs(a - b) < 24 for a, b in zip(s, want))
            until(lambda: near(700, 500))
            packet(host, 2, 400, 300)
            packet(host, 0, 125, 1)
            packet(host, 3, 0x111, 1)
            packet(host, 2, 500, 350)
            packet(host, 2, 200, 200)
            packet(host, 3, 0x111, 0)
            packet(host, 0, 125, 0)
            until(lambda: near(500, 400) and calm(root, host))
            # Foot resizes in whole cells, and Wadi centers it in its frame.
            assert abs(left() - start) < 10
            # The size stays through a move.
            start = left()
            chord(host, 125, 42, 38)
            until(lambda: left() == start + 32)
            assert near(500, 400), size()
            end = status(root, host)
            assert (end[0] == 0) == (outer.get("TEST_MODE") == "embedded")
            print(f"PASS {profile} terminal configured actions and mouse resize")


def autoreload(root, outer):
    """A save applies by itself, in every way that editors save a file."""
    home = root / "auto"
    real = home / "dots/wadi"
    (real / "setups/mine").mkdir(parents=True)
    config = home / "wadi"
    config.symlink_to("dots/wadi")
    init, look = real / "init.lua", real / "setups/mine/look.lua"
    errors = root / "auto-errors"
    text = errors.read_text

    def lines(what):
        return text().count(what)

    def border(color):
        return f"local w = require('wadi')\nw.layout {{ border = 8 }}\nw.appearance {{ focused_border = '#{color}' }}\n"

    def replace(path, content):
        # As Vim and most others: a new file under the old name.
        aside, fresh = path.with_name(path.name + "~"), path.with_name(".fresh.swp")
        fresh.write_text(content)
        path.rename(aside)
        fresh.rename(path)
        aside.unlink()

    # A file that does not work at the start ends nothing.
    init.write_text("local w = require('wadi')\nw.layout { gapz = 3 }\n")
    with errors.open("wb") as err, session(
            root, outer, "--config", config / "init.lua", stderr=err) as (host, inner):
        until(lambda: 'layout has no option "gapz", did you mean "gaps"?' in text())
        with run(inner, "foot", "-d", "error", "sleep", "120"):
            until(lambda: status(root, host)[3] == 1)
            worker = workers(host)
            packet(host, 1, 1)

            def shows(color):
                until(lambda: bytes.fromhex(color) in screenshot(outer))

            def saved(color, save):
                before = lines("configuration reloaded")
                save()
                try:
                    shows(color)
                except RuntimeError:
                    raise RuntimeError(f"no {color} in {text()[-900:]}")
                until(lambda: lines("configuration reloaded") == before + 1)
                time.sleep(.3)
                assert lines("configuration reloaded") == before + 1, text()[-600:]

            saved("ff0000", lambda: init.write_text(border("ff0000")))
            saved("00ff00", lambda: replace(init, border("00ff00")))

            # Neither other files nor the same content.
            before = text()
            (real / ".init.lua.swp").write_text("x")
            (real / "notes").write_text("x")
            init.touch()
            replace(init, init.read_text())
            time.sleep(.7)
            assert text() == before, text()[len(before):]

            # A mistake keeps what works, and a fix applies.
            init.write_text("local w = require('wadi')\nw.appearance { blur_sice = 3 }\n")
            until(lambda: 'appearance has no option "blur_sice", did you mean "blur_size"?' in text())
            assert "init.lua:2:" in text()
            shows("00ff00")

            # A module that did not exist, then in a setup that did not.
            init.write_text("require('extra')")
            until(lambda: 'module "extra" not found' in text())
            saved("0000ff", lambda: (real / "extra.lua").write_text(border("0000ff")))
            init.write_text("require('wadi').setup('new')")
            until(lambda: 'setup "new" not found' in text())

            def folder():
                (real / "setups/new").mkdir()
                time.sleep(.2)
                (real / "setups/new/init.lua").write_text(border("ff00ff"))

            saved("ff00ff", folder)
            look.write_text(border("ffff00"))
            (real / "setups/mine/init.lua").write_text("require('look')")
            saved("ffff00", lambda: init.write_text("require('wadi').setup('mine')"))
            saved("00ffff", lambda: look.write_text(border("00ffff")))
            # This computer's settings win, and leave with their file.
            local = real / "local/init.lua"
            local.parent.mkdir()
            saved("ff8000", lambda: local.write_text(border("ff8000")))
            saved("00ffff", local.unlink)

            # A switch to a setup with a mistake happens when that is fixed.
            broken = real / "setups/broken/init.lua"
            broken.parent.mkdir()
            broken.write_text(border("aa00aa") + "w.oops()\n")
            keys = "local w = require('wadi')\nw.bind('Super+F9', w.switch_setup('broken'))\n"
            before = lines("configuration reloaded")
            init.write_text(keys + "w.setup('mine')\n")
            until(lambda: lines("configuration reloaded") > before and calm(root, host))
            chord(host, 125, 67)
            until(lambda: 'wadi has no "oops"' in text())
            broken.write_text(border("aa00aa") + "w.oopz()\n")
            until(lambda: 'wadi has no "oopz"' in text())
            shows("00ffff")
            saved("aa00aa", lambda: broken.write_text(border("aa00aa")))
            init.write_text("require('wadi').setup('mine')")
            until(lambda: bytes.fromhex("aa00aa") in screenshot(outer) or bytes.fromhex("00ffff") in screenshot(outer))
            time.sleep(.4)
            init.write_text(border("00ffff") + "w.setup('mine')\n")
            time.sleep(.4)
            broken.unlink()
            shows("00ffff")

            # Many saves in a row are one, and the last one counts.
            before = lines("configuration reloaded")
            for step in range(12):
                look.write_text(border(f"{step:02x}8040"))
                time.sleep(.02)
            shows("0b8040")
            assert lines("configuration reloaded") - before <= 6

            # The whole folder is another one.
            other = home / "other"
            other.mkdir()
            (other / "init.lua").write_text(border("8000ff"))

            def relink():
                (home / "next").symlink_to("other")
                (home / "next").rename(config)

            saved("8000ff", relink)
            before = text()
            init.write_text(border("123456"))
            time.sleep(.4)
            assert text() == before

            # Off, saving does nothing until the shortcut.
            off = "local w = require('wadi')\nw.auto_reload(false)\n"
            saved("654321", lambda: (other / "init.lua").write_text(off + border("654321")))
            (other / "init.lua").write_text(border("abcdef"))
            time.sleep(.4)
            assert bytes.fromhex("abcdef") not in screenshot(outer)
            chord(host, 125, 42, 19)
            shows("abcdef")
            saved("fedcba", lambda: (other / "init.lua").write_text(border("fedcba")))

            assert workers(host) == worker
            # Nothing runs between two saves.
            rest(root, host)
            time.sleep(.3)  # The last question was a wake too.

            def wakes():
                pids = [host.pid, *worker]
                return [next(line for line in Path(f"/proc/{pid}/status").read_text().splitlines()
                             if line.startswith("voluntary")) for pid in pids]

            before = wakes()
            time.sleep(1)
            assert wakes() == before, (before, wakes())
    print("PASS saved files apply once, mistakes keep the working configuration")


def fault_panel(root, outer):
    """A mistake shows on the screen until it is fixed or clicked away."""
    red, dark, marked = (bytes.fromhex(c) for c in ("e05c66", "1c1d24", "472730"))
    config = root / "panel.lua"
    base = "local w = require('wadi')\nw.layout { border = 0, gaps = 0, margin = 0 }\n"
    errors = root / "panel-errors"

    def pixel(shot, px, py):
        start = (py * 1280 + px) * 3
        return shot[start:start + 3]

    def panel(shot=None):
        """The box of the accent and the background, and the marked line."""
        shot = shot or screenshot(outer)
        accent, body = bounds(shot, red), bounds(shot, dark)
        if not accent or not body:
            return None
        line = bounds(shot, marked)
        x, y = accent[0], min(accent[1], body[1])
        return x, y, body[0] + body[2] - x, max(accent[1] + accent[3], body[1] + body[3]) - y, line

    config.write_text(base + "w.appearance {\n    title_bars = false,\n    corner_radios = 12,\n}\n")
    with errors.open("wb") as err, session(root, outer, "--config", config, stderr=err) as (host, inner):
        packet(host, 1, 1)
        x, y, w, h, line = until(panel)
        # In the middle of the top, and only the wrong line is marked.
        assert y == 16 and abs(x + w / 2 - 640) <= 1 and 400 < w < 1000 and 100 < h < 300, (x, y, w, h)
        assert line and y + h / 3 < line[1] < y + h and line[3] < 25, line
        shot = screenshot(outer)
        letters = {pixel(shot, px, py) for px in range(x, x + w, 2) for py in range(y, y + h, 2)}
        assert len(letters) > 40

        # A session with the defaults works, and typing goes to the window.
        typed = root / "typed"
        with run(inner, "foot", "-d", "error", "-o", "colors-dark.background=0000ff", "sh", "-c",
                 'read -r line; printf %s "$line" >"$1"; sleep 60', "x", typed):
            until(lambda: status(root, host)[3] == 1)
            until(lambda: bytes.fromhex("0000ff") in screenshot(outer))
            assert panel()
            chord(host, 30)
            chord(host, 28)
            until(lambda: typed.exists() and typed.read_text() == "a")

            # Another mistake is a new message in the same program.
            first, = panels_of(host)
            config.write_text(base + "\n" * 9 + "w.layout {\n")
            until(lambda: "keeping previous configuration" in errors.read_text())
            until(lambda: panel() and panel()[:4] != (x, y, w, h))
            assert panels_of(host) == [first], (panels_of(host), first, errors.read_text()[-900:])

            # Fixed, nothing is left.
            config.write_text(base)
            until(lambda: panel() is None)
            until(lambda: not panels_of(host))

            def working(more):
                done = errors.read_text().count("configuration reloaded")
                config.write_text(base + more)
                until(lambda: errors.read_text().count("configuration reloaded") > done and calm(root, host))
                until(lambda: panel() is None)

            # No scale cuts letters off. The space at the right stays empty.
            for scale in (1.25, 1.5, 1.75, 2):
                working(f"w.output('nested-0', {{ scale = {scale} }})\n")
                config.write_text(base + "w.appearance { corner_radius = " + "{ 'long words' }, " * 9 + "}\n")
                until(lambda: panel() and panel()[1] == round(16 * scale))
                shot = screenshot(outer)
                px, py, pw, ph, _ = panel(shot)
                edge = {pixel(shot, right, down) for right in range(px + pw - round(12 * scale), px + pw)
                        for down in range(py, py + ph)}
                assert edge <= {dark, marked}, (scale, len(edge))
            config.write_text(base)
            until(lambda: panel() is None)

            # Not whole pixels, and a click that only the panel gets.
            working("w.output('nested-0', { scale = 1.6 })\n")
            config.write_text(base + "w.close_windows()\n")
            bx, by, bw, bh, line = until(panel)
            until(lambda: panel()[1] == 26)
            bx, by, bw, bh, line = panel()
            assert bh > 1.3 * 100 and bx + bw <= 1280
            packet(host, 2, bx + 40, by + 40)
            packet(host, 3, 0x110, 1)
            packet(host, 3, 0x110, 0)
            until(lambda: panel() is None)
            until(lambda: not panels_of(host))
            # It comes back with the next mistake.
            config.write_text(base + "w.close_windowz()\n")
            until(panel)

            # Closing the panel by force changes nothing else.
            pid, = panels_of(host)
            os.kill(pid, signal.SIGKILL)
            until(lambda: panel() is None)
            config.write_text(base + "w.close_windoww()\n")
            until(panel)
            assert status(root, host)[3] == 1
        # The lock covers it, and it is there again afterwards.
        with probe(root, inner, "lock", observer=(outer, host)) as (locker, _):
            assert panel() is None
            locker.stdin.close()
            assert locker.wait(timeout=3) == 0
        until(panel)
        config.write_text(base)
        until(lambda: panel() is None)

    # A window manager that ends without a word. What the screen said before is
    # about something else, even if a click hid it.
    if outer.get("TEST_MODE") != "embedded":
        with errors.open("wb") as err, session(root, dict(outer, WADI_NESTED_PATIENCE="60"), "--config", config,
                                               stderr=err) as (host, _):
            packet(host, 1, 1)
            # This search takes years, so the worker never answers. Ended before it
            # has read the file, it would leave that to the next one.
            endless = base + "local _ = ('a'):rep(40):find(('a?'):rep(40) .. ('a'):rep(40))\n"
            used = lambda: int(Path(f"/proc/{workers(host)[0]}/stat").read_text().split()[13])
            # The third failure comes soon after the others, so it is enough.
            for hide, failures in ((False, 2), (True, 1)):
                config.write_text(base + "w.close_windowz()\n")
                x, y, _, _, line = until(panel)
                assert line
                if hide:
                    packet(host, 2, x + 40, y + 40)
                    packet(host, 3, 0x110, 1)
                    packet(host, 3, 0x110, 0)
                    until(lambda: panel() is None)
                    until(lambda: not panels_of(host))
                rest(root, host)  # No look at the last file is left.
                before = used()
                config.write_text(endless)
                until(lambda: used() > before + 20)
                if failures == 2:
                    # Some editors write a file twice. The next worker reads that
                    # anyway, so it must not stop the defaults too.
                    config.touch()
                    time.sleep(.3)  # Wadi has noticed it by then.
                for _ in range(failures):
                    pid, = workers(host)
                    kill(pid)
                    until(lambda: workers(host) not in ([], [pid]))
                # It names no line.
                until(lambda: (shown := panel()) and shown[4] is None)
                until(lambda: calm(root, host))
                config.write_text(base)
                until(lambda: panel() is None)
            # A fix that is saved while nobody answers waits for the next worker.
            rest(root, host)
            before, done = used(), errors.read_text().count("configuration reloaded")
            config.write_text(endless)
            until(lambda: used() > before + 20)
            config.write_text(base)
            time.sleep(.3)  # Wadi has noticed it by then.
            kill(*workers(host))
            until(lambda: errors.read_text().count("configuration reloaded") > done)
            until(lambda: panel() is None)
            # Who asks for the defaults gets them, whatever was saved before.
            rest(root, host)
            before = used()
            config.write_text(endless)
            until(lambda: used() > before + 20)
            config.touch()
            time.sleep(.3)
            pid, = workers(host)
            chord(host, 125, 29, 42, 1)
            replaced(root, host, pid)
        # The same from the start with a mistake. Wadi runs on its defaults then,
        # and a restart has to read the fix by itself.
        config.write_text(base + "w.close_windowz()\n")
        with errors.open("wb") as err, session(root, dict(outer, WADI_NESTED_PATIENCE="60"), "--config", config,
                                               stderr=err) as (host, _):
            packet(host, 1, 1)
            until(panel)
            rest(root, host)
            before = used()
            config.write_text(endless)
            until(lambda: used() > before + 20)
            config.write_text(base)
            time.sleep(.3)
            crash(root, host)
            until(lambda: panel() is None)
            assert "using default scrolling" not in errors.read_text(), errors.read_text()

    # A window manager that fails later than its file loads, under a name that
    # is no text.
    folder = root / "policy"
    (folder / "plugins/broken").mkdir(parents=True)
    plugin = folder / "plugins/broken/init.lua"
    good = Path("share/wadi/plugins/floating/init.lua").read_text()
    main = os.fsencode(folder) + b"/caf\xe9.lua"
    with open(main, "w") as file:
        file.write("local w = require('wadi')\nw.use(w.plugin('broken'))\n")
    plugin.write_text(good.replace("local function propose(view)\n", "local function propose(view)\n    if view then error('not today') end\n"))
    assert "not today" in plugin.read_text()
    with errors.open("wb") as err, session(root, outer, "--config", main, stderr=err) as (host, inner):
        packet(host, 1, 1)
        until(lambda: "using default scrolling" in errors.read_text())
        until(panel)
        assert "init.lua" in errors.read_text() and "not today" in errors.read_text()
        # It started only once there was something to connect to.
        assert "wadi-panel" not in errors.read_text(), errors.read_text()
        with run(inner, "foot", "-d", "error", "sleep", "60"):
            until(lambda: status(root, host)[3] == 1)
            plugin.write_text(good)
            until(lambda: "configuration reloaded" in errors.read_text())
            until(lambda: panel() is None)
            assert status(root, host)[3] == 1

    # One that works at first. Nothing reads its files again when it breaks, so
    # the message of the failure itself has to stay.
    propose, focus = "local function propose(view)\n", '    elseif kind == "focus" then\n'
    foot = lambda i: run(inner, "foot", "-d", "error", "-o", f"colors-dark.background={COLORS[i]}", "sleep", "60")
    for name, changes in {
            "decides": {propose: propose + "    if next(windows) then error('not today') end\n"},
            # Wadi refuses the decision, and no line is to blame.
            "refused": {"stack = table.move(state, 1, #state, 1, {})": "stack = {}"},
            # Without saved state it fails again while it hears what is open.
            "forgets": {focus: focus + "        error('not today')\n", "state = state, ": ""}}.items():
        text = good
        for old, new in changes.items():
            assert text.count(old) == 1, old
            text = text.replace(old, new)
        plugin.write_text(text)
        with errors.open("wb") as err, session(root, outer, "--config", main, stderr=err) as (host, inner), \
                ExitStack() as stack:
            packet(host, 1, 1)
            until(lambda: calm(root, host))
            assert not errors.read_text() and panel() is None
            stack.enter_context(foot(0))
            if name == "forgets":
                x, y, *_ = until(lambda: bounds(screenshot(outer), bytes.fromhex(COLORS[0])))
                stack.enter_context(foot(1))
                until(lambda: bytes.fromhex(COLORS[1]) in screenshot(outer))
                assert not errors.read_text()
                packet(host, 2, x + 2, y + 2)
                packet(host, 3, 0x110, 1)
                packet(host, 3, 0x110, 0)
            until(lambda: "using default scrolling" in errors.read_text())
            shown = until(panel)
            time.sleep(.3)
            assert panel() == shown, (name, shown, panel())
            # The red headline names the file and the line, or only says
            # "Configuration". An error at run time shows no code.
            x, y, w, *_ = shown
            shot = screenshot(outer)
            end = max(px for px in range(x + 10, x + w) for py in range(y + 5, y + 40) if pixel(shot, px, py) == red)
            assert (end - x > 200) == (name != "refused"), (name, end - x)
            assert "keeping previous" not in errors.read_text(), errors.read_text()
            plugin.write_text(good)
            until(lambda: "configuration reloaded" in errors.read_text())
            until(lambda: panel() is None)
    print("PASS a mistake shows until it is fixed or clicked away")


def reload_profiles(root, outer):
    from shutil import copytree

    config = root / "wadi"
    config.mkdir()
    copytree("share/wadi/plugins", config / "plugins")
    init = config / "init.lua"
    lua = config / "plugins/floating/init.lua"
    init.write_text("require('wadi')")
    with trio(root, outer) as (host, logs, clients):
        initial = workers(host)

        def reload(text):
            init.write_text(text)
            chord(host, 125, 42, 19)
            until(lambda: status(root, host)[1:] == (0, 0, 3, 1))
            assert workers(host) == initial

        def left():
            data = screenshot(outer)[1280*240*3:1280*241*3]
            return data.find(bytes.fromhex(COLORS[2])) // 3

        until(lambda: widths(outer)[0] == 0)
        for profile in ("floating-rust", "floating"):
            source = Path(f"examples/{profile}.lua").read_text()
            reload(source)
            until(lambda: left() in range(122, 132))
            start = left()
            chord(host, 125, 42, 38)
            until(lambda: left() == start + 32)
            reload(source.replace("= 12", "= 15"))
            assert left() == start + 32
            reload("require('wadi').use('missing')")
            chord(host, 125, 42, 35)
            until(lambda: left() == start)
            # Verify overlap by clicking a point shared by the three clients.
            packet(host, 2, 200, 175)
            packet(host, 3, 0x110, 1)
            packet(host, 3, 0x110, 0)
            prior = logs[2].read_bytes()
            chord(host, 30)
            chord(host, 28)
            until(lambda: logs[2].read_bytes() == prior + b"a\n")
            assert all(c.poll() is None for c in clients)
        lua.write_text(lua.read_text().replace("* 40", "* 45"))
        reload(source)
        until(lambda: left() == start + 15)
        reload("require('wadi')")
        until(lambda: widths(outer)[0] == 0)
        chord(host, 125, 13)
        until(lambda: 450 < widths(outer)[1] < 590)
        if initial:
            # Hold activation while the host retires a surface.
            fd = os.pidfd_open(initial[0])
            try:
                signal.pidfd_send_signal(fd, signal.SIGSTOP)
                until(lambda: Path(f"/proc/{initial[0]}/stat").read_text().split()[2] == "T")
                init.write_text(source)
                chord(host, 125, 42, 19)
                until(lambda: status(root, host)[2] == 1)
                clients[2].terminate()
                clients[2].wait(timeout=3)
                until(lambda: status(root, host)[3] == 2 and widths(outer)[2] == 0)
            finally:
                signal.pidfd_send_signal(fd, signal.SIGCONT)
                os.close(fd)
        else:
            reload(source)
            chord(host, 125, 16)
        until(lambda: clients[2].poll() is not None and status(root, host)[1:] == (0, 0, 2, 1))
        assert workers(host) == initial
        assert all(c.poll() is None for c in clients[:2])
        chord(host, 48)
        chord(host, 28)
        until(lambda: logs[1].read_bytes().endswith(b"b\n"))
        print("PASS live scrolling, Rust and Lua reload, rollback, source switch, overlap, clipping, close and survivor focus")


def xdg(root, outer, policy):
    trace = root / "menus"
    flags = [] if policy == "scrolling" else ["--config", small(root, policy)]
    with session(root, outer, *flags) as (host, inner), trace.open("wb") as events, run(
        inner, "target/release/examples/test-xdg", "--menu", stdout=events
    ) as client:
        packet(host, 1, 1)
        blue, orange, pink, green = map(bytes.fromhex, ("2266aa", "e08723", "d42ab1", "29d7a3"))

        def send(command):
            client.stdin.write((command + "\n").encode())
            client.stdin.flush()

        def expect(line, action):
            start = len(trace.read_text())
            action()
            until(lambda: line in trace.read_text()[start:])

        def locate(color, count=None):
            data = screenshot(outer)
            n = data.count(color)
            if not n or count is not None and n != count:
                return None
            y, x = divmod(data.index(color) // 3, 1280)
            return x, y

        def click(x, y):
            packet(host, 2, x, y)
            packet(host, 3, 0x110, 1)
            packet(host, 3, 0x110)

        def recipient(name):
            expect(f"key 30 {name}\n", lambda: chord(host, 30))

        def press(color, name):
            x, y = until(lambda: locate(color))
            expect(f"click {name}\n", lambda: click(x + 8, y + 8))

        for _ in range(3):
            # An app must not confirm a size from before it unmaps.
            until(lambda: locate(blue) and calm(root, host))
            send("unmap")
            until(lambda: not locate(blue))
            send("map")
        press(blue, "parent")
        expect("done 0", lambda: send("bad-grab"))
        send("tooltip")
        until(lambda: locate(pink, 144*84))
        recipient("parent")
        send("pop")
        until(lambda: not locate(pink))
        press(blue, "parent")
        send("menu")
        corner = until(lambda: locate(pink, 144*84))
        assert corner == (1098 if flags else 1136, 636), corner
        check_repaint(root, outer, host)
        recipient("menu")
        press(pink, "menu")
        assert "enter menu 12 11" in trace.read_text()
        send("submenu")
        until(lambda: locate(green, 100*56))
        recipient("submenu")
        press(green, "submenu")
        send("pop")
        until(lambda: not locate(green))
        recipient("menu")
        expect("repositioned 42\nholding popup", lambda: send("reposition"))
        assert locate(pink, 144*84) == corner
        press(pink, "menu")
        send("apply-position")
        until(lambda: (at := locate(pink, 144*84)) and at != corner)
        check_repaint(root, outer, host)
        press(pink, "menu")
        send("submenu")
        until(lambda: locate(green, 100*56))
        expect("done 1\ndone 0", lambda: click(1275, 715))
        until(lambda: not locate(green) and not locate(pink))
        recipient("parent")
        send("menu")
        until(lambda: locate(pink, 144*84))
        expect("done 0", lambda: packet(host, 1, 0))
        until(lambda: not locate(pink))
        packet(host, 1, 1)
        recipient("parent")
        if flags:
            # Beside the window, where a press would drag its edge.
            send("menu")
            until(lambda: locate(pink, 144*84))
            x, y = locate(blue)
            expect("done 0", lambda: click(x - 6, y + 60))
            until(lambda: not locate(pink))
            recipient("parent")
        send("dialog")
        until(lambda: locate(orange, 316*196 if flags else 764*428))
        recipient("dialog")
        if flags:
            # Raising the parent must leave its transient above it.
            press(blue, "parent")
            recipient("parent")
            until(lambda: locate(orange, 316*196))
            press(orange, "dialog")
            recipient("dialog")
        send("shrink")
        until(lambda: locate(orange, 380*180 if not flags else 316*180))
        send("limits")
        until(lambda: locate(orange, 520*470 if not flags else 460*470))
        send("clear-limits")
        until(lambda: locate(orange, (764*428 if not flags else 316*196)))
        rest(root, host)
        before = query(root, host, 6, "metrics")
        time.sleep(0.25)
        assert query(root, host, 6, "metrics")[1:] == before[1:], "configure loop"
        send("tooltip")
        until(lambda: locate(pink, 144*84))

        def close_parent():
            expect("done 0", lambda: send("close-parent"))
            until(lambda: not locate(blue) and not locate(pink) and locate(orange))

        if not flags and outer.get("TEST_MODE") != "embedded":
            # Keep a policy transaction outstanding through retirement.
            pid, = workers(host)
            fd = os.pidfd_open(pid)
            try:
                signal.pidfd_send_signal(fd, signal.SIGSTOP)
                until(lambda: Path(f"/proc/{pid}/stat").read_text().split()[2] == "T")
                chord(host, 125, 35)
                assert status(root, host)[2] == 1
                close_parent()
                assert status(root, host)[2:] == (1, 1, 1)
            finally:
                signal.pidfd_send_signal(fd, signal.SIGCONT)
                os.close(fd)
        else:
            close_parent()
        until(lambda: status(root, host)[1:] == (0, 0, 1, 1))
        press(orange, "dialog")
        recipient("dialog")
        assert status(root, host)[1:] == (0, 0, 1, 1)
        # Disconnect without destroying any of the three roles first.
        send("menu")
        until(lambda: locate(pink, 144 * 84))
        recipient("menu")
        send("submenu")
        until(lambda: locate(green, 100 * 56))
        recipient("submenu")
        client.stdin.close()
        assert client.wait(timeout=3) == 0
        until(lambda: status(root, host)[1:] == (0, 0, 0, 1))
        until(lambda: all(c not in screenshot(outer) for c in (pink, green, orange)))
        print(f"PASS {policy} remap, popup serial, nested grab, coordinates, reposition, "
              "dismissal, hints, dialog focus and disconnect")


def clipboard(root, outer):
    with session(root, outer) as (host, inner), ExitStack() as stack:
        packet(host, 1, 1)
        clients = []
        for i, role in enumerate(("source", "sink")):
            clients.append(stack.enter_context(run(
                inner, "foot", "-d", "error", "-o", "security.osc52=copy-enabled",
                "-o", f"colors-dark.background={COLORS[i]}",
                "python3", "-B", "scripts/test-clipboard.py", root, role)))
            until(lambda: widths(outer)[i] > 560)
        log = root / "received"
        until(log.exists)
        copied = root / "copied"

        def copy(key):
            copied.unlink(missing_ok=True)
            chord(host, 125, 35)
            chord(host, key)
            until(copied.exists)
            time.sleep(0.1)
            chord(host, 125, 38)
            until(lambda: status(root, host)[1:] == (0, 0, 2, 1))

        def paste():
            chord(host, 29, 42, 47)

        def fds():
            return len(list(Path(f"/proc/{host.pid}/fd").iterdir()))

        copy(30)
        paste()
        until(lambda: log.read_bytes() == b"a" * 8)
        baseline = fds()
        copy(48)
        packet(host, 1, 0)
        paste()
        time.sleep(0.1)
        assert log.stat().st_size == 8
        packet(host, 1, 1)
        for n in range(16):
            paste()
            until(lambda: log.stat().st_size == 8 * (n + 2))
        assert log.read_bytes() == b"a"*8 + b"b"*128
        copy(46)
        paste()
        until(lambda: log.stat().st_size > 136)
        chord(host, 125, 13)
        until(lambda: widths(outer)[1] > 660)
        assert log.stat().st_size < 136 + 512*1024
        until(lambda: log.stat().st_size == 136 + 512*1024)
        assert log.read_bytes()[136:] == b"c" * (512*1024)
        until(lambda: fds() == baseline)
        clients[0].terminate()
        clients[0].wait(timeout=3)
        until(lambda: status(root, host)[1:] == (0, 0, 1, 1))
        paste()
        chord(host, 30)
        until(lambda: log.stat().st_size == 137 + 512*1024)
        assert log.read_bytes()[-1:] == b"a"
        print("PASS private Foot clipboard replacement, focus, repeated transfers, slow reader, fd baseline and source exit")




def primary(root, outer):
    """A middle click pastes the text that was selected last, in any app."""
    words = root / "words"
    with session(root, outer) as (host, inner), ExitStack() as stack:
        packet(host, 1, 1)
        for i, text in enumerate((b"fromfoot", b"")):
            show = 'stty raw -echo; printf %s "$1"; exec cat > "$2"'
            stack.enter_context(run(
                inner, "foot", "-d", "error", "-o", f"colors-dark.background={COLORS[i]}",
                "sh", "-c", show, "show", text, words))
            until(lambda: widths(outer)[i] > 560)

        def tool(name, *flags, data=None):
            return subprocess.run([name, *flags], input=data, env=inner, timeout=5,
                                  stdout=subprocess.PIPE if name == "wl-paste" else subprocess.DEVNULL,
                                  stderr=subprocess.DEVNULL).stdout

        def click(x, y, button, times=1):
            packet(host, 2, x, y)
            for _ in range(times):
                packet(host, 3, button, 1)
                packet(host, 3, button, 0)
                time.sleep(.05)  # As fast as a hand.

        def middle(expected):
            before = words.stat().st_size
            click(900, 400, 0x112)
            until(lambda: words.read_bytes()[before:] == expected)

        tool("wl-copy", "clipboard")
        # A double click selects a word. On a busy computer it can take longer
        # than the 0.3 s that foot allows, so it is done again after that time.
        def selected():
            click(40, 21, 0x110, 2)
            time.sleep(.4)
            return tool("wl-paste", "-n", "--primary") == b"fromfoot"

        until(selected)
        assert tool("wl-paste", "-n") == b"clipboard"
        # The first click after a focus change arrives too.
        middle(b"fromfoot")
        tool("wl-copy", "--primary", "tool")
        until(lambda: tool("wl-paste", "-n", "--primary") == b"tool")
        middle(b"tool")
        assert tool("wl-paste", "-n") == b"clipboard"
        tool("wl-copy", "--primary", "--clear")
        until(lambda: not tool("wl-paste", "-n", "--primary"))
        size = words.stat().st_size
        click(900, 400, 0x112)
        time.sleep(.2)
        assert words.stat().st_size == size and tool("wl-paste", "-n") == b"clipboard"
        print("PASS primary selection by mouse and tool, separate from the clipboard, and cleared")


def ticket(root, host):
    return query(root, host, 13, "blank")[0]


def observe_blank(root, outer, host, trace, exercise):
    def reply(op, value):
        packet(host, op, value & 65535, value >> 16)

    def replacement(previous):
        value = ticket(root, host)
        return value if value != previous else None

    black = bytes(1280 * 720 * 3)
    current = until(lambda: ticket(root, host))
    until(lambda: screenshot(outer) == black)
    if exercise:
        # A second redraw, missing feedback and an obsolete observation must
        # all leave the client waiting. A discard requests one replacement.
        packet(host, 10, 0)
        newer = until(lambda: replacement(current))
        reply(14, current)
        assert ticket(root, host) == newer
        reply(15, newer)
        retry = until(lambda: replacement(newer))
        packet(host, 7, 1)
        until(lambda: replacement(retry))
        reply(14, retry)
        packet(host, 7, 3)
        check_repaint(root, outer, host)
        assert ticket(root, host) == 0
        packet(host, 7, 0)
        current = until(lambda: ticket(root, host))
        rest(root, host)
        before = query(root, host, 6, "metrics")
        time.sleep(.25)
        assert query(root, host, 6, "metrics")[1:4] == before[1:4]
        assert "ready" not in trace.read_text()
    # A hidden window that repaints late asks for one more black frame.
    def confirm():
        now = ticket(root, host)
        if now and screenshot(outer) == black and ticket(root, host) == now:
            reply(14, now)
        return "ready" in trace.read_text()
    until(confirm)


def unavailable(root, outer, trace=False):
    # Trace only the host's connection to the disposable parent.
    env = dict(outer, WAYLAND_DEBUG="client") if trace else outer
    with session(root, env) as (_, inner):
        inner.pop("WAYLAND_DEBUG", None)
        info = subprocess.check_output(["wayland-info"], env=inner, text=True, timeout=3)
        assert "wl_compositor" in info and "ext_session_lock_manager_v1" not in info
        if trace:
            with run(inner, "foot", "-d", "error", "-o",
                     f"colors-dark.background={COLORS[0]}", "sleep", "15"):
                until(lambda: widths(outer)[0] > 560)
    print("PASS no session lock without a private presentation observer")


def pending_exit(root, outer):
    with session(root, outer) as (host, inner), ExitStack() as stack:
        stack.enter_context(run(inner, "target/release/examples/test-xdg", "--frame",
                                stdout=subprocess.DEVNULL))
        until(lambda: bytes.fromhex("2266aa") in screenshot(outer))
        client = stack.enter_context(run(inner, "target/release/examples/test-shell",
                                         "lock", "probe", stdout=subprocess.DEVNULL))
        current = until(lambda: ticket(root, host))
        client.kill()
        client.wait(timeout=3)
        until(lambda: ticket(root, host) == 0)
        packet(host, 14, current & 65535, current >> 16)
        until(lambda: screenshot(outer) == bytes(1280 * 720 * 3))
        check_repaint(root, outer, host)
        assert screenshot(outer) == bytes(1280 * 720 * 3)
    print("PASS lost pending owner stays black and rejects late confirmation")


@contextmanager
def probe(root, inner, role, *more, observer=None, exercise=False, stderr=None):
    trace = root / role
    with trace.open("wb") as events, run(inner, "target/release/examples/test-shell",
                                         role, "probe", *more, stdout=events, stderr=stderr) as client:
        if observer:
            observe_blank(root, *observer, trace, exercise)
        until(lambda: "ready" in trace.read_text())

        def request(command):
            before = len(trace.read_text())
            client.stdin.write((command + "\n").encode())
            client.stdin.flush()
            until(lambda: "processed" in trace.read_text()[before:])
            return trace.read_text()[before:]

        yield client, request


def panels(root, outer):
    for policy in ("scrolling", "floating-rust", "floating"):
        flags = [] if policy == "scrolling" else ["--config", small(root, policy)]
        trace = root / "xdg"
        with session(root, outer, *flags) as (host, inner), trace.open("wb") as events, run(
            inner, "target/release/examples/test-xdg", "--menu", stdout=events
        ):
            packet(host, 1, 1)
            blue, panel = bytes.fromhex("2266aa"), bytes.fromhex("ca5e18")

            def top(height):
                data = screenshot(outer)
                if blue in data and data.count(panel) == height * 1280:
                    return data.index(blue) // (1280 * 3)

            origin = until(lambda: top(0))
            for crash in (False, True):
                with probe(root, inner, "panel") as (client, request):
                    until(lambda: top(48) == origin + (48 if flags else 24))
                    chord(host, 30)
                    status(root, host)
                    assert "key 30" in request("resize")
                    assert "key 30" not in trace.read_text()
                    until(lambda: top(64) == origin + (68 if flags else 34))
                    check_repaint(root, outer, host)
                    before = query(root, host, 6, "metrics")
                    request("demand")
                    request("same")
                    assert query(root, host, 6, "metrics")[4:] == before[4:]
                    packet(host, 2, 100, 30)
                    packet(host, 3, 0x110, 1)
                    packet(host, 3, 0x110)
                    chord(host, 48)
                    status(root, host)
                    assert "key 48" in request("none")
                    if crash:
                        client.kill()
                    else:
                        client.stdin.close()
                    assert client.wait(timeout=3) == (-9 if crash else 0)
                until(lambda: top(0) == origin)
                start = len(trace.read_text())
                chord(host, 46)
                until(lambda: "key 46 parent" in trace.read_text()[start:])
            print("PASS", policy, "panel reservation, resize, focus, unchanged area and crash")




def bars(root, outer, below, scales=()):
    """What each change of a panel repaints, and that no pixel is missed."""
    log, trace, config = root / "bars", root / "bars-host", root / "bars.lua"

    def setting(scale="1", blur=0, alpha=1, floating=False):
        shutil.copytree("share/wadi/plugins", root / "plugins", dirs_exist_ok=True)
        config.write_text(f"""
local w = require('wadi')
{"w.use(w.plugin('floating'))" if floating else "w.layout { gaps = 20, margin = 20 }"}
w.output('nested-0', {{ scale = {scale} }})
w.appearance {{ blur_size = {blur}, focused_opacity = {alpha}, inactive_opacity = {alpha} }}
""")

    @contextmanager
    def desk(**options):
        setting(**options)
        with trace.open("wb") as err, session(
                root, outer, "--config", config, stderr=err) as (host, inner), log.open(
                "wb") as out, run(inner, "target/release/examples/test-bar", stdout=out) as client, ExitStack() as stack:
            packet(host, 1, 1)
            made = lambda: query(root, host, 12, "resources")[8]

            def settled():
                last = [None]

                def still():
                    old, last[0] = last[0], (query(root, host, 6, "metrics")[3], screenshot(outer))
                    return old == last[0] and calm(root, host)
                until(still)
                return last[0][1]

            def tell(*commands):
                for command in commands:
                    done = log.read_text().count("processed")
                    client.stdin.write((command + "\n").encode())
                    client.stdin.flush()
                    until(lambda: log.read_text().count("processed") > done)

            def areas(*commands, action=None):
                """The changed pixels of each frame, once a full repaint agrees."""
                settled()
                start = trace.stat().st_size
                packet(host, 9, 1)
                tell(*commands)
                if action:
                    action()
                settled()
                packet(host, 9, 0)
                query(root, host, 6, "metrics")
                lines = trace.read_bytes()[start:].decode().splitlines()
                check_repaint(root, outer, host)
                found = [tuple(map(int, line.split()[3:5])) for line in lines
                         if line.startswith("frame ") and " area " in line]
                # A buffer that missed older frames would be repainted whole, which proves nothing.
                assert not found or found[-1][0] == found[-1][1], found
                return [part for part, _ in found]

            def terminal(i):
                count = status(root, host)[3]
                proc = stack.enter_context(run(
                    inner, "foot", "-d", "error", "-o", f"colors-dark.background={COLORS[i]}",
                    "-o", f"colors-dark.foreground={COLORS[i]}", "--window-size-pixels", "384x400", "sleep", "80"))
                until(lambda: status(root, host)[3] == count + 1)
                settled()
                return proc
            yield host, inner, client, tell, areas, terminal, settled, made

    def only(got, want, what):
        """No frame changed more than this area, and one changed all of it."""
        assert got and max(got) == want, (what, got, want)

    if scales:
        with desk() as (host, inner, client, tell, areas, terminal, settled, made):
            red, blue = bytes.fromhex("aa3300"), bytes.fromhex("0033aa")
            tell("add old top tlr 0 40 40 ffaa3300", "add other top blr 0 20 20 ff0033aa")
            assert settled().count(red) == 40 * 1280
            # The program lives on, and the surface fills the rest as a new panel.
            tell("renew old bottom")
            data = settled()
            assert client.poll() is None and data.count(red) == 700 * 1280 and data.count(blue) == 20 * 1280
            tell("close old")
            assert red not in settled() and client.poll() is None

    for scale in scales:
        factor = float(scale)
        px = lambda size: round(size * factor)
        with desk(scale=scale) as (host, inner, client, tell, areas, terminal, settled, made):
            terminal(0)
            terminal(1)
            # Content of a bar, small or whole, and of its subsurface.
            tell("add bar top tlr 0 20 20 ffca5e18")
            bar = 1280 * px(20)
            # The engine answers the smaller area after the bar is there.
            settled()
            before = query(root, host, 6, "metrics")[4:]
            only(areas("patch bar 10 4 50 8 ff000000"), bar, "patch")
            only(areas("fill bar ff1890ca"), bar, "fill")
            only(areas("child bar 100 4 30 40 ff00ff00"), bar, "child")
            only(areas("tint bar ff0000ff"), bar, "tint")
            only(areas("shift bar 300 2"), bar, "shift")
            # The engine heard of none of this.
            assert query(root, host, 6, "metrics")[4:] == before
            areas("drop bar")
            # Without news the client still gets its frame, or this would not return.
            only(areas("nothing bar"), bar, "nothing")
            # So does a bar that hides beyond the edge, and it can come back.
            areas("margin bar -20 0 0 0")
            tell("nothing bar", "play bar 3")
            areas("margin bar 0 0 0 0")

            # Far below it, a second one. Both change, and nothing between them.
            tell("add dock top blr 0 24 24 ff405060")
            dock = 1280 * px(24)
            found = areas("patch dock 4 4 40 8 ffffffff", "patch bar 10 4 50 8 ffffffff")
            assert found and max(found) <= bar + dock, (found, bar, dock)

            # A panel without a zone moves no window. Its old and new place change.
            tell("add note top tl 200 100 0 80402000", "margin note 200 0 0 100")
            note = px(200) * px(100)
            # Edges round to whole pixels, so allow one more on each side.
            wide = lambda w, h: (px(w) + 1) * (px(h) + 1)
            for what, command, limit in (
                    ("content", "fill note 80002040", wide(200, 100)),
                    ("move", "margin note 300 0 0 500", 2 * wide(200, 100)),
                    ("shrink", "size note 120 60 0", wide(200, 100)),
                    ("grow", "size note 220 90 0", wide(220, 90)),
                    ("layer", "layer note overlay", wide(220, 90)),
                    ("below", "layer note bottom", wide(220, 90)),
                    ("above", "layer note top", wide(220, 90)),
                    ("unmap", "unmap note", wide(220, 90))):
                found = areas(command)
                assert found and note // 4 < max(found) <= limit, (scale, what, found, limit)
            # Two in one layer overlap. The lower one must not cover the upper.
            tell("add note top tl 200 100 0 80402000", "margin note 200 0 0 100",
                 "add over top tl 200 100 0 80004020", "margin over 250 0 0 200")
            areas("fill note ff806040")
            areas("close over")
            found = areas("close note")
            assert found and max(found) <= wide(200, 100), (scale, "close", found)

            # A popup of the bar, partly over it. The engine hears nothing of it.
            engine = query(root, host, 6, "metrics")[5:]
            pop = wide(300, 90)
            for what, command, limit in (
                    ("open", "popup menu bar 300 0 40 10 bl br 300 90 80402000", pop),
                    ("content", "patch menu 10 10 30 20 ffffffff", pop),
                    ("child", "child menu 40 40 30 20 ff00ff00", pop),
                    ("tint", "tint menu ff0000ff", pop),
                    ("nothing", "nothing menu", pop),
                    ("submenu", "popup sub menu 300 20 1 1 bl br 120 60 80004020", wide(120, 60)),
                    ("below", "fill bar ffca5e18", bar),
                    ("close submenu", "close sub", wide(120, 60)),
                    ("move", "popup menu bar 500 0 40 10 bl br 300 90 80402000", 2 * pop),
                    ("close", "close menu", pop)):
                found = areas(command)
                assert found and max(found) <= limit, (scale, "popup", what, found, limit)
            assert query(root, host, 6, "metrics")[5:] == engine
            # A zone moves the windows, which report their own change.
            for command in ("size bar 0 40 40", "margin bar 6 0 0 0", "size bar 0 20 20", "margin bar 0 0 0 0"):
                areas(command)
            # Behind a fullscreen window nothing is drawn, also not for a new digit.
            areas(action=lambda: chord(host, 125, 33))
            assert areas("patch bar 10 4 50 8 ff00ff00", "fill dock ff112233") == []
            areas(action=lambda: chord(host, 125, 33))
            # A killed client leaves nothing behind.
            tell("add note overlay tl 200 100 0 80402000", "margin note 200 0 0 100")
            areas(action=lambda: (client.kill(), client.wait()))
            shot = settled()
            for color in ("1890ca", "112233"):
                assert bytes.fromhex(color) not in shot, color

    if not below:
        print("PASS panels and popups repaint their own old and new place at scale", *scales)
        return
    # Windows and a popup over a panel below them.
    with desk(floating=True) as (host, inner, client, tell, areas, terminal, settled, made):
        tell("add under bottom - 1000 600 0 ffca5e18")
        terminal(0)
        terminal(1)
        menu = root / "bars-menu"
        with menu.open("wb") as out, run(
                inner, "target/release/examples/test-xdg", "--menu", stdout=out) as app:
            until(lambda: status(root, host)[3] == 3)
            settled()
            app.stdin.write(b"tooltip\n")
            app.stdin.flush()
            until(lambda: "popup" in menu.read_text())
            only(areas("fill under ff1890ca"), 600_000, "under")
            only(areas("patch under 300 200 400 300 ffffff00"), 600_000, "under")
            def pop():
                app.stdin.write(b"pop\n")
                app.stdin.flush()
                until(lambda: query(root, host, 12, "resources")[3] == 0)
            only(areas(action=pop), 144 * 84, "closed popup of a window")
            areas("size under 700 300 0")
        areas("close under")

    # Windows show a panel below them through their blur, and none above them.
    for scale in ("1", "1.6"):
        with desk(blur=24, alpha=.5, scale=scale) as (host, inner, client, tell, areas, terminal, settled, made):
            tell("add paper background tblr 0 0 -1 ffca5e18", "add low bottom t 300 120 0 ff1890ca", "add bar top blr 0 20 20 ff405060")
            terminal(0)
            terminal(1)
            settled()
            before = made()
            only(areas("patch bar 10 4 50 8 ffffffff"), 1280 * round(20 * float(scale)), "above")
            assert made() == before, "a panel above the windows made a new picture"
            # Neither does a popup, not even one of a panel below them.
            tell("popup tip low 0 0 40 40 bl br 400 200 80402000")
            areas("fill tip 80004020")
            areas("close tip")
            assert made() == before, "a popup above the windows made a new picture"
            old = settled()
            found = areas("fill low ffffffff")
            assert made() == before + 1, (made(), before)
            assert max(found) > 300 * 120
            kept = settled()
            assert kept != old
            # Beyond the edge it cannot show, so its content makes no picture.
            tell("margin low -120 0 0 0")
            settled()
            before = made()
            tell("nothing low", "fill low ff00ff00", "nothing low")
            settled()
            assert made() == before, (made(), before)
            tell("fill low ffffffff", "margin low 0 0 0 0")
            assert settled() == kept
            # A picture made from nothing is the same.
            for size in (0, 24):
                done = trace.read_text().count("configuration reloaded")
                setting(blur=size, alpha=.5, scale=scale)
                chord(host, 125, 42, 19)
                until(lambda: trace.read_text().count("configuration reloaded") > done)
                fresh = settled()
            assert len(fresh) == len(kept) and all(abs(a - b) <= 1 for a, b in zip(fresh, kept))
            before = made()
            areas("close low")
            assert made() == before + 1, (made(), before)
    print("PASS panels repaint their own area below windows, a popup and blur")


def bar_menus(root, outer, places):
    """Popups of a panel: where they open, or who gets the input and how they end."""
    log, trace, config = root / "bar-menus", root / "bar-menus-app", root / "bar-menus.lua"
    blue, pink, green = map(bytes.fromhex, ("2266aa", "d42ab1", "29d7a3"))

    @contextmanager
    def desk(scale="1"):
        config.write_text(f"""
local w = require('wadi')
w.layout {{ gaps = 0, margin = 0 }}
w.output('nested-0', {{ scale = {scale} }})
""")
        with session(root, outer, "--config", config) as (host, inner), log.open("wb") as out, trace.open(
                "wb") as events, run(inner, "target/release/examples/test-bar", stdout=out) as client, run(
                    inner, "target/release/examples/test-xdg", "--menu", stdout=events) as app:
            packet(host, 1, 1)

            def said(action):
                """What both clients print meanwhile, the owner of the bar first."""
                starts = [len(f.read_text()) for f in (log, trace)]
                action()
                until(lambda: calm(root, host))
                # A round trip of each client takes what the host has sent it.
                tell("sync all")
                sync(app, trace)
                return [f.read_text()[at:].splitlines() for f, at in zip((log, trace), starts)]

            def tell(*commands):
                start = len(log.read_text())
                for command in commands:
                    done = log.read_text().count("processed")
                    client.stdin.write((command + "\n").encode())
                    client.stdin.flush()
                    until(lambda: log.read_text().count("processed") > done)
                return log.read_text()[start:].splitlines()

            tell("listen all", "add bar top tlr 0 20 20 ffca5e18")
            until(lambda: status(root, host)[1:] == (0, 0, 1, 1) and blue in screenshot(outer))
            yield host, inner, client, app, tell, said

    def box(color):
        """The place of a color, which has to fill its whole box."""
        data = screenshot(outer)
        found = data.find(color)
        while found % 3 and found >= 0:
            found = data.find(color, found + 1)
        if found < 0:
            return None
        y, x = divmod(found // 3, 1280)
        row = data[found:(y + 1) * 1280 * 3]
        w = next((i for i in range(len(row) // 3) if row[3*i:3*i+3] != color), len(row) // 3)
        h = 0
        while data[found + 3840 * h:][:3 * w] == color * w:
            h += 1
        assert data.count(color) == w * h, (x, y, w, h, data.count(color))
        return x, y, w, h

    def click(host, x, y):
        packet(host, 2, x, y)
        packet(host, 3, 0x110, 1)
        packet(host, 3, 0x110)

    def shows(color, want):
        until(lambda: box(color) == want)

    # Places, with an edge of the screen in the way, and nothing but the popup.
    for scale in ("1", "1.6") if places else ():
        factor = float(scale)
        width, height = round(1280 / factor), round(720 / factor)

        def at(x, y, w, h):
            near, far = [(round(a * factor), round(b * factor)) for a, b in ((x, y), (x + w, y + h))]
            return *near, far[0] - near[0], far[1] - near[1]
        with desk(scale) as (host, inner, client, app, tell, said):
            tell("add dock bottom blr 0 30 30 ff405060")
            for command, place in (
                    ("tip bar 100 0 40 20 bl br 140 80", (100, 20, 140, 80)),
                    # Its panel is below the windows, but the popup is not.
                    ("tip dock 100 0 40 30 tl tr 140 80", (100, height - 110, 140, 80)),
                    ("tip dock 100 0 40 30 bl br 140 80 ffd42ab1 flip", (100, height - 110, 140, 80)),
                    (f"tip bar {width - 50} 0 40 20 bl br 140 80 ffd42ab1 slide", (width - 140, 20, 140, 80)),
                    # Over the panel itself, and past the edge.
                    ("tip bar 10 5 1 1 tl br 140 80", (10, 5, 140, 80)),
                    ("tip bar 0 0 10 20 bl bl 140 80", (0, 20, 0, 0))):
                words = command.split()
                command = " ".join(["popup", *words, *(["ffd42ab1"] if len(words) == 10 else [])])
                assert not any(line.startswith("done") for line in tell(command)), command
                if place[2]:
                    shows(pink, at(*place))
                else:
                    time.sleep(.1)
                    assert pink not in screenshot(outer)
                check_repaint(root, outer, host)
                tell("close tip")
                until(lambda: pink not in screenshot(outer))
                check_repaint(root, outer, host)

            # A shadow around it shows, but does not take clicks.
            tell("popup tip bar 100 0 40 20 bl br 140 80 ffd42ab1 shadow")
            shows(pink, at(90, 10, 160, 100))
            pointed = said(lambda: packet(host, 2, round(110 * factor), round(40 * factor)))
            x, y = (float(v) for v in next(l for l in pointed[0] if l.startswith("enter tip")).split()[2:])
            assert abs(x - 20) < 1 and abs(y - 30) < 1, pointed
            pointed = said(lambda: packet(host, 2, round(95 * factor), round(12 * factor)))
            assert any(l.startswith("enter bar") for l in pointed[0]), pointed
            # A child of the popup changes alone, and its popup moves.
            tell("child tip 20 20 30 20 ff29d7a3")
            shows(green, at(110, 30, 30, 20))
            moved = tell("popup tip bar 200 0 40 20 bl br 100 60 ffd42ab1")
            assert "repositioned tip 7" in moved, moved
            shows(green, at(210, 30, 30, 20))
            check_repaint(root, outer, host)
            # Popups follow their panel. One that asked for it keeps off the edge.
            tell("close tip", "add note top tl 60 40 0 ff405060", "margin note 80 0 0 100",
                 "popup tip note 0 0 60 40 bl br 140 80 ffd42ab1 reactive flip")
            shows(pink, at(100, 140, 140, 80))
            tell("margin note 180 0 0 300")
            shows(pink, at(300, 240, 140, 80))
            tell(f"margin note {height - 90} 0 0 300", "sync all")
            shows(pink, at(300, height - 150, 140, 80))
            check_repaint(root, outer, host)
            # So does a submenu whose menu moves.
            tell("close tip", "popup tip bar 100 0 40 20 bl br 140 80 ffd42ab1",
                 "popup sub tip 0 0 140 80 tr br 60 40 ff29d7a3 reactive slide")
            shows(green, at(240, 20, 60, 40))
            tell(f"popup tip bar {width - 170} 0 40 20 bl br 140 80 ffd42ab1", "sync all")
            shows(green, at(width - 60, 20, 60, 40))
            check_repaint(root, outer, host)
            client.kill()
            until(lambda: pink not in screenshot(outer) and green not in screenshot(outer))
            check_repaint(root, outer, host)
        print(f"PASS popups of a panel at scale {scale}: place, edges, shadow, child, reposition and crash")

    if places:
        return
    with desk() as (host, inner, client, app, tell, said):
        key = lambda: said(lambda: chord(host, 30))
        # A tooltip leaves the keyboard alone.
        tell("popup tip bar 100 0 40 20 bl br 140 80 ffd42ab1")
        assert "key 30 parent" in key()[1]
        tell("close tip")
        # Without a panel or window it can never open.
        assert "done lost" in tell("popup lost bar 100 0 40 20 bl br 140 80 ffd42ab1 orphan")
        # A grab needs the last press on this panel.
        assert "done menu" in tell("popup menu bar 100 0 40 20 bl br 140 80 ffd42ab1 bad")
        tell("add dock bottom blr 0 30 30 ff405060")
        assert "click dock" in said(lambda: click(host, 50, 710))[0]
        assert "done menu" in tell("popup menu bar 100 0 40 20 bl br 140 80 ffd42ab1 grab")
        assert "key 30 parent" in key()[1]

        def open_menu(*flags):
            assert "click bar" in said(lambda: click(host, 110, 10))[0]
            opened = tell(" ".join(("popup menu bar 100 0 40 20 bl br 140 80 ffd42ab1 grab", *flags)))
            assert "focus menu" in opened and "done menu" not in opened, opened
            shows(pink, (100, 20, 140, 80))

        # Asked for before the panel is named, which is allowed too.
        said(lambda: click(host, 110, 10))
        opened = tell("popup menu bar 100 0 40 20 bl br 140 80 ffd42ab1 grab early", "sync all")
        assert "focus menu" in opened and "repositioned menu 8" in opened, opened
        shows(pink, (130, 20, 140, 80))
        assert "key 30 menu" in key()[0]
        tell("close menu")
        assert "key 30 parent" in key()[1]

        open_menu()
        assert key() == [["key 30 menu", "processed"], ["synced"]]
        clicked = said(lambda: click(host, 110, 30))[0]
        assert "click menu" in clicked, clicked
        opened = tell("popup sub menu 0 10 140 20 tr br 100 60 ff29d7a3 grab")
        assert "focus sub" in opened, opened
        shows(green, (240, 30, 100, 60))
        assert "key 30 sub" in key()[0]
        # Its own program still gets clicks, and nothing closes by itself.
        assert "click bar" in said(lambda: click(host, 600, 10))[0]
        assert box(green) and box(pink)
        assert "focus menu" in tell("close sub")
        assert "key 30 menu" in key()[0]
        # A submenu that brings no picture yet changes nothing about the keyboard.
        tell("popup slow menu 0 10 140 20 tr br 100 60 ff29d7a3 grab empty")
        chord(host, 125, 13)
        until(lambda: calm(root, host))
        assert "key 30 menu" in key()[0]
        tell("close slow")
        # A key press may open one too.
        assert "focus sub" in tell("popup sub menu 0 10 140 20 tr br 100 60 ff29d7a3 grab")
        # Nothing wakes the host while they are open and still.
        rest(root, host)
        before = query(root, host, 6, "metrics")
        time.sleep(.3)
        after = query(root, host, 6, "metrics")
        assert after[1:5] == before[1:5] and after[0] - before[0] <= 2, (before, after)

        # One click on the bar can change from this menu to another, and so can
        # the pointer without a click, as in the menu bar of an app.
        for go in (lambda: said(lambda: click(host, 600, 10)), lambda: None):
            go()
            tell("close sub", "close menu")
            opened = tell("popup menu bar 300 0 40 20 bl br 140 80 ffd42ab1 grab",
                          "popup sub menu 0 10 140 20 tr br 100 60 ff29d7a3 grab")
            assert "focus sub" in opened and "done menu" not in opened, opened
            shows(green, (440, 30, 100, 60))

        # A click on another program closes them all, and does nothing else.
        x, y, w, h = box(blue)
        bar, other = said(lambda: click(host, x + w // 2, y + h // 2))
        assert [l for l in bar if l.startswith("done")] == ["done sub", "done menu"], bar
        assert not any(l.startswith("click") for l in other), other
        until(lambda: pink not in screenshot(outer) and green not in screenshot(outer))
        assert "key 30 parent" in key()[1]
        assert "click parent" in said(lambda: click(host, x + w // 2, y + h // 2))[1]
        # So does one on nothing.
        open_menu()
        assert "done menu" in said(lambda: click(host, 1270, 400))[0]
        # The other way round, a click on the bar closes the menu of a window.
        said(lambda: click(host, x + w // 2, y + h // 2))
        app.stdin.write(b"menu\n")
        app.stdin.flush()
        until(lambda: "popup 0" in trace.read_text())
        bar, other = said(lambda: click(host, 110, 10))
        assert "done 0" in other and not any(l.startswith("click") for l in bar), (bar, other)
        assert "click bar" in said(lambda: click(host, 110, 10))[0]
        check_repaint(root, outer, host)

        # Every other way in which it ends.
        def ends(action, back=lambda: None):
            open_menu()
            assert "done menu" in said(action)[0]
            until(lambda: pink not in screenshot(outer))
            back()
            until(lambda: calm(root, host))
            assert "key 30 parent" in key()[1]

        ends(lambda: chord(host, 125, 33), lambda: chord(host, 125, 33))
        ends(lambda: tell("close bar"), lambda: tell("add bar top tlr 0 20 20 ffca5e18"))
        ends(lambda: tell("sever bar", "sync all"), lambda: tell("add bar top tlr 0 20 20 ffca5e18"))
        if outer.get("TEST_MODE") != "embedded":
            ends(lambda: (os.kill(workers(host)[0], signal.SIGKILL), until(
                lambda: "done menu" in tell("sync all") or "done menu" in log.read_text()[-400:])),
                 lambda: until(lambda: status(root, host)[4] == 1))
        ends(lambda: tell("add taker top tl 100 100 0 ff29d7a3", "keys taker exclusive"),
             lambda: tell("close taker"))
        ends(lambda: packet(host, 1, 0), lambda: packet(host, 1, 1))
        # The menu of a panel that has the keyboard itself.
        tell("keys bar exclusive")
        open_menu()
        assert "key 30 menu" in key()[0]
        assert "focus bar" in tell("close menu")
        assert "key 30 bar" in key()[0]
        tell("keys bar none")
        assert "key 30 parent" in key()[1]
        open_menu()
        with probe(root, inner, "lock", observer=(outer, host)) as (locker, request):
            assert "done menu" in tell("sync all")
            request("show")
            # None can open under a lock.
            assert "done tip" in tell("popup tip bar 100 0 40 20 bl br 140 80 ffd42ab1")
            assert pink not in screenshot(outer)
            locker.stdin.close()
            assert locker.wait(timeout=3) == 0
        until(lambda: blue in screenshot(outer))
        assert "key 30 parent" in key()[1]
        open_menu()
        assert "done menu" in tell("unmap bar", "sync all")
        until(lambda: pink not in screenshot(outer))
        # Without a panel there is no popup.
        tell("add bar top tlr 0 20 20 ffca5e18")
        open_menu()
        check_repaint(root, outer, host)
        client.kill()
        until(lambda: pink not in screenshot(outer))
        start = len(trace.read_text())
        chord(host, 30)
        until(lambda: "key 30 parent" in trace.read_text()[start:])
    print("PASS popups of a panel: grabs, submenus, clicks outside, and every way to end")

    with desk() as (host, inner, client, app, tell, said):
        packet(host, 7, 1)
        until(lambda: calm(root, host))
        # On the second display, at scale 2 and rotated, and not beyond it.
        tell("sync all")
        tell("add side top tlr 0 20 20 ff405060 1", "popup tip side 0 0 10 20 bl bl 40 30 ffd42ab1 slide")
        shows(pink, (640, 40, 80, 60))
        check_repaint(root, outer, host)
        packet(host, 7, 0)
        until(lambda: pink not in screenshot(outer))
        tell("sync all")
        assert "closed side" in log.read_text()
        assert "done tip" in log.read_text()
    print("PASS popups of a panel on the second display, until it goes")


def locked_bar(root, outer):
    """A bar that ticks under a lock costs no frame and is up to date afterwards."""
    log = root / "locked-bar"
    with session(root, outer) as (host, inner), log.open("wb") as out, run(
            inner, "target/release/examples/test-bar", stdout=out) as bar:
        packet(host, 1, 1)
        done = lambda: log.read_text().count("processed")
        swaps = lambda: query(root, host, 6, "metrics")[3]

        def tell(command, wait=True):
            before = done()
            bar.stdin.write((command + "\n").encode())
            bar.stdin.flush()
            if wait:
                until(lambda: done() > before)
            return before

        tell("add bar top tlr 0 20 20 ffca5e18")

        def wide():
            # The display can get its size after the bar. This client hears of
            # it, and sends its new picture, only during a command.
            tell("sync all")
            return screenshot(outer).count(bytes.fromhex("ca5e18")) == 1280 * 20

        until(wide)
        with probe(root, inner, "lock", observer=(outer, host)) as (locker, request):
            request("show")
            cover = bytes.fromhex("8721ad")
            until(lambda: screenshot(outer) == cover * (1280 * 720))
            # A part of the cover can change on its own.
            for command, color in (("part", "2266aa"), ("tint", "ca5e18")):
                request(command)
                until(lambda: screenshot(outer).count(bytes.fromhex(color)) == 1600)
            rest(root, host)
            before = swaps()
            for color in ("ff112233", "ff445566", "ff1890ca"):
                tell(f"fill bar {color}")
                time.sleep(.05)
            count = tell("nothing bar", wait=False)
            time.sleep(.2)
            assert swaps() == before, (before, swaps())
            assert done() == count, "a frame callback under the lock"
            locker.stdin.close()
            assert locker.wait(timeout=3) == 0
        until(lambda: done() > count)
        until(lambda: screenshot(outer).count(bytes.fromhex("1890ca")) == 1280 * 20)
        check_repaint(root, outer, host)
        print("PASS a bar under a lock draws nothing, and its new content after it")


def locking(root, outer):
    trace = root / "keys"
    black = bytes(1280*720*3)
    cover = bytes.fromhex("8721ad") * (1280*720)
    with session(root, outer) as (host, inner), trace.open("wb") as events, run(
        inner, "target/release/examples/test-xdg", "--menu", stdout=events
    ) as app:
        packet(host, 1, 1)
        until(lambda: bytes.fromhex("2266aa") in screenshot(outer))
        packet(host, 0, 30, 1)
        until(lambda: "key 30 parent" in trace.read_text())
        with probe(root, inner, "lock", observer=(outer, host), exercise=True) as (locker, request):
            assert screenshot(outer) == black
            packet(host, 0, 30)
            chord(host, 48)
            chord(host, 125, 42, 19)
            request("show")
            until(lambda: screenshot(outer) == cover)
            packet(host, 1, 0)
            chord(host, 46)
            status(root, host)  # Process the inactive input before pumping the locker.
            assert "key 46" not in request("pump")
            assert screenshot(outer) == cover
            packet(host, 1, 1)
            before = query(root, host, 6, "metrics")
            children = workers(host)
            for keys in [(125, 42, 19), (125, 42, 1), (125, 29, 42, 1), (125, 16), (46,)]:
                chord(host, *keys)
            packet(host, 2, 300, 320)
            packet(host, 3, 0x110, 1)
            packet(host, 3, 0x110)
            assert query(root, host, 6, "metrics")[4:] == before[4:]
            assert "key 46" in request("pump")
            assert workers(host) == children
            if children:
                fd = os.pidfd_open(children[0])
                try:
                    signal.pidfd_send_signal(fd, signal.SIGKILL)
                    until(lambda: not Path(f"/proc/{children[0]}").exists())
                    until(lambda: status(root, host)[1:] == (0, 0, 1, 1))
                    until(lambda: workers(host) and workers(host) != children)
                finally:
                    os.close(fd)
            app.stdin.write(b"dialog\n")
            app.stdin.flush()
            until(lambda: status(root, host)[1:] == (0, 0, 2, 1))
            with probe(root, inner, "panel"):
                assert screenshot(outer) == cover
            assert screenshot(outer) == cover
            assert "click " not in trace.read_text() and trace.read_text().count("key ") == 1
            locker.stdin.close()
            assert locker.wait(timeout=3) == 0
        until(lambda: bytes.fromhex("e08723") in screenshot(outer))
        chord(host, 48)
        until(lambda: "key 48 dialog" in trace.read_text())
        with probe(root, inner, "lock", observer=(outer, host)) as (locker, request):
            request("show")
            until(lambda: screenshot(outer) == cover)
            locker.kill()
            locker.wait(timeout=3)
            until(lambda: screenshot(outer) == black)
            chord(host, 125, 29, 42, 1)
            chord(host, 46)
            time.sleep(0.2)
            assert screenshot(outer) == black and "key 46" not in trace.read_text()
        with probe(root, inner, "lock", observer=(outer, host)) as (locker, request):
            assert screenshot(outer) == black
            request("show")
            until(lambda: screenshot(outer) == cover)
            # A living owner keeps the lock.
            with run(inner, "target/release/examples/test-shell", "lock",
                     stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) as rival:
                assert rival.wait(timeout=3) != 0
            assert screenshot(outer) == cover
            locker.stdin.close()
            assert locker.wait(timeout=3) == 0
        until(lambda: bytes.fromhex("e08723") in screenshot(outer))
        chord(host, 46)
        until(lambda: "key 46 dialog" in trace.read_text())
        print("PASS blank before locker, lock across reactivation, lock-only input, recovery isolation, unlock, fail-closed exit and takeover")


def covers(root, outer):
    black, purple, green = ("000000", "8721ad", "158561")

    def frame(left, right):
        expected = (bytes.fromhex(left)*640 + bytes.fromhex(right)*640)*720
        until(lambda: screenshot(outer) == expected)

    with session(root, outer) as (host, inner):
        packet(host, 1, 1)
        packet(host, 7, 1)
        until(lambda: calm(root, host))
        with probe(root, inner, "lock", observer=(outer, host)) as (locker, request):
            log = request("pair")
            frame(purple, green)
            right = next(line.split()[-1] for line in log.splitlines()
                         if line.startswith("cover 158561 "))
            children = workers(host)
            fd = os.pidfd_open(children[0]) if children else None
            try:
                if fd is not None:
                    signal.pidfd_send_signal(fd, signal.SIGSTOP)
                    until(lambda: Path(f"/proc/{children[0]}/stat").read_text().split()[2] == "T")
                request("drop-first")
                frame(black, green)
                chord(host, 30)
                status(root, host)
                request("pump")
                log = (root / "lock").read_text().splitlines()
                assert [s for s in log if s.startswith("focus ")][-1] == f"focus {right}"
                assert "key 30" in log
                request("replace")
                frame(purple, green)
                request("release-root")
                check_repaint(root, outer, host)
                frame(purple, green)
            finally:
                if fd is not None:
                    signal.pidfd_send_signal(fd, signal.SIGCONT)
                    os.close(fd)
            check_repaint(root, outer, host)
            packet(host, 7, 2)
            frame(black, green)
            packet(host, 7, 1)
            until(lambda: calm(root, host))
            frame(black, green)
            request("clear")
            frame(black, black)
            rest(root, host)
            before = query(root, host, 6, "metrics")
            time.sleep(.3)
            assert query(root, host, 6, "metrics")[1:4] == before[1:4]
            locker.stdin.close()
            assert locker.wait(timeout=3) == 0
        until(lambda: ticket(root, host) == 0)
        print("PASS independent covers, surviving focus, replacement, reconnect and idle")

    for bad, reason in (("duplicate", "head already covered"), ("null", "missing lock buffer"),
                        ("wrong-size", "incorrect lock buffer size"),
                        ("invalid-serial", "unknown lock configure")):
        error = root / "lock-error"
        with session(root, outer) as (host, inner), error.open("wb") as log:
            packet(host, 7, 1)
            with probe(root, inner, "lock", observer=(outer, host), stderr=log) as (locker, request):
                request("pair")
                frame(purple, green)
                locker.stdin.write((bad + "\n").encode())
                locker.stdin.flush()
                assert locker.wait(timeout=3) != 0
                assert reason in error.read_text()
                frame(black, black)
                assert host.poll() is None
        print("PASS rejected", bad, "and blanked after locker disconnect")


def late_question(root, host, inner):
    """An app may ask about a display that was just unplugged."""
    with socketlib.socket(socketlib.AF_UNIX) as wire:
        wire.settimeout(3)
        wire.connect(inner["WAYLAND_DISPLAY"])

        def send(target, op, *words):
            body = b"".join(w if isinstance(w, bytes) else struct.pack("<I", w) for w in words)
            wire.sendall(struct.pack("<II", target, (8 + len(body)) << 16 | op) + body)

        def sync(new):
            """Return every event up to the answer."""
            send(1, 0, new)
            data, found = b"", []
            while not found or found[-1][0] != new:
                more = wire.recv(65536)
                assert more, "disconnected"
                data += more
                while len(data) >= 8 and len(data) >= (size := struct.unpack_from("<I", data, 4)[0] >> 16):
                    target, word = struct.unpack_from("<II", data)
                    # The display object also confirms deleted IDs.
                    if (target, word & 65535) != (1, 1):
                        found.append((target, word & 65535, data[8:size]))
                    data = data[size:]
            return found

        def bind(name, interface, version, new):
            text = interface.encode() + b"\0"
            send(2, 0, name, len(text), text + bytes(-len(text) % 4), version, new)

        send(1, 1, 2)
        names = {}
        for target, _, body in sync(3):
            if target == 2:
                name, size = struct.unpack_from("<II", body)
                names.setdefault(body[8:7 + size].decode(), []).append(name)
        assert len(names["wl_output"]) == 2, names
        # The last one is the display that goes away.
        bind(max(names["wl_output"]), "wl_output", 4, 4)
        bind(names["zxdg_output_manager_v1"][0], "zxdg_output_manager_v1", 3, 5)
        sync(6)
        packet(host, 7, 0)
        until(lambda: calm(root, host))
        send(5, 1, 7, 4)
        assert all(target != 1 for target, _, _ in sync(8))


def outputs(root, outer):
    with session(root, outer) as (host, inner):
        packet(host, 1, 1)
        packet(host, 7, 1)
        until(lambda: calm(root, host))
        late_question(root, host, inner)
    blue = bytes.fromhex("2266aa")
    trace = root / "xdg"
    for policy in ("scrolling", "floating-rust", "floating"):
        flags = [] if policy == "scrolling" else ["--config", small(root, policy)]
        with session(root, outer, *flags) as (host, inner), ExitStack() as stack:
            packet(host, 1, 1)

            def layout(n):
                packet(host, 7, n)
                until(lambda: calm(root, host))

            def registry():
                return subprocess.check_output(["wayland-info", "-i", "wl_output"],
                                               env=inner, timeout=3, text=True)

            def locate(side):
                data = screenshot(outer)
                if blue not in data:
                    return None
                y, x = divmod(data.index(blue) // 3, 1280)
                if (x >= 640) != side:
                    return None
                a = 0 if side else 640
                assert all(blue not in data[(1280*i+a)*3:(1280*i+a+640)*3] for i in range(720))
                return x, y, data.count(blue)

            layout(3)
            events = stack.enter_context(trace.open("wb"))
            stack.enter_context(run(inner, "target/release/examples/test-xdg", "--menu", stdout=events))
            until(lambda: "configured" in trace.read_text())
            until(lambda: status(root, host)[1:] == (0, 0, 1, 1))
            assert blue not in screenshot(outer)
            layout(1)
            info = registry()
            assert info.count("interface: 'wl_output'") == 2
            assert "x: -640, y: 0, scale: 1" in info and "scale: 2" in info
            assert "output_transform: 90" in info and "width: 720 px, height: 640 px" in info
            x, y, count = until(lambda: locate(False))
            assert count == (316*196 if flags else 301*240), count
            layout(4)
            rotated = registry()
            assert rotated.count("output_transform: normal") == 2
            def globals_in(text):
                return [line for line in text.splitlines() if "interface: 'wl_output'" in line]
            assert globals_in(info) == globals_in(rotated)
            with probe(root, inner, "panel") as (panel, request):
                orange = bytes.fromhex("ca5e18")
                until(lambda: screenshot(outer).count(orange) == 640*48)
                request("resize")
                until(lambda: screenshot(outer).count(orange) == 640*64)
                panel.stdin.close()
                assert panel.wait(timeout=3) == 0
            until(lambda: orange not in screenshot(outer))
            layout(1)
            x, y, _ = until(lambda: locate(False))
            packet(host, 2, x+16, y+16)
            packet(host, 0, 125, 1)
            packet(host, 3, 0x110, 1)
            packet(host, 2, x+24, y+24)
            # A completed worker reply can precede presentation. Unplug
            # only once the drag is visible on the source head.
            until(lambda: (pos := locate(False)) and pos[:2] != (x, y))
            layout(2)
            packet(host, 3, 0x110)
            packet(host, 0, 125)
            x, y, count = until(lambda: locate(True))
            assert count == 4 * (316*196 if flags else 301*240), count
            check_repaint(root, outer, host)
            start = len(trace.read_text())
            packet(host, 2, x+20, y+20)
            packet(host, 3, 0x110, 1)
            packet(host, 3, 0x110)
            chord(host, 30)
            until(lambda: "key 30 parent" in trace.read_text()[start:])
            assert "enter parent 10 10" in trace.read_text()[start:], trace.read_text()
            if not flags and outer.get("TEST_MODE") != "embedded":
                pid, = workers(host)
                fd = os.pidfd_open(pid)
                try:
                    signal.pidfd_send_signal(fd, signal.SIGSTOP)
                    until(lambda: Path(f"/proc/{pid}/stat").read_text().split()[2] == "T")
                    chord(host, 125, 13)
                    packet(host, 7, 3)
                    until(lambda: blue not in screenshot(outer))
                    assert status(root, host)[2] == 1
                finally:
                    signal.pidfd_send_signal(fd, signal.SIGCONT)
                    os.close(fd)
            layout(3)
            layout(0)
            until(lambda: locate(False))
            with probe(root, inner, "lock", observer=(outer, host)) as (locker, request):
                request("show")
                purple = bytes.fromhex("8721ad")
                until(lambda: screenshot(outer).count(purple) == 1280*720)
                layout(1)
                until(lambda: screenshot(outer) == bytes(1280*720*3))
                request("pump")
                until(lambda: screenshot(outer).count(purple) == 640*720)
                check_repaint(root, outer, host)
                assert blue not in screenshot(outer)
                layout(2)
                until(lambda: screenshot(outer) == bytes(1280*720*3))
                check_repaint(root, outer, host)
                layout(0)
                assert screenshot(outer) == bytes(1280*720*3)
                locker.stdin.close()
                assert locker.wait(timeout=3) == 0
            until(lambda: locate(False))
            print("PASS", policy, "mixed scale, rotation, drag unplug, zero outputs, reconnect and locked hotplug")


def xcursor(path, color, size=24, hotspot=(4, 6)):
    """Write one solid image in the Xcursor file format."""
    pixels = (bytes.fromhex(color)[::-1] + b"\xff") * size * size
    path.parent.mkdir(parents=True)
    path.write_bytes(b"Xcur" + struct.pack("<6I", 16, 0x10000, 1, 0xfffd0002, size, 28)
                     + struct.pack("<9I", 36, 0xfffd0002, size, 1, size, size, *hotspot, 0)
                     + pixels)


def cursor(root, outer):
    red, green, blue, gold = map(bytes.fromhex, ("f01414", "14f014", "2266aa", "f0c814"))
    xcursor(root / "icons/fixture/cursors/default", "f0c814")
    env = dict(outer, XCURSOR_PATH=str(root / "icons"), XCURSOR_THEME="fixture", XCURSOR_SIZE="24")
    trace, frames = root / "cursor-client", root / "cursor-frames"
    with frames.open("wb") as err, session(root, env, stderr=err) as (host, inner), \
            ExitStack() as stack:
        packet(host, 1, 1)
        client = stack.enter_context(run(inner, "target/release/examples/test-xdg", "--menu",
                                        stdout=stack.enter_context(trace.open("wb"))))
        until(lambda: screenshot(outer).count(blue) == 320 * 240)

        def ask(command):
            seen = trace.read_text().count(command)
            client.stdin.write(command.encode() + b"\n")
            client.stdin.flush()
            until(lambda: trace.read_text().count(command) > seen)

        def rel(x, y=0):
            packet(host, 16, x & 0xffff, y & 0xffff)

        def shots():
            """Pointer position and the rectangles last submitted."""
            path = root / "host"
            before = len(path.read_text().splitlines())
            packet(host, 18, 0)
            until(lambda: len(path.read_text().splitlines()) > before)
            _, x, y, *rest = path.read_text().splitlines()[-1].split()
            rest = list(map(int, rest))
            return (float(x), float(y)), [tuple(rest[i:i+4]) for i in range(0, len(rest), 4)]

        def box(color):
            """Exact bounds of one color, which must be a filled rectangle."""
            data = screenshot(outer)
            # Neighbouring pixels can spell another color across their boundary.
            hits = [divmod(i, 1280) for i in range(1280 * 720) if data[3*i:3*i+3] == color]
            count = len(hits)
            if not count:
                return None
            ys, xs = [y for y, _ in hits], [x for _, x in hits]
            rect = min(xs), min(ys), max(xs) - min(xs) + 1, max(ys) - min(ys) + 1
            return rect if rect[2] * rect[3] == count else ("broken", rect, count)

        def swaps():
            return query(root, host, 6, "metrics")[3]

        # An outer window draws named shapes. Hover must then cost no frame.
        x, y, _, _ = box(blue)
        packet(host, 2, x + 50, y + 60)
        until(lambda: "enter parent 50 60" in trace.read_text())
        rest(root, host)
        quiet = swaps()
        for _ in range(40):
            rel(1)
        ask("cursor-text")
        time.sleep(.2)
        assert swaps() == quiet and shots() == ((x + 90, y + 60), [])

        # Client images follow the hotspot, offsets, motion and new content.
        ask("cursor-red")
        until(lambda: box(red) == (x + 85, y + 53, 20, 20))
        rel(30, -10)
        until(lambda: box(red) == (x + 115, y + 43, 20, 20))
        check_repaint(root, outer, host)
        ask("cursor-shift")
        until(lambda: box(red) == (x + 105, y + 43, 20, 20))
        ask("cursor-green")
        # Both client images asked for a frame callback.
        until(lambda: trace.read_text().count("frame") >= 2)
        until(lambda: box(green) == (x + 115, y + 43, 20, 20))
        assert box(red) is None
        for hidden in ("cursor-hide", "cursor-empty"):
            ask("cursor-green")
            until(lambda: box(green))
            ask(hidden)
            until(lambda: box(green) is None)
            rest(root, host)
            still = query(root, host, 6, "metrics")[2:4]
            rel(5)
            time.sleep(.2)
            assert query(root, host, 6, "metrics")[2:4] == still, f"{hidden} still redraws"
        ask("cursor-red")
        until(lambda: box(red))
        # Leaving the client restores the outer window's shape.
        rel(0, 300)
        until(lambda: box(red) is None)

        # From here this host owns the cursor, as on a real display.
        packet(host, 17, 1)
        rel(1)
        (px, py), _ = shots()
        until(lambda: box(gold) == (px - 4, py - 6, 24, 24))
        packet(host, 9, 1)
        start = len(frames.read_text())
        for step in ((-500, -300), (700, 90), (-900, 200), (333, -77)):
            rel(*step)
            (px, py), _ = shots()
            assert 0 <= px < 1280 and 0 <= py < 720
            until(lambda: shots()[1] and shots()[1][0][:2] == (max(px - 4, 0), max(py - 6, 0)))
            check_repaint(root, outer, host)
        areas = [line.split()[-3:] for line in frames.read_text()[start:].splitlines()
                 if " area " in f" {line}"]
        partial = [int(a[0]) for a in areas if a[0] != a[2]]
        assert len(partial) >= 4 and max(partial) <= 4 * 24 * 24, areas
        packet(host, 9, 0)

        # Every edge stops the pointer inside. A pause hides it in place.
        for step, at in (((-9999, 0), (0, None)), ((9999, 0), (1279, None)),
                         ((0, -9999), (None, 0)), ((0, 9999), (None, 719))):
            rel(*step)
            (px, py), _ = shots()
            assert at[0] in (None, px) and at[1] in (None, py), (step, px, py)
        until(lambda: box(gold) == (1275, 713, 5, 7))
        packet(host, 1, 0)
        until(lambda: box(gold) is None)
        rel(-200, -200)
        packet(host, 1, 1)
        until(lambda: box(gold))

        # Mixed scale and a missing corner beside the smaller right head.
        packet(host, 7, 1)
        until(lambda: calm(root, host))
        assert shots()[0] == (319.5, 359.5), shots()
        rel(-300, 0)
        until(lambda: shots()[0] == (19.5, 359.5))
        # On both sides of the seam, each at its own scale.
        rel(-20, -100)
        until(lambda: len(shots()[1]) == 2)
        assert shots()[1] == [(635, 253, 5, 24), (640, 507, 39, 48)], shots()
        check_repaint(root, outer, host)
        rel(-100, 350)
        until(lambda: shots()[0] == (-100.5, 609.5))
        rel(150, 0)
        until(lambda: shots()[0] == (-1, 609.5))
        packet(host, 7, 3)
        until(lambda: calm(root, host))
        until(lambda: box(gold) is None)
        rel(40, 40)
        packet(host, 7, 2)
        until(lambda: calm(root, host))
        until(lambda: shots()[1])
        assert shots()[0] == (0, 359.5), shots()
        packet(host, 7, 0)
        until(lambda: calm(root, host))

        # A dying client takes its cursor along. The host keeps its own.
        x, y, _, _ = until(lambda: box(blue))
        rel(-9999, -9999)
        rel(x + 20, y + 20)
        until(lambda: "enter parent 20 20" in trace.read_text())
        ask("cursor-red")
        until(lambda: box(red))
        check_repaint(root, outer, host)
        rest(root, host)
        still = swaps()
        time.sleep(.5)
        assert swaps() == still, "a still cursor drew a frame"
        client.kill()
        client.wait(timeout=3)
        until(lambda: box(blue) is None and box(red) is None)
        until(lambda: box(gold))
        check_repaint(root, outer, host)
        print("PASS outer shapes, client images, hotspot offsets, hiding, damage, edges,"
              " pause, mixed-scale seam, notch, zero outputs, idle and client exit")

    with session(root, dict(env, XCURSOR_THEME="missing", XCURSOR_PATH="/nonexistent")) as (host, _):
        packet(host, 1, 1)
        packet(host, 17, 1)
        packet(host, 16, 100, -50 & 0xffff)

        def tip():
            # The start depends on when the outer window reached its size.
            shot = query(root, host, 18, "cursor")
            if len(shot) != 6:
                return False
            data = screenshot(outer)
            i = 3 * (1280 * shot[1] + shot[0])
            return data[i:i+3] == bytes(3) and data[i+3*1280*3+3:i+3*1280*3+6] == b"\xff" * 3
        until(tip)
        check_repaint(root, outer, host)
        print("PASS built-in arrow without a cursor theme")


def children(host):
    """Map every direct child to its command line. Zombies have an empty one."""
    found = {}
    for f in Path(f"/proc/{host.pid}/task").glob("*/children"):
        for pid in f.read_text().split():
            try:
                found[int(pid)] = Path(f"/proc/{pid}/cmdline").read_bytes().split(b"\0")
            except FileNotFoundError:
                pass
    return found


def programs(host):
    return {p: c for p, c in children(host).items() if b"--internal-worker" not in c}


def launch(root, outer):
    # Foot runs the login shell, which a container user may not have.
    outer = dict(outer, DISPLAY=":77", SHELL="/bin/sh")
    config, report, marks = root / "launch.lua", root / "report", root / "marks"
    script = ('printf "%s\\n" "$1" "$WAYLAND_DISPLAY" "${DISPLAY-none}" "${WAYLAND_SOCKET-none}" > "$2.tmp";'
              ' ls -l /proc/self/fd >> "$2.tmp"; mv "$2.tmp" "$2"')
    config.write_text(f"""
local w = require('wadi')
w.x11(false)
w.bind('Super+A', function() w.spawn('sh', '-c', [==[{script}]==], 'sh', 'two  words; $HOME', '{report}') end)
w.bind('Super+B', function() w.spawn('/nonexistent/wadi') end)
w.bind('Super+C', function() for _ = 1, 40 do w.spawn('sh', '-c', 'echo x >> {marks}') end end)
w.bind('Super+D', function() w.spawn('foot', '-d', 'error', '-o', 'colors-dark.background={COLORS[0]}', 'sleep', '45') end)
""")
    errors = root / "errors"
    with errors.open("wb") as err, session(root, outer, "--config", config, stderr=err) as (host, inner):
        packet(host, 1, 1)
        chord(host, 125, 30)
        until(report.exists)
        lines = report.read_text().splitlines()
        assert lines[:4] == ["two  words; $HOME", inner["WAYLAND_DISPLAY"], "none", "none"], lines
        handles = dict(l.split()[-3::2] for l in lines[4:] if " -> " in l)
        # The fourth is the directory that ls itself is reading.
        assert sorted(handles) == ["0", "1", "2", "3"] and handles["3"].startswith("/proc/"), lines
        chord(host, 125, 48)
        until(lambda: 'starting "/nonexistent/wadi"' in errors.read_text())
        for _ in range(3):
            chord(host, 125, 46)
        until(lambda: marks.exists() and len(marks.read_text().split()) == 120)
        until(lambda: not programs(host))
        chord(host, 125, 32)
        until(lambda: widths(outer)[0] > 560)
        app, = programs(host)
        if outer.get("TEST_MODE") != "embedded":
            # A decision can return after the screen locks. It must not launch.
            pid, = (p for p in children(host) if p not in programs(host))
            report.unlink()
            fd = os.pidfd_open(pid)
            try:
                signal.pidfd_send_signal(fd, signal.SIGSTOP)
                chord(host, 125, 30)
                trace = root / "late-lock"
                with trace.open("wb") as events, run(
                    inner, "target/release/examples/test-shell", "lock", "probe", stdout=events
                ) as locker:
                    until(lambda: ticket(root, host))
                    signal.pidfd_send_signal(fd, signal.SIGCONT)
                    until(lambda: "while locked" in errors.read_text())
                    assert not report.exists()
                    observe_blank(root, outer, host, trace, False)
                    until(lambda: "ready" in trace.read_text())
                    # Killing a locker keeps the screen locked. Unlock instead.
                    locker.stdin.close()
                    assert locker.wait(timeout=3) == 0
            finally:
                os.close(fd)
        else:
            report.unlink()
        with probe(root, inner, "lock", observer=(outer, host)) as (locker, request):
            chord(host, 125, 30)
            chord(host, 125, 32)
            request("pump")
            time.sleep(0.3)
            assert not report.exists() and list(programs(host)) == [app]
            locker.stdin.close()
            assert locker.wait(timeout=3) == 0
        until(lambda: widths(outer)[0] > 560)
        chord(host, 125, 30)
        until(report.exists)
        if outer.get("TEST_MODE") != "embedded":
            os.kill(pid, signal.SIGKILL)
            until(lambda: pid not in children(host) and status(root, host)[1:] == (0, 0, 1, 1))
        else:
            chord(host, 125, 29, 42, 1)
        until(lambda: status(root, host)[1:] == (0, 0, 1, 1))
        assert list(programs(host)) == [app]
        chord(host, 125, 28)  # The default Super+Return opens Foot.
        until(lambda: status(root, host)[1:] == (0, 0, 2, 1))
        assert len(programs(host)) == 2
        for p in programs(host):
            os.kill(p, signal.SIGTERM)
        until(lambda: not programs(host) and status(root, host)[3] == 0)
        print("PASS launch arguments, display, descriptors, missing program, 120 fast exits, lock and engine loss")


def media(root, outer):
    config, errors = root / "media.lua", root / "errors"
    up, down, mute, play, right = 115, 114, 113, 164, 106
    marks = {name: root / f"mark-{name}" for name in ("up", "down", "mute", "play", "late")}
    count = lambda name: len(marks[name].read_text()) if marks[name].exists() else 0
    say = lambda name, after="": f"{{'sh', '-c', 'printf x >> {marks[name]}{after}'}}"
    base = f"""
local w = require('wadi')
w.keyboard {{ repeat_delay = 300, repeat_rate = 20 }}
w.bind('XF86AudioRaiseVolume', {say("up")}, {{repeating=true, locked=true}})
w.bind('XF86AudioLowerVolume', {say("down", "; sleep .3")}, {{repeating=true, locked=true}})
w.bind('XF86AudioMute', {say("mute")})
w.bind('XF86AudioPlay', function() w.spawn('sh', '-c', 'printf x >> {marks["play"]}') end)
"""
    config.write_text(base)
    with errors.open("wb") as err, session(root, outer, "--config", config, stderr=err) as (host, inner), \
            ExitStack() as stack:
        packet(host, 1, 1)

        def terminal(i):
            stack.enter_context(run(inner, "foot", "-d", "error", "-o",
                                    f"colors-dark.background={COLORS[i]}", "sleep", "60"))

        def still(name):
            """Nothing more starts, and no timer is left behind."""
            until(lambda: not programs(host))  # The last one can still write its mark.
            before, waits = count(name), query(root, host, 6, "metrics")[1]
            time.sleep(.5)
            assert count(name) == before, name
            assert query(root, host, 6, "metrics")[1] == waits, "a timer survived the hold"

        def hold(name, code, seconds):
            before = count(name)
            packet(host, 0, code, 1)
            time.sleep(seconds)
            return before

        def tap(name, code):
            before = count(name)
            chord(host, code)
            until(lambda: count(name) == before + 1)

        terminal(0)
        until(lambda: widths(outer)[0] > 560)
        for name, code in (("up", up), ("mute", mute), ("play", play)):
            tap(name, code)
        # 300 ms, then 20 per second. A busy machine can only skip ticks.
        start = time.monotonic()
        before = hold("up", up, 1.25)
        packet(host, 0, up)
        held = time.monotonic() - start
        still("up")
        assert 8 <= count("up") - before <= (held - .3) * 20 + 2.1, (count("up") - before, held)
        before = hold("mute", mute, .6)
        packet(host, 0, mute)
        until(lambda: not programs(host))
        assert count("mute") == before + 1
        # A program that takes 300 ms cannot overlap itself.
        start = time.monotonic()
        before = hold("down", down, 1.5)
        packet(host, 0, down)
        held = time.monotonic() - start
        still("down")
        assert 2 <= count("down") - before < held / .3 + 1, (count("down") - before, held)

        def reload():
            seen = errors.read_text().count("configuration reloaded")
            chord(host, 125, 42, 19)
            until(lambda: errors.read_text().count("configuration reloaded") > seen and calm(root, host))

        # Everything that ends a hold while the key itself stays down.
        for end in (lambda: chord(host, 30), lambda: chord(host, 42), reload,
                    lambda: (packet(host, 1, 0), packet(host, 1, 1))):
            hold("up", up, .5)
            end()
            still("up")
            packet(host, 0, up)
        # Releasing an older key does not.
        packet(host, 0, 30, 1)
        before = hold("up", up, .4)
        packet(host, 0, 30)
        reached = count("up")
        until(lambda: count("up") >= reached + 3)
        packet(host, 0, up)

        if outer.get("TEST_MODE") != "embedded":
            pid, = (p for p in children(host) if p not in programs(host))
            os.kill(pid, signal.SIGSTOP)
            try:
                tap("up", up)
                tap("mute", mute)
                # The configuration that arrives later ends the hold.
                seen = errors.read_text().count("configuration reloaded")
                chord(host, 125, 42, 19)
                before = hold("up", up, .5)
                until(lambda: count("up") > before + 1)
            finally:
                os.kill(pid, signal.SIGCONT)
            until(lambda: errors.read_text().count("configuration reloaded") > seen and calm(root, host))
            still("up")
            packet(host, 0, up)
            until(lambda: status(root, host)[1:] == (0, 0, 1, 1))

        # A hold never crosses the start or the end of a lock.
        hold("up", up, .5)
        with probe(root, inner, "lock", observer=(outer, host)) as (locker, request):
            still("up")
            packet(host, 0, up)
            tap("up", up)
            quiet = count("mute"), count("play"), status(root, host)[3]
            for keys in ((mute,), (play,), (125, 28), (125, 16), (125, 42, 1)):
                chord(host, *keys)
            before = hold("up", up, .8)
            until(lambda: count("up") > before + 2)
            assert quiet == (count("mute"), count("play"), status(root, host)[3])
            locker.stdin.close()
            assert locker.wait(timeout=3) == 0
        still("up")
        packet(host, 0, up)
        assert status(root, host)[1:] == (0, 0, 1, 1)
        tap("mute", mute)

        # Native resize repeats, until a new window could receive it.
        before = widths(outer)[0]
        packet(host, 0, 125, 1)
        packet(host, 0, 12, 1)
        until(lambda: 0 < widths(outer)[0] < before - 192)
        packet(host, 0, 125)  # Without Super this is an ordinary key.
        until(lambda: calm(root, host))
        shape = widths(outer)
        time.sleep(.3)
        assert widths(outer) == shape
        packet(host, 0, 12)
        # Larger again, since a slow computer may have made it as small as possible.
        packet(host, 0, 125, 1)
        packet(host, 0, 13, 1)
        until(lambda: widths(outer)[0] > shape[0] + 64)
        terminal(1)
        until(lambda: status(root, host)[3] == 2 and widths(outer)[1])
        until(lambda: calm(root, host))
        time.sleep(.2)
        shape = widths(outer)
        time.sleep(.4)
        assert widths(outer) == shape
        packet(host, 0, 13)
        packet(host, 0, 125)

        # A bad option keeps the working bindings.
        config.write_text(base + "w.bind('XF86AudioMute', w.close_window, {locked=true})")
        chord(host, 125, 42, 19)
        until(lambda: "can be locked = true" in errors.read_text())
        tap("mute", mute)
    print("PASS media keys, held repeats, slow programs, a stuck worker and the lock")


def idle(root, outer):
    config, log, errors, started = (root / n for n in ("idle.lua", "events", "errors", "started"))
    wait = 500
    base = f"""
local w = require('wadi')
w.autostart {{ 'sh', '-c', 'printf "a %s\\n" "$WAYLAND_DISPLAY" >> {started}' }}
w.autostart {{ '/nonexistent/wadi' }}
w.autostart {{ 'sleep', '61' }}
w.idle {{ lock = 1, displays_off = 1 }}
w.lock_screen {{ program = {{ 'touch', '{root / "locker"}' }} }}
w.on_idle(1, {{ 'touch', '{root / "locker"}' }})
w.bind('Super+F1', w.lock)
w.bind('Super+F2', function() w.displays_off() end)
"""
    config.write_text(base)

    def seen(name):
        """The changes one timer reported, and when, in milliseconds of this clock."""
        rows = [line.split() for line in log.read_text().splitlines()]
        return [(r[1], int(r[2])) for r in rows if r[0] == name]

    def last(name):
        return (seen(name) or [("resumed", 0)])[-1][0]

    with errors.open("wb") as err, log.open("wb") as out, \
            session(root, outer, "--config", config, stderr=err) as (host, inner):
        until(lambda: started.exists() and started.read_text())
        until(lambda: 'starting "/nonexistent/wadi"' in errors.read_text())
        assert started.read_text() == f"a {inner['WAYLAND_DISPLAY']}\n"
        until(lambda: len(programs(host)) == 1)
        packet(host, 1, 1)
        # A timer starts when the app asks for it, not at the last activity.
        time.sleep(.3)
        began = [time.time() * 1000]
        with run(inner, "target/release/examples/test-xdg", "--idle", str(wait), stdout=out) as client:
            def say(text):
                client.stdin.write(text.encode() + b"\n")
                client.stdin.flush()

            def both(state):
                until(lambda: last("user") == last("input") == state)

            def tap():
                """Shift alone. Some activity that changes nothing else."""
                chord(host, 42)

            until(lambda: status(root, host)[1:] == (0, 0, 1, 1))
            both("idled")
            for i in range(4):  # One key, a moving mouse and a button.
                began.append(time.time() * 1000)
                (tap, lambda: packet(host, 2, 200, 200), lambda: packet(host, 16, 3, 3),
                 lambda: packet(host, 3, 272))[i]()
                both("resumed")
                both("idled")
            for name in ("user", "input"):
                events = seen(name)
                assert [e for e, _ in events] == ["idled", "resumed"] * 4 + ["idled"], events
                # The app can hear of an input late, so count from before it.
                assert all(at - start >= wait - 5 for start, (_, at) in zip(began, events[::2])), (began, events)
            # Everything that waited has fired. Nothing is left to wake for.
            rest(root, host)
            before = query(root, host, 6, "metrics")
            time.sleep(.5)
            after = query(root, host, 6, "metrics")
            assert after[1:4] == before[1:4] and after[0] - before[0] <= 2, (before, after)

            quiet = len(seen("user"))
            for i in range(24):
                packet(host, 2, 100 + i, 100)
                time.sleep(.05)
            assert len(seen("user")) == quiet + 1 and last("user") == "resumed", seen("user")
            both("idled")

            def blocked():
                """Only the timer that ignores inhibitors may fire."""
                tap()
                both("resumed")
                until(lambda: last("input") == "idled")
                time.sleep(.4)
                assert last("user") == "resumed", seen("user")

            def unblocked():
                tap()
                both("resumed")
                both("idled")

            say("inhibit")
            until(lambda: last("user") == "resumed")
            blocked()
            chord(host, 125, 3)  # An empty workspace hides the window.
            both("idled")
            chord(host, 125, 2)
            blocked()
            say("unmap")
            until(lambda: status(root, host)[3] == 0)
            both("idled")
            say("map")
            until(lambda: status(root, host)[1:] == (0, 0, 1, 1))
            blocked()
            say("release")
            both("idled")
            say("inhibit")
            blocked()
            # Another console, then back.
            packet(host, 1, 0)
            both("idled")
            packet(host, 1, 1)
            both("resumed")
            blocked()
            with probe(root, inner, "lock", observer=(outer, host)) as (locker, request):
                both("idled")
                unblocked()
                locker.stdin.close()
                assert locker.wait(timeout=3) == 0
            blocked()

            # Idle rules and both actions need a host that owns the displays.
            chord(host, 125, 59)
            until(lambda: "displays can lock the screen" in errors.read_text())
            chord(host, 125, 60)
            until(lambda: "displays can switch them off" in errors.read_text())
            time.sleep(1.2)
            assert not (root / "locker").exists() and "is not installed" not in errors.read_text()

            # Neither a reload nor a new engine starts the programs again.
            config.write_text(base + "w.autostart { 'touch', '%s' }" % (root / "late"))
            chord(host, 125, 42, 19)
            until(lambda: "configuration reloaded" in errors.read_text())
            if outer.get("TEST_MODE") != "embedded":
                pid, = (p for p in children(host) if p not in programs(host))
                os.kill(pid, signal.SIGKILL)
                until(lambda: pid not in children(host) and status(root, host)[1:] == (0, 0, 1, 1))
            blocked()
            assert len(started.read_text().splitlines()) == 1 and not (root / "late").exists()
            assert len(programs(host)) == 1

            # A program that vanishes takes its inhibitor and timers along.
            client.kill()
            client.wait(timeout=3)
        until(lambda: status(root, host)[3] == 0)
        with run(inner, "target/release/examples/test-xdg", "--idle", str(wait), stdout=log.open("wb")):
            until(lambda: status(root, host)[1:] == (0, 0, 1, 1))
            until(lambda: last("user") == last("input") == "idled")
        for p in programs(host):
            os.kill(p, signal.SIGTERM)
    print("PASS idle timers, activity, visible inhibitors, the lock, another console and autostart")


def gestures(root, outer):
    config, log, errors = root / "swipe.lua", root / "events", root / "errors"
    marks = {name: root / f"mark-{name}" for name in ("up", "down", "left", "late")}
    count = lambda name: len(marks[name].read_text()) if marks[name].exists() else 0
    say = lambda name: f"{{'sh', '-c', 'printf x >> {marks[name]}'}}"
    base = f"""
local w = require('wadi')
w.touchpad {{ natural_scroll = true }}
w.swipe(3, 'up', {say("up")})
w.swipe(3, 'down', {say("down")})
w.swipe(3, 'left', {say("left")}, {{repeating=true}})
w.swipe(3, 'right', w.close_window)
"""
    config.write_text(base)
    with errors.open("wb") as err, log.open("wb") as out, \
            session(root, outer, "--config", config, stderr=err) as (host, inner), run(
                inner, "target/release/examples/test-xdg", "--seat", stdout=out) as app:
        packet(host, 1, 1)
        until(lambda: "configured" in log.read_text())
        until(lambda: status(root, host)[1:] == (0, 0, 1, 1))
        x, y, w, h = until(lambda: bounds(screenshot(outer), bytes.fromhex("2266aa")))
        packet(host, 2, x + w // 2, y + h // 2)
        until(lambda: "enter parent" in log.read_text())

        def move(x, y, steps=1):
            for _ in range(steps):
                packet(host, 20, x & 0xffff, y & 0xffff)

        def swipe(fingers, x, y, steps):
            packet(host, 19, fingers)
            move(x, y, steps)
            packet(host, 19, 0, 1)

        def lines():
            """What the app saw, after the host handled everything before it."""
            status(root, host)
            sync(app, log)
            return [s for s in log.read_text().splitlines() if s.startswith("swipe")]

        def settled(want):
            until(lambda: tuple(map(count, ("up", "down", "left"))) == want)
            time.sleep(.15)
            assert tuple(map(count, ("up", "down", "left"))) == want

        # Once per swipe, or by distance. A short one does nothing.
        swipe(3, 0, -10, 40)
        settled((1, 0, 0))
        swipe(3, 0, 10, 8)
        settled((1, 1, 0))
        swipe(3, -10, 0, 40)
        settled((1, 1, 3))
        swipe(3, 0, -10, 7)
        settled((1, 1, 3))
        assert not lines(), lines()
        # Another number of fingers belongs to the app, scaled as it is.
        swipe(4, 5, -3, 10)
        assert lines() == ["swipe begin 4", "swipe end false 50 -30"], lines()

        def reload():
            seen = errors.read_text().count("configuration reloaded")
            chord(host, 125, 42, 19)
            until(lambda: errors.read_text().count("configuration reloaded") > seen and calm(root, host))

        # A reload in the middle ends a bound swipe. Its end reaches nobody.
        packet(host, 19, 3)
        move(0, -5, 10)
        config.write_text(base + f"w.swipe(4, 'up', {say('late')})")
        reload()
        move(0, -10, 40)
        packet(host, 19, 0, 1)
        settled((1, 1, 3))
        assert len(lines()) == 2, lines()
        swipe(4, 0, -10, 10)
        until(lambda: count("late") == 1)
        assert len(lines()) == 2, lines()
        config.write_text(base + "w.touchpad { speed = 7 }")
        chord(host, 125, 42, 19)
        until(lambda: "touchpad.speed must be" in errors.read_text())
        swipe(4, 0, -10, 10)
        until(lambda: count("late") == 2)

        # A pause and a lock cancel what the app saw begin, exactly once.
        packet(host, 19, 5)
        move(1, 1)
        packet(host, 1, 0)
        move(1, 1)
        packet(host, 19, 0, 1)
        packet(host, 1, 1)
        assert lines()[2:] == ["swipe begin 5", "swipe end true 1 1"], lines()
        packet(host, 19, 3)
        move(0, -5, 10)
        with probe(root, inner, "lock", observer=(outer, host)) as (locker, request):
            move(0, -10, 40)
            packet(host, 19, 0, 1)
            for direction in ((0, -10), (-10, 0), (10, 0)):
                swipe(3, *direction, 40)
            settled((1, 1, 3))
            locker.stdin.close()
            assert locker.wait(timeout=3) == 0
        assert status(root, host)[1:] == (0, 0, 1, 1)
        assert len(lines()) == 4, lines()

        # Fingers at rest or gone leave no timer and draw nothing.
        packet(host, 19, 3)
        move(0, -10, 20)
        settled((2, 1, 3))
        rest(root, host)
        before = query(root, host, 6, "metrics")
        time.sleep(.5)
        after = query(root, host, 6, "metrics")
        assert after[1:4] == before[1:4] and after[0] - before[0] <= 2, (before, after)
        packet(host, 19, 0, 1)

        # Window actions work with either engine, and nothing hides the app.
        swipe(3, 10, 0, 8)
        until(lambda: status(root, host)[3] == 0)
    print("PASS bound swipes, distance, app gestures, reloads, pauses and the lock")


def keyboard(root, outer):
    config, log, errors = root / "keys.lua", root / "typed", root / "errors"
    compose = root / "compose"
    compose.write_text('<Multi_key> <apostrophe> <e> : "\u00e9"\n')
    base = "local w = require('wadi')\n"
    config.write_text(base)
    q, enter = 16, 28
    with errors.open("wb") as err, session(root, outer, "--config", config, stderr=err) as (host, inner), run(
        dict(inner, XCOMPOSEFILE=str(compose)), "foot", "-d", "error", "-o",
        f"colors-dark.background={COLORS[0]}", "sh", "-c",
        'stty raw -echo && exec cat >> "$1"', "record", log
    ) as client:
        packet(host, 1, 1)
        until(lambda: log.exists() and widths(outer)[0] > 560)

        def typed(expected):
            chord(host, enter)
            try:
                until(lambda: log.read_bytes().endswith(b"\r"))
            finally:
                text = log.read_bytes().split(b"\r")
            assert text[-2].decode() == expected, (text, expected)
            with log.open("r+b") as f:
                f.truncate(0)

        def accent():
            for key in (100, 40, 18):  # Right Alt, apostrophe, e
                chord(host, key)

        def reload(text, message):
            config.write_text(base + text)
            before = errors.read_text().count(message)
            chord(host, 125, 42, 19)
            until(lambda: errors.read_text().count(message) > before and calm(root, host))

        def hold():
            packet(host, 0, q, 1)
            time.sleep(0.8)
            packet(host, 0, q)

        chord(host, q)
        accent()
        typed("q'e")
        hold()
        chord(host, enter)
        until(lambda: log.read_bytes().endswith(b"\r"))
        assert log.read_bytes().count(b"q") > 3
        with log.open("r+b") as f:
            f.truncate(0)
        # Keep a letter down across the change. Its release must still arrive.
        packet(host, 0, 30, 1)
        good = ("w.keyboard { layout='us,fr', options='compose:ralt,grp:alt_shift_toggle', typing_rate=0 }\n"
                "w.bind('Super+W', w.close_window)\n")
        reload(good, "configuration reloaded")
        packet(host, 0, 30)
        chord(host, q)
        accent()
        hold()
        typed("aq\u00e9q")
        chord(host, 56, 42)  # Left Alt+Shift selects French, where Q types a.
        chord(host, q)
        typed("a")
        for bad, why in [("layout='zz'", "zz"), ("layout='us', options='foo:bar'", "foo:bar"),
                         ("layout='us', typing_rate=1000", "typing_rate")]:
            reload(f"w.keyboard {{ {bad} }}\nw.unbind('Super+W')\n", "keeping previous configuration")
            assert why in errors.read_text().split("keeping previous configuration")[-1]
            chord(host, q)
            typed("a")
        chord(host, 125, 29, 42, 1)
        until(lambda: status(root, host)[1:] == (0, 0, 1, 1))
        chord(host, q)
        typed("a")
        chord(host, 56, 42)
        chord(host, q)
        accent()
        typed("q\u00e9")
        assert client.poll() is None
        print("PASS layouts, Compose, typing repeat, held keys across reload, rejected settings and recovery")


def pattern(width, height, pane=0):
    """The pixels test-scale.rs draws. Each one stores its own position."""
    return [b"".join(bytes((x & 255, y & 255, x >> 8 | (y >> 8) << 3 | pane << 6))
                     for x in range(width)) for y in range(height)]


def exact(data, rows, near=(0, 0), far=(None, None)):
    """Find part of a drawn buffer and require every pixel. Return its rectangle."""
    seen = [row[3 * near[0]:far[0] and 3 * far[0]] for row in rows[near[1]:far[1]]]
    width = len(seen[0]) // 3
    at = -1
    while (at := data.find(seen[0], at + 1)) >= 0 and at % 3:
        pass
    if at < 0:
        return None
    y, x = divmod(at // 3, 1280)
    for i, row in enumerate(seen):
        start = 3 * (1280 * (y + i) + x)
        if data[start:start + 3 * width] != row:
            return None
    return x, y, width, len(seen)


def border(data, rect):
    """The width of the uniform frame around a rectangle."""
    x, y, w, h = rect
    def pixel(px, py):
        return data[3 * (1280 * py + px):][:3]
    color = pixel(x - 1, y - 1)
    assert color in (bytes.fromhex("70cac0"), bytes.fromhex("404650")), color.hex()
    sides = []
    for px, py, dx, dy in ((x - 1, y + h // 2, -1, 0), (x + w, y + h // 2, 1, 0),
                           (x + w // 2, y - 1, 0, -1), (x + w // 2, y + h, 0, 1)):
        n = 0
        while pixel(px + n * dx, py + n * dy) == color:
            n += 1
        sides.append(n)
    assert len(set(sides)) == 1, f"uneven border {sides}"
    return sides[0]


def scale(root, outer):
    config, errors = root / "scale.lua", root / "errors"
    base = "local w = require('wadi')\n"
    config.write_text(base + "w.output('nested-0', {scale=1.6})\n")
    client = "target/release/examples/test-scale"
    with errors.open("wb") as err, session(root, outer, "--config", config, stderr=err) as (
        host, inner
    ), ExitStack() as stack:
        packet(host, 1, 1)
        until(lambda: calm(root, host))  # The scale comes with the first answer.
        logs = [root / f"scale-{i}" for i in range(2)]
        for log, flags in zip(logs, (["popup"], ["shadow"])):
            stack.enter_context(run(inner, client, *flags, stdout=stack.enter_context(log.open("wb"))))
            until(lambda: "ready" in log.read_text())
            # The first frame must already have the right scale.
            assert log.read_text().startswith("window scale 192\n"), log.read_text()

        def painted(index, name):
            lines = [s.split() for s in logs[index].read_text().splitlines()]
            last = [s for s in lines if s[:2] == [name, "painted"]][-1]
            return int(last[5]), tuple(map(int, last[2:4])), tuple(map(int, last[7:9]))

        def drawn(expected, side=None, names=("window", "popup")):
            """Both windows and the popup, pixel for pixel."""
            data = screenshot(outer)
            found = []
            for index, name, inset, pane in ((0, "window", (0, 0), 0), (1, "window", (7, 5), 0),
                                             (0, "popup", (0, 0), 1)):
                if name not in names:
                    continue
                told, size, logical = painted(index, name)
                if told != expected:
                    return None
                far = tuple((2 * (v + n) * told + 120) // 240 for v, n in zip(inset, logical))
                inset = tuple((2 * v * told + 120) // 240 for v in inset)
                rect = exact(data, pattern(*size, pane), inset, far) if name == "popup" or inset[0] else None
                if name == "window" and not inset[0]:
                    # The popup covers part of its own window. Check the rest.
                    rows = pattern(*size)
                    rect = exact(data, rows[:20])
                    if rect:
                        x, y, w, _ = rect
                        for i, row in enumerate(rows):
                            start = 3 * (1280 * (y + i) + x)
                            if data[start:start + 60] != row[:60] or \
                                    data[start + 3 * w - 60:start + 3 * w] != row[-60:]:
                                return None
                        rect = x, y, w, len(rows)
                if not rect or (side is not None and (rect[0] >= 640) != side):
                    return None
                found.append(rect)
            return data, found

        def apply(text, expected, side=None):
            config.write_text(base + text)
            before = errors.read_text().count("configuration reloaded")
            chord(host, 125, 42, 19)
            until(lambda: errors.read_text().count("configuration reloaded") > before and calm(root, host))
            return until(lambda: drawn(expected, side))

        def at(index, x, y):
            """Where a client thinks the pointer is, in its own pixels."""
            before = len(logs[index].read_text())
            packet(host, 2, x, y)
            line = until(lambda: next((s for s in reversed(logs[index].read_text()[before:].splitlines())
                                       if " at " in s or s == "leave"), None))
            if line == "leave":
                return None
            name, _, sx, sy = line.split()
            told = painted(index, name)[0]
            return name, *(int(float(v) * told / 120 + 0.02) for v in (sx, sy))

        until(lambda: drawn(192))
        for text, expected in ((1.6, 192), (1.25, 150), (1.5, 180), (1.75, 210), (2, 240), (1, 120)):
            data, (first, second, popup) = apply(f"w.output('nested-0', {{scale={text}}})\n", expected)
            thick = (2 * 2 * expected + 120) // 240
            assert [border(data, r) for r in (first, second)] == [thick] * 2, (text, thick)
            inset = (14 * expected + 120) // 240, (10 * expected + 120) // 240
            for index, (x, y, w, h), name, (dx, dy) in (
                (0, first, "window", (0, 0)), (1, second, "window", inset), (0, popup, "popup", (0, 0))
            ):
                packet(host, 2, 1, 1)
                for px, py in ((0, 0), (w - 1, h - 1), (w - 1, 0)):
                    got = at(index, x + px, y + py)
                    assert got == (name, px + dx, py + dy), (text, got, (name, px + dx, py + dy))
            # One pixel further is the border, which belongs to the host.
            x, y, w, h = second
            for px, py in ((x - 1, y), (x + w, y + h - 1)):
                at(1, x + 5, y + 5)
                assert at(1, px, py) is None, text
            check_repaint(root, outer, host)
        print("PASS exact pixels, even borders and pixel-true clicks at six scales")

        info = subprocess.check_output(["wayland-info", "-i", "wl_output"], env=inner, text=True, timeout=3)
        assert "scale: 1," in info
        apply("w.output('nested-0', {scale=1.6})\n", 192)
        info = subprocess.check_output(["wayland-info", "-i", "wl_output"], env=inner, text=True, timeout=3)
        assert "scale: 2," in info and "width: 1280 px, height: 720 px" in info
        good = screenshot(outer)
        config.write_text(base + "w.output('nested-0', {scale=7})\n")
        chord(host, 125, 42, 19)
        until(lambda: "must be a number from 1 to 4" in errors.read_text())
        # Without the panel, everything looks as before.
        shown, = until(lambda: panels_of(host))
        os.kill(shown, signal.SIGKILL)
        until(lambda: screenshot(outer) == good)
        if workers(host):
            os.kill(workers(host)[0], signal.SIGKILL)
            until(lambda: "management failed" in errors.read_text())
            # Recovery closes popups and arranges the windows again.
            until(lambda: "popup dismissed" in logs[0].read_text())
            until(lambda: calm(root, host))
            # The mistake is still there, and so is the panel.
            shown, = until(lambda: panels_of(host))
            os.kill(shown, signal.SIGKILL)
            until(lambda: drawn(192, names=("window",)))
        print("PASS whole scale for older clients, rejected setting and kept scale after a crash")

    config.write_text(base + "w.output('nested-0', {scale=1.6}) w.output('nested-1', {scale=1.25})\n")
    log = root / "moved"
    with session(root, outer, "--config", config, stderr=subprocess.DEVNULL) as (host, inner), \
            ExitStack() as stack:
        packet(host, 1, 1)
        packet(host, 7, 1)
        until(lambda: calm(root, host))
        info = subprocess.check_output(["wayland-info", "-i", "wl_output"], env=inner, text=True, timeout=3)
        assert info.count("scale: 2,") == 2 and "x: -400, y: 0" in info, info
        stack.enter_context(run(inner, client, stdout=stack.enter_context(log.open("wb"))))

        def shown(expected, side):
            lines = [s.split() for s in log.read_text().splitlines() if " painted " in s]
            if not lines or int(lines[-1][5]) != expected:
                return None
            rect = exact(screenshot(outer), pattern(*map(int, lines[-1][2:4])))
            return rect if rect and (rect[0] >= 640) == side else None

        until(lambda: shown(192, False))
        for expected, side in ((150, True), (192, False)):
            chord(host, 125, 42, 24)  # Carry the window to the other output.
            # It can draw the new scale before it knows its new size.
            x, y, w, h = until(lambda: calm(root, host) and shown(expected, side))
            assert border(screenshot(outer), (x, y, w, h)) == 3
            for px, py in ((x, y), (x + w - 1, y + h - 1)):
                packet(host, 2, 1, 1)
                before = len(log.read_text())
                packet(host, 2, px, py)
                line = until(lambda: next((s for s in log.read_text()[before:].splitlines() if " at " in s), None))
                got = [int(float(v) * expected / 120 + .02) for v in line.split()[2:]]
                assert got == [px - x, py - y], (got, px - x, py - y)
            check_repaint(root, outer, host)
        packet(host, 7, 2)  # Unplug the output that shows it.
        until(lambda: shown(150, True))
        with probe(root, inner, "panel") as (panel, request):
            # 48 units high and as wide as the output.
            until(lambda: screenshot(outer).count(bytes.fromhex("ca5e18")) == 640 * 60)
            until(lambda: shown(150, True))
        print("PASS a window changes scale with its output, also when one is unplugged")


def handles(host):
    return len(list(Path(f"/proc/{host.pid}/fd").iterdir()))


def dmabuf(root, outer, node):
    """GPU buffers from a synthetic client, a broken one and real programs."""
    green, orange = bytes.fromhex("33aa55"), bytes.fromhex("cc5533")
    trace, other = root / "gpu", root / "fake"

    def tell(client, line):
        client.stdin.write(line.encode() + b"\n")
        client.stdin.flush()

    with session(root, outer) as (host, inner), ExitStack() as stack:
        packet(host, 1, 1)
        fresh = handles(host)
        app = stack.enter_context(run(inner, "target/release/examples/test-dmabuf", node,
                                      stdout=stack.enter_context(trace.open("wb"))))
        until(lambda: green in screenshot(outer))
        chord(host, 125, 13)  # Super+Equal
        until(lambda: "painted 685x696" in trace.read_text())
        until(lambda: screenshot(outer).count(green) == 685 * 696)
        tell(app, "repaint")
        until(lambda: screenshot(outer).count(orange) == 685 * 696)
        # Refused politely, then refused fatally. Only that client may notice.
        bad = stack.enter_context(run(inner, "target/release/examples/test-dmabuf", node,
                                      stdout=stack.enter_context(other.open("wb")),
                                      stderr=subprocess.DEVNULL))
        until(lambda: status(root, host)[3] == 2)
        tell(bad, "fake")
        until(lambda: "refused" in other.read_text())
        tell(bad, "fake-now")
        assert bad.wait(timeout=3) != 0
        until(lambda: status(root, host)[3] == 1)
        until(lambda: screenshot(outer).count(orange) == 685 * 696)
        steady = None
        for i in range(120):
            tell(app, "repaint")
            chord(host, 125, 12 if i % 2 else 13)
            if i % 40 == 39:
                rest(root, host)
                now = handles(host)
                assert steady in (None, now), f"descriptors {steady} then {now}"
                steady = now
        tell(app, "close")
        assert app.wait(timeout=3) == 0
        until(lambda: status(root, host)[3] == 0)
        chord(host, 125, 13)
        rest(root, host)
        assert handles(host) <= fresh + 2, f"{fresh} descriptors grew to {handles(host)}"
        modifiers = {" ".join(line.split()[2:]) for line in trace.read_text().splitlines()
                     if line.startswith("painted")}
        print("PASS GPU buffers, resize, refusal and descriptors with", *modifiers)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--input", action="store_true")
    parser.add_argument("--mode", choices=("ipc", "embedded"))
    parser.add_argument("--reload", action="store_true")
    parser.add_argument("--pacing", action="store_true")
    parser.add_argument("--damage", action="store_true")
    parser.add_argument("--xdg", action="store_true")
    parser.add_argument("--clipboard", action="store_true")
    parser.add_argument("--panels", action="store_true")
    parser.add_argument("--bars", action="store_true")
    parser.add_argument("--bars-scaled", action="store_true")
    parser.add_argument("--bars-below", action="store_true")
    parser.add_argument("--bar-popups", action="store_true")
    parser.add_argument("--bar-menus", action="store_true")
    parser.add_argument("--lock-unavailable", action="store_true")
    parser.add_argument("--presentation-trace", choices=("pixman", "gles2"),
                        help="trace host requests on a private parent during the unsupported lock check")
    parser.add_argument("--covers", action="store_true")
    parser.add_argument("--locking", action="store_true")
    parser.add_argument("--outputs", action="store_true")
    parser.add_argument("--cursor", action="store_true")
    parser.add_argument("--launch", action="store_true")
    parser.add_argument("--keyboard", action="store_true")
    parser.add_argument("--scale", action="store_true")
    parser.add_argument("--restore", action="store_true")
    parser.add_argument("--canvas", action="store_true")
    parser.add_argument("--scripts", action="store_true")
    parser.add_argument("--crowd", action="store_true")
    parser.add_argument("--gtk", action="store_true")
    parser.add_argument("--chromium", action="store_true")
    parser.add_argument("--capture", action="store_true")
    parser.add_argument("--media", action="store_true")
    parser.add_argument("--gestures", action="store_true")
    parser.add_argument("--idle", action="store_true")
    parser.add_argument("--fullscreen", action="store_true")
    parser.add_argument("--setups", action="store_true")
    parser.add_argument("--titles", action="store_true")
    parser.add_argument("--x11", action="store_true")
    parser.add_argument("--activation", action="store_true")
    parser.add_argument("--windows", action="store_true")
    parser.add_argument("--workspaces", action="store_true")
    parser.add_argument("--maximize", action="store_true")
    parser.add_argument("--mouse", action="store_true")
    parser.add_argument("--drag", action="store_true")
    parser.add_argument("--edges", action="store_true")
    parser.add_argument("--corners", action="store_true")
    parser.add_argument("--opacity", action="store_true")
    parser.add_argument("--shadows", action="store_true")
    parser.add_argument("--blur", action="store_true")
    parser.add_argument("--autoreload", action="store_true")
    parser.add_argument("--panel", action="store_true")
    parser.add_argument("--dmabuf", metavar="RENDER_NODE", help="needs a real GPU")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="wadi-outer-", dir="/tmp") as tmp:
        root = Path(tmp)
        config = root / "config"
        config.write_text("output * mode 1280x720\ndefault_border none\nxwayland disable\n")
        env = dict(PATH=os.environ["PATH"], LANG="C.UTF-8", HOME=tmp,
                   XDG_RUNTIME_DIR=tmp, XDG_CONFIG_HOME=tmp,
                   WLR_BACKENDS="headless", WLR_HEADLESS_OUTPUTS="1",
                   WLR_RENDERER="pixman", LIBGL_ALWAYS_SOFTWARE="1")
        if args.presentation_trace == "gles2" or args.dmabuf:
            env.pop("LIBGL_ALWAYS_SOFTWARE")
            env.update(WLR_RENDERER="gles2", WLR_RENDER_DRM_DEVICE="/dev/dri/renderD128")
        with run(env, "sway", "-c", config):
            display = until(lambda: next((s for s in root.glob("wayland-*") if listens(s)), None))
            outer = dict(env, WAYLAND_DISPLAY=str(display))
            if args.mode:
                outer["TEST_MODE"] = args.mode
            if args.damage:
                damage(root, dict(outer, WADI_NESTED_FIXTURE="1"))
                return
            if args.clipboard:
                clipboard(root, dict(outer, WADI_NESTED_FIXTURE="1"))
                primary(root, dict(outer, WADI_NESTED_FIXTURE="1"))
                return
            if args.panels:
                panels(root, dict(outer, WADI_NESTED_FIXTURE="1"))
                return
            if args.bars:
                bars(root, dict(outer, WADI_NESTED_FIXTURE="1"), below=False, scales=("1",))
                return
            if args.bars_scaled:
                bars(root, dict(outer, WADI_NESTED_FIXTURE="1"), below=False, scales=("1.6",))
                return
            if args.bar_popups:
                bar_menus(root, dict(outer, WADI_NESTED_FIXTURE="1"), places=True)
                return
            if args.bar_menus:
                bar_menus(root, dict(outer, WADI_NESTED_FIXTURE="1", WADI_NESTED_LOCK_PROBE="1"), places=False)
                return
            if args.bars_below:
                bars(root, dict(outer, WADI_NESTED_FIXTURE="1"), below=True)
                return
            if args.lock_unavailable or args.presentation_trace:
                unavailable(root, outer, trace=bool(args.presentation_trace))
                return
            if args.covers:
                covers(root, dict(outer, WADI_NESTED_FIXTURE="1", WADI_NESTED_LOCK_PROBE="1"))
                return
            if args.locking:
                unavailable(root, dict(outer, WADI_NESTED_FIXTURE="1"))
                observed = dict(outer, WADI_NESTED_FIXTURE="1", WADI_NESTED_LOCK_PROBE="1")
                pending_exit(root, observed)
                locking(root, observed)
                locked_bar(root, observed)
                return
            if args.outputs:
                outputs(root, dict(outer, WADI_NESTED_FIXTURE="1", WADI_NESTED_LOCK_PROBE="1"))
                return
            if args.cursor:
                cursor(root, dict(outer, WADI_NESTED_FIXTURE="1"))
                return
            if args.idle:
                idle(root, dict(outer, WADI_NESTED_FIXTURE="1", WADI_NESTED_LOCK_PROBE="1"))
                return
            if args.gestures:
                gestures(root, dict(outer, WADI_NESTED_FIXTURE="1", WADI_NESTED_LOCK_PROBE="1"))
                return
            if args.media:
                media(root, dict(outer, WADI_NESTED_FIXTURE="1", WADI_NESTED_LOCK_PROBE="1"))
                return
            if args.capture:
                capture(root, dict(outer, WADI_NESTED_FIXTURE="1", WADI_NESTED_LOCK_PROBE="1"))
                return
            if args.fullscreen:
                observed = dict(outer, WADI_NESTED_FIXTURE="1", WADI_NESTED_LOCK_PROBE="1")
                fullscreen(root, observed)
                client_drags(root, observed)
                return
            if args.setups:
                setups(root, dict(outer, WADI_NESTED_FIXTURE="1"))
                return
            if args.x11:
                x11(root, dict(outer, WADI_NESTED_FIXTURE="1"))
                return
            if args.panel:
                fault_panel(root, dict(outer, WADI_NESTED_FIXTURE="1", WADI_NESTED_LOCK_PROBE="1"))
                return
            if args.autoreload:
                autoreload(root, dict(outer, WADI_NESTED_FIXTURE="1"))
                return
            if args.blur:
                blur(root, dict(outer, WADI_NESTED_FIXTURE="1"))
                return
            if args.shadows:
                shadows(root, dict(outer, WADI_NESTED_FIXTURE="1"))
                return
            if args.opacity:
                opacity(root, dict(outer, WADI_NESTED_FIXTURE="1"))
                return
            if args.corners:
                corners(root, dict(outer, WADI_NESTED_FIXTURE="1"))
                return
            if args.edges:
                edges(root, dict(outer, WADI_NESTED_FIXTURE="1"))
                return
            if args.drag:
                drag(root, dict(outer, WADI_NESTED_FIXTURE="1", WADI_NESTED_LOCK_PROBE="1"))
                return
            if args.mouse:
                mouse(root, dict(outer, WADI_NESTED_FIXTURE="1", WADI_NESTED_LOCK_PROBE="1"))
                x11_mouse(root, dict(outer, WADI_NESTED_FIXTURE="1"))
                return
            if args.windows:
                windows(root, dict(outer, WADI_NESTED_FIXTURE="1", WADI_NESTED_LOCK_PROBE="1"))
                return
            if args.maximize:
                maximize(root, dict(outer, WADI_NESTED_FIXTURE="1", WADI_NESTED_LOCK_PROBE="1"))
                return
            if args.workspaces:
                workspaces(root, dict(outer, WADI_NESTED_FIXTURE="1", WADI_NESTED_LOCK_PROBE="1"))
                return
            if args.activation:
                activation(root, dict(outer, WADI_NESTED_FIXTURE="1", WADI_NESTED_LOCK_PROBE="1"))
                return
            if args.titles:
                titles(root, dict(outer, WADI_NESTED_FIXTURE="1"))
                return
            if args.restore:
                restore(root, dict(outer, WADI_NESTED_FIXTURE="1"))
                return
            if args.crowd:
                crowd(root, dict(outer, WADI_NESTED_FIXTURE="1"))
                return
            if args.gtk:
                gtk(root, dict(outer, WADI_NESTED_FIXTURE="1"))
                return
            if args.chromium:
                chromium(root, dict(outer, WADI_NESTED_FIXTURE="1"))
                return
            if args.scripts:
                scripts(root, dict(outer, WADI_NESTED_FIXTURE="1"))
                return
            if args.canvas:
                canvas(root, dict(outer, WADI_NESTED_FIXTURE="1"))
                return
            if args.launch:
                launch(root, dict(outer, WADI_NESTED_FIXTURE="1", WADI_NESTED_LOCK_PROBE="1"))
                return
            if args.dmabuf:
                dmabuf(root, dict(outer, WADI_NESTED_FIXTURE="1"), args.dmabuf)
                return
            if args.scale:
                scale(root, dict(outer, WADI_NESTED_FIXTURE="1"))
                return
            if args.keyboard:
                keyboard(root, dict(outer, WADI_NESTED_FIXTURE="1"))
                return
            if args.xdg:
                outer["WADI_NESTED_FIXTURE"] = "1"
                for policy in ("scrolling", "floating-rust", "floating"):
                    xdg(root, outer, policy)
                negotiation(root, outer)
                return
            if args.pacing:
                pacing(root, dict(outer, WADI_NESTED_FIXTURE="1"))
                return
            if args.reload:
                outer["WADI_NESTED_FIXTURE"] = "1"
                reload_profiles(root, outer)
                return
            for _ in range(2):
                lifecycle(root, outer)
            if args.input:
                outer["WADI_NESTED_FIXTURE"] = "1"
                negotiation(root, outer)
                terminals(root, outer)
                pointer(root, outer)
                for profile in ("floating-rust", "floating"):
                    floating(root, outer, profile)
                stop_callback(root, outer)
                if args.mode != "embedded":
                    pressure(root, outer)
                    delayed(root, outer)
                reload_profiles(root, outer)


if __name__ == "__main__":
    main()
