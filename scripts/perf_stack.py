"""Private, single-output release stacks shared by the performance fixtures."""
from contextlib import contextmanager, ExitStack
import os
from pathlib import Path
import tempfile
from types import SimpleNamespace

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
    return (None if excluded and len(pids) == 1 else pss / 1024), excluded / 1024


@contextmanager
def private_stack(mode, *flags, probe=False, software=True, parent_renderer="pixman",
                  ordinary=False, lock_probe=False, binary="target/release/wadi-nested"):
    with ExitStack() as stack:
        tmp = stack.enter_context(tempfile.TemporaryDirectory(prefix="wadi-compare-", dir="/tmp"))
        root = Path(tmp)
        config = root / "config"
        config.write_text("output * mode 1280x720\ndefault_border none\nxwayland disable\n")
        if mode == "sway":
            with config.open("a") as out:
                out.write("gaps inner 14\ngaps horizontal -2\ngaps vertical -2\n")
        env = dict(PATH=os.environ["PATH"], HOME=tmp, SHELL="/bin/sh", LANG="C.UTF-8",
                   XDG_RUNTIME_DIR=tmp, XDG_CONFIG_HOME=tmp, WLR_BACKENDS="headless",
                   WLR_HEADLESS_OUTPUTS="1", WLR_RENDERER=parent_renderer)
        if parent_renderer == "gles2":
            env["WLR_RENDER_DRM_DEVICE"] = "/dev/dri/renderD128"
        else:
            env["LIBGL_ALWAYS_SOFTWARE"] = "1"
        command = ("sway", "-c", config)
        log = None
        if probe:
            log = stack.enter_context((root / "parent").open("wb"))
            command += ("-V",)
        parent = stack.enter_context(run(env, *command, stderr=log))
        display = until(lambda: next((s for s in root.glob("wayland-*") if s.is_socket()), None))
        outer = dict(env, WAYLAND_DISPLAY=display.name)
        diagnostics = root / "renderer"
        if mode == "sway":
            host = None
            inner = outer
            pids = [parent.pid]
        else:
            outer["TEST_MODE"] = mode
            if not ordinary:
                outer["WADI_NESTED_FIXTURE"] = "1"
                if lock_probe:
                    outer["WADI_NESTED_LOCK_PROBE"] = "1"
            stderr = None
            if probe:
                outer["WADI_RENDERER_PROBE"] = "1"
                stderr = stack.enter_context(diagnostics.open("wb"))
            host_env = outer.copy()
            if software:
                host_env["LIBGL_ALWAYS_SOFTWARE"] = "1"
            else:
                host_env.pop("LIBGL_ALWAYS_SOFTWARE", None)
            host, inner = stack.enter_context(session(root, host_env, *flags, stderr=stderr, binary=binary))
            inner["LIBGL_ALWAYS_SOFTWARE"] = "1"  # identical client environment across host selections
            if not ordinary:
                packet(host, 1, 1)
            pids = [parent.pid, host.pid, *workers(host)]
        yield SimpleNamespace(
            stack=stack, root=root, outer=outer, inner=inner, host=host,
            pids=pids, mode=mode)
