"""Sample ordinary nested release processes in private, static three-client sessions."""
from pathlib import Path
import time

from nested import COLORS, until, widths, workers
from perf_stack import cpu_ticks, memory, private_stack
from workloads import terminal


def snapshot(lab):
    pids = [lab.host.pid, *workers(lab.host)]
    assert pids == lab.pids[1:]
    switches = {}
    for pid in pids:
        for task in Path(f"/proc/{pid}/task").iterdir():
            switches[pid, task.name] = sum(int(line.split()[1])
                for line in (task / "status").read_text().splitlines() if "ctxt_switches:" in line)
    return cpu_ticks(pids), memory(lab.pids)[0], switches


def trial(mode):
    with private_stack(mode) as lab:
        for i, color in enumerate(COLORS):
            terminal(lab, color)
            until(lambda: widths(lab.outer)[i] > 560)
        time.sleep(1)
        ticks, pss, switches = snapshot(lab)
        time.sleep(60)
        end, settled, after = snapshot(lab)
        assert switches.keys() == after.keys(), "thread population changed"
        print(mode, "CPU ticks", end-ticks, "context switches",
              sum(after[k]-v for k, v in switches.items()), "PSS MiB", pss, settled, flush=True)
        assert widths(lab.outer)[2] > 560


if __name__ == "__main__":
    for mode in ("embedded", "ipc"):
        trial(mode)
