"""Profile only the children of a private workload, with opt-in Linux perf."""
import argparse
from collections import Counter
import json
from pathlib import Path
import re
import signal
import subprocess
import tempfile
import time

from nested import query
from perf_stack import private_stack
from workloads import desktop, motion


def threads(pid):
    result = {}
    for task in Path(f"/proc/{pid}/task").iterdir():
        try:
            name = (task / "comm").read_text().strip()
            runtime, waiting, _ = map(int, (task / "schedstat").read_text().split())
            result[int(task.name)] = (name, runtime, waiting)
        except FileNotFoundError:
            continue  # a helper exited between directory enumeration and sampling
    return result


def mappings(pid):
    """Partition PSS once per process. Do not sum per-thread address spaces."""
    totals = Counter()
    try:
        with Path(f"/proc/{pid}/smaps").open() as maps:
            for line in maps:
                if re.match(r"^[0-9a-f]+-", line):
                    fields = line.split(maxsplit=5)
                    kind = Path(fields[5].strip()).name if len(fields) > 5 else "anonymous"
                elif line.startswith("Pss:"):
                    totals[kind] += int(line.split()[1])
    except PermissionError:
        return None
    return dict(totals.most_common(6))


class Observer:
    def __init__(self, lab, policy, sample):
        self.lab = lab
        self.policy = policy
        self.clients = []
        self.recording = None
        if sample:
            pids = lab.pids if lab.mode == "river" else lab.pids[1:]
            path = lab.root / "profile.data"
            self.recording = subprocess.Popen([
                "perf", "record", "-q", "--user-callchains", "-F", "199",
                "-e", "cycles:u", "--call-graph", "dwarf,4096", "--clockid", "mono",
                "-o", path, "-p", ",".join(map(str, pids))])
            lab.stack.callback(self.stop)
            time.sleep(.25)
            if self.recording.poll() is not None:
                raise RuntimeError("perf attach failed, retry without --perf")

    def stop(self):
        if self.recording.poll() is None:
            self.recording.send_signal(signal.SIGINT)
        if self.recording.wait(timeout=10) not in (0, -signal.SIGINT):
            raise RuntimeError("perf recording failed")
        report(self.lab.root / "profile.data")

    def timing(self):
        if self.lab.mode == "river":
            return ()
        return query(self.lab.root, self.lab.host, 8, "timing")

    def begin(self):
        self.wall = self.timing()
        self.before = {pid: threads(pid) for pid in self.lab.pids + self.clients}

    def end(self, start):
        cpu, waiting = Counter(), Counter()
        for pid, before in self.before.items():
            for tid, (name, run, wait) in threads(pid).items():
                if tid not in before:
                    continue
                key = "foot" if pid in self.clients else (
                    f"p{self.lab.pids.index(pid)}:" + ("main" if tid == pid else name))
                cpu[key] += (run - before[tid][1]) / 1e6
                waiting[key] += (wait - before[tid][2]) / 1e6
        elapsed = [(b-a)/1e6 for a, b in zip(self.wall, self.timing())]
        return dict(start=start, pids=self.lab.pids, policy=self.policy, threads=cpu, run_queue=waiting,
                    wall=elapsed, mappings_kib=[mappings(pid) for pid in self.lab.pids],
                    profiled=self.recording is not None)


def report(path):
    """Emit user-mode samples separately, keyed by CLOCK_MONOTONIC."""
    with subprocess.Popen(["perf", "script", "--no-inline", "-i", path, "-F",
                           "comm,pid,tid,time,ip,sym,dso"], stdout=subprocess.PIPE,
                          text=True, errors="replace") as proc:
        for line in proc.stdout:
            match = re.search(r"(\d+)/(\d+)\s+([0-9.]+):", line)
            if not match:
                continue
            frames = []
            for entry in proc.stdout:
                if not entry.strip():
                    break
                parts = entry.split(maxsplit=1)
                if len(parts) == 2:
                    frames.append(parts[1].strip())
            print(json.dumps(dict(sample=float(match[3]), pid=int(match[1]),
                                  tid=int(match[2]), frames=frames)))
        if proc.wait():
            raise RuntimeError("perf script failed")


def trial(mode, policy, sample):
    with tempfile.TemporaryDirectory(prefix="wadi-profile-", dir="/tmp") as tmp:
        flags = []
        if policy != "scrolling":
            import shutil
            config = Path(tmp) / "init.lua"
            shutil.copytree("share/wadi/plugins", config.parent / "plugins")
            config.write_text(Path(f"examples/{policy}.lua").read_text()
                              + '\nwadi.animation{enabled=true,duration=180,easing="linear"}\n')
            flags = ["--config", str(config)]
        with private_stack(mode, *flags) as lab:
            lab.order = (False,)
            lab.observer = Observer(lab, policy, sample)
            (desktop if policy == "scrolling" else motion)(lab, 1)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--perf", action="store_true")
    parser.add_argument("--modes", nargs="+", choices=["river", "embedded", "ipc"],
                        default=["river", "embedded", "ipc"])
    args = parser.parse_args()
    for mode in args.modes:
        trial(mode, "scrolling", args.perf)
        if mode != "river":
            for profile in ("floating-rust", "floating"):
                trial(mode, profile, args.perf)
