#!/usr/bin/env python3
"""Run against a private compositor, never an inherited desktop socket."""

import argparse
import json
import os
import re
import select
import shutil
import signal
import subprocess
import tempfile
import time
from functools import partial
from pathlib import Path

WADI = str(Path(__file__).resolve().parents[1] / "target/release/wadi")


def wait_for(condition, description, timeout=5):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if condition():
            return
        time.sleep(0.02)
    raise RuntimeError(f"timed out waiting for {description}")


class Keyboard:
    """Keep one keyboard and keymap attached while a client handles input."""

    def __init__(self, session):
        self.session = session
        self.child = session.fixture("keyboard")
        self.expect("ready")

    def expect(self, reply):
        ready, _, _ = select.select([self.child.stdout], [], [], 3)
        if not ready or self.child.stdout.readline().strip() != reply:
            raise RuntimeError(f"test keyboard did not respond with {reply}")

    def press(self, key):
        offset = self.session.offset()
        print(key, file=self.child.stdin, flush=True)
        self.expect("ok")
        return offset

    def close(self):
        self.child.stdin.close()
        if self.child.wait(timeout=3) != 0:
            raise RuntimeError("test keyboard failed")


class Session:
    """One disposable desktop. Scenarios intentionally build on earlier state."""

    colors = ("aa1122", "22bb33", "3344cc")

    def __init__(self, env, root):
        self.env = env
        self.root = root
        self.path = root / "trace"
        self.path.touch()
        self.config = root / "wadi" / "init.lua"
        self.config.parent.mkdir()
        self.children = []
        self.wm = None

    def offset(self):
        return len(self.path.read_text())

    def last_x(self, window, *, before=None):
        trace = self.path.read_text()
        if before:
            trace = trace.rpartition(before)[0]
        matches = re.findall(rf"place WindowId\({window}\) Frame \{{ x: (-?\d+)", trace)
        if not matches:
            raise RuntimeError(f"no placement for window {window}")
        return int(matches[-1])

    def capture(self, *args):
        return subprocess.check_output(
            ["grim", *args, "-t", "ppm", "-"], env=self.env, timeout=3
        )

    def start(self, *args, stderr_path=None, **extra_env):
        with (stderr_path or self.path).open("a") as log:
            child = subprocess.Popen(
                args, env=dict(self.env, WADI_TRACE="1", **extra_env), stderr=log
            )
        self.children.append(child)
        return child

    def expect(self, line, start=0):
        wait_for(lambda: line in self.path.read_text()[start:], line)

    def check_policy(self, start, count=0):
        trace = self.path.read_text()[start:]
        if (
            trace.count("engine input") != count
            or trace.count("policy proposal") != count
        ):
            raise RuntimeError(f"expected {count} inputs and proposals: {trace}")

    def key(self, name, shift=False, *, ctrl=False, alt=False):
        offset = self.offset()
        mods = ["-M", "logo"]
        if shift:
            mods += ["-M", "shift"]
        if ctrl:
            mods += ["-M", "ctrl"]
        if alt:
            mods += ["-M", "alt"]
        subprocess.run(
            ["wtype", *mods, "-k", name], env=self.env, check=True, timeout=3
        )
        return offset

    def fixture(self, name, *args):
        child = subprocess.Popen(
            [Path(WADI).parent / f"examples/test-{name}", *args],
            env=dict(
                self.env, WADI_TEST_SOCKET=str(self.root / self.env["WAYLAND_DISPLAY"])
            ),
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            text=True,
        )
        self.children.append(child)
        return child

    def shell(self, mode):
        offset = self.offset()
        child = self.fixture("shell", mode)
        ready, _, _ = select.select([child.stdout], [], [], 5)
        if not ready or child.stdout.readline() != "ready\n":
            raise RuntimeError(f"shell fixture failed to start {mode}")
        return child, offset

    def dismiss(self, child):
        offset = self.offset()
        print(file=child.stdin, flush=True)
        if child.wait(timeout=3) != 0:
            raise RuntimeError("shell fixture failed to exit")
        return offset

    def check_border(self, visible, color="70cac0"):
        def matches():
            ppm = self.capture()
            return (bytes.fromhex(color) * 80 in ppm) == visible

        wait_for(matches, f"focused border visible={visible}")

    def check_view(self, expected):
        def matches():
            ppm = self.capture()
            magic, dimensions, maximum, pixels = ppm.split(b"\n", 3)
            if magic != b"P6" or maximum != b"255":
                raise RuntimeError("unexpected grim output")
            width, height = map(int, dimensions.split())
            start = width * (height // 2) * 3
            row = pixels[start : start + width * 3]
            positions = [row.find(bytes.fromhex(color) * 80) for color in self.colors]
            visible = sorted((x, i) for i, x in enumerate(positions, 1) if x >= 0)
            return [i for _, i in visible] == expected

        wait_for(matches, f"visible columns {expected}")

    def check_rectangle(self, color, x, y, width, height):
        pixel = bytes.fromhex(color)

        def matches():
            _, dimensions, _, pixels = self.capture().split(b"\n", 3)
            stride = int(dimensions.split()[0]) * 3
            first = pixels.find(pixel)
            if first < 0:
                return False
            row, column = divmod(first, stride)
            if (column // 3 % 1280, row) != (x, y):
                return False
            stripe = pixel * width
            return pixels.count(pixel) == width * height and all(
                pixels.startswith(stripe, first + line * stride)
                for line in range(height)
            )

        wait_for(matches, f"#{color} rectangle {width}x{height} at ({x}, {y})")

    def start_clients(self, *, record_input=False):
        self.wm = self.start(WADI)
        self.expect("outputs=2 seats=1")
        duplicate = subprocess.run(
            [WADI], check=False, env=self.env, capture_output=True, text=True, timeout=3
        )
        if duplicate.returncode != 1 or "unavailable" not in duplicate.stderr:
            raise RuntimeError(f"duplicate manager result: {duplicate}")
        for n in range(1, 4):
            command = ["sleep", "60"]
            if record_input:
                command = [
                    "timeout", "60", "sh", "-c",
                    'stty -echo && exec cat > "$1"', "record", self.root / f"keys-{n}",
                ]
            self.start(
                "foot",
                "-d",
                "error",
                "-o",
                f"colors-dark.background={self.colors[n - 1]}",
                *command,
            )
            self.expect(f"place WindowId({n})")
            if record_input:
                wait_for((self.root / f"keys-{n}").exists, f"terminal {n} ready")
        self.expect("hide Some(WindowId(1))")

    def key_repeat(self, test_lock):
        keyboard = Keyboard(self)

        def quiet(start, interval=0.28):
            # Leave time for more than two repeat periods. Any extra action
            # indicates the old key is still driving a timer.
            time.sleep(interval)
            if "action " in self.path.read_text()[start:]:
                raise RuntimeError("unexpected repeated shortcut")

        self.expect("focus=Some(WindowId(2))", keyboard.press("hold-left"))
        quiet(self.offset(), 0.55)
        keyboard.press("release")
        self.expect("focus=Some(WindowId(3))", self.key("l"))

        settings = """
            local w = require('wadi')
            w.keyboard {repeat_delay=150, repeat_rate=10}
            w.animation {enabled=true, duration=250}
            w.layout {center_focused_column=true}
        """
        self.config.write_text(settings)
        self.expect("configuration reloaded", self.key("r", shift=True))
        offset = keyboard.press("hold-left")
        self.expect("focus=Some(WindowId(1))", offset)
        self.expect("motion settled", offset)
        quiet(self.offset())
        keyboard.press("release")

        def hold_resize():
            offset = keyboard.press("hold-shrink")
            self.expect("propose WindowId(1) 557x696", offset)
            self.expect("propose WindowId(1) 493x696", offset)

        for interrupt, event in [("release", "Released"), ("interrupt", "StopRepeat")]:
            hold_resize()
            self.expect(f"repeat stopped {event}", keyboard.press(interrupt))
            quiet(self.offset())
            if interrupt != "release":
                keyboard.press("release")
            self.expect("propose WindowId(1) 621x696", self.key("0"))

        if test_lock:
            hold_resize()
            lock, offset = self.shell("lock")
            self.expect("session locked", offset)
            quiet(self.offset())
            self.expect("session unlocked", self.dismiss(lock))
            quiet(self.offset())
            keyboard.press("release")
            self.expect("propose WindowId(1) 621x696", self.key("0"))

        # Replace a repeatable shortcut with a callback on the same binding.
        hold_resize()
        self.config.write_text(
            settings + "w.bind('Super+Minus', function() w.narrow() end)"
        )
        offset = self.offset()
        self.wm.send_signal(signal.SIGHUP)
        self.expect("configuration reloaded", offset)
        quiet(self.offset())
        keyboard.press("release")
        self.expect("propose WindowId(1) 621x696", self.key("0"))
        self.expect("propose WindowId(1) 557x696", keyboard.press("hold-shrink"))
        quiet(self.offset())
        keyboard.press("release")
        keyboard.close()
        self.expect("propose WindowId(1) 621x696", self.key("0"))

        # A shortcut switches the setup, and a reload keeps it.
        for name in ("one", "two"):
            folder = self.config.parent / "setups" / name
            folder.mkdir(parents=True)
            (folder / "init.lua").write_text("")
        self.config.write_text(
            "local w = require('wadi') w.setup('one') w.bind('Super+0', w.switch_setup('two'))"
        )
        self.expect("reloaded, setup one", self.key("r", shift=True))
        self.expect("reloaded, setup two", self.key("0"))
        offset = self.offset()
        self.wm.send_signal(signal.SIGHUP)
        self.expect("reloaded, setup two", offset)
        self.config.unlink()
        self.expect("configuration reloaded", self.key("r", shift=True))
        self.expect("focus=Some(WindowId(2))", self.key("l"))
        self.expect("focus=Some(WindowId(3))", self.key("l"))
        self.check_view([2, 3])
        print("key repeat, motion, release, interruption and reload passed")

    def arrow_bindings(self):
        example = Path(__file__).resolve().parents[1] / "examples/arrows.lua"
        self.config.write_text(example.read_text())
        self.expect("configuration reloaded", self.key("r", shift=True))
        self.expect("focus=Some(WindowId(2))", self.key("Left", ctrl=True))
        self.expect("propose WindowId(2) 621x341", self.key("bracketright"))
        self.expect("propose WindowId(2) 621x696", self.key("bracketleft"))
        self.expect("focus=Some(WindowId(3))", self.key("Right", ctrl=True))
        self.expect("propose WindowId(3) 748x696", self.key("r"))
        self.expect("propose WindowId(3) 557x696", self.key("r", shift=True))
        self.expect("propose WindowId(3) 1256x696", self.key("r", shift=True))
        self.expect("propose WindowId(3) 557x696", self.key("r"))
        for _ in range(2):
            self.expect(
                "focus=None output=Some(OutputId(1)) workspace=2",
                self.key("Down", ctrl=True),
            )
            self.check_view([])
        self.expect("focus=Some(WindowId(3))", self.key("Up", ctrl=True))
        self.expect("workspace=2", self.key("Down", shift=True, ctrl=True))
        self.check_view([3])
        self.expect("propose WindowId(3) 748x696", self.key("r"))
        self.expect("workspace=1", self.key("Up", shift=True, ctrl=True))
        self.expect("propose WindowId(3) 621x696", self.key("0"))
        self.output_arrows()
        self.config.unlink()
        self.expect("configuration reloaded", self.key("r", ctrl=True))
        self.check_view([2, 3])
        print("arrow example, width presets and vertical workspace movement passed")

    def output_arrows(self):
        def correct_pixels(right, ids):
            _, dimensions, _, pixels = self.capture().split(b"\n", 3)
            width, height = map(int, dimensions.split())
            if width != 2560:
                raise RuntimeError("expected two side-by-side 1280px outputs")
            start = width * (height // 2) * 3
            left_half = pixels[start : start + 1280 * 3]
            right_half = pixels[start + 1280 * 3 : start + width * 3]
            for window in ids:
                color = bytes.fromhex(self.colors[window - 1]) * 80
                if (color in right_half, color in left_half) != (right, not right):
                    return False
            return True

        # River can enumerate the two 1280px outputs in either order.
        right = self.last_x(3) >= 1280
        away, back = ("Left", "Right") if right else ("Right", "Left")
        self.expect("output=Some(OutputId(1))", self.key(back, alt=True))
        self.expect("focus=None output=Some(OutputId(2))", self.key(away, alt=True))
        self.expect("focus=Some(WindowId(3))", self.key(back, alt=True))
        for carry_workspace in (False, True):
            for name in (away, back):
                offset = self.key(name, shift=True, ctrl=carry_workspace, alt=True)
                self.expect("place WindowId(3)", offset)
                right = not right
                if (self.last_x(3) >= 1280) != right:
                    raise RuntimeError("failed to move across logical output boundary")
                # A partially visible column can have its origin on the
                # neighboring output. Verify the actual clipped pixels.
                ids = (2, 3) if carry_workspace else (3,)
                wait_for(
                    partial(correct_pixels, right, ids), f"window(s) {ids} moved {name}"
                )
        print("directional monitor focus, window and workspace transfers passed")

    def motion(self):
        self.config.write_text("""
            local w = require("wadi")
            w.animation {enabled = true, duration = 180, easing = "ease_out_cubic"}
            w.layout {center_focused_column = true}
        """)
        start = self.key("r", shift=True)
        self.expect("configuration reloaded", start)
        wait_for(
            lambda: "render finished" in self.path.read_text()[start:].split(
                "configuration reloaded", 1
            )[1],
            "first render after motion reload",
        )
        offset = self.key("h")
        wait_for(
            lambda: self.path.read_text()[offset:].count("motion frame") >= 3,
            "motion samples",
        )
        reverse = self.key("l")
        self.expect("motion settled", reverse)
        trace = self.path.read_text()[offset:]
        if (
            "propose " in trace
            or "motion settled" in self.path.read_text()[offset:reverse]
        ):
            raise RuntimeError("unexpected resize or no interrupted animation")
        self.check_policy(offset, 2)  # Only the two navigation keys.
        frames = re.findall(r"motion frame (\d+)us", trace)
        print("interrupted motion samples in microseconds", frames)
        offset = self.offset()
        time.sleep(0.15)
        if "motion frame" in self.path.read_text()[offset:]:
            raise RuntimeError("animation did not stop")
        self.config.unlink()
        self.expect("configuration reloaded", self.key("r", shift=True))

    def stacks_and_floats(self):
        self.expect("propose WindowId(3) 557x696", self.key("minus"))
        self.expect("propose WindowId(3) 621x696", self.key("0"))
        self.expect("propose WindowId(3) 621x341", self.key("comma"))
        self.expect("propose WindowId(3) 621x277", self.key("minus", shift=True))
        self.expect("propose WindowId(3) 621x696", self.key("period"))
        print("stack, resize and split passed")
        offset = self.key("space", shift=True)
        self.expect("propose WindowId(3) 764x428", offset)
        # The placement of the split before can arrive late.
        self.expect("content_width: 762,", offset)
        x = self.last_x(3)
        self.expect(
            f"place WindowId(3) Frame {{ x: {x - 32},", self.key("h", shift=True)
        )
        self.expect("focus=Some(WindowId(2))", self.key("space"))
        self.expect("focus=Some(WindowId(3))", self.key("space"))
        self.expect("propose WindowId(3) 621x696", self.key("space", shift=True))
        print("floating, movement and layer focus passed")

    def fullscreen(self):
        self.check_view([2, 3])
        self.expect("focus=Some(WindowId(2))", self.key("h"))
        self.expect("focus=Some(WindowId(1))", self.key("h"))
        self.check_view([1, 2])
        self.key("f")
        self.check_view([1])
        self.key("f")
        self.check_view([1, 2])
        self.key("f")
        self.check_view([1])
        self.expect("focus=Some(WindowId(2))", self.key("l"))
        self.check_view([1, 2])
        self.expect("focus=Some(WindowId(1))", self.key("h"))
        print("fullscreen, restoration and focus exit passed")

    def workspaces(self):
        self.expect("focus=None", self.key("2"))
        self.check_view([])
        self.expect("focus=Some(WindowId(1))", self.key("1"))
        self.check_view([1, 2])
        self.expect("propose WindowId(1) 557x696", self.key("minus"))
        self.expect("workspace=2", self.key("2", shift=True))
        self.expect("propose WindowId(1) 493x696", self.key("minus"))
        self.expect("propose WindowId(1) 621x696", self.key("0"))
        self.check_view([1])
        self.expect("workspace=1", self.key("1", shift=True))
        self.check_view([2, 1])
        self.expect("action Shift(Left)", self.key("h", shift=True))
        self.check_view([1, 2])
        self.expect("output=Some(OutputId(2))", self.key("o", shift=True))
        self.expect("output=Some(OutputId(1))", self.key("o"))
        self.expect("output=Some(OutputId(2))", self.key("o"))
        self.expect("focus=Some(WindowId(1))", self.key("o", shift=True))
        self.expect("action Shift(Left)", self.key("h", shift=True))
        self.check_view([1, 2])
        print("workspace and output transfers passed")

    def locked_restart(self):
        # Keep one window hidden and the other fullscreen when Wadi dies.
        self.expect("workspace=2", self.key("2", shift=True))
        self.check_view([2])
        self.expect("action Fullscreen", self.key("f"))
        wait_for(lambda: self.widths()[1] > 1000, "fullscreen before lock")
        locker, offset = self.shell("lock")
        self.expect("session locked", offset)
        self.wm.kill()
        if self.wm.wait(timeout=3) != -signal.SIGKILL:
            raise RuntimeError("manager exited before the crash test")

        start = self.offset()
        self.wm = self.start(WADI, WAYLAND_DEBUG="client")
        self.expect("prior session lock recorded", start)
        self.expect(".get_xkb_binding(", start)
        self.expect("place WindowId(2)", start)
        self.key("h")
        self.wm.send_signal(signal.SIGHUP)
        self.expect("configuration reloaded", start)
        offset = self.dismiss(locker)
        self.expect("session unlocked", offset)
        self.expect(".enable()", offset)
        trace = self.path.read_text()[start:].split("session unlocked", 1)[0]
        if any(op in trace for op in (".enable()", ".focus_window(", "action ")):
            raise RuntimeError("manager activated input before unlock")
        wait_for(
            lambda: all(600 <= w <= 621 for w in self.widths()[1:]),
            "both tiles after manager replacement",
        )
        self.check_view([2, 3])
        for key, target, requests in [("h", 1, 1), ("h", 1, 0), ("l", 2, 1)]:
            start = self.key(key)
            self.expect("action Navigate", start)
            self.expect(f"focus=Some(WindowId({target}))", start)
            trace = self.path.read_text()[start:]
            if (
                trace.count(".focus_window(") != requests
                or trace.count(".place_top(") != requests
                or ".propose_dimensions(" in trace
            ):
                raise RuntimeError(
                    f"unexpected focus, raise or resize after {key}: {trace}"
                )
        print("locked restart, shortcut suppression and recovery of both tiles passed")

    def handoff(self, test_lock):
        self.expect("windows=2", self.key("q"))
        self.check_view([2, 3])
        if test_lock:
            self.locked_restart()
        self.key("Escape", shift=True)
        if self.wm.wait(timeout=3) != 0:
            raise RuntimeError("unclean shutdown")
        offset = self.offset()
        self.wm = self.start(WADI)
        self.expect("windows=2", offset)
        self.expect("place WindowId(2)", offset)
        print("manager handoff passed")
        self.expect("place WindowId(3)", self.key("Return"))
        self.expect("exited with", self.key("q"))

    def panel_and_lock(self):
        self.check_border(True)
        panel, offset = self.shell("panel")
        self.expect("layer focus Exclusive", offset)
        self.expect("propose WindowId(1) 621x648", offset)
        self.check_border(False)
        self.expect("ignored close without a stable keyboard target", self.key("q"))
        offset = self.dismiss(panel)
        self.expect("layer focus None", offset)
        self.expect("propose WindowId(1) 621x696", offset)
        self.check_border(True)
        lock, offset = self.shell("lock")
        self.expect("session locked", offset)
        self.expect("render finished", offset)
        self.key("q")
        self.key("Return")
        self.key("Escape", shift=True)
        self.key("Escape", shift=True, ctrl=True)
        self.wm.send_signal(signal.SIGHUP)
        self.expect("configuration reloaded", offset)
        trace = self.path.read_text()[offset:]
        if "action " in trace or "native scrolling recovered" in trace or self.wm.poll() is not None:
            raise RuntimeError("Wadi accepted a shortcut during session lock")
        offset = self.dismiss(lock)
        self.expect("session unlocked", offset)
        self.expect("manage windows=2", offset)
        self.check_border(True)
        self.expect("focus=Some(WindowId(1))", self.key("h"))
        self.expect("focus=Some(WindowId(2))", self.key("l"))
        print("panel exclusive zone, layer focus, lock, reload and unlock passed")

    def lua_reload(self):
        (self.config.parent / "keys.lua").write_text("return 'Super+U'")
        self.config.write_text("""
            local w = require('wadi')
            w.layout {column_width_px = 500}
            w.appearance {focused_border="#F36E28", inactive_border="#617AB3"}
            w.bind(require('keys'), function() w.focus_left() end)
            w.bind('Super+M', function() w.column_width_px(400) w.widen() w.widen() end)
            w.bind('Super+Z', function() w.focus_left() w.close_window() end)
            w.bind('Super+Y', function() w.close_window() error('oops') end)
            w.bind('Super+N', function() w.spawn('/dev/null/wadi-test-command', 'secret-sentinel') end)
            w.bind('Super+B', function()
                w.close_window()
                while true do pcall(function() while true do end end) end
            end)
        """)
        subprocess.run([WADI, "--check-config"], env=self.env, check=True, timeout=3)
        self.expect("configuration reloaded", self.key("r", shift=True))
        self.expect("propose WindowId(1) 496x696")
        self.check_border(True, "f36e28")
        self.check_border(True, "617ab3")
        self.check_border(False)
        offset = self.key("m")
        # Start below the 500 px default. Each widen uses the previous
        # action's result. Only 400 + 64 + 64 minus both borders reaches River.
        self.expect("propose WindowId(2) 524x696", offset)
        if self.path.read_text()[offset:].count("propose WindowId(2)") != 1:
            raise RuntimeError("compound resize sent an intermediate proposal")
        self.expect("propose WindowId(2) 496x696", self.key("0"))
        offset = self.key("z")
        self.expect("ignored close without a stable keyboard target", offset)
        self.expect("focus=Some(WindowId(1))", offset)
        self.expect("focus=Some(WindowId(2))", self.key("l"))
        self.check_view([2, 3])
        self.expect("callback failed", self.key("y"))
        self.expect("Lua instruction budget exceeded", self.key("b"))
        # The reserved native chord restores even a hidden client after a
        # failing callback queued a close. No Lua callback handles this key.
        self.expect("workspace=2", self.key("2", shift=True))
        start = self.key("Escape", shift=True, ctrl=True)
        self.expect("native scrolling recovered", start)
        self.expect("workspace=1", start)
        self.check_view([2, 3])
        if self.path.read_text()[start:].count("native scrolling recovered") != 1:
            raise RuntimeError("repeated recovery")
        offset = self.key("n")
        self.expect('starting "/dev/null/wadi-test-command"', offset)
        if "secret-sentinel" in self.path.read_text()[offset:]:
            raise RuntimeError("spawn argument leaked to diagnostic output")
        self.expect("focus=Some(WindowId(1))", self.key("u"))
        self.expect("focus=Some(WindowId(2))", self.key("l"))
        module = self.config.parent / "keys.lua"
        module.unlink()
        os.mkfifo(module)
        self.expect("expected a regular file", self.key("r", shift=True))
        self.expect("focus=Some(WindowId(1))", self.key("u"))
        self.expect("focus=Some(WindowId(2))", self.key("l"))
        module.unlink()
        self.config.write_text("require('wadi').layout {gaps = -1}")
        offset = self.offset()
        self.wm.send_signal(signal.SIGHUP)
        self.expect("reload failed", offset)
        self.expect("focus=Some(WindowId(1))", self.key("u"))
        self.check_border(True, "f36e28")
        print("Lua modules, callback isolation and failed reload passed")

    def pointer(self, test_xdg):
        self.config.write_text("""
            local w=require("wadi")
            w.mouse {move="Super+Left", resize="Super+Right", focus_follows_mouse=true}
            w.layout {column_width_px=500}
        """)
        self.expect("configuration reloaded", self.key("r", shift=True))
        pointer = self.fixture("pointer")

        def send(command):
            offset = self.offset()
            print(command, file=pointer.stdin, flush=True)
            ready, _, _ = select.select([pointer.stdout], [], [], 3)
            if not ready or pointer.stdout.readline() != "ok\n":
                raise RuntimeError(f"virtual pointer failed on {command}")
            return offset

        x = self.last_x(1)
        second = self.last_x(2)
        send(f"warp {x + 150} 120")
        self.expect("focus=Some(WindowId(2))", send(f"warp {second + 150} 120"))
        self.expect("focus=Some(WindowId(1))", self.key("h"))
        entry = send(f"warp {x + 150} 120")
        self.expect("action Focus(WindowId(1))", entry)
        self.expect("render finished", entry)
        # Each move includes a Wayland round trip. River can stay idle until
        # the next management event, so synchronize with a no-op reload.
        move = self.offset()
        for _ in range(3):
            send("move 2 0")
        reload_start = self.key("r", shift=True)
        self.expect("configuration reloaded", reload_start)
        self.expect("render finished", reload_start)
        self.check_policy(move)
        print("pointer entry, keyboard override and policy-free motion passed")
        keyboard = Keyboard(self)
        keyboard.press("hold-super")
        send(f"warp {x + 150} 120")
        offset = send("left down")
        self.expect("pointer start WindowId(1) Move", offset)
        self.expect("render finished", offset)
        x = self.last_x(1)
        self.expect(f"x: {x + 90},", send("move 90 5"))
        self.expect(f"x: {x + 100},", send("move 10 0"))
        self.expect("cancelled=false", send("left up"))
        # The pointer is still inside the moved window. A plain click here
        # must reach it without initiating a second move.
        keyboard.press("release-super")
        offset = send("left down")
        self.expect("action Focus(WindowId(1))", offset)
        send("left up")
        if "pointer start" in self.path.read_text()[offset:]:
            raise RuntimeError("plain click started a new drag after releasing Super")
        keyboard.press("hold-super")
        self.expect("pointer start WindowId(1) Resize", send("right down"))
        self.expect("propose WindowId(1) 446x596", send("move -50 -100"))
        self.expect("cancelled=false", send("right up"))
        self.expect("pointer start WindowId(1) Move", send("left down"))
        self.expect("cancelled=true", self.key("2"))
        send("left up")
        keyboard.press("release-super")
        self.expect("focus=Some(WindowId(1))", self.key("1"))
        offset = self.key("space", shift=True)
        self.expect("action ToggleFloating", offset)
        self.expect("place WindowId(1)", offset)
        extra = self.start("foot", "-d", "error", "sleep", "60")
        self.expect("place WindowId(4)")
        x = self.last_x(4)
        keyboard.press("hold-super")
        send(f"warp {x + 120} 120")
        self.expect("pointer start WindowId(4) Resize", send("right down"))
        offset = self.offset()
        extra.terminate()
        self.expect("pointer end WindowId(4) cancelled=true", offset)
        send("right up")
        keyboard.press("release-super")
        self.expect("focus=Some(WindowId(1))", offset)
        print(
            "pointer move, resize, release, workspace switch and mid-drag close passed"
        )
        if test_xdg:
            self.drag_during_motion(send, keyboard)
        keyboard.close()

    def drag_during_motion(self, send, keyboard):
        centered = 'local w=require("wadi")\nw.layout {center_focused_column=true}\n'
        self.config.write_text(
            centered + 'w.animation {enabled=true, duration=1600, easing="linear"}'
        )
        self.expect("configuration reloaded", self.key("r", shift=True))
        client = self.fixture("xdg")
        self.check_rectangle("2266aa", 479, 240, 320, 240)
        send(f"warp {self.last_x(5) + 160} 320")

        def interrupt(key, button):
            start = self.key(key, shift=button == "right")
            self.expect("motion frame", start)
            keyboard.press("hold-super")
            trigger = "pointer start WindowId(5)"
            self.expect(trigger, send(f"{button} down"))
            self.expect("motion settled", start)
            # Compare the last placement before the press with real pixels
            # after the press. Frame timing can vary between runs.
            x = self.last_x(5, before=trigger) % 1280
            self.check_rectangle("2266aa", x, 240, 320, 240)
            return x

        def release(button):
            self.expect("cancelled=false", send(f"{button} up"))
            keyboard.press("release-super")

        x = interrupt("h", "left")
        send("move -60 0")
        self.check_rectangle("2266aa", x - 60, 240, 320, 240)
        release("left")
        x = interrupt("l", "right")
        send("move -64 -64")
        self.check_rectangle("2266aa", x - 32, 208, 320, 240)
        release("right")

        # Let the right edge of the work area constrain detachment.
        # Even the first delta must move the newly visible window.
        self.config.write_text(centered)
        self.expect("configuration reloaded", self.key("r", shift=True))
        self.expect("action ToggleFloating", self.key("space", shift=True))
        self.expect("place WindowId(5)", self.key("h"))
        self.check_rectangle("2266aa", 1114, 240, 166, 240)
        send(f"warp {self.last_x(5) + 75} 300")
        keyboard.press("hold-super")
        self.expect("pointer start WindowId(5) Move", send("left down"))
        self.check_rectangle("2266aa", 807, 240, 320, 240)
        send("move -40 0")
        self.check_rectangle("2266aa", 767, 240, 320, 240)
        release("left")
        self.expect("windows=2", self.key("q"))
        if client.wait(timeout=3) != 0:
            raise RuntimeError("drag fixture failed")
        print("mid-scroll move, interrupted floating resize and clipped drag passed")

    def window_rules(self):
        self.config.write_text("""
            local w = require("wadi")
            w.rule {app_id="wadi-test", floating=true, workspace=3, width=0.5}
            w.rule {app_id="wadi-test", title="Summary", height_px=300}
        """)
        self.expect("configuration reloaded", self.key("r", shift=True))
        offset = self.offset()
        ruled = self.start(
            "foot", "-d", "error", "-a", "wadi-test", "-T", "Summary", "sleep", "60"
        )
        self.expect("workspace=3", offset)
        self.expect("636x296", offset)
        self.expect("workspace=2", self.key("2", shift=True))
        offset = self.key("r", shift=True)
        self.expect("configuration reloaded", offset)
        self.expect("workspace=2", offset)
        self.expect("windows=2", self.key("q"))
        ruled.wait(timeout=3)
        self.expect("focus=Some(WindowId(1))", self.key("1"))
        print("app ID and title rules, workspace placement and manual override passed")

    def observers(self):
        self.config.write_text("""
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
        self.expect("configuration reloaded", self.key("r", shift=True))
        offset = self.offset()
        observed = self.start("foot", "-d", "error", "-a", "wadi-event", "sleep", "60")
        self.expect("windows=3", offset)
        self.expect("focus=Some(WindowId(1))", self.key("t"))
        self.expect("action Focus(WindowId(", self.key("u"))
        offset = self.key("q")
        self.expect("window_close observer failed", offset)
        self.expect("windows=2", offset)
        observed.wait(timeout=3)
        self.expect("focus=Some(WindowId(1))", self.key("t"))
        self.expect("windows=2", self.key("u"))
        print("window observers, focus by ID and stale target rejection passed")

    def negotiation(self):
        self.config.unlink()
        self.expect("configuration reloaded", self.key("r", shift=True))
        self.expect("workspace=4", self.key("4"))
        start = self.offset()
        client = self.fixture("xdg")

        def send(command):
            offset = self.offset()
            print(command, file=client.stdin, flush=True)
            return offset

        self.expect("content_width: 320, content_height: 240", start)
        self.check_rectangle("2266aa", 162, 240, 320, 240)
        offset = send("retitle")
        self.expect("render finished redraw=false", offset)
        self.check_policy(offset)
        if "propose " in self.path.read_text()[offset:]:
            raise RuntimeError("title change triggered a size proposal")
        parent = re.search(r"propose (WindowId\(\d+\))", self.path.read_text()[start:])[
            1
        ]
        offset = send("dialog")
        self.expect("764x428", offset)
        self.check_rectangle("e08723", 258, 146, 764, 428)
        offset = send("shrink")
        self.expect("content_width: 380, content_height: 180", offset)
        self.expect("render finished redraw=true", offset)
        self.check_rectangle("e08723", 450, 270, 380, 180)
        self.check_policy(offset)
        if "propose " in self.path.read_text()[offset:]:
            raise RuntimeError("unexpected proposal after client resize")
        offset = send("limits")
        self.expect("520x470", offset)
        self.check_rectangle("e08723", 380, 125, 520, 470)
        self.expect("764x428", send("clear-limits"))
        self.check_rectangle("e08723", 258, 146, 764, 428)
        if self.path.read_text()[offset:].count("propose ") != 2:
            raise RuntimeError("size hint change caused extra proposals")
        print("floating dialog min/max hints and restoring the preferred size passed")
        self.expect(f"focus=Some({parent})", self.key("q"))
        self.check_rectangle("2266aa", 162, 240, 320, 240)
        send("fullscreen")
        self.check_rectangle("2266aa", 0, 0, 1280, 720)
        send("restore")
        self.check_rectangle("2266aa", 162, 240, 320, 240)
        self.expect("windows=2", self.key("q"))
        if client.wait(timeout=3) != 0:
            raise RuntimeError("xdg-shell fixture failed")
        client = self.fixture("xdg", "--fullscreen")
        self.check_rectangle("2266aa", 0, 0, 1280, 720)
        send("restore")
        self.check_rectangle("2266aa", 162, 240, 320, 240)
        send("dialog")
        self.check_rectangle("e08723", 258, 146, 764, 428)
        self.expect("windows=3", send("close-parent"))
        self.check_rectangle("e08723", 258, 146, 764, 428)
        self.expect("windows=2", self.key("q"))
        if client.wait(timeout=3) != 0:
            raise RuntimeError("orphaned dialog fixture failed")
        self.expect("focus=Some(WindowId(1))", self.key("1"))
        print("actual dimensions, parent focus, clipping and client fullscreen passed")

    def late_configure(self):
        self.expect("workspace=4", self.key("4"))
        client = self.fixture("xdg")

        def step(expected):
            ready, _, _ = select.select([client.stdout], [], [], 5)
            if not ready or client.stdout.readline().strip() != expected:
                raise RuntimeError(f"slow client failed to reach {expected}")

        step("configured")
        self.check_rectangle("2266aa", 162, 240, 320, 240)
        print("hold", file=client.stdin, flush=True)
        step("armed")
        print(
            "deliberately delaying two configures, expect River timeouts",
            flush=True,
        )
        offset = self.key("minus")
        step("holding 557x696")
        self.expect("557x696", offset)
        self.check_rectangle("2266aa", 130, 240, 320, 240)
        # Another resize can arrive while the app is still painting. Keep
        # showing the old buffer in the latest slot until the app responds.
        self.expect("493x696", self.key("minus"))
        step("holding 493x696")
        self.check_rectangle("2266aa", 98, 240, 320, 240)
        print("resume", file=client.stdin, flush=True)
        self.check_rectangle("2266aa", 12, 12, 493, 696)
        self.expect("621x696", self.key("0"))
        self.check_rectangle("2266aa", 12, 12, 621, 696)
        proposed = re.findall(
            r"propose WindowId\(\d+\) (\d+x\d+)", self.path.read_text()[offset:]
        )
        if proposed != ["557x696", "493x696", "621x696"]:
            raise RuntimeError(
                f"unexpected proposals during timeout recovery: {proposed}"
            )
        self.expect("windows=2", self.key("q"))
        if client.wait(timeout=3) != 0:
            raise RuntimeError("slow client failed to close after recovery")
        self.expect("focus=Some(WindowId(1))", self.key("1"))
        print("coalesced configures, fallback frames and recovery passed")

    def widths(self, *args):
        _, dimensions, _, pixels = self.capture("-s", "1", *args).split(b"\n", 3)
        width, height = map(int, dimensions.split())
        stride = width * 3
        start = (height // 2) * stride
        row = pixels[start : start + stride]
        return [row.count(bytes.fromhex(c)) for c in self.colors]

    def output_loss(self):
        def randr(*args):
            return subprocess.check_output(
                ["wlr-randr", *args], env=self.env, timeout=3
            )

        outputs = json.loads(randr("--json"))
        offset = self.key("f")
        self.expect("action Fullscreen", offset)

        wait_for(lambda: max(self.widths()) > 1000, "fullscreen")
        [(active, color)] = [
            (o["name"], i)
            for o in outputs
            for i, count in enumerate(self.widths("-o", o["name"]))
            if count > 1000
        ]
        offset = self.offset()
        randr("--output", active, "--off")
        self.expect("outputs=1", offset)
        self.expect("place WindowId(1)", offset)
        # The old output may still exist inside River while disabled. Check
        # the actual scene, since the WM's own position cache can look right.
        wait_for(
            lambda: all(600 <= w <= 621 for w in self.widths()[1:]),
            "both half-width terminals on the remaining output",
        )
        offset = self.offset()
        randr(
            "--output",
            active,
            "--on",
            "--scale",
            "1.5",
            "--transform",
            "90",
            "--pos",
            "-600,-40",
        )
        self.expect("outputs=2", offset)
        self.expect("place WindowId(1)", self.key("o", shift=True))
        # 1280×720 rotated and scaled gives a logical width of 480.
        if not -600 <= self.last_x(1) < -120:
            raise RuntimeError(
                "placement escaped the reconnected negative-origin output"
            )
        wait_for(
            lambda: 200 <= self.widths("-o", active)[color] <= 225,
            "restored tile on the rotated output",
        )
        print("fullscreen output loss, reconnect, scale and rotation passed")

    def stop(self, split_outputs):
        self.expect("windows=1", self.key("q"))
        if split_outputs:
            self.expect("focus=Some(WindowId(2))", self.key("o"))
        self.expect("windows=0", self.key("q"))
        self.wm.terminate()
        if self.wm.wait(timeout=3) != 0:
            raise RuntimeError("SIGTERM did not stop Wadi cleanly")
        if "Protocol error" in self.path.read_text():
            raise RuntimeError("client reported a protocol error")
        print("spawn, reap and SIGTERM passed")

    def binding_reload(self):
        prefix = "local w=require('wadi')\n"
        self.config.write_text(
            prefix + "w.bind('Super+B', function() w.workspace(8) end)"
        )
        profile = self.root / "test profile" / "arrows.lua"
        profile.parent.mkdir()
        (profile.parent / "keys.lua").write_text("return 'Super+B'")
        profile.write_text(
            prefix + "w.bind(require('keys'), function() w.workspace(2) end)"
        )
        offset = self.offset()
        self.wm = self.start(WADI, "--config", profile, WAYLAND_DEBUG="client")
        # Check the trace format before making negative assertions about it.
        self.expect(".get_xkb_binding(", offset)
        self.expect(".get_pointer_binding(", offset)
        self.expect("render finished", offset)
        self.expect("workspace=2", self.key("b"))
        profile.unlink()
        self.expect(f"{profile.name} not found", self.key("r", shift=True))
        self.expect("workspace=1", self.key("1"))
        self.expect("workspace=2", self.key("b"))

        def reload_and_count(source, expected):
            profile.write_text(prefix + source)
            start = self.offset()
            self.wm.send_signal(signal.SIGHUP)
            self.expect("configuration reloaded", start)
            marker = self.path.read_text().rindex("configuration reloaded")
            self.expect("render finished redraw=false", marker)
            requests = [
                line
                for line in self.path.read_text()[start:].splitlines()
                if "-> " in line and "binding" in line
            ]
            if len(requests) != expected:
                raise RuntimeError(
                    f"expected {expected} binding requests, got {requests}"
                )

        shortcut = "w.bind('Super+B', function() w.workspace(3) end)"
        reload_and_count(shortcut, 0)
        self.expect("workspace=3", self.key("b"))
        extra = "w.bind('Super+A', function() w.workspace(4) end)\n"
        # Creating and enabling A shifts B's callback index in the new Lua VM.
        reload_and_count(extra + shortcut, 2)
        self.expect("workspace=4", self.key("a"))
        self.expect("workspace=3", self.key("b"))
        # Only the removed key and disabled button need destruction.
        reload_and_count(extra + "w.mouse {move=false}", 2)
        self.expect("workspace=4", self.key("a"))
        self.wm.terminate()
        if self.wm.wait(timeout=3) != 0:
            raise RuntimeError("unclean stop after binding reload")
        self.config.unlink()
        print(
            "explicit config, reload recovery and incremental binding requests passed"
        )

    def failed_log(self):
        self.config.write_text("require('wadi').layout {gaps = -2}")
        with open("/dev/full", "wb") as sink:
            self.wm = subprocess.Popen(
                [WADI], env=dict(self.env, WADI_TRACE="1"), stderr=sink
            )
        self.children.append(self.wm)
        client = self.fixture("xdg")
        ready, _, _ = select.select([client.stdout], [], [], 5)
        if not ready or client.stdout.readline() != "configured\n":
            raise RuntimeError("client stalled while diagnostics were unavailable")
        self.wm.send_signal(signal.SIGHUP)
        self.key("q")
        if client.wait(timeout=3) != 0:
            raise RuntimeError("close failed with unavailable diagnostics")
        self.key("Escape", shift=True)
        if self.wm.wait(timeout=3) != 0:
            raise RuntimeError("unclean stop with unavailable diagnostics")
        self.config.unlink()
        print("startup fallback, failed reload and input with full log device passed")

    def disconnected(self):
        def randr(*args):
            return subprocess.check_output(
                ["wlr-randr", *args], env=self.env, timeout=3
            )

        offset = self.offset()
        self.wm = self.start(WADI)
        self.expect("windows=0 outputs=2", offset)
        first, second = [o["name"] for o in json.loads(randr("--json"))]
        randr("--output", first, "--off", "--output", second, "--off")
        self.expect("windows=0 outputs=0", offset)
        client = self.fixture("xdg")
        self.expect("windows=1 outputs=0 seats=1 focus=None", offset)
        ready, _, _ = select.select([client.stdout], [], [], 3)
        if not ready or client.stdout.readline() != "configured\n":
            raise RuntimeError("unplugged client stalled before its first configure")
        offset = self.offset()
        randr(
            "--output",
            first,
            "--on",
            "--scale",
            "1",
            "--transform",
            "normal",
            "--pos",
            "0,0",
        )
        self.expect("windows=1 outputs=1 seats=1 focus=Some(WindowId(1))", offset)
        self.check_rectangle("2266aa", 162, 240, 320, 240)
        self.expect("windows=0 outputs=1", self.key("q"))
        if client.wait(timeout=3) != 0:
            raise RuntimeError("client did not recover after reconnect")
        self.wm.terminate()
        if self.wm.wait(timeout=3) != 0:
            raise RuntimeError("unclean stop after reconnect")
        print("initial configure with no outputs and focus after reconnect passed")

    def cleanup(self):
        for child in reversed(self.children):
            if child.poll() is None:
                child.terminate()
            try:
                child.wait(timeout=2)
            except subprocess.TimeoutExpired:
                child.kill()
                child.wait()
            for pipe in (child.stdin, child.stdout):
                if pipe is not None:
                    pipe.close()

    def run(self, options):
        try:
            self.start_clients()
            if options.keyboard:
                self.key_repeat(options.shell)
            self.arrow_bindings()
            self.motion()
            self.stacks_and_floats()
            self.fullscreen()
            self.workspaces()
            self.handoff(options.shell)
            if options.shell:
                self.panel_and_lock()
            self.lua_reload()
            if options.pointer:
                self.pointer(options.xdg)
            self.window_rules()
            self.observers()
            if options.xdg:
                self.negotiation()
            if options.late_configure:
                self.late_configure()
            if options.outputs:
                self.output_loss()
            self.stop(options.outputs)
            self.binding_reload()
            if options.xdg:
                self.failed_log()
            if options.outputs and options.xdg:
                self.disconnected()
        except Exception:
            print(self.path.read_text()[-4000:])
            raise
        finally:
            self.cleanup()


def exercise(env, root, options):
    probe = subprocess.check_output([WADI, "--probe"], env=env, text=True, timeout=5)
    print(probe, end="")
    if "river_window_manager_v1" not in probe:
        raise RuntimeError("missing manager interface")
    Session(env, root).run(options)


def small(example):
    """An example with windows of 320 x 200, so that all of them overlap."""
    line = "wm.snap_distance = 12\n"
    source = example.read_text()
    assert source.count(line) == 1
    return source.replace(line, line + """
wm.default_width = { pixels = 320 }
wm.default_height = { pixels = 200 }
""")


def floating_clients(env, root, profile):
    """Check actual overlap, input delivery and survival on two private outputs."""
    session = Session(env, root)
    examples = Path(__file__).resolve().parents[1] / "examples"
    received = ["", "", ""]

    def recipient(n):
        received[n - 1] += "a\n"
        keyboard.press("a")
        keyboard.press("return")
        wait_for(
            lambda: [(root / f"keys-{i}").read_text() for i in (1, 2, 3)] == received,
            f"terminal input histories {received}",
        )

    def pixels(output, samples):
        def matches():
            _, dimensions, _, data = session.capture("-o", output).split(b"\n", 3)
            width = int(dimensions.split()[0])
            # All three windows intersect y=160. Sample inside the content,
            # away from the terminal cursor, cell rounding and borders.
            for x, n in samples:
                start = (160 * width + x) * 3
                if not data.startswith(bytes.fromhex(session.colors[n - 1]) * 4, start):
                    return False
            return True

        return matches

    def reload(source, expected="configuration reloaded"):
        session.config.write_text(source)
        session.expect(expected, session.key("r", shift=True))

    try:
        session.start_clients(record_input=True)
        clients = session.children[-3:]
        keyboard = Keyboard(session)
        session.check_view([2, 3])
        recipient(3)
        shutil.copytree(examples / "plugins", session.config.parent / "plugins")
        source = small(examples / profile).replace("= 12", "= 0")
        reload(source)
        outputs = json.loads(subprocess.check_output(["wlr-randr", "--json"], env=env, timeout=3))
        names = [o["name"] for o in outputs]
        initial = [(60, 1), (100, 2), (200, 3)]
        wait_for(lambda: any(pixels(o, initial)() for o in names), "three overlapping clients")
        [active] = [o for o in names if pixels(o, initial)()]
        [remaining] = [o for o in names if o != active]
        recipient(3)
        session.key("h")
        wait_for(pixels(active, [(60, 1), (200, 2), (420, 3)]), "raised middle client")
        recipient(2)
        session.key("space")
        session.key("h", shift=True)
        wait_for(pixels(active, [(64, 2), (390, 3)]), "first move")
        reload('require("wadi.wm.missing").new()', "reload failed, keeping previous configuration")
        session.key("h", shift=True)
        wait_for(pixels(active, [(28, 2), (345, 3), (390, 3)]), "second move after rejection")
        reload(source.replace("= 0", "= 16"))
        wait_for(pixels(active, [(10, 2), (330, 3), (390, 3)]), "inclusive snap at 16")
        recipient(2)
        if any(c.poll() is not None for c in clients):
            raise RuntimeError("lost a terminal during reload")
        session.expect("windows=2", session.key("q"))
        clients[1].wait(timeout=3)
        survivors = [(60, 1), (200, 3)]
        wait_for(pixels(active, survivors), "successor after close")
        recipient(3)
        subprocess.run(["wlr-randr", "--output", active, "--off"], env=env, check=True, timeout=3)
        wait_for(pixels(remaining, survivors), "both survivors after output removal")
        recipient(3)
        session.key("h")
        wait_for(pixels(remaining, [(200, 1), (390, 3)]), "raised first survivor")
        recipient(1)
        session.expect("native scrolling recovered", session.key("Escape", shift=True, ctrl=True))
        session.check_view([1, 3])
        wait_for(lambda: all(600 <= w <= 621 for w in session.widths()[::2]), "two full tiles")
        recipient(1)
        session.expect("focus=Some(WindowId(3))", session.key("l"))
        recipient(3)
        session.key("Escape", shift=True)
        if session.wm.wait(timeout=3) != 0:
            raise RuntimeError("unclean handoff")
        start = session.offset()
        session.config.unlink()
        session.wm = session.start(WADI)
        session.expect("windows=2 outputs=1", start)
        session.check_view([1, 3])
        recipient(3)
        if any(clients[i].poll() is not None for i in (0, 2)):
            raise RuntimeError("lost a survivor during handoff")
        print(f"{profile} overlap, input recipients, snap, close, unplug, recovery and handoff passed")
    except Exception:
        print([(p.name, p.read_bytes()) for p in root.glob("keys-*")])
        print(session.path.read_text()[-4000:])
        raise
    finally:
        session.cleanup()


def policy_selection(env, root):
    session = Session(env, root)
    try:
        session.start_clients()
        clients = session.children[-3:]
        examples = Path(__file__).resolve().parents[1] / "examples"
        profile = small(examples / "floating-rust.lua")
        shutil.copytree(examples / "plugins", session.config.parent / "plugins")

        def reload(source):
            session.config.write_text(source)
            start = session.key("r", shift=True)
            session.expect("configuration reloaded", start)
            return start

        def position(x, start):
            session.expect(f"place WindowId(3) Frame {{ x: {x},", start)

        for name, source in [
            ("floating_rust", profile),
            ("floating", small(examples / "floating.lua")),
        ]:
            initial = source.replace("= 12", "= 0")
            start = reload(initial)
            session.expect("focus=Some(WindowId(3))", start)
            if name == "floating_rust":
                session.expect("propose WindowId(3) 316x196", start)
            session.expect("render finished", session.path.read_text().rindex("configuration reloaded"))
            # Foot may report content narrower than the proposal. Keep the
            # offset introduced by centering that content inside the target.
            content_offset = session.last_x(3) - 120
            for x in (88, 56, 24):
                position(content_offset + x, session.key("h", shift=True))
            snapped = initial.replace("= 0", "= 24")
            position(content_offset, reload(snapped))
            # The raw request was 24 even while the displayed position was zero.
            position(content_offset + 24, reload(initial))
            position(content_offset, reload(snapped))
            start = reload(snapped + '\nwadi.appearance {focused_border="#c88822"}\n')
            session.check_border(True, "c88822")
            if "policy proposal for replacement settings" in session.path.read_text()[start:]:
                raise RuntimeError("appearance edit recomputed placement")
            session.config.write_text(snapped + "\nwm['snap_' .. 'distnace'] = 3\n")
            start = session.key("r", shift=True)
            session.expect('has no option "snap_distnace"', start)
            position(content_offset + 32, session.key("l", shift=True))

        # Edit only the implementation, then only the name of the plugin.
        policy = session.config.parent / "plugins/floating/init.lua"
        original = policy.read_text()
        changed = original.replace("move_right = {32, 0}", "move_right = {48, 0}")
        assert changed != original
        policy.write_text(changed)
        position(content_offset + 120, reload(snapped))
        position(content_offset + 168, session.key("l", shift=True))
        assert 'plugin("floating")' in snapped
        snapped = snapped.replace('plugin("floating")', 'plugin("alternate")')
        alternate = policy.parent.with_name("alternate") / "init.lua"
        alternate.parent.mkdir()
        alternate.write_text(original)
        position(content_offset + 120, reload(snapped))
        position(content_offset + 152, session.key("l", shift=True))
        for bad, x in [
            ("return {", 184),
            (original.replace("initialize = function(live)", "initialize = function(live) error('bad init')"), 216),
        ]:
            alternate.write_text(bad)
            session.config.write_text(snapped.replace("Super+Shift+L", "Super+Shift+J"))
            start = session.key("r", shift=True)
            session.expect("reload failed, keeping previous configuration", start)
            position(content_offset + x, session.key("l", shift=True))
            if any(client.poll() is not None for client in clients):
                raise RuntimeError("client exited during Lua reload rejection")
        session.config.unlink()
        start = session.key("r", shift=True)
        session.expect("configuration reloaded", start)
        session.expect("propose WindowId(3) 621x696", start)
        session.check_view([2, 3])
        session.expect("focus=Some(WindowId(2))", session.key("h"))
        session.key("Escape", shift=True)
        if session.wm.wait(timeout=3) != 0:
            raise RuntimeError("unclean native manager handoff")
        explicit = root / "floating.lua"
        explicit.write_text(profile)
        start = session.offset()
        session.wm = session.start(WADI, "--config", explicit)
        session.expect("propose WindowId(3) 316x196", start)
        session.expect("focus=Some(WindowId(3))", start)
        session.key("space")
        session.expect("native scrolling recovered", session.key("Escape", shift=True, ctrl=True))
        session.check_view([2, 3])
        # Switch the same live clients to a tiny Lua policy. Reject its
        # replacement, then trigger the original VM's bound action.
        policy = root / "probe.lua"
        policy.write_text("""
            return {
                descriptor={id="probe", version=1, actions={"fail"}},
                initialize=function(live) assert(#live.windows==3) end,
                update=function(_, event)
                    if event.kind=="command" then error("active probe fault") end
                    return true
                end,
                propose=function(v)
                    local id, output = v.live.windows[1].id, v.live.outputs[1].id
                    return {hide_rest=true, active=output, focus=id,
                        targets={{id=id, output=output, x=0, y=0,
                                  width=400, height=300, border=0}}}
                end
            }
        """)
        explicit.write_text("""
            local w=require("wadi")
            w.use(w.lua("probe.lua"))
            w.bind("Super+Space",w.action("fail"))
        """)
        start = session.key("r", shift=True)
        session.expect("configuration reloaded", start)
        session.expect("focus=Some(WindowId(1))", start)
        policy.write_text(policy.read_text().replace("assert(#live.windows==3)", "error('bad candidate')"))
        start = session.key("r", shift=True)
        session.expect("reload failed, keeping previous configuration", start)
        start = session.key("space")
        session.expect("active probe fault", start)
        session.expect("native scrolling recovered", start)
        session.check_view([1, 2])
        session.expect("focus=Some(WindowId(2))", session.key("l"))
        if any(client.poll() is not None for client in clients):
            raise RuntimeError("a client exited during replacement")
        print("native, Rust floating and Lua selection, settings reload, rollback and recovery passed")
    except Exception:
        print(session.path.read_text()[-5500:])
        raise
    finally:
        session.cleanup()


def clipboard(env, root):
    """Use the same synthetic Foot selection source and sink as nested.py."""
    session = Session(env, root)
    socket = str(root / env["WAYLAND_DISPLAY"])
    copied, received = root / "copied", root / "received"

    try:
        session.wm = session.start(WADI)
        session.expect("outputs=2 seats=1")
        clients = []
        for n, role in enumerate(("source", "sink"), 1):
            clients.append(session.start(
                "foot", "-d", "error", "-o", "security.osc52=copy-enabled",
                "python3", "-B", "scripts/test-clipboard.py", root, role,
                WAYLAND_DISPLAY=socket, WADI_TEST_SOCKET=socket,
            ))
            session.expect(f"place WindowId({n})")
        wait_for(received.exists, "clipboard sink ready")
        keyboard = Keyboard(session)
        expected = b""
        for key, repetitions in (("a", 1), ("b", 16), ("c", 1)):
            copied.unlink(missing_ok=True)
            session.expect("focus=Some(WindowId(1))", keyboard.press("left"))
            keyboard.press(key)
            wait_for(copied.exists, "clipboard source wrote OSC 52")
            time.sleep(0.1)
            session.expect("focus=Some(WindowId(2))", keyboard.press("right"))
            for _ in range(repetitions):
                keyboard.press("paste")
                previous = len(expected)
                expected += key.encode() * (512 * 1024 if key == "c" else 8)
                if key == "c":
                    wait_for(lambda: received.stat().st_size > previous, "slow transfer started")
                    session.expect("propose WindowId(2) 685x696", keyboard.press("grow"))
                    if received.stat().st_size == len(expected):
                        raise RuntimeError("slow transfer finished before resize")
                wait_for(lambda: received.read_bytes() == expected, f"exact clipboard payload ({key}, {len(expected)} bytes)")
        clients[0].terminate()
        clients[0].wait(timeout=3)
        keyboard.press("paste")
        keyboard.press("a")
        wait_for(lambda: received.read_bytes() == expected + b"a", "cleared selection")
        print("Foot clipboard replacement, repeated paste, slow reader and source exit passed")
    except Exception:
        print(session.path.read_text()[-1600:])
        if received.exists():
            print("received", received.stat().st_size, received.read_bytes()[:32])
        raise
    finally:
        session.cleanup()


def private_session(test, *, river_debug=False, xwayland=False):
    with tempfile.TemporaryDirectory(prefix="wadi-", dir="/tmp") as tmp:
        root = Path(tmp)
        env = {
            "PATH": os.environ["PATH"],
            "HOME": tmp,
            "SHELL": "/bin/sh",
            "XDG_RUNTIME_DIR": tmp,
            "XDG_CONFIG_HOME": tmp,
            "LANG": "C.UTF-8",
            "WLR_BACKENDS": "headless",
            "WLR_RENDERER": "pixman",
            "WLR_HEADLESS_OUTPUTS": "2",
        }
        if xwayland:
            # Only River's init child knows the new X display number. The
            # environment above has no inherited DISPLAY or XAUTHORITY.
            env["LIBGL_ALWAYS_SOFTWARE"] = "1"
            command = [
                "river",
                "-c",
                'printf "%s\\n" "$DISPLAY" > "$XDG_RUNTIME_DIR/display"',
            ]
        else:
            command = ["river", "-no-xwayland", "-c", "true"]
        if river_debug:
            command.extend(["-log-level", "debug"])
        with subprocess.Popen(command, env=env) as river:
            try:
                wait_for(
                    lambda: any(p.is_socket() for p in root.glob("wayland-*")),
                    "private socket",
                )
                (socket,) = (p for p in root.glob("wayland-*") if p.is_socket())
                env["WAYLAND_DISPLAY"] = socket.name
                if xwayland:
                    display = root / "display"
                    wait_for(
                        lambda: (
                            display.is_file() and display.read_text().endswith("\n")
                        ),
                        "Xwayland display",
                    )
                    name = display.read_text().strip()
                    if not re.fullmatch(r":[0-9]+", name):
                        raise RuntimeError("River did not supply an Xwayland display")
                    env["DISPLAY"] = name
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
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--xdg", action="store_true", help="exercise xdg-shell negotiation and dialogs"
    )
    parser.add_argument(
        "--late-configure",
        action="store_true",
        help="deliberately trigger River configure timeouts with the xdg fixture",
    )
    parser.add_argument(
        "--keyboard", action="store_true", help="hold and interrupt repeating shortcuts"
    )
    parser.add_argument(
        "--pointer", action="store_true", help="use the virtual pointer fixture"
    )
    parser.add_argument(
        "--shell", action="store_true", help="test panel and lock surfaces"
    )
    parser.add_argument(
        "--outputs",
        action="store_true",
        help="reconfigure private outputs with wlr-randr",
    )
    parser.add_argument(
        "--clipboard", action="store_true", help="test private Foot clipboard transfers"
    )
    args = parser.parse_args()
    private_session(lambda env, root: exercise(env, root, args))
    private_session(policy_selection)
    if args.clipboard:
        private_session(clipboard)
    if args.outputs:
        for profile in ("floating-rust.lua", "floating.lua"):
            private_session(partial(floating_clients, profile=profile))
