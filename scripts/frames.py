"""Read the private compare-nested trace. Times are host-relative microseconds."""
from collections import Counter
from pathlib import Path
import sys


def sessions(path):
    mode = None
    events = []
    for line in Path(path).read_text().splitlines():
        if line.startswith("trace "):
            if mode:
                yield mode, events
            mode = line.split()[1]
            events = []
        elif line.startswith("frame "):
            _, stamp, kind, *fields = line.split()
            events.append((int(stamp), kind, fields))
    if mode:
        yield mode, events


def reasons(events):
    counts = Counter()
    pending = set()
    for _, kind, fields in events:
        counts[kind] += 1
        if kind == "commit" and fields[0] != "0" and fields[1] == "true" and int(fields[2]):
            pending.discard("state")
            pending.add("buffer")
        elif kind == "commit" and fields[0] != "0" and "buffer" not in pending:
            pending.add("state")
        elif kind in ("geometry", "focus", "motion", "outputs", "lock", "lock-state"):
            pending.add(kind)
        elif kind == "opportunity" and fields == ["true"]:
            pending.add("exposure")
        elif kind == "swap":
            counts["swap-" + ("+".join(sorted(pending)) or "unclassified")] += 1
            pending.clear()
    return counts


if __name__ == "__main__":
    for path in sys.argv[1:]:
        for mode, events in sessions(path):
            print(path, mode, dict(reasons(events)))
