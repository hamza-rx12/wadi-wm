"""Summarize each complete sustained.py window without mixing renderer selections."""
import argparse
from collections import defaultdict, namedtuple
import csv
import json
import math
from pathlib import Path
from statistics import median
import sys


Window = namedtuple("Window", "mode forced ordinary index phase inputs cpu swaps missed "
                    "p50 p95 pss fds idle_ticks idle_swaps idle_wakes idle_redraws wakes redraws")


COMMON = {"updates", "focus", "resize", "scroll", "drag", "churn"}


def validate(rows, idle):
    phases = COMMON | {"empty", "static"}
    if idle["ordinary"]:
        phases = {"empty", "updates"}
    elif idle["mode"] != "river":
        phases |= {"outputs", "interrupt"}
    keys = {(r["phase"], r["capture"]) for r in rows}
    if len(rows) != 2 * len(phases) or keys != {(p, c) for p in phases for c in (True, False)}:
        raise ValueError("missing or duplicate phases")
    counts = {r["phase"]: r["count"] for r in rows if not r["capture"]}
    for r in rows:
        if r["capture"] and (r["count"] != counts[r["phase"]] or r["missed"] < 0
                             or len(r["observed_ms"]) + r["missed"] != r["count"]):
            raise ValueError("unmatched observations in " + r["phase"])
        if any(r.get(k) != idle.get(k) for k in ("mode", "forced", "round", "renderer",
                                                  "actual_parent")) or r.get("ordinary", False) != idle["ordinary"]:
            raise ValueError("mixed windows")


def window(rows, idle):
    for name, selected in (("common", COMMON), ("outputs", {"outputs"}),
                           ("interrupt", {"interrupt"})):
        active = [r for r in rows if r["phase"] in selected]
        if not active:
            continue
        plain = [r for r in active if not r["capture"]]
        observed = [r for r in active if r["capture"]]
        samples = sorted(v for r in observed for v in r["observed_ms"])
        inputs = sum(r["count"] for r in plain)
        cpu = sum(sum(r["cpu_ms"]) for r in plain)
        wakes, redraws, swaps = ("", "", "")
        if plain[0]["counters"]:
            wakes, redraws, swaps = (sum(r["counters"][i] for r in plain) for i in (0, 2, 3))
        missed = sum(r["missed"] for r in observed)
        yield Window(
            idle["mode"], idle["forced"], idle["ordinary"], idle["round"], name,
            inputs, round(cpu / inputs, 2), swaps, missed,
            round(median(samples), 1) if samples else "",
            round(samples[math.ceil(.95 * len(samples))-1], 1) if samples else "",
            round(idle["pss"], 1), "+".join(map(str, idle["fds"])),
            idle["idle_ticks"], idle["swaps"], idle.get("idle_wakes"), idle.get("idle_redraws"),
            wakes, redraws,
        )


def read_windows(lines):
    rows = []
    for line in lines:
        record = json.loads(line)
        if record["phase"] == "settled":
            validate(rows, record)
            yield rows, record
            rows = []
        else:
            rows.append(record)
    if rows:
        raise ValueError("incomplete final window")


def report(lines):
    for rows, idle in read_windows(lines):
        yield from window(rows, idle)


def observations(lines):
    """Pool screenshot samples within one file, keeping renderer and phase separate."""
    groups = defaultdict(list)
    misses = defaultdict(int)
    for rows, idle in read_windows(lines):
        for row in rows:
            if not row["capture"] or row["phase"] not in ("focus", "scroll", "resize"):
                continue
            key = (idle["mode"], idle["forced"], idle["actual_parent"],
                   idle["renderer"].get("GL Renderer", ""), row["phase"])
            groups[key].extend(row["observed_ms"])
            misses[key] += row["missed"]
    for key, samples in groups.items():
        samples.sort()
        # Preserve all-missed phases without manufacturing a zero latency.
        times = ("", "", "")
        if samples:
            times = (round(median(samples), 1),
                     round(samples[math.ceil(.95 * len(samples))-1], 1),
                     round(samples[math.ceil(.99 * len(samples))-1], 1))
        yield (*key, len(samples), misses[key], *times)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--observations", action="store_true",
                        help="summarize focus, scroll and resize screenshot timings per file")
    parser.add_argument("files", nargs="+", type=Path)
    args = parser.parse_args()
    writer = csv.writer(sys.stdout, lineterminator="\n")
    if args.observations:
        writer.writerow("mode forced parent renderer phase samples missed "
                        "screen_p50_ms screen_p95_ms screen_p99_ms".split())
    else:
        writer.writerow("mode forced ordinary round phases inputs cpu_ms/input swaps missed "
                        "p50_ms p95_ms settled_mib fds idle_ticks idle_swaps "
                        "idle_wakes idle_redraws wakes redraws".split())
    for path in args.files:
        with path.open() as lines:
            writer.writerows(observations(lines) if args.observations else report(lines))
