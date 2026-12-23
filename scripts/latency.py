"""Summarize ordered S13 fixture actions, without inferring physical presentation."""
import csv
from collections import defaultdict
from math import ceil
from statistics import median
import sys

from frames import sessions


def actions(events):
    """S13 alternates focus and scroll, then resizes between two fixed endpoints."""
    group = None
    navigation = 0
    resizing = False
    for event in events:
        _, kind, fields = event
        label = None
        if kind == "input":
            op, code, value = map(int, fields)
            if op == 0 and code in (35, 38) and value:
                label = "scroll" if navigation % 2 else "focus"
                navigation += 1
            elif op == 3 and code == 273:
                resizing = bool(value)
                if group:
                    yield group
                    group = None
            elif op == 2 and resizing:
                label = "resize"
        if label:
            if group:
                yield group
            group = label, []
        if group:
            group[1].append(event)
    if group:
        yield group


def stages(events):
    start = events[0][0]
    first = {}
    configured = {}
    acked = set()
    for stamp, kind, args in events:
        elapsed = (stamp - start) / 1000
        if kind == "configure":
            configured[args[1]] = args[0]
            first.setdefault("configure", elapsed)
        elif kind == "ack" and args[0] in configured:
            acked.add(configured[args[0]])
            first.setdefault("ack", elapsed)
        elif kind == "commit" and args[0] in acked and args[1] == "true":
            first.setdefault("client", elapsed)
        elif kind == "swap" and "client" in first:
            first.setdefault("client_swap", elapsed)
        if kind == "opportunity" and "swap" in first:
            first.setdefault("next_opportunity", elapsed)
        if kind in ("decision", "geometry", "opportunity", "redraw", "submit", "swap"):
            first.setdefault(kind, elapsed)
    if "swap" in first:
        for name, left, right in (("wait", "decision", "redraw"),
                                  ("draw", "redraw", "submit"), ("egl", "submit", "swap")):
            if left in first and right in first:
                first[name] = first[right] - first[left]
    return first


def main(paths):
    writer = csv.writer(sys.stdout, lineterminator="\n")
    writer.writerow(("run", "mode", "action", "stage", "n", "min", "median", "p95", "p99", "max"))
    for index, path in enumerate(paths):
        for mode, events in sessions(path):
            groups = defaultdict(list)
            for action, batch in actions(events):
                for stage, value in stages(batch).items():
                    groups[action, stage].append(value)
            for (action, stage), values in sorted(groups.items()):
                values.sort()
                n = len(values)
                writer.writerow([index, mode, action, stage, n,
                                 *(round(v, 3) for v in (values[0], median(values),
                                     values[ceil(.95*n)-1], values[ceil(.99*n)-1], values[-1]))])


if __name__ == "__main__":
    main(sys.argv[1:])
