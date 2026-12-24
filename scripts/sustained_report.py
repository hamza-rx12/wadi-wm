"""Summarize each complete sustained.py window without mixing renderer selections."""
from collections import namedtuple
import csv
import json
import math
from pathlib import Path
from statistics import median
import sys


Window = namedtuple("Window", "mode forced ordinary index phase inputs cpu swaps missed "
                    "p50 p95 pss fds idle_ticks idle_swaps")


def window(rows, idle):
    common = {"updates", "focus", "resize", "scroll", "drag", "churn"}
    phases = common | {"empty", "static"}
    if idle["ordinary"]:
        phases = {"empty", "updates"}
    elif idle["mode"] != "river":
        phases |= {"outputs", "interrupt"}
    keys = {(r["phase"], r["capture"]) for r in rows}
    if len(rows) != 2 * len(phases) or keys != {(p, c) for p in phases for c in (True, False)}:
        raise ValueError("missing or duplicate phases")
    for r in rows:
        if any(r.get(k) != idle.get(k) for k in ("mode", "forced", "round", "renderer",
                                                  "actual_parent")) or r.get("ordinary", False) != idle["ordinary"]:
            raise ValueError("mixed windows")
    for name, selected in (("common", common), ("outputs", {"outputs"}),
                           ("interrupt", {"interrupt"})):
        active = [r for r in rows if r["phase"] in selected]
        if not active:
            continue
        plain = [r for r in active if not r["capture"]]
        observed = [r for r in active if r["capture"]]
        samples = sorted(v for r in observed for v in r["observed_ms"])
        inputs = sum(r["count"] for r in plain)
        cpu = sum(sum(r["cpu_ms"]) for r in plain)
        swaps = sum(r["counters"][3] for r in plain) if plain[0]["counters"] else ""
        missed = sum(r["missed"] for r in observed)
        if len(samples) + missed != inputs:
            raise ValueError("unmatched observations")
        yield Window(
            idle["mode"], idle["forced"], idle["ordinary"], idle["round"], name,
            inputs, round(cpu / inputs, 2), swaps, missed,
            round(median(samples), 1) if samples else "",
            round(samples[math.ceil(.95 * len(samples))-1], 1) if samples else "",
            round(idle["pss"], 1), "+".join(map(str, idle["fds"])),
            idle["idle_ticks"], idle["swaps"],
        )


def report(lines):
    rows = []
    for line in lines:
        record = json.loads(line)
        if record["phase"] == "settled":
            yield from window(rows, record)
            rows.clear()
        else:
            rows.append(record)
    if rows:
        raise ValueError("incomplete final window")


if __name__ == "__main__":
    writer = csv.writer(sys.stdout, lineterminator="\n")
    writer.writerow("mode forced ordinary round phases inputs cpu_ms/input swaps missed "
                    "p50_ms p95_ms settled_mib fds idle_ticks idle_swaps".split())
    for path in sys.argv[1:]:
        with Path(path).open() as lines:
            writer.writerows(report(lines))
