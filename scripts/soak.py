"""Rotate P12 windows over long-lived private stacks. Use a separate ordinary binary."""
import argparse
from contextlib import ExitStack
from itertools import product
import json
from pathlib import Path
import signal
import sys
import time

from nested import query, workers
from perf_stack import cpu_ticks
from sustained import persistent, window


def record(event, **fields):
    print(json.dumps(dict(event=event, **fields)), file=sys.stderr, flush=True)


def stop(signum, frame):
    raise TimeoutError(f"soak interrupted by signal {signum}")


def exercise(lab, index, start):
    previous = getattr(lab, "idle", None)
    gap = {}
    if previous:
        stamp, ticks = previous
        gap = dict(idle_seconds=time.monotonic() - stamp, idle_ticks=cpu_ticks(lab.pids) - ticks)
    record("start", name=lab.name, index=index, elapsed=time.monotonic() - start, **gap)
    signal.alarm(150)
    try:
        window(lab, index)
        if workers(lab.host) != lab.pids[2:]:
            raise RuntimeError("unexpected worker replacement")
        resources = None if lab.ordinary else query(lab.root, lab.host, 12, "resources")
        if resources and any(resources[:5]):
            raise RuntimeError(f"retained client resources {resources}")
        lab.idle = (time.monotonic(), cpu_ticks(lab.pids))
        record("settled", name=lab.name, index=index, elapsed=time.monotonic() - start,
               resources=resources, pids=lab.pids)
    except BaseException:
        for path in ("renderer", "parent", "host", "lock"):
            log = lab.root / path
            if log.exists():
                record("diagnostic", name=lab.name, path=path, tail=log.read_text(errors="replace")[-1500:])
        raise
    finally:
        signal.alarm(0)


def soak(ordinary, seconds):
    fixture = Path("target/release/wadi-nested")
    if fixture.read_bytes() == ordinary.read_bytes():
        raise ValueError("build separate ordinary and fixture releases")
    signal.signal(signal.SIGALRM, stop)
    signal.signal(signal.SIGTERM, stop)
    with ExitStack() as stack:
        labs = []
        for plain, software, mode in product((False, True), (False, True), ("ipc", "embedded")):
            lab = stack.enter_context(persistent(mode, software, plain,
                                                binary=ordinary if plain else fixture))
            lab.name = "-".join(("ordinary" if plain else "fixture", mode,
                                 "software" if software else "auto"))
            labs.append(lab)
        start = time.monotonic()
        index = 0
        while time.monotonic() - start < seconds:
            for lab in labs:
                exercise(lab, index, start)
            index += 1
        elapsed = time.monotonic() - start
        record("finished", rounds=index, seconds=elapsed)
    for lab in labs:
        if lab.root.exists() or any(Path(f"/proc/{pid}").exists() for pid in lab.pids):
            raise RuntimeError(f"incomplete teardown for {lab.name}")
    record("teardown", stacks=len(labs))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("ordinary", type=Path)
    parser.add_argument("--seconds", type=int, default=7200, help="finish the current round after this time")
    args = parser.parse_args()
    if args.seconds <= 0:
        parser.error("duration must be positive")
    soak(args.ordinary.resolve(strict=True), args.seconds)
