"""Private, single-output release stacks shared by the performance fixtures."""
from contextlib import contextmanager, ExitStack
import os
from pathlib import Path
import select
import tempfile
from types import SimpleNamespace

from headless import Keyboard, Session, WADI
from nested import packet, run, session, until, workers


def cpu_ticks(pids):
    return sum(sum(map(int, Path(f"/proc/{pid}/stat").read_text().split()[13:15]))
               for pid in pids)


def memory(pids):
    """Sum PSS where accessible and report excluded parent RSS separately."""
    pss = excluded = 0
    for pid in pids:
        proc = Path(f"/proc/{pid}")
        try:
            lines = (proc / "smaps_rollup").read_text().splitlines()
            pss += next(int(line.split()[1]) for line in lines if line.startswith("Pss:"))
        except PermissionError:
            if pid != pids[0] or (proc / "comm").read_text().strip() != "sway":
                raise
            lines = (proc / "status").read_text().splitlines()
            excluded = next(int(line.split()[1]) for line in lines if line.startswith("VmRSS:"))
    return pss / 1024, excluded / 1024


@contextmanager
def private_stack(mode, *flags):
    river = mode == "river"
    with ExitStack() as stack:
        tmp = stack.enter_context(tempfile.TemporaryDirectory(prefix="wadi-compare-", dir="/tmp"))
        root = Path(tmp)
        config = root / "config"
        config.write_text("output * mode 1280x720\ndefault_border none\nxwayland disable\n")
        env = dict(PATH=os.environ["PATH"], HOME=tmp, SHELL="/bin/sh", LANG="C.UTF-8",
                   XDG_RUNTIME_DIR=tmp, XDG_CONFIG_HOME=tmp, WLR_BACKENDS="headless",
                   WLR_HEADLESS_OUTPUTS="1", WLR_RENDERER="pixman", LIBGL_ALWAYS_SOFTWARE="1")
        command = ("river", "-no-xwayland", "-c", "true") if river else ("sway", "-c", config)
        parent = stack.enter_context(run(env, *command))
        display = until(lambda: next((s for s in root.glob("wayland-*") if s.is_socket()), None))
        outer = dict(env, WAYLAND_DISPLAY=display.name)
        if river:
            inner = dict(outer, WADI_TEST_SOCKET=str(display))
            host = stack.enter_context(run(inner, WADI))
            desktop = Session(inner, root)
            stack.callback(desktop.cleanup)
            keyboard = Keyboard(desktop)
            pointer = desktop.fixture("pointer")

            def send(command):
                print(command, file=pointer.stdin, flush=True)
                if not select.select([pointer.stdout], [], [], 3)[0] or pointer.stdout.readline() != "ok\n":
                    raise RuntimeError(f"virtual pointer failed on {command}")

            pids = [parent.pid, host.pid]
        else:
            outer.update(TEST_MODE=mode, WADI_NESTED_FIXTURE="1")
            host, inner = stack.enter_context(session(root, outer, *flags))
            packet(host, 1, 1)
            keyboard = send = None
            pids = [parent.pid, host.pid, *workers(host)]
        yield SimpleNamespace(
            stack=stack, root=root, outer=outer, inner=inner, host=host,
            keyboard=keyboard, send=send, pids=pids, mode=mode)
