"""Validate the soak timeline and print per-stack trends from P12 windows."""
from collections import defaultdict
import json
from pathlib import Path
from statistics import median
import sys

from sustained_report import report


def timeline(lines):
    events = [json.loads(line) for line in lines if line.startswith('{"event":')]
    if [e["event"] for e in events[-2:]] != ["finished", "teardown"]:
        raise ValueError("missing finish or teardown")
    finish, teardown = events[-2:]
    count = finish["rounds"]
    pairs = events[:-2]
    if count < 1 or teardown["stacks"] != 8 or len(pairs) != 16 * count:
        raise ValueError("incomplete soak")
    sessions = defaultdict(list)
    for start, end in zip(pairs[::2], pairs[1::2]):
        name = start["name"]
        if (start["event"] != "start" or end["event"] != "settled"
                or name != end["name"] or start["index"] != end["index"]
                or start["index"] != len(sessions[name])):
            raise ValueError("unmatched window")
        sessions[name].append((start, end))
    if len(sessions) != 8 or any(len(items) != count for items in sessions.values()):
        raise ValueError("missing stack")
    return finish, sessions


def summarize(lines, log):
    finish, sessions = timeline(log)
    groups = defaultdict(list)
    for row in report(lines):
        name = "-".join(("ordinary" if row.ordinary else "fixture", row.mode,
                         "software" if row.forced else "auto"))
        if name not in sessions or row.index != len(groups[name, row.phase]):
            raise ValueError("unexpected result order")
        groups[name, row.phase].append(row)
    print(finish)
    for name, items in sessions.items():
        rows = groups[name, "common"]
        if len(rows) != len(items):
            raise ValueError("missing results")
        pss = [r.pss for r in rows]
        print(name, "MiB first/middle/last/max", pss[0], pss[len(pss)//2], pss[-1], max(pss),
              "fds", sorted({r.fds for r in rows}), "settled ticks", sum(r.idle_ticks for r in rows),
              "gap ticks", sum(s.get("idle_ticks", 0) for s, _ in items),
              "gap seconds", round(sum(s.get("idle_seconds", 0) for s, _ in items)))
        for phase in ("common", "outputs", "interrupt"):
            rows = groups.get((name, phase))
            if rows:
                print(" ", phase, "inputs", sum(r.inputs for r in rows), "missed", sum(r.missed for r in rows),
                      "cpu/swaps/p50/p95 min,median,max", *[spread(rows, i) for i in ("cpu", "swaps", "p50", "p95")])


def spread(rows, column):
    values = [getattr(r, column) for r in rows if getattr(r, column) != ""]
    return (min(values), round(median(values), 2), max(values)) if values else "-"


if __name__ == "__main__":
    with Path(sys.argv[1]).open() as results, Path(sys.argv[2]).open() as log:
        summarize(results, log)
