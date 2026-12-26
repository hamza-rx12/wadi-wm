"""Sample resource ownership at repeatable private desktop checkpoints."""
import argparse
from contextlib import ExitStack
import csv
from pathlib import Path
from shutil import copytree
import sys
import time

from isolation import identity
from nested import COLORS, chord, packet, query, run, status, until, widths, workers
from perf_stack import private_stack


def usage(pid):
    proc = Path(f"/proc/{pid}")
    status = dict(line.split(":", 1) for line in (proc / "status").read_text().splitlines())
    row = {key: int(status[key].split()[0]) for key in ("VmRSS", "VmHWM", "RssShmem")}
    buckets = dict(heap=0, mesa=0, anon=0, other=0)
    bucket = "other"
    for line in (proc / "smaps").read_text().splitlines():
        fields = line.split()
        if "-" in fields[0]:
            path = fields[5] if len(fields) > 5 else ""
            bucket = ("heap" if path == "[heap]" else "anon" if not path else
                      "mesa" if any(k in path.lower() for k in ("mesa", "llvm", "gallium", "radeonsi"))
                      else "other")
        elif line.startswith("Pss:"):
            buckets[bucket] += int(fields[1])
    return dict(row, fds=len(list((proc / "fd").iterdir())), pss=sum(buckets.values()), **buckets)


def trial(mode, gpu, cycles, writer):
    parent = "gles2" if gpu else "pixman"
    with private_stack(mode, probe=True, software=not gpu, parent_renderer=parent) as lab:
        root, host = lab.root, lab.host
        renderer = identity(root, mode, parent)[1]["GL Renderer"]
        config = root / "wadi"
        copytree("share/wadi/plugins", config / "plugins", dirs_exist_ok=True)
        init = config / "init.lua"

        def settled(n):
            until(lambda: status(root, host)[1:] == (0, 0, n, 1))

        def sample(cycle, stage):
            resources = query(root, host, 12, "resources")
            if stage in ("empty", "settled", "idle"):
                assert resources[:5] == (0, 0, 0, 0, 0), resources
            children = workers(host)
            assert len(children) == int(mode == "ipc")
            for child in children:
                for fd in Path(f"/proc/{child}/fd").iterdir():
                    target = str(fd.readlink())
                    assert not target.startswith(("/dev/dri/", "/dev/udmabuf", "/memfd:lp_dma_buf")), target
            for role, pid in zip(("host", "worker"), [host.pid, *children]):
                writer.writerow([mode, renderer, cycle, stage, role, *resources, *usage(pid).values()])
            sys.stdout.flush()

        time.sleep(.4)
        sample(0, "empty")
        for cycle in range(1, cycles + 1):
            with ExitStack() as stack:
                for i, color in enumerate(COLORS):
                    stack.enter_context(run(lab.inner, "foot", "-d", "error", "-o",
                                            f"colors-dark.background={color}", "sleep", "45"))
                    until(lambda: widths(lab.outer)[i] > 560)
                time.sleep(.25)
                sample(cycle, "three")
                chord(host, 125, 13)
                until(lambda: widths(lab.outer)[2] > 660)
                for topology in (1, 2, 3, 0):
                    packet(host, 7, topology)
                    settled(3)
                for profile in ("floating-rust", "floating", "scrolling"):
                    init.write_text("require('wadi')" if profile == "scrolling" else
                                    Path(f"examples/{profile}.lua").read_text())
                    chord(host, 125, 42, 19)
                    settled(3)
                    time.sleep(.15)
                    sample(cycle, profile)
                old = workers(host)
                chord(host, 125, 29, 42, 1)
                settled(3)
                if old:
                    until(lambda: workers(host) and workers(host) != old)
                until(lambda: max(widths(lab.outer)) > 560)
                sample(cycle, "recovered")
            settled(0)
            time.sleep(.6)
            sample(cycle, "settled")
        time.sleep(3)
        sample(cycles, "idle")
        log = (root / "renderer").read_text()
        if log.count("configuration reloaded") != 3 * cycles:
            raise RuntimeError(log[-1200:])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--gpu-parent", action="store_true")
    parser.add_argument("--cycles", type=int, default=6)
    args = parser.parse_args()
    if args.cycles < 1:
        parser.error("cycles must be positive")
    writer = csv.writer(sys.stdout, lineterminator="\n")
    writer.writerow("mode renderer cycle stage process mapped inventory toplevels popups panels heads shown spare blurs VmRSS VmHWM RssShmem fds pss heap mesa anon other".split())
    for mode in ("embedded", "ipc"):
        trial(mode, args.gpu_parent, args.cycles, writer)
