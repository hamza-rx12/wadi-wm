"""Exercise the nested host entirely inside a disposable headless Sway."""
from contextlib import contextmanager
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


def lifecycle(root, outer):
    log = root / "host"
    with log.open("wb") as out, run(outer, "target/release/wadi-nested", stdout=out) as host:
        address = until(lambda: log.read_text().strip())
        assert address.startswith("WAYLAND_DISPLAY=/tmp/wadi-")
        socket = Path(address.split("=", 1)[1])
        assert socket.is_socket() and str(socket) != outer["WAYLAND_DISPLAY"]
        assert socket.parent.stat().st_mode & 0o777 == 0o700
        inner = dict(outer, WAYLAND_DISPLAY=str(socket), WADI_TEST_SOCKET=str(socket),
                     XDG_RUNTIME_DIR=str(socket.parent))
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
        stat = Path(f"/proc/{host.pid}/stat")
        time.sleep(0.2)
        before = stat.read_text().split()[13:15]
        time.sleep(0.3)
        assert stat.read_text().split()[13:15] == before, "host still busy after exit"
        host.terminate()
        assert host.wait(timeout=3) == 0
        assert not socket.parent.exists()
        print("PASS private socket, configure, frame, 320x240 pixels, disconnect and shutdown")


def main():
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


if __name__ == "__main__":
    main()
