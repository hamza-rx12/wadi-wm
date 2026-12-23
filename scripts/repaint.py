"""Compare the previous bounding box with incremental borders in the same private host."""
import argparse
import json
from statistics import median
import time

from isolation import Components
from nested import COLORS, check_repaint, chord, packet, query, run, until, widths
from perf_stack import private_stack
from workloads import row, span, terminal, wait_until


def report(lines):
    start = None
    delays = []
    painted = submitted = full = borders = swaps = 0
    for line in lines:
        if not line.startswith("frame "):
            continue
        _, stamp, kind, *args = line.split()
        if kind == "input" and args in (["0", "35", "1"], ["0", "38", "1"]):
            if start is not None:
                raise RuntimeError("superseded focus")
            start = int(stamp)
        elif kind == "area":
            changed, repaint, size = map(int, args)
            submitted += changed
            painted += repaint
            full += repaint == size
        elif kind == "borders":
            borders += 1
            submitted += int(args[0])
            painted += int(args[0])
        elif kind == "swap":
            swaps += 1
            if start is not None:
                delays.append((int(stamp) - start) / 1000)
                start = None
    if len(delays) != 10:
        raise RuntimeError("incomplete trace")
    return dict(swaps=swaps, borders=borders, full=full, painted=painted,
                submitted=submitted, first_ms=median(delays))


def trial(mode, gpu, exact):
    parent = "gles2" if gpu else "pixman"
    with private_stack(mode, probe=True, software=not gpu, parent_renderer=parent) as lab:
        observer = Components(lab, parent, not gpu, 0)
        for i, color in enumerate(COLORS[:2]):
            if exact:
                lab.stack.enter_context(run(lab.inner, "foot", "-d", "error",
                    "-o", "resize-by-cells=no", "-o", "csd.preferred=none",
                    "-o", f"colors-dark.background={color}", "sleep", "60"))
            else:
                terminal(lab, color)
            until(lambda: widths(lab.outer)[i] > 560)
        time.sleep(.3)
        log = lab.root / "renderer"
        for index in range(3):
            for boxes in (index % 2 == 0, index % 2 != 0):
                packet(lab.host, 11, boxes)
                offset = log.stat().st_size
                packet(lab.host, 9, 1)
                observer.begin()
                start = time.monotonic()
                for i in range(10):
                    chord(lab.host, 125, 38 if i % 2 else 35)
                    wait_until(start + (i+1)*.14)
                metrics = observer.end(start)
                packet(lab.host, 9, 0)
                query(lab.root, lab.host, 6, "metrics")
                with log.open("rb") as stream:
                    stream.seek(offset)
                    data = report(stream.read().decode().splitlines())
                pixels = row(lab)
                x = span(pixels, COLORS[1])[0] * 3
                assert x >= 6 and bytes.fromhex("70cac0") in pixels[x-6:x]
                check_repaint(lab.root, lab.outer, lab.host)
                print(json.dumps(dict(mode=mode, exact=exact, boxes=boxes, index=index,
                                      renderer=metrics["renderer"]["GL Renderer"],
                                      cpu_ms=sum(metrics["runtime_ms"])/10, **data)), flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--gpu-parent", action="store_true")
    parser.add_argument("--exact", action="store_true", help="use P03 borderless exact-size tiles")
    args = parser.parse_args()
    for mode in ("embedded", "ipc"):
        trial(mode, args.gpu_parent, args.exact)
