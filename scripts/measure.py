#!/usr/bin/env python3
"""Linux process counters, startup and virtual key round trips on private River."""

import os
import signal
import statistics
import subprocess
import time
from pathlib import Path

from headless import WADI, private_session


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
                return
        raise RuntimeError(f"manager stopped before {needle}")
    finally:
        signal.alarm(0)
        signal.signal(signal.SIGALRM, previous)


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
            read_until(wm.stderr, "render finished")
            starts.append((time.perf_counter_ns() - start) / 1e6)
            wm.terminate()
            if wm.wait(timeout=3) != 0:
                raise RuntimeError("manager handoff failed")
        print(
            f"startup to first render trace, median of 10: {statistics.median(starts):.3f} ms"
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
        wm = subprocess.Popen(
            [WADI], env=dict(env, WADI_TRACE="1"), stderr=subprocess.PIPE, text=True
        )
        processes.append(wm)
        read_until(wm.stderr, "windows=3")
        read_until(wm.stderr, "render finished")
        samples = []
        for key, target in [("h", 2), ("h", 1), ("l", 2), ("l", 3)] * 25:
            start = time.perf_counter_ns()
            sender = subprocess.Popen(["wtype", "-M", "logo", "-k", key], env=env)
            read_until(wm.stderr, "action Navigate")
            read_until(wm.stderr, f"focus=Some(WindowId({target}))")
            read_until(wm.stderr, "render finished")
            samples.append((time.perf_counter_ns() - start) / 1e6)
            if sender.wait(timeout=3) != 0:
                raise RuntimeError("key injection failed")
        samples.sort()
        print(
            f"wtype launch to render trace, n=100, median {statistics.median(samples):.3f} ms, "
            f"p95 {samples[94]:.3f} ms, max {samples[-1]:.3f} ms"
        )
    finally:
        for p in reversed(processes):
            if p.poll() is None:
                p.terminate()
                try:
                    p.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    p.kill()
                    p.wait()


if __name__ == "__main__":
    private_session(measure)
