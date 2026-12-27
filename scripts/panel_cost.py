"""Compare what a bar costs in two builds, on the GPU and in private hosts."""
import argparse
from pathlib import Path
import re
from statistics import median
import time

from nested import COLORS, packet, query, run, until
from perf_stack import private_stack

BAR, LAUNCHER = "add bar top tlr 0 30 30 ff405060", "add bar overlay tblr 0 0 -1 80102030"


def runtime(pid):
    """CPU time of the compositor's threads in milliseconds."""
    return sum(int((task / "schedstat").read_text().split()[0]) for task in Path(f"/proc/{pid}/task").iterdir()) / 1e6


def gpu(pid):
    """Time of the GPU's graphics engine in milliseconds, where the driver reports it."""
    clients = {}
    for info in Path(f"/proc/{pid}/fdinfo").iterdir():
        try:
            text = info.read_text()
        except OSError:
            continue
        client = re.search(r"drm-client-id:\s*(\d+)", text)
        busy = re.search(r"drm-engine-(?:gfx|render):\s*(\d+) ns", text)
        if client and busy:
            clients[client[1]] = int(busy[1]) / 1e6
    if not clients:
        raise RuntimeError("the driver reports no GPU time")
    return sum(clients.values())


def trial(binary, mode, frames, ticks):
    """A bar that changes every frame, one that changes once per second, and
    a transparent launcher over the whole screen."""
    with private_stack(mode, probe=True, software=False, parent_renderer="gles2", binary=binary) as lab:
        for color in COLORS[:2]:
            lab.stack.enter_context(run(lab.inner, "foot", "-d", "error", "-o",
                                        f"colors-dark.background={color}", "sleep", "60"))
        log = lab.root / "bar"
        client = lab.stack.enter_context(run(lab.inner, "target/release/examples/test-bar",
                                             stdout=lab.stack.enter_context(log.open("wb"))))
        trace = lab.root / "renderer"

        def tell(command):
            done = log.read_text().count("processed")
            client.stdin.write((command + "\n").encode())
            client.stdin.flush()
            until(lambda: log.read_text().count("processed") > done)

        swaps = lambda: query(lab.root, lab.host, 6, "metrics")[3]

        def measure(work, sample):
            time.sleep(.5)
            packet(lab.host, 9, 0)
            before = swaps(), runtime(lab.host.pid), gpu(lab.host.pid)
            work()
            time.sleep(.1)
            after = swaps(), runtime(lab.host.pid), gpu(lab.host.pid)
            count, cpu, busy = (b - a for a, b in zip(before, after))
            # Again with a log, which would add to the times.
            start = trace.stat().st_size
            packet(lab.host, 9, 1)
            for command in sample:
                tell(command)
                time.sleep(.1)
            packet(lab.host, 9, 0)
            swaps()
            lines = trace.read_bytes()[start:].decode().splitlines()
            areas = [int(line.split()[4]) for line in lines if line.startswith("frame ") and " area " in line]
            return count, cpu / count, busy / count, median(areas)

        def second():
            start = time.monotonic()
            for i in range(ticks):
                tell(f"patch bar 8 8 60 16 {'ffffffff' if i % 2 else 'ff000000'}")
                time.sleep(max(0, start + i + 1 - time.monotonic()))

        tell(BAR)
        rows = dict(second=measure(second, ["patch bar 8 8 60 16 ffff0000", "patch bar 8 8 60 16 ff00ff00"]), frame=measure(lambda: tell(f"play bar {frames}"), ["play bar 10"]))
        tell("close bar")
        tell(LAUNCHER)
        rows["launcher"] = measure(lambda: tell(f"play bar {frames}"), ["play bar 10"])
        return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("before", help="an older wadi-nested with nested-fixture")
    parser.add_argument("after", nargs="?", default="target/release/wadi-nested")
    parser.add_argument("--rounds", type=int, default=3)
    parser.add_argument("--frames", type=int, default=120)
    parser.add_argument("--ticks", type=int, default=3)
    args = parser.parse_args()
    results = {}
    for index in range(args.rounds):
        for mode in ("embedded", "ipc"):
            builds = [("before", args.before), ("after", args.after)]
            for name, binary in builds if index % 2 else builds[::-1]:
                for phase, row in trial(binary, mode, args.frames, args.ticks).items():
                    results.setdefault((phase, mode, name), []).append(row)
    print("phase mode build frames cpu_us gpu_us repainted_pixels, medians per frame and all runs")
    for key, rows in sorted(results.items()):
        cpu, busy = ([round(row[i] * 1000) for row in rows] for i in (1, 2))
        print(*key, [row[0] for row in rows], median(cpu), median(busy), median(r[3] for r in rows), cpu, busy)


if __name__ == "__main__":
    main()
