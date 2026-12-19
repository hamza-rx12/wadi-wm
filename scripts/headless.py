#!/usr/bin/env python3
"""Run against a private compositor, never an inherited desktop socket."""

import os
import sys
import json
import signal
import select
import re
from pathlib import Path
import subprocess
import tempfile
import time

WADI = str(Path(__file__).resolve().parents[1] / "target/release/wadi")


def wait_for(condition, description, timeout=5):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if condition():
            return
        time.sleep(0.02)
    raise RuntimeError(f"timed out waiting for {description}")


def exercise(env, root):
    probe = subprocess.check_output([WADI, "--probe"], env=env, text=True, timeout=5)
    print(probe, end="")
    if "river_window_manager_v1" not in probe:
        raise RuntimeError("missing manager interface")

    path = root / "trace"
    children = []

    def start(*args):
        with path.open("a") as log:
            child = subprocess.Popen(args, env=dict(env, WADI_TRACE="1"), stderr=log)
        children.append(child)
        return child

    def expect(line, start=0):
        wait_for(lambda: line in path.read_text()[start:], line)

    def key(name, shift=False):
        offset = len(path.read_text())
        mods = ["-M", "logo"]
        if shift:
            mods += ["-M", "shift"]
        subprocess.run(["wtype", *mods, "-k", name], env=env, check=True, timeout=3)
        return offset

    def fixture(name, *args):
        child = subprocess.Popen(
            [Path(WADI).parent / f"examples/test-{name}", *args],
            env=dict(env, WADI_TEST_SOCKET=str(root / env["WAYLAND_DISPLAY"])),
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        children.append(child)
        return child

    def shell(mode):
        offset = len(path.read_text())
        child = fixture("shell", mode)
        ready, _, _ = select.select([child.stdout], [], [], 5)
        if not ready or child.stdout.readline() != "ready\n":
            raise RuntimeError(f"shell fixture failed to start {mode}")
        return child, offset

    def dismiss(child):
        offset = len(path.read_text())
        print(file=child.stdin, flush=True)
        if child.wait(timeout=3) != 0:
            raise RuntimeError("shell fixture failed to exit")
        return offset

    colors = ["aa1122", "22bb33", "3344cc"]

    def check_focus_border(visible, color="70cac0"):
        def matches():
            ppm = subprocess.check_output(["grim", "-t", "ppm", "-"], env=env, timeout=3)
            return (bytes.fromhex(color) * 80 in ppm) == visible

        wait_for(matches, f"focused border visible={visible}")

    def check_view(expected):
        def matches():
            ppm = subprocess.check_output(["grim", "-t", "ppm", "-"], env=env, timeout=3)
            magic, dimensions, maximum, pixels = ppm.split(b"\n", 3)
            if magic != b"P6" or maximum != b"255":
                raise RuntimeError("unexpected grim output")
            width, height = map(int, dimensions.split())
            start = width * (height // 2) * 3
            row = pixels[start:start + width * 3]
            positions = [row.find(bytes.fromhex(color) * 80) for color in colors]
            visible = sorted((x, i) for i, x in enumerate(positions, 1) if x >= 0)
            return [i for _, i in visible] == expected

        wait_for(matches, f"visible columns {expected}")

    try:
        wm = start(WADI)
        expect("outputs=2 seats=1")
        duplicate = subprocess.run([WADI], env=env, capture_output=True, text=True, timeout=3)
        if duplicate.returncode != 1 or "unavailable" not in duplicate.stderr:
            raise RuntimeError(f"duplicate manager result: {duplicate}")
        for n in range(1, 4):
            start("foot", "-d", "error", "-o", f"colors-dark.background={colors[n-1]}", "sleep", "60")
            expect(f"place WindowId({n})")
        expect("hide Some(WindowId(1))")
        config = root / "wadi" / "init.lua"
        config.parent.mkdir()
        config.write_text("""
            local w = require("wadi")
            w.animation {enabled = true, duration = 180, easing = "ease_out_cubic"}
            w.layout {center_focused_column = true}
        """)
        expect("configuration reloaded", key("r", shift=True))
        offset = key("h")
        wait_for(lambda: path.read_text()[offset:].count("motion frame") >= 3, "motion samples")
        reverse = key("l")
        expect("motion settled", reverse)
        trace = path.read_text()[offset:]
        if "propose " in trace or "motion settled" in path.read_text()[offset:reverse]:
            raise RuntimeError("unexpected resize or no interrupted animation")
        frames = re.findall(r"motion frame (\d+)us", trace)
        print("interrupted motion samples in microseconds", frames)
        offset = len(path.read_text())
        time.sleep(0.15)
        if "motion frame" in path.read_text()[offset:]:
            raise RuntimeError("animation did not stop")
        config.unlink()
        expect("configuration reloaded", key("r", shift=True))
        expect("propose WindowId(3) 557x696", key("minus"))
        expect("propose WindowId(3) 621x696", key("0"))
        expect("propose WindowId(3) 621x341", key("comma"))
        expect("propose WindowId(3) 621x277", key("minus", shift=True))
        expect("propose WindowId(3) 621x696", key("period"))
        print("stack, resize and split passed")
        offset = key("space", shift=True)
        expect("propose WindowId(3) 764x428", offset)
        expect("place WindowId(3)", offset)
        match = re.search(r"place WindowId\(3\) Frame \{ x: (-?\d+)", path.read_text()[offset:])
        expect(f"place WindowId(3) Frame {{ x: {int(match[1])-32},", key("h", shift=True))
        expect("focus=Some(WindowId(2))", key("space"))
        expect("focus=Some(WindowId(3))", key("space"))
        expect("propose WindowId(3) 621x696", key("space", shift=True))
        print("floating, movement and layer focus passed")
        check_view([2, 3])
        expect("focus=Some(WindowId(2))", key("h"))
        expect("focus=Some(WindowId(1))", key("h"))
        check_view([1, 2])
        key("f")
        check_view([1])
        key("f")
        check_view([1, 2])
        key("f")
        check_view([1])
        expect("focus=Some(WindowId(2))", key("l"))
        check_view([1, 2])
        expect("focus=Some(WindowId(1))", key("h"))
        print("fullscreen, restoration and focus exit passed")
        expect("focus=None", key("2"))
        check_view([])
        expect("focus=Some(WindowId(1))", key("1"))
        check_view([1, 2])
        expect("workspace=2", key("2", shift=True))
        check_view([1])
        expect("workspace=1", key("1", shift=True))
        check_view([2, 1])
        expect("action Shift(Left)", key("h", shift=True))
        check_view([1, 2])
        expect("output=Some(OutputId(2))", key("o", shift=True))
        expect("output=Some(OutputId(1))", key("o"))
        expect("output=Some(OutputId(2))", key("o"))
        expect("focus=Some(WindowId(1))", key("o", shift=True))
        expect("action Shift(Left)", key("h", shift=True))
        check_view([1, 2])
        print("workspace and output transfers passed")
        expect("windows=2", key("q"))
        check_view([2, 3])
        key("Escape", shift=True)
        if wm.wait(timeout=3) != 0:
            raise RuntimeError("unclean shutdown")
        offset = len(path.read_text())
        wm = start(WADI)
        expect("windows=2", offset)
        expect("place WindowId(2)", offset)
        print("manager handoff passed")
        expect("place WindowId(3)", key("Return"))
        expect("exited with", key("q"))
        if "--shell" in sys.argv:
            check_focus_border(True)
            panel, offset = shell("panel")
            expect("layer focus Exclusive", offset)
            expect("propose WindowId(1) 621x648", offset)
            check_focus_border(False)
            expect("ignored close without a stable keyboard target", key("q"))
            offset = dismiss(panel)
            expect("layer focus None", offset)
            expect("propose WindowId(1) 621x696", offset)
            check_focus_border(True)
            lock, offset = shell("lock")
            expect("session locked", offset)
            expect("render finished", offset)
            key("q")
            key("Return")
            key("Escape", shift=True)
            wm.send_signal(signal.SIGHUP)
            expect("configuration reloaded", offset)
            if "action " in path.read_text()[offset:] or wm.poll() is not None:
                raise RuntimeError("Wadi accepted a shortcut during session lock")
            offset = dismiss(lock)
            expect("session unlocked", offset)
            expect("manage windows=2", offset)
            check_focus_border(True)
            expect("focus=Some(WindowId(1))", key("h"))
            expect("focus=Some(WindowId(2))", key("l"))
            print("panel exclusive zone, layer focus, lock, reload and unlock passed")
        (config.parent / "keys.lua").write_text("return 'Super+U'")
        config.write_text("""
            local w = require('wadi')
            w.layout {column_width_px = 500}
            w.appearance {focused_border="#F36E28", inactive_border="#617AB3"}
            w.bind(require('keys'), function() w.focus_left() end)
            w.bind('Super+M', function() w.column_width_px(500) w.widen() w.widen() end)
            w.bind('Super+Z', function() w.focus_left() w.close_window() end)
            w.bind('Super+Y', function() w.close_window() error('oops') end)
            w.bind('Super+B', function()
                w.close_window()
                while true do pcall(function() while true do end end) end
            end)
        """)
        subprocess.run([WADI, "--check-config"], env=env, check=True, timeout=3)
        expect("configuration reloaded", key("r", shift=True))
        expect("propose WindowId(1) 496x696")
        check_focus_border(True, "f36e28")
        check_focus_border(True, "617ab3")
        check_focus_border(False)
        offset = key("m")
        expect("propose WindowId(2) 624x696", offset)
        if path.read_text()[offset:].count("propose WindowId(2)") != 1:
            raise RuntimeError("compound resize sent an intermediate proposal")
        expect("propose WindowId(2) 496x696", key("0"))
        expect("ignored close without a stable keyboard target", key("z"))
        expect("focus=Some(WindowId(2))", key("l"))
        expect("callback failed", key("y"))
        expect("Lua instruction budget exceeded", key("b"))
        expect("focus=Some(WindowId(1))", key("u"))
        expect("focus=Some(WindowId(2))", key("l"))
        config.write_text("require('wadi').layout {gaps = -1}")
        offset = len(path.read_text())
        wm.send_signal(signal.SIGHUP)
        expect("reload failed", offset)
        expect("focus=Some(WindowId(1))", key("u"))
        check_focus_border(True, "f36e28")
        print("Lua modules, callback isolation and failed reload passed")
        if "--pointer" in sys.argv:
            config.write_text("""
                local w=require("wadi")
                w.mouse {move="Super+Left", resize="Super+Right", focus_follows_mouse=true}
                w.bind("Super+U",w.focus_left)
                w.bind("Super+F12",w.reset_size)
                w.layout {column_width_px=500}
            """)
            expect("configuration reloaded", key("r", shift=True))
            pointer = fixture("pointer")

            def send(command):
                offset = len(path.read_text())
                print(command, file=pointer.stdin, flush=True)
                ready, _, _ = select.select([pointer.stdout], [], [], 3)
                if not ready or pointer.stdout.readline() != "ok\n":
                    raise RuntimeError(f"virtual pointer failed on {command}")
                return offset

            x = int(re.findall(r"place WindowId\(1\) Frame \{ x: (-?\d+)", path.read_text())[-1])
            second = int(re.findall(r"place WindowId\(2\) Frame \{ x: (-?\d+)", path.read_text())[-1])
            send(f"warp {x + 150} 120")
            expect("focus=Some(WindowId(2))", send(f"warp {second + 150} 120"))
            expect("focus=Some(WindowId(1))", key("h"))
            expect("action Focus(WindowId(1))", send(f"warp {x + 150} 120"))
            print("pointer entry and keyboard focus override passed")
            offset = len(path.read_text())
            keyboard = start("wtype", "-M", "logo", "-k", "u", "-s", "3000")
            expect("action Navigate(Left)", offset)
            send(f"warp {x + 150} 120")
            offset = send("left down")
            expect("pointer start WindowId(1) Move", offset)
            expect("render finished", offset)
            x = int(re.findall(r"place WindowId\(1\) Frame \{ x: (-?\d+)", path.read_text())[-1])
            expect(f"x: {x+90},", send("move 90 5"))
            expect(f"x: {x+100},", send("move 10 0"))
            expect("cancelled=false", send("left up"))
            expect("pointer start WindowId(1) Resize", send("right down"))
            expect("propose WindowId(1) 446x596", send("move -50 -100"))
            expect("cancelled=false", send("right up"))
            expect("pointer start WindowId(1) Move", send("left down"))
            expect("cancelled=true", key("2"))
            send("left up")
            keyboard.terminate()
            keyboard.wait(timeout=3)
            expect("focus=Some(WindowId(1))", key("1"))
            expect("action ToggleFloating", key("space", shift=True))
            extra = start("foot", "-d", "error", "sleep", "60")
            expect("place WindowId(4)")
            x = int(re.findall(r"place WindowId\(4\) Frame \{ x: (-?\d+)", path.read_text())[-1])
            offset = len(path.read_text())
            keyboard = start("wtype", "-M", "logo", "-k", "F12", "-s", "3000")
            expect("action ResetSize", offset)
            send(f"warp {x + 120} 120")
            expect("pointer start WindowId(4) Resize", send("right down"))
            offset = len(path.read_text())
            extra.terminate()
            expect("pointer end WindowId(4) cancelled=true", offset)
            send("right up")
            keyboard.terminate()
            keyboard.wait(timeout=3)
            expect("focus=Some(WindowId(1))", offset)
            print("pointer move, resize, release, workspace switch and mid-drag close passed")
        config.write_text("""
            local w = require("wadi")
            w.rule {app_id="wadi-test", floating=true, workspace=3, width=0.5}
            w.rule {app_id="wadi-test", title="Summary", height_px=300}
        """)
        expect("configuration reloaded", key("r", shift=True))
        offset = len(path.read_text())
        ruled = start("foot", "-d", "error", "-a", "wadi-test", "-T", "Summary", "sleep", "60")
        expect("workspace=3", offset)
        expect("636x296", offset)
        expect("workspace=2", key("2", shift=True))
        offset = key("r", shift=True)
        expect("configuration reloaded", offset)
        expect("workspace=2", offset)
        expect("windows=2", key("q"))
        ruled.wait(timeout=3)
        expect("focus=Some(WindowId(1))", key("1"))
        print("app ID and title rules, workspace placement and manual override passed")
        config.write_text("""
            local w = require("wadi")
            local first, opened, active, closed
            w.on("focus_changed", function(window)
                if window then
                    first = first or window.id
                    active = window.id
                end
            end)
            w.on("window_open", function(window)
                if window.app_id == "wadi-event" then opened = window.id end
            end)
            w.on("window_close", function(window)
                if opened == window.id then closed = true end
                w.close_window()
            end)
            w.bind("Super+T", function()
                assert(opened == active or closed)
                w.focus_window(first)
            end)
            w.bind("Super+U", function() w.focus_window(opened) end)
        """)
        expect("configuration reloaded", key("r", shift=True))
        offset = len(path.read_text())
        observed = start("foot", "-d", "error", "-a", "wadi-event", "sleep", "60")
        expect("windows=3", offset)
        expect("focus=Some(WindowId(1))", key("t"))
        expect("action Focus(WindowId(", key("u"))
        offset = key("q")
        expect("window_close observer failed", offset)
        expect("windows=2", offset)
        observed.wait(timeout=3)
        expect("focus=Some(WindowId(1))", key("t"))
        expect("windows=2", key("u"))
        print("window observers, focus by ID and stale target rejection passed")
        if "--outputs" in sys.argv:
            def randr(*args):
                return subprocess.check_output(["wlr-randr", *args], env=env, timeout=3)

            outputs = json.loads(randr("--json"))
            offset = key("f")
            expect("action Fullscreen", offset)
            wait_for(lambda: any(bytes.fromhex(c)*1000 in subprocess.check_output(
                ["grim", "-t", "ppm", "-"], env=env, timeout=3) for c in colors), "fullscreen")
            active, = [o["name"] for o in outputs if any(bytes.fromhex(c)*1000 in
                subprocess.check_output(["grim", "-o", o["name"], "-t", "ppm", "-"],
                                        env=env, timeout=3) for c in colors)]
            offset = len(path.read_text())
            randr("--output", active, "--off")
            expect("outputs=1", offset)
            expect("place WindowId(1)", offset)
            offset = len(path.read_text())
            randr("--output", active, "--on", "--scale", "1.5", "--transform", "90")
            expect("outputs=2", offset)
            expect("place WindowId(1)", key("o", shift=True))
            print("fullscreen output loss, reconnect, scale and rotation passed")
        wm.terminate()
        if wm.wait(timeout=3) != 0:
            raise RuntimeError("SIGTERM did not stop Wadi cleanly")
        print("spawn, reap and SIGTERM passed")
    except Exception:
        print(path.read_text()[-4000:])
        raise
    finally:
        for child in reversed(children):
            if child.poll() is None:
                child.terminate()
            try:
                child.wait(timeout=2)
            except subprocess.TimeoutExpired:
                child.kill()
                child.wait()


def private_session(test):
    with tempfile.TemporaryDirectory(prefix="wadi-", dir="/tmp") as tmp:
        root = Path(tmp)
        env = dict(PATH=os.environ["PATH"], HOME=tmp, SHELL="/bin/sh", XDG_RUNTIME_DIR=tmp,
                   XDG_CONFIG_HOME=tmp, LANG="C.UTF-8", WLR_BACKENDS="headless",
                   WLR_RENDERER="pixman", WLR_HEADLESS_OUTPUTS="2")
        with subprocess.Popen(["river", "-no-xwayland", "-c", "true"], env=env) as river:
            try:
                wait_for(lambda: any(p.is_socket() for p in root.glob("wayland-*")),
                         "private socket")
                socket, = (p for p in root.glob("wayland-*") if p.is_socket())
                env["WAYLAND_DISPLAY"] = socket.name
                test(env, root)
                if river.poll() is not None:
                    raise RuntimeError("River exited unexpectedly")
            finally:
                river.terminate()
                try:
                    river.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    river.kill()
                    raise


if __name__ == "__main__":
    private_session(exercise)
