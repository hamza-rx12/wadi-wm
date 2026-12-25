"""Fixed-cadence private release workloads. Emit one JSON record per phase."""
import argparse
from collections import defaultdict
import shutil
import tempfile
import json
import csv
import math
import os
from pathlib import Path
from statistics import median
import subprocess
import sys
import time

from nested import COLORS, chord, packet, query, run, screenshot, until, widths
from perf_stack import cpu_ticks, memory, private_stack


def wait_until(deadline):
    time.sleep(max(0, deadline - time.monotonic()))


def row(lab):
    start = 1280 * getattr(lab, "y", 350) * 3
    return screenshot(lab.outer)[start:start+1280*3]


def span(data, color):
    rgb = bytes.fromhex(color)
    return data.find(rgb) // 3, data.count(rgb)


def counters(lab):
    if getattr(lab, "ordinary", False):
        return ()
    return query(lab.root, lab.host, 6, "metrics") if lab.mode in ("ipc", "embedded") else ()


def measure(lab, name, capture, step, check, count, period):
    """Keep the absolute schedule even when an observation overruns its slot."""
    time.sleep(.15)
    observer = getattr(lab, "observer", None)
    if observer:
        observer.begin()
    before = counters(lab)
    ticks = [cpu_ticks([pid]) for pid in lab.pids]
    observations, lag = [], []
    start = time.monotonic()
    for i in range(count):
        deadline = start + i * period
        wait_until(deadline)
        sent = time.monotonic()
        lag.append(1000 * (sent - deadline))
        step(i)
        if capture:
            while True:
                data = row(lab)
                now = time.monotonic()
                if check(data, i):
                    observations.append(1000 * (now - sent))
                    break
                if now >= deadline + period:
                    break
    wait_until(start + count * period)
    seconds = time.monotonic() - start
    cpu = [(cpu_ticks([pid]) - value) * 1000 / os.sysconf("SC_CLK_TCK")
           for pid, value in zip(lab.pids, ticks)]
    changes = [b-a for a, b in zip(before, counters(lab))]
    if changes:
        changes[0] -= 1
    extra = observer.end(start) if observer else {}
    pss, rss = memory(lab.pids)
    # Verification is deliberately outside the sampled interval.
    until(lambda: check(row(lab), count - 1))
    print(json.dumps(dict(mode=lab.mode, phase=name, capture=capture, count=count,
                          seconds=seconds, cpu_ms=cpu, cpu_pct=sum(cpu)/seconds/10,
                          ms_per_input=sum(cpu)/count, pss=pss, excluded_rss=rss,
                          counters=changes, observed_ms=observations,
                          missed=count-len(observations) if capture else None,
                          lag_ms=max(lag), **extra)), flush=True)


def pair(lab, name, step, check, period=.14, repeat=1):
    # Warm up, then restore the same starting state between samples.
    count = 4 * repeat + 1
    for i in (0, 1):
        step(i)
        until(lambda: check(row(lab), i))
    for capture in lab.order:
        measure(lab, name, capture, step, check, count, period)
        step(1)
        until(lambda: check(row(lab), 1))


def terminal(lab, color, *command):
    proc = lab.stack.enter_context(run(
        lab.inner, "foot", "-d", "error", "-o", f"colors-dark.background={color}",
        *(command or ("sleep", "120"))))
    if hasattr(lab, "observer"):
        lab.observer.clients.append(proc.pid)
    return proc


def desktop(lab, repeat, fifo=None):
    red, green, blue = COLORS
    idle = lambda _: None
    pair(lab, "empty", idle, lambda data, _: len(set(data[i:i+3] for i in range(0, len(data), 3))) == 1)
    fifo = fifo or lab.root / "paint"
    os.mkfifo(fifo)
    terminal(lab, red, "cat", fifo)
    until(lambda: widths(lab.outer)[0] > 560)
    with fifo.open("wb", buffering=0) as pipe:
        def paint(i):
            rgb = "51;68;204" if i % 2 == 0 else "170;17;34"
            pipe.write(f"\033[48;2;{rgb}m\033[2J".encode())

        def painted(data, i):
            return span(data, red if i % 2 else blue)[1] > 560

        pair(lab, "updates", paint, painted, .10, repeat * 2)
        if getattr(lab, "ordinary", False):
            return
        if lab.mode != "river":
            pair(lab, "outputs", lambda i: packet(lab.host, 7, 1-i%2),
                 lambda data, i: (span(data, red)[1] > 500 if i%2 else
                                  250 < span(data, red)[1] < 340), .22, repeat)
        # Keep the first client alive through subsequent phases.
        terminal(lab, green)
        until(lambda: widths(lab.outer)[1] > 560)
        interactions(lab, repeat)


def interactions(lab, repeat):
    river = lab.mode == "river"
    red, green, _ = COLORS

    def key(name):
        if river:
            lab.keyboard.press(name)
        else:
            chord(lab.host, 125, {"left": 35, "right": 38, "grow": 13}[name])

    def focus(i):
        key("right" if i%2 else "left")

    def focused(data, i):
        x = span(data, green if i%2 else red)[0] * 3
        return x >= 6 and bytes.fromhex("70cac0") in data[x-6:x]

    def gesture(button, code, name):
        if river:
            lab.send("warp 2100 500")
            lab.keyboard.press("hold-super")
            lab.send(f"{button} down")
        else:
            packet(lab.host, 2, 1050, 500)
            packet(lab.host, 0, 125, 1)
            packet(lab.host, 3, code, 1)
        time.sleep(.12)
        dimension = 1 if name == "resize" else 0
        baseline = span(row(lab), green)[dimension]

        def move(i):
            if river:
                lab.send(f"move {96 if i%2 else -96} 0")
            else:
                packet(lab.host, 2, 1050 if i%2 else 954, 500)

        def moved(data, i):
            value = span(data, green)[dimension]
            return value == baseline if i%2 else 0 < value < baseline - 60

        pair(lab, name, move, moved, .17, repeat)
        if river:
            lab.send(f"{button} up")
            lab.keyboard.press("release-super")
        else:
            packet(lab.host, 3, code)
            packet(lab.host, 0, 125)

    pair(lab, "static", lambda _: None, lambda data, _: focused(data, 1))
    pair(lab, "focus", focus, focused, repeat=repeat)
    gesture("right", 0x111, "resize")
    key("grow")
    until(lambda: widths(lab.outer)[1] > 660)
    def scrolled(data, i):
        width = span(data, red)[1]
        return focused(data, i) and (width < 600 if i%2 else width > 600)

    pair(lab, "scroll", focus, scrolled, repeat=repeat)
    gesture("left", 0x110, "drag")

    client = None
    def churn(i):
        nonlocal client
        if i%2:
            client.stdin.close()
            if client.wait(timeout=3):
                raise RuntimeError("xdg client failed")
        else:
            client = lab.stack.enter_context(run(
                lab.inner, "target/release/examples/test-xdg", "--frame",
                stdout=subprocess.DEVNULL))

    pair(lab, "churn", churn, lambda data, i: (bytes.fromhex("2266aa") in data) == (i%2 == 0),
         .20, repeat)


def motion(lab, repeat):
    terminal(lab, COLORS[0])
    lab.y = 140
    until(lambda: span(row(lab), COLORS[0])[1] > 100)
    time.sleep(.4)
    x = span(row(lab), COLORS[0])[0]

    def interrupt(i):
        direction = (38, 35)  # avoid snapping at the left edge
        chord(lab.host, 125, 42, direction[0])
        time.sleep(.085)
        chord(lab.host, 125, 42, direction[1])

    def restored(data, _):
        return span(data, COLORS[0])[0] == x

    chord(lab.host, 125, 42, 38)
    until(lambda: x < span(row(lab), COLORS[0])[0] < x + 32)
    chord(lab.host, 125, 42, 35)
    until(lambda: restored(row(lab), 0))
    pair(lab, "interrupt", interrupt, restored, .40, repeat)


def trial(mode, reverse, repeat):
    with private_stack(mode) as lab:
        lab.order = (reverse, not reverse)
        desktop(lab, repeat)
    if mode != "river":
        with tempfile.TemporaryDirectory(prefix="wadi-motion-", dir="/tmp") as tmp:
            config = Path(tmp) / "init.lua"
            shutil.copytree("share/wadi/plugins", config.parent / "plugins")
            config.write_text(Path("examples/floating.lua").read_text()
                              + '\nwadi.animation{enabled=true,duration=180,easing="linear"}\n')
            with private_stack(mode, "--config", str(config)) as lab:
                lab.order = (reverse, not reverse)
                motion(lab, repeat)


def summary(path):
    groups = defaultdict(list)
    for line in Path(path).read_text().splitlines():
        r = json.loads(line)
        groups[r["mode"], r["phase"], r["capture"]].append(r)
    writer = csv.writer(sys.stdout, lineterminator="\n")
    writer.writerow(("mode", "phase", "capture", "runs", "inputs", "seconds", "cpu_pct",
                     "cpu_ms/input", "pss_mib", "max_lag_ms", "wakes", "redraws", "swaps",
                     "missed", "observed", "cpu_ms/observed", "observation_ms", "p95_ms"))
    for key, runs in sorted(groups.items()):
        samples = sorted(v for r in runs for v in r["observed_ms"])
        columns = [spread([r[k] for r in runs]) for k in
                   ("seconds", "cpu_pct", "ms_per_input", "pss", "lag_ms")]
        metrics = [spread([r["counters"][i] for r in runs]) if runs[0]["counters"] else ""
                   for i in (0, 2, 3)]
        observed = []
        if key[2]:
            observed = [sum(r["missed"] for r in runs), len(samples)]
            if samples:
                observed += [round(sum(sum(r["cpu_ms"]) for r in runs)/len(samples), 2),
                             spread(samples), round(samples[math.ceil(len(samples)*.95)-1], 2)]
        writer.writerow([*key, len(runs), sum(r["count"] for r in runs), *columns,
                         *metrics, *observed, *([""] * (5-len(observed)))])


def spread(values):
    return f"{median(values):.2f} [{min(values):.2f}..{max(values):.2f}]"


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rounds", type=int, default=3)
    parser.add_argument("--repeat", type=int, default=1)
    parser.add_argument("--modes", nargs="+", default=["river", "embedded", "ipc"],
                        choices=["river", "embedded", "ipc"])
    parser.add_argument("--summary")
    args = parser.parse_args()
    if args.summary:
        summary(args.summary)
        sys.exit()
    if args.rounds < 1 or args.repeat < 1:
        parser.error("rounds and repeat must be positive")
    for i in range(args.rounds):
        offset = i % len(args.modes)
        for mode in args.modes[offset:] + args.modes[:offset]:
            trial(mode, bool(i % 2), args.repeat)
