#!/usr/bin/env python3
"""Run against a private compositor, never an inherited desktop socket."""

import os
from pathlib import Path
import subprocess
import tempfile
import time

WADI = str(Path(__file__).resolve().parents[1] / "target/release/wadi")


def wait_for(condition, description, timeout=5):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if condition():
            return
        time.sleep(0.02)
    raise RuntimeError(f"timed out waiting for {description}")


def exercise(env, root):
    probe = subprocess.check_output([WADI, "--probe"], env=env, text=True, timeout=5)
    print(probe, end="")
    if "river_window_manager_v1" not in probe:
        raise RuntimeError("missing manager interface")


def main():
    with tempfile.TemporaryDirectory(prefix="wadi-") as tmp:
        root = Path(tmp)
        env = dict(PATH=os.environ["PATH"], HOME=tmp, XDG_RUNTIME_DIR=tmp,
                   XDG_CONFIG_HOME=tmp, LANG="C.UTF-8", WLR_BACKENDS="headless",
                   WLR_RENDERER="pixman", WLR_HEADLESS_OUTPUTS="2")
        with subprocess.Popen(["river", "-no-xwayland", "-c", "true"], env=env) as river:
            try:
                wait_for(lambda: any(p.is_socket() for p in root.glob("wayland-*")),
                         "private socket")
                socket, = (p for p in root.glob("wayland-*") if p.is_socket())
                env["WAYLAND_DISPLAY"] = socket.name
                exercise(env, root)
                if river.poll() is not None:
                    raise RuntimeError("River exited unexpectedly")
            finally:
                river.terminate()
                try:
                    river.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    river.kill()
                    raise


if __name__ == "__main__":
    main()
