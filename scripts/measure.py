#!/usr/bin/env python3
"""Linux process counters, startup and virtual key round trips on private River."""

import argparse
import math
import os
import signal
import statistics
import subprocess
import time
from pathlib import Path

from headless import WADI, Keyboard, Session, private_session


def snapshot(pid):
    proc = Path("/proc") / str(pid)
    ticks = (proc / "stat").read_text().split()
    status = dict(
        line.split(":", 1) for line in (proc / "status").read_text().splitlines()
    )
    memory = dict(
        line.split(":", 1)
        for line in (proc / "smaps_rollup").read_text().splitlines()[1:]
    )
    return (
        int(ticks[13]) + int(ticks[14]),
        int(status["voluntary_ctxt_switches"]),
        int(status["nonvoluntary_ctxt_switches"]),
        memory["Rss"].strip(),
        memory["Pss"].strip(),
    )


def idle(wm, label):
    time.sleep(0.5)
    before = snapshot(wm.pid)
    start = time.monotonic()
    time.sleep(5)
    after = snapshot(wm.pid)
    elapsed = time.monotonic() - start
    print(
        f"{label}, {elapsed:.3f} s, {after[0] - before[0]} CPU ticks "
        f"({os.sysconf('SC_CLK_TCK')} Hz), voluntary switches {after[1] - before[1]}, "
        f"involuntary {after[2] - before[2]}, RSS {after[3]}, PSS {after[4]}",
        flush=True,
    )


def read_until(stream, needle):
    def timeout(*_):
        raise TimeoutError(f"no {needle} within 5 s")

    previous = signal.signal(signal.SIGALRM, timeout)
    signal.alarm(5)
    try:
        for line in stream:
            if needle in line:
                return line
        raise RuntimeError(f"manager stopped before {needle}")
    finally:
        signal.alarm(0)
        signal.signal(signal.SIGALRM, previous)


def report(label, samples, unit):
    samples.sort()
    p95 = samples[math.ceil(len(samples) * 0.95) - 1]
    print(
        f"{label}, n={len(samples)}, median {statistics.median(samples):.3f} {unit}, "
        f"p95 {p95:.3f} {unit}, max {samples[-1]:.3f} {unit}"
    )


def focus_samples(wm, env, mode):
    if mode == "timing":
        read_until(wm.stderr, "timing ready focus=Some(WindowId(3))")
    else:
        read_until(wm.stderr, "windows=3")
        read_until(wm.stderr, "render finished")
    launch, manage, render = [], [], []
    for key, target in [("h", 2), ("h", 1), ("l", 2), ("l", 3)] * 25:
        start = time.perf_counter_ns()
        sender = subprocess.Popen(["wtype", "-M", "logo", "-k", key], env=env)
        try:
            focus = f"focus=Some(WindowId({target}))"
            if mode == "timing":
                line = read_until(wm.stderr, "key timing")
                if focus not in line:
                    raise RuntimeError(f"expected {focus}, got {line.strip()}")
                times = dict(field.split("=") for field in line.split()[-2:])
                managed = int(times["manage_ns"])
                rendered = int(times["render_ns"])
                if not 0 <= managed <= rendered:
                    raise RuntimeError(f"invalid timing order in {line.strip()}")
                manage.append(managed / 1000)
                render.append(rendered / 1000)
            else:
                read_until(wm.stderr, "action Navigate")
                read_until(wm.stderr, focus)
                read_until(wm.stderr, "render finished")
                launch.append((time.perf_counter_ns() - start) / 1e6)
            if sender.wait(timeout=3) != 0:
                raise RuntimeError("key injection failed")
        finally:
            if sender.poll() is None:
                sender.kill()
                sender.wait()
    if mode == "timing":
        report("bound key dispatch to manage_finish", manage, "us")
        report("bound key dispatch to render_finish", render, "us")
    else:
        report("wtype launch to render trace", launch, "ms")


def measure(env, _root):
    processes = []
    try:
        starts = []
        for _ in range(10):
            start = time.perf_counter_ns()
            wm = subprocess.Popen(
                [WADI], env=dict(env, WADI_TRACE="1"), stderr=subprocess.PIPE, text=True
            )
            processes.append(wm)
            read_until(wm.stderr, "manage windows=0 outputs=2 seats=1")
            read_until(wm.stderr, "render finished")
            starts.append((time.perf_counter_ns() - start) / 1e6)
            wm.terminate()
            if wm.wait(timeout=3) != 0:
                raise RuntimeError("manager handoff failed")
        print(
            f"startup to first managed render, median of 10: {statistics.median(starts):.3f} ms"
        )
        wm = subprocess.Popen([WADI], env=env)
        processes.append(wm)
        idle(wm, "empty")
        for _ in range(3):
            child = subprocess.Popen(["foot", "-d", "error", "sleep", "60"], env=env)
            processes.append(child)
        idle(wm, "three terminals")
        if any(p.poll() is not None for p in processes[-3:]):
            raise RuntimeError("a terminal exited early")
        wm.terminate()
        if wm.wait(timeout=3) != 0:
            raise RuntimeError("manager did not stop")
        for mode in ("1", "timing"):
            wm = subprocess.Popen(
                [WADI],
                env=dict(env, WADI_TRACE=mode),
                stderr=subprocess.PIPE,
                text=True,
            )
            processes.append(wm)
            focus_samples(wm, env, mode)
            wm.terminate()
            if wm.wait(timeout=3) != 0:
                raise RuntimeError("manager did not stop")
    finally:
        for p in reversed(processes):
            if p.poll() is None:
                p.terminate()
                try:
                    p.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    p.kill()
                    p.wait()
            if p.stderr is not None:
                p.stderr.close()


def measure_held_key(env, root):
    s = Session(env, root)
    try:
        s.config.write_text("""
            local w = require("wadi")
            w.keyboard {repeat_rate=25, repeat_delay=150}
            w.animation {enabled=true, duration=180}
            w.layout {center_focused_column=true}
        """)
        s.start_clients()
        keyboard = Keyboard(s)
        start = keyboard.press("hold-left")
        s.expect("focus=Some(WindowId(1))", start)
        s.expect("motion settled", start)
        idle(s.wm, "left edge with Super+H held")
        trace = s.path.read_text()[start:]
        print(
            f"{trace.count('motion frame')} motion samples, "
            f"{trace.count('action Navigate')} navigation actions including the edge"
        )
        keyboard.press("release")
        keyboard.close()
        for remaining in [2, 1, 0]:
            s.expect(f"windows={remaining}", s.key("q"))
        s.wm.terminate()
        if s.wm.wait(timeout=3) != 0:
            raise RuntimeError("manager did not stop")
    finally:
        s.cleanup()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--held-key",
        action="store_true",
        help="measure idle at the strip's edge with Super+H held",
    )
    private_session(measure_held_key if parser.parse_args().held_key else measure)
