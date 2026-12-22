"""Compare private release desktops using the same three Foot clients."""
from contextlib import ExitStack
import math
import os
from pathlib import Path
import select
from statistics import median
import tempfile
import time

from headless import Keyboard, Session, WADI
from nested import COLORS, chord, packet, query, run, screenshot, session, until, widths, workers


def cpu_ticks(pids):
    return sum(sum(map(int, Path(f"/proc/{pid}/stat").read_text().split()[13:15]))
               for pid in pids)


def memory(pids):
    """Sum PSS where accessible and report excluded parent RSS separately."""
    pss = excluded = 0
    for pid in pids:
        proc = Path(f"/proc/{pid}")
        try:
            lines = (proc / "smaps_rollup").read_text().splitlines()
            pss += next(int(line.split()[1]) for line in lines if line.startswith("Pss:"))
        except PermissionError:
            if pid != pids[0] or (proc / "comm").read_text().strip() != "sway":
                raise
            lines = (proc / "status").read_text().splitlines()
            excluded = next(int(line.split()[1]) for line in lines if line.startswith("VmRSS:"))
    return pss / 1024, excluded / 1024


def trial(mode, cycles):
    river = mode == "river"
    with ExitStack() as stack:
        tmp = stack.enter_context(tempfile.TemporaryDirectory(prefix="wadi-compare-", dir="/tmp"))
        root = Path(tmp)
        config = root / "config"
        config.write_text("output * mode 1280x720\ndefault_border none\nxwayland disable\n")
        env = dict(PATH=os.environ["PATH"], HOME=tmp, SHELL="/bin/sh", LANG="C.UTF-8",
                   XDG_RUNTIME_DIR=tmp, XDG_CONFIG_HOME=tmp, WLR_BACKENDS="headless",
                   WLR_HEADLESS_OUTPUTS="1", WLR_RENDERER="pixman", LIBGL_ALWAYS_SOFTWARE="1")
        command = ("river", "-no-xwayland", "-c", "true") if river else ("sway", "-c", config)
        parent = stack.enter_context(run(env, *command))
        display = until(lambda: next((s for s in root.glob("wayland-*") if s.is_socket()), None))
        outer = dict(env, WAYLAND_DISPLAY=display.name)
        if river:
            inner = outer
            host = stack.enter_context(run(inner, WADI))
            desktop = Session(inner, root)
            stack.callback(desktop.cleanup)
            keyboard = Keyboard(desktop)
            pointer = desktop.fixture("pointer")

            def send(command):
                print(command, file=pointer.stdin, flush=True)
                if not select.select([pointer.stdout], [], [], 3)[0] or pointer.stdout.readline() != "ok\n":
                    raise RuntimeError(f"virtual pointer failed on {command}")

            pids = [parent.pid, host.pid]
        else:
            outer.update(TEST_MODE=mode, WADI_NESTED_FIXTURE="1")
            host, inner = stack.enter_context(session(root, outer))
            packet(host, 1, 1)
            pids = [parent.pid, host.pid, *workers(host)]

        for index, color in enumerate(COLORS):
            stack.enter_context(run(inner, "foot", "-d", "error", "-o",
                                    f"colors-dark.background={color}", "sleep", "45"))
            until(lambda: widths(outer)[index] > 560)
        until(lambda: widths(outer)[0] == 0)

        def metrics():
            return () if river else query(root, host, 6, "metrics")[:4]

        def sample(work):
            before = metrics()
            ticks = cpu_ticks(pids)
            start = time.monotonic()
            work()
            seconds = time.monotonic() - start
            cpu = (cpu_ticks(pids) - ticks) * 100 / os.sysconf("SC_CLK_TCK") / seconds
            delta = [b-a for a, b in zip(before, metrics())]
            if delta:
                delta[0] -= 1  # observation wake
            return [seconds, cpu, *memory(pids), *delta]

        times = {"focus": [], "scroll": [], "resize": []}

        def observe(kind, action, matches):
            start = time.monotonic_ns()
            action()
            while True:
                row = screenshot(outer)[1280*350*3:1280*351*3]
                elapsed = (time.monotonic_ns() - start) / 1e6
                if matches(row):
                    times[kind].append(elapsed)
                    break
                if elapsed > 2000:
                    raise RuntimeError((mode, kind, widths(outer), row.find(bytes.fromhex("70cac0"))))
            time.sleep(0.04)

        def workload():
            # Moving onto the middle tile only changes focus. The outer
            # tiles require scrolling to bring the hidden client into view.
            for _ in range(cycles):
                for index, key in ((1, "left"), (0, "left"), (1, "right"), (2, "right")):
                    def navigate():
                        if river:
                            keyboard.press(key)
                        else:
                            chord(host, 125, 35 if key == "left" else 38)

                    def focused(row):
                        x = row.find(bytes.fromhex(COLORS[index]))
                        if x < 6 or bytes.fromhex("70cac0") not in row[x-6:x]:
                            return False
                        return index == 1 or bytes.fromhex(COLORS[2-index]) not in row

                    observe("focus" if index == 1 else "scroll", navigate, focused)

            if river:
                send("warp 2100 500")  # pointer fixture uses a 2560-wide reference
                keyboard.press("hold-super")
                send("right down")
            else:
                packet(host, 2, 1050, 500)
                packet(host, 0, 125, 1)
                packet(host, 3, 0x111, 1)
            time.sleep(0.1)
            baseline = widths(outer)[2]
            for _ in range(cycles):
                for dx in (-96, 96):
                    def move():
                        if river:
                            send(f"move {dx} 0")
                        else:
                            packet(host, 2, 954 if dx < 0 else 1050, 500)

                    def resized(row):
                        width = row.count(bytes.fromhex(COLORS[2]))
                        return 0 < width < baseline-60 if dx < 0 else width == baseline

                    observe("resize", move, resized)
            if river:
                send("right up")
                keyboard.press("release-super")
            else:
                packet(host, 3, 0x111)
                packet(host, 0, 125)
            time.sleep(0.2)

        time.sleep(0.5)
        idle = sample(lambda: time.sleep(2))
        active = sample(workload)
        return idle, active, times


def main():
    modes = ["river", "embedded", "ipc"]
    results = {mode: [] for mode in modes}
    for i in range(3):
        for mode in modes[i:] + modes[:i]:
            result = trial(mode, 18)
            results[mode].append(result)
            print(mode, "idle", result[0], "active", result[1], flush=True)
    for mode, runs in results.items():
        for i, label in enumerate(("idle", "active")):
            print(mode, label, "seconds CPU% accessible_PSS_MiB excluded_Sway_RSS_MiB [wakes deadlines redraws swaps]",
                  *(f"{median(v):.2f} [{min(v):.2f},{max(v):.2f}]" for v in zip(*(r[i] for r in runs))))
        for kind in runs[0][2]:
            values = sorted(v for _, _, latencies in runs for v in latencies[kind])
            print(mode, kind, len(values), "min median p95 p99 max (ms)",
                  *(round(v, 2) for v in (values[0], median(values),
                    values[math.ceil(len(values)*.95)-1], values[math.ceil(len(values)*.99)-1], values[-1])))


if __name__ == "__main__":
    main()
