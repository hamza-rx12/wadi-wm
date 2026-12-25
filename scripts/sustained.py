"""Repeat P01 windows on one private release stack per renderer and mode."""
import argparse
from contextlib import ExitStack, contextmanager
import json
import os
from pathlib import Path
import shutil
import signal
import time

from isolation import Components
from nested import chord, probe, screenshot, status, until, widths, workers
from perf_stack import cpu_ticks, memory, private_stack
from workloads import counters, desktop, motion


def transitions(lab, first):
    host, root = lab.host, lab.root
    init = root / "wadi" / "init.lua"

    def reload(source):
        log = root / "renderer"
        count = log.read_text().count("configuration reloaded")
        init.write_text(source)
        chord(host, 125, 42, 19)
        until(lambda: log.read_text().count("configuration reloaded") == count + 1)

    reload(Path("examples/floating-rust.lua").read_text())
    reload(Path("examples/floating.lua").read_text()
           + '\nwadi.animation{enabled=true,duration=180,easing="linear"}\n')
    motion(lab, 1)
    reload("require('wadi')")
    until(lambda: widths(lab.outer)[0] > 560)
    cover = bytes.fromhex("8721ad") * (1280 * 720)
    with probe(root, lab.inner, "lock", observer=(lab.outer, host)) as (locker, request):
        request("show")
        until(lambda: screenshot(lab.outer) == cover)
        # Only one automatic recovery is available per host.
        if first and lab.mode == "ipc":
            old, = workers(host)
            fd = os.pidfd_open(old)
            try:
                if workers(host) != [old]:
                    raise RuntimeError("worker changed before failure injection")
                signal.pidfd_send_signal(fd, signal.SIGKILL)
            finally:
                os.close(fd)
            until(lambda: not Path(f"/proc/{old}").exists() and workers(host))
            lab.pids[2:] = workers(host)
            until(lambda: status(root, host)[1:] == (0, 0, 1, 1))
            if screenshot(lab.outer) != cover:
                raise RuntimeError("cover changed during recovery")
        locker.stdin.close()
        if locker.wait(timeout=3):
            raise RuntimeError("unlock failed")
    until(lambda: widths(lab.outer)[0] > 560)


def settled(lab):
    time.sleep(.6)
    before = counters(lab)
    ticks = cpu_ticks(lab.pids)
    start = time.monotonic()
    time.sleep(3)
    elapsed = time.monotonic() - start
    delta = cpu_ticks(lab.pids) - ticks
    after = counters(lab)
    pss, rss = memory(lab.pids)
    fds = [len(list(Path(f"/proc/{pid}/fd").iterdir())) for pid in lab.pids[1:]]
    # As in workloads.measure, exclude the wake caused by the metrics query.
    wakes = after[0] - before[0] - 1 if after else None
    redraws = after[2] - before[2] if after else None
    print(json.dumps(dict(lab.observer.info, mode=lab.mode, phase="settled",
                          ordinary=lab.ordinary, seconds=elapsed, pss=pss,
                          excluded_rss=rss, fds=fds, idle_ticks=delta,
                          idle_wakes=wakes, idle_redraws=redraws,
                          swaps=after[3]-before[3] if after else None)), flush=True)
    if after and after[3] != before[3]:
        raise RuntimeError("idle submissions")


class Ordinary:
    def __init__(self, software, index):
        self.info = dict(forced=software, round=index, ordinary=True)

    def begin(self):
        pass

    def end(self, start):
        return self.info


@contextmanager
def persistent(mode, software, ordinary, **options):
    river = mode == "river"
    parent = "pixman" if river else "gles2"
    with private_stack(mode, probe=not ordinary, software=software, parent_renderer=parent,
                       ordinary=ordinary, lock_probe=not ordinary, **options) as lab:
        lab.ordinary = ordinary
        if not river and not ordinary:
            shutil.copytree("share/wadi/plugins", lab.root / "wadi" / "plugins", dirs_exist_ok=True)
        lab.software = software
        lab.parent_renderer = parent
        yield lab


def window(lab, index):
    river = lab.mode == "river"
    ordinary, software = lab.ordinary, lab.software
    lab.order = (bool(index % 2), not bool(index % 2))
    lab.y = 350
    if ordinary:
        lab.observer = Ordinary(software, index)
    else:
        lab.observer = Components(lab, lab.parent_renderer, software, index)
        renderer = lab.observer.info["renderer"].get("GL Renderer", "")
        if not river and ("llvmpipe" in renderer.lower()) != software:
            raise RuntimeError(f"unexpected renderer {renderer}")
    lab.observer.clients = []
    with ExitStack() as lab.stack:
        desktop(lab, 1, lab.root / f"paint-{index}")
    if not river and not ordinary:
        until(lambda: status(lab.root, lab.host)[1:] == (0, 0, 0, 1))
        with ExitStack() as lab.stack:
            transitions(lab, index == 0)
        until(lambda: status(lab.root, lab.host)[1:] == (0, 0, 0, 1))
    settled(lab)


def trial(mode, software, windows, ordinary):
    with persistent(mode, software, ordinary) as lab:
        for index in range(windows):
            window(lab, index)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ordinary", action="store_true")
    parser.add_argument("--windows", type=int, default=3)
    parser.add_argument("--mode", choices=("embedded", "ipc", "river"))
    args = parser.parse_args()
    if args.windows < 1 or (args.ordinary and args.mode == "river"):
        parser.error("use positive windows and a nested mode for ordinary builds")
    for mode in ([args.mode] if args.mode else ["ipc", "embedded"]):
        for software in ([True] if mode == "river" else [False, True]):
            trial(mode, software, args.windows, args.ordinary)
