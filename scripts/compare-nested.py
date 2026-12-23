"""Compare private release desktops using the same three Foot clients."""
import argparse
import math
import os
from statistics import median
import sys
import time

from perf_stack import cpu_ticks, memory, private_stack
from nested import COLORS, chord, packet, query, run, screenshot, until, widths


def trial(mode, cycles, trace=False, gpu=False):
    river = mode == "river"
    with private_stack(mode, probe=trace, software=not gpu,
                       parent_renderer="gles2" if gpu else "pixman") as lab:
        stack, root, outer, inner, host = lab.stack, lab.root, lab.outer, lab.inner, lab.host
        keyboard, send, pids = lab.keyboard, lab.send, lab.pids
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
        if trace:
            print("trace", mode, file=sys.stderr, flush=True)
            packet(host, 9, 1)
        idle = sample(lambda: time.sleep(2))
        active = sample(workload)
        if trace:
            packet(host, 9, 0)
            query(root, host, 6, "metrics")  # flush the trace before copying
            print((root / "renderer").read_text(), file=sys.stderr, flush=True)
            if (root / "parent").exists():
                for line in (root / "parent").read_text().splitlines():
                    if "GL renderer:" in line:
                        print(line, file=sys.stderr)
        return idle, active, times


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--trace", action="store_true", help="trace private nested frames to stderr")
    parser.add_argument("--gpu-parent", action="store_true", help="trace on a headless GLES parent")
    args = parser.parse_args()
    if args.gpu_parent and not args.trace:
        parser.error("--gpu-parent requires --trace")
    if args.trace:
        for mode in ("embedded", "ipc"):
            print(mode, trial(mode, 18, trace=True, gpu=args.gpu_parent)[:2], flush=True)
        return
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
