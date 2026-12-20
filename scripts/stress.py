#!/usr/bin/env python3
"""Repeat window creation, input bursts, reload and abrupt client loss."""

import argparse
import signal
import subprocess
import time
from pathlib import Path

from headless import WADI, private_session, wait_for
from measure import snapshot


def stress(env, root, cycles, count, exit_mode, client):
    path = root / "trace"
    config = root / "wadi/init.lua"
    config.parent.mkdir()
    clients = []
    with path.open("w") as log:
        wm = subprocess.Popen([WADI], env=dict(env, WADI_TRACE="1"), stderr=log)

    def expect(text, offset, n=1):
        with path.open("rb") as trace:

            def observed():
                if wm.poll() is not None:
                    raise RuntimeError(f"manager exited with {wm.returncode}")
                trace.seek(offset)
                return trace.read().count(text.encode()) >= n

            wait_for(observed, f"{n} x {text}", timeout=12)

    def offset():
        return path.stat().st_size

    def launch(log):
        private = dict(env, WAYLAND_DEBUG="client")
        if client == "xdg":
            private["WADI_TEST_SOCKET"] = str(root / env["WAYLAND_DISPLAY"])
            return subprocess.Popen(
                [Path(WADI).parent / "examples/test-xdg"],
                env=private,
                stdin=subprocess.PIPE,
                stdout=subprocess.DEVNULL,
                stderr=log,
            )
        return subprocess.Popen(
            ["foot", "-d", "error", "-o", "workers=1", "sleep", "120"],
            env=private,
            stderr=log,
        )

    def burst(key, length, shift=False):
        mark = offset()
        command = ["wtype", "-M", "logo"]
        if shift:
            command += ["-M", "shift"]
        subprocess.run(command + ["-k", key] * length, env=env, check=True, timeout=10)
        expect("action ", mark, length)
        if key == "b":
            expect("action Navigate(Left)", mark)

    started = time.monotonic()
    try:
        expect("manage windows=0 outputs=2 seats=1", 0)
        for cycle in range(cycles):
            mark = offset()
            for index in range(count):
                with (root / f"client-{index}").open("w") as client_log:
                    clients.append(launch(client_log))
            expect(f"windows={count} ", mark)
            expect("propose WindowId(", mark, count)
            burst("h", count - 1)
            burst("l", count - 1)
            burst("minus", 6)
            burst("equal", 6)
            burst("comma", min(5, count - 1))
            burst("period", 2)
            for i in range(10):
                invalid = i % 3 == 0
                config.write_text(
                    "not valid!"
                    if invalid
                    else f"local w=require('wadi'); w.layout{{gaps={i}}}; "
                    "w.bind('Super+B',function() w.focus_left() end)"
                )
                mark = offset()
                wm.send_signal(signal.SIGHUP)
                expect("reload failed" if invalid else "configuration reloaded", mark)
            burst("b", 1)
            mark = offset()
            for i, child in enumerate(clients):
                if child.poll() is not None:
                    raise RuntimeError(f"client {i} exited early")
            if exit_mode == "close":
                for left in reversed(range(count)):
                    before = offset()
                    command = ["wtype", "-M", "logo", "-k", "q"]
                    subprocess.run(command, env=env, check=True, timeout=5)
                    expect(f"windows={left} ", before)
            else:
                for i, child in enumerate(clients):
                    child.send_signal(
                        signal.SIGKILL
                        if exit_mode == "kill" or i % 2
                        else signal.SIGTERM
                    )
            for i, child in enumerate(clients):
                result = child.wait(timeout=5)
                if child.stdin is not None:
                    child.stdin.close()
                data = (root / f"client-{i}").read_text()
                if any(
                    error in data.lower()
                    for error in (
                        "protocol error",
                        "wl_display#1.error",
                        "wl_display@1.error",
                    )
                ):
                    print(data[-2100:])
                    raise RuntimeError(f"protocol error on client {i}, pid {child.pid}")
                if client == "xdg":
                    expected = 0
                    if exit_mode != "close":
                        expected = -(
                            signal.SIGKILL
                            if exit_mode == "kill" or i % 2
                            else signal.SIGTERM
                        )
                    if result != expected:
                        raise RuntimeError(
                            f"xdg client {i} exited with {result}, expected {expected}"
                        )
            clients.clear()
            expect("windows=0 outputs=2 seats=1 focus=None", mark)
            rss, pss = snapshot(wm.pid)[3:]
            descriptors = len(list(Path(f"/proc/{wm.pid}/fd").iterdir()))
            print(
                f"cycle {cycle + 1}/{cycles}, {count} {client} clients, RSS {rss}, PSS {pss}, {descriptors} open fds",
                flush=True,
            )
        wm.terminate()
        if wm.wait(timeout=5) != 0:
            raise RuntimeError("unclean manager shutdown")
        print(
            f"{cycles * count} clients, {cycles * 10} reloads in {time.monotonic() - started:.2f} s"
        )
    except Exception:
        print(path.read_text()[-2000:])
        raise
    finally:
        for child in clients + [wm]:
            if child.poll() is None:
                child.terminate()
                try:
                    child.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    child.kill()
                    child.wait()
            if child.stdin is not None:
                child.stdin.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--cycles", type=int, default=5)
    parser.add_argument("--windows", type=int, default=16)
    parser.add_argument("--client", choices=["foot", "xdg"], default="foot")
    parser.add_argument(
        "--river-debug",
        action="store_true",
        help="emit River's transaction log on stderr for configure timeout analysis",
    )
    parser.add_argument(
        "--exit-mode", choices=["mixed", "kill", "close"], default="mixed"
    )
    args = parser.parse_args()
    if args.cycles < 1 or not 3 <= args.windows <= 64:
        parser.error("use at least one cycle and between 3 and 64 windows")
    private_session(
        lambda env, root: stress(
            env, root, args.cycles, args.windows, args.exit_mode, args.client
        ),
        river_debug=args.river_debug,
    )
