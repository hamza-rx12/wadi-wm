"""Paired renderer and parent comparisons on disposable headless outputs."""
import argparse
import csv
import json
import os
import subprocess
import sys
import time

from attribution import threads
from nested import COLORS, chord, run, screenshot, until, widths
from perf_stack import private_stack
from workloads import measure, row, span


def identity(root, mode, parent):
    log = (root / "parent").read_text()
    if parent == "pixman":
        if "Creating pixman renderer" not in log:
            raise RuntimeError("unverified parent renderer")
        actual = "pixman"
    else:
        actual = next((line.split("GL renderer: ")[1] for line in log.splitlines()
                       if "GL renderer: " in line), None)
        if not actual:
            raise RuntimeError("missing parent GL renderer")
    child = {}
    if mode in ("embedded", "ipc"):
        for line in (root / "renderer").read_text().splitlines():
            if line.startswith("renderer-probe "):
                key, value = line.removeprefix("renderer-probe ").split(": ", 1)
                child[key] = value.strip('"')
        for key in ("EGL Version", "GL Renderer", "GL Vendor", "GL Version"):
            if not child.get(key):
                raise RuntimeError(f"missing {key} for nested renderer")
    return actual, child


class Components:
    def __init__(self, lab, parent, software, index):
        actual, child = identity(lab.root, lab.mode, parent)
        self.info = dict(parent=parent, actual_parent=actual, renderer=child,
                         forced=software, round=index)
        self.pids = lab.pids

    def begin(self):
        self.before = [threads(pid) for pid in self.pids]

    def end(self, start):
        runtimes = []
        pipe = 0
        for pid, previous in zip(self.pids, self.before):
            total = 0
            for tid, (name, cpu, _) in threads(pid).items():
                if tid in previous:
                    delta = (cpu - previous[tid][1]) / 1e6
                    total += delta
                    if name.startswith("llvmpipe"):
                        pipe += delta
            runtimes.append(total)
        return dict(self.info, runtime_ms=runtimes, llvmpipe_ms=pipe)


def confirm_geometry(lab):
    data = screenshot(lab.outer)
    for c, x in zip(COLORS[:2], (12, 647)):
        rgb = bytes.fromhex(c)
        start = (1280 * 350 + x) * 3
        if data[start:start+621*3] != rgb * 621 or data.count(rgb) < 621*696 - 500:
            raise RuntimeError(f"unmatched Foot geometry in {lab.mode}: {widths(lab.outer)}")


def workload(lab, repeat):
    fifo = lab.root / "paint"
    os.mkfifo(fifo)
    for i, color in enumerate(COLORS[:2]):
        lab.stack.enter_context(run(
            lab.inner, "foot", "-d", "error", "-o", "resize-by-cells=no", "-o", "csd.preferred=none",
            "-o", f"colors-dark.background={color}", "--app-id", f"probe-{i}",
            *(("cat", fifo) if i == 0 else ("sleep", "60"))))
        until(lambda: widths(lab.outer)[i] > 560)
    time.sleep(.25)
    confirm_geometry(lab)

    def sway(*command):
        socket, = lab.root.glob("sway-ipc.*.sock")
        return json.loads(subprocess.check_output(
            ["swaymsg", "-r", "-s", socket, *command], env=lab.outer, timeout=3))

    def focus(i):
        direction = "right" if i%2 else "left"
        if lab.mode == "sway":
            if not sway("focus", direction)[0]["success"]:
                raise RuntimeError("private Sway focus failed")
        elif lab.mode == "river":
            lab.keyboard.press(direction)
        else:
            chord(lab.host, 125, 38 if i%2 else 35)

    def focused(data, i):
        if lab.mode == "sway":
            pending = [sway("-t", "get_tree")]
            while pending:
                node = pending.pop()
                if node["focused"]:
                    return node.get("app_id") == f"probe-{i%2}"
                pending.extend(node["nodes"])
            return False
        x = span(data, COLORS[i%2])[0]*3
        return x >= 6 and bytes.fromhex("70cac0") in data[x-6:x]

    def phase(name, action, check):
        for i in (0, 1):
            action(i)
            until(lambda: check(row(lab), i))
        measure(lab, name, False, action, check, repeat, .14)
        action(1)
        until(lambda: check(row(lab), 1))

    with fifo.open("wb", buffering=0) as pipe:
        def paint(i):
            rgb = "170;17;34" if i%2 else "51;68;204"
            pipe.write(f"\033[48;2;{rgb}m\033[2J".encode())

        def painted(data, i):
            return span(data, COLORS[0 if i%2 else 2])[1] >= 610

        phase("updates", paint, painted)
        phase("focus", focus, focused)


def report(path):
    """Preserve the actual renderer strings and per-run component costs."""
    writer = csv.writer(sys.stdout, lineterminator="\n")
    writer.writerow(("round", "mode", "phase", "parent", "parent_renderer",
                     "selection", "egl", "gl", "vendor", "renderer", "inputs",
                     "parent_ms", "host_ms", "worker_ms", "combined_ms",
                     "llvmpipe_ms", "swaps", "max_lag_ms"))
    with open(path) as stream:
        for r in map(json.loads, stream):
            child = r["renderer"]
            selection = ("software" if r["forced"] else "auto") if child else ""
            times = [v / r["count"] for v in r["runtime_ms"]]
            writer.writerow([r["round"], r["mode"], r["phase"], r["parent"],
                             r["actual_parent"], selection,
                             *(child.get(k, "") for k in ("EGL Version", "GL Version",
                                                         "GL Vendor", "GL Renderer")),
                             r["count"], *(round(v, 4) for v in times),
                             *([""] * (3-len(times))), round(sum(times), 4),
                             round(r["llvmpipe_ms"]/r["count"], 4),
                             r["counters"][3] if r["counters"] else "",
                             round(r["lag_ms"], 3)])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rounds", type=int, default=3)
    parser.add_argument("--gpu-parent", action="store_true",
                        help="also test headless GLES using /dev/dri/renderD128")
    parser.add_argument("--report", help="convert a saved JSONL run to CSV")
    args = parser.parse_args()
    if args.report:
        report(args.report)
        return
    if args.rounds < 1:
        parser.error("rounds must be positive")
    cases = [("river", "pixman", True)]
    for parent in (["pixman", "gles2"] if args.gpu_parent else ["pixman"]):
        cases.append(("sway", parent, True))
        for mode in ("embedded", "ipc"):
            for software in (True, False):
                cases.append((mode, parent, software))
    for i in range(args.rounds):
        offset = i * 3 % len(cases)
        order = cases[offset:] + cases[:offset]
        for mode, parent, software in (order[::-1] if i%2 else order):
            with private_stack(mode, probe=True, software=software, parent_renderer=parent) as lab:
                lab.observer = Components(lab, parent, software, i)
                workload(lab, 9)


if __name__ == "__main__":
    main()
