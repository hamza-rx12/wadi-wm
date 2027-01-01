#!/usr/bin/env python3
"""Run every check of the compositor at once, as far as the computer allows.

Each job has its own container or virtual machine, so none can disturb the
state of another. A job that fails runs a second time alone. That only tells a
busy computer from a broken test: the result stays a failure.
"""
import argparse
import os
import re
import subprocess
import sys
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
MODES = ("ipc", "embedded")
# The slowest first, so that none of them is left alone at the end.
GUESTS = ("seat", "sleep", "away", "mouse", "power", "touchpad", "login", "lock", "tty", "buffers",
          "lid", "scale", "resume", "outputs", "input", "loss", "bars")
BUILDS = (("--examples",), ("--features", "direct", "--example", "test-dmabuf"),
          ("--features", "direct-input,nested-fixture,panel", "--bins"))
PODMAN = ["podman", "run", "--rm", "--network=none", "--cap-drop=ALL", "--security-opt=no-new-privileges",
          "--read-only", "--tmpfs", "/tmp:rw,nosuid,nodev"]


def profiles():
    text = (REPO / "scripts/nested-suite.sh").read_text()
    return re.search(r"^for profile in (.*); do$", text, re.M)[1].split()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("logs", type=Path, help="a new folder, outside the checkout")
    parser.add_argument("--base", type=Path, help="the virtual machine image. Without it, those jobs are left out")
    parser.add_argument("--gpu", help="a render node, to run the virtual machines with 3D as well")
    parser.add_argument("--desktops", type=int, default=8, help="nested sessions at once")
    parser.add_argument("--guests", type=int, default=8, help="virtual machines at once")
    parser.add_argument("--only", help="a pattern for the names of the jobs")
    args = parser.parse_args()
    logs = args.logs.resolve()
    if logs.is_relative_to(REPO):
        parser.error("keep logs outside the checkout")
    logs.mkdir(parents=True)
    start = time.monotonic()
    for build in BUILDS:
        # The containers run the programs as another user.
        subprocess.run(["cargo", "build", "--release", "--locked", "--quiet", *build], cwd=REPO, check=True,
                       umask=0o022)
    print(f"built in {time.monotonic() - start:.0f} s", flush=True)

    mounts = [part for name in ("scripts", "examples", "share", "target/release")
              for part in ("-v", f"{REPO / name}:/wadi/{name}:ro")]
    cargo, desktops, guests = [], [], []
    # Without the files of an installed Wadi, as on a clean computer.
    test = ["env", "XDG_DATA_DIRS=/nonexistent", "cargo", "test", "--locked"]
    cargo.append(("unit-default", [*test, "--workspace"], 400))
    cargo.append(("unit-compositor", [*test, "--workspace", "--features", "direct-input,nested-fixture"], 400))
    cargo.append(("unit-helper", [*test, "--features", "helper", "--test", "helper"], 400))
    cargo.append(("unit-panel", [*test, "--features", "panel", "--bin", "wadi-panel"], 400))
    # A limit is only for what hangs. At 2 GHz and under load, one session took 71 s.
    desktops.append(("river", [*PODMAN, "--timeout=400", *mounts, "wadi-river:check"], 420))
    # A browser is too large for the image of the others, so it has its own.
    desktops += [(f"{profile}-{mode}", [*PODMAN, "--timeout=190", *mounts,
                                       f"wadi-{'chromium' if profile == 'chromium' else 'nested'}:check",
                                       "timeout", "-k", "5", "180", "python3", "-B", "scripts/nested.py",
                                       "--mode", mode, f"--{profile}"], 210)
                 for profile in (*profiles(), "chromium") for mode in MODES]
    if args.base:
        lab = ["python3", "-B", "scripts/lab/run.py"]
        for name in (*GUESTS, "direct"):
            for kind, extra in (("cpu", ["--renderer", "pixman"]), ("gpu", ["--gpu", args.gpu])):
                if name == "direct":
                    extra = []
                if kind == "gpu" and (not args.gpu or name == "direct"):
                    continue
                job = f"vm-{name}-{kind}"
                # The seat check takes up to 160 s at 2 GHz.
                guests.append((job, [*lab, f"--{name}", *extra, str(args.base), str(logs / f"{job}.d")], 400))

    timings, lock = {}, threading.Lock()

    def run(job, suffix=""):
        name, command, limit = job
        if suffix and (logs / f"{name}.d").exists():
            # The second run needs the place, and the first one shows what failed.
            (logs / f"{name}.d").rename(logs / f"{name}-failed.d")
        begin = time.monotonic()
        with (logs / f"{name}{suffix}.txt").open("wb") as log, subprocess.Popen(
                command, cwd=REPO, stdin=subprocess.DEVNULL, stdout=log, stderr=log) as process:
            try:
                code = process.wait(limit)
            except subprocess.TimeoutExpired:
                code = "timeout"
                # Killed at once, it would leave its virtual machine running.
                # A container has a limit of its own.
                process.terminate()
                try:
                    process.wait(15)
                except subprocess.TimeoutExpired:
                    process.kill()
        with lock:
            timings[name + suffix] = time.monotonic() - begin
            if code != 0:
                print(f"FAILED {name}{suffix}: {code}", flush=True)
        return code == 0

    pools = []
    for jobs, width in ((cargo, 1), (desktops, args.desktops), (guests, args.guests)):
        jobs = [job for job in jobs if not args.only or re.search(args.only, job[0])]
        pool = ThreadPoolExecutor(width)
        pools.append((pool, [(job, pool.submit(run, job)) for job in jobs]))
    results = [(job, future.result()) for pool, jobs in pools for job, future in jobs]
    failed = [job for job, passed in results if not passed]
    for job in failed:
        print(f"{job[0]} alone: {'passed' if run(job, '-alone') else 'failed again'}", flush=True)
    slowest = sorted(timings.items(), key=lambda item: -item[1])[:8]
    print("slowest: " + ", ".join(f"{name} {seconds:.0f} s" for name, seconds in slowest))
    print(f"{len(results) - len(failed)} of {len(results)} passed in {time.monotonic() - start:.0f} s, "
          f"{sum(timings.values()):.0f} s one after another")
    return bool(failed) or not results


if __name__ == "__main__":
    os.umask(0o077)
    sys.exit(main())
