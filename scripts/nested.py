"""Exercise the nested host entirely inside a disposable headless Sway."""
from contextlib import contextmanager, ExitStack
import argparse
import struct
import os
from pathlib import Path
import subprocess
import tempfile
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
def run(env, *cmd, stdout=None):
    with subprocess.Popen(cmd, env=env, stdin=subprocess.PIPE, stdout=stdout) as proc:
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


def screenshot(env):
    ppm = subprocess.check_output(["grim", "-t", "ppm", "-"], env=env, timeout=3)
    header, size, depth, data = ppm.split(b"\n", 3)
    assert (header, size, depth) == (b"P6", b"1280 720", b"255")
    return data


@contextmanager
def session(root, outer):
    log = root / "host"
    with log.open("wb") as out, run(outer, "target/release/wadi-nested", "--wm-mode=embedded", stdout=out) as host:
        address = until(lambda: log.read_text().strip())
        assert address.startswith("WAYLAND_DISPLAY=/tmp/wadi-")
        socket = Path(address.split("=", 1)[1])
        assert socket.is_socket() and str(socket) != outer["WAYLAND_DISPLAY"]
        assert socket.parent.stat().st_mode & 0o777 == 0o700
        inner = dict(outer, WAYLAND_DISPLAY=str(socket), WADI_TEST_SOCKET=str(socket),
                     XDG_RUNTIME_DIR=str(socket.parent))
        yield host, inner
        stat = Path(f"/proc/{host.pid}/stat")
        time.sleep(0.2)
        before = stat.read_text().split()[13:15]
        time.sleep(0.3)
        assert stat.read_text().split()[13:15] == before, "host still busy after exit"
        host.terminate()
        assert host.wait(timeout=3) == 0
        assert not socket.parent.exists()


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
    host.stdin.write(struct.pack("<BHH", op, a, b))
    host.stdin.flush()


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
        client.stdin.close()
        assert client.wait(timeout=3) == 0
        print("PASS delayed and superseded configure, actual size and oversized clip")


@contextmanager
def trio(root, outer, mouse=False):
    with session(root, outer) as (host, inner), ExitStack() as stack:
        packet(host, 1, 1)
        prefix = "mouse" if mouse else "keys"
        logs = [root / f"{prefix}-{i}" for i in range(3)]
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
        assert not any(p.read_text().strip() for p in Path(f"/proc/{host.pid}/task").glob("*/children"))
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
        print("PASS three Foot clients, reverse, clip, resize, focus, close, independent exit, stop")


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
            seen = [log.read_bytes().count(b"\x1b[<0;") for log in logs]
            motion(x)
            button(left, True)
            button(left, False)
            seen[index] += 2  # SGR reports both press and release
            until(lambda: [log.read_bytes().count(b"\x1b[<0;") for log in logs] == seen)

        until(lambda: widths(outer)[0] == 0)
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
        until(lambda: widths(outer)[2] in range(610, 622))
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
        until(lambda: 440 < widths(outer)[2] < 490)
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
        time.sleep(0.3)
        idle = counts()
        time.sleep(0.3)
        assert counts() == idle
        print("PASS 256 motions with zero policy calls, grab recipients, clipped edge, overlap, move, resize, focus interruption, grabbed exit and idle")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--input", action="store_true")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="wadi-outer-", dir="/tmp") as tmp:
        root = Path(tmp)
        config = root / "config"
        config.write_text("output * mode 1280x720\ndefault_border none\nxwayland disable\n")
        env = dict(PATH=os.environ["PATH"], LANG="C.UTF-8", HOME=tmp,
                   XDG_RUNTIME_DIR=tmp, XDG_CONFIG_HOME=tmp,
                   WLR_BACKENDS="headless", WLR_HEADLESS_OUTPUTS="1",
                   WLR_RENDERER="pixman", LIBGL_ALWAYS_SOFTWARE="1")
        with run(env, "sway", "-c", config):
            display = until(lambda: next((s for s in root.glob("wayland-*") if s.is_socket()), None))
            outer = dict(env, WAYLAND_DISPLAY=str(display))
            for _ in range(2):
                lifecycle(root, outer)
            if args.input:
                outer["WADI_NESTED_FIXTURE"] = "1"
                negotiation(root, outer)
                terminals(root, outer)
                pointer(root, outer)


if __name__ == "__main__":
    main()
