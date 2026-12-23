"""Replay P12's five output changes. Keep trace I/O outside measured runs."""
import json
import sys
import time

from isolation import identity
from nested import COLORS, packet, query, until, widths
from perf_stack import private_stack
from workloads import measure, row, span, terminal


def trial(mode, software):
    with private_stack(mode, probe=True, software=software, parent_renderer="gles2") as lab:
        parent, child = identity(lab.root, mode, "gles2")
        host = lab.host
        terminal(lab, COLORS[0])
        until(lambda: widths(lab.outer)[0] > 560)

        def change(i):
            packet(host, 7, 1 - i % 2)

        def matches(data, i):
            width = span(data, COLORS[0])[1]
            return width > 500 if i % 2 else 250 < width < 340

        def restore():
            change(1)
            until(lambda: matches(row(lab), 1))

        change(0)
        until(lambda: matches(row(lab), 0))
        restore()
        print(json.dumps(dict(parent=parent, renderer=child, mode=mode, forced=software)))
        for index in range(3):
            for capture in (bool(index % 2), not bool(index % 2)):
                measure(lab, "outputs", capture, change, matches, 5, .22)
                restore()

        time.sleep(.25)
        packet(host, 9, 1)
        for i in range(5):
            change(i)
            time.sleep(.22)
            until(lambda: matches(row(lab), i))
        packet(host, 9, 0)
        query(lab.root, host, 6, "metrics")
        print("trace", mode, "software" if software else "auto", file=sys.stderr)
        for line in (lab.root / "renderer").read_text().splitlines():
            if line.startswith("frame "):
                print(line, file=sys.stderr)
        restore()


if __name__ == "__main__":
    for selection in (False, True):
        for backend in ("ipc", "embedded"):
            trial(backend, selection)
