"""Compare GTK 3 top-level and transient windows on private Wayland and X11 sessions."""

import argparse
import os
import select
import subprocess
import sys
from pathlib import Path

from headless import WADI, Session, private_session


def gtk_client(control):
    # Load GTK only in the child, after selecting the private display.
    root = Path(os.environ["XDG_RUNTIME_DIR"])
    socket = root / os.environ["WAYLAND_DISPLAY"]
    if not socket.is_socket() or str(socket) != os.environ.get("WADI_TEST_SOCKET"):
        raise RuntimeError("GTK fixture requires a private Wayland socket")
    import gi

    gi.require_version("Gtk", "3.0")
    gi.require_version("Gdk", "3.0")
    from gi.repository import Gdk, GLib, Gtk

    display = Gdk.Display.get_default()
    backend = os.environ["GDK_BACKEND"]
    if backend not in type(display).__name__.lower():
        raise RuntimeError(f"expected {backend}, got {display}")
    print(f"GTK backend {backend}", file=sys.stderr)

    def window(title, color):
        widget = Gtk.Window(title=title)
        widget.set_decorated(False)
        widget.set_default_size(300, 200)
        area = Gtk.DrawingArea()

        def paint(_, context):
            context.set_source_rgb(*(c / 255 for c in bytes.fromhex(color)))
            context.paint()
            return True

        area.connect("draw", paint)
        widget.add(area)
        widget.connect("key-press-event", on_key)
        return widget

    def open_dialog():
        child = window("Wadi test dialog", "3a5cd6")
        child.set_transient_for(parent)
        child.set_modal(True)
        child.show_all()
        return child

    def on_key(widget, event):
        target = "parent" if widget == parent else "dialog"
        print(f"GTK key {target} {Gdk.keyval_name(event.keyval)}", file=sys.stderr)
        if widget == parent and event.keyval == Gdk.KEY_Return:
            open_dialog()
            return True
        return False

    parent = window("Wadi test parent", "ac4420")
    parent.connect("destroy", lambda _: Gtk.main_quit())
    parent.show_all()
    if control:
        gi.require_version("GdkX11", "3.0")
        from gi.repository import GdkX11

        def destroy(widget):
            xid = GdkX11.X11Window.get_xid(widget.get_window())
            print(f"GTK destroying X11 window {xid}", file=sys.stderr)
            widget.destroy()
            return GLib.SOURCE_REMOVE

        # Without a manager there is no focus or close shortcut. Give
        # Xwayland time to register both windows, then close them in order.
        GLib.timeout_add(250, destroy, open_dialog())
        GLib.timeout_add(500, destroy, parent)
    Gtk.main()


def client_env(env, root):
    return {
        "WADI_TEST_SOCKET": str(root / env["WAYLAND_DISPLAY"]),
        "GDK_BACKEND": "x11" if "DISPLAY" in env else "wayland",
        "GSETTINGS_BACKEND": "memory",
        "NO_AT_BRIDGE": "1",
        "LIBGL_ALWAYS_SOFTWARE": "1",
    }


def xwayland_control(env, root):
    subprocess.run(
        [sys.executable, "-B", __file__, "--client", "control"],
        env={**env, **client_env(env, root)},
        check=True,
        timeout=5,
    )


def exercise(env, root):
    settings = client_env(env, root)
    backend = settings["GDK_BACKEND"]
    s = Session(env, root)
    s.config.write_text("""
        local w = require("wadi")
        w.rule {title="Wadi test parent", width_px=640}
        w.rule {has_parent=true, width_px=400, height_px=260}
    """)
    try:
        s.wm = s.start(WADI)
        s.expect("windows=0 outputs=2 seats=1")
        keyboard = s.fixture("keyboard")

        def expect_keyboard(reply):
            ready, _, _ = select.select([keyboard.stdout], [], [], 3)
            if not ready or keyboard.stdout.readline().strip() != reply:
                raise RuntimeError(f"test keyboard did not respond with {reply}")

        def send(key):
            offset = s.offset()
            print(key, file=keyboard.stdin, flush=True)
            expect_keyboard("ok")
            return offset

        expect_keyboard("ready")
        client = s.start(
            sys.executable, "-B", __file__, "--client", "managed", **settings
        )
        s.expect(f"GTK backend {backend}")
        s.expect("propose WindowId(1) 636x696")
        s.check_rectangle("ac4420", 12, 12, 636, 696)
        s.expect("propose WindowId(1) 572x696", send("shrink"))
        s.check_rectangle("ac4420", 12, 12, 572, 696)
        s.expect("GTK key parent Return", send("return"))
        s.expect("propose WindowId(2) 396x256")
        s.check_rectangle("3a5cd6", 442, 232, 396, 256)
        s.expect("GTK key dialog a", send("a"))
        s.expect("windows=1 outputs=2 seats=1 focus=Some(WindowId(1))", send("close"))
        s.check_rectangle("ac4420", 12, 12, 572, 696)
        s.expect("GTK key parent a", send("a"))
        s.expect("windows=0 outputs=2 seats=1 focus=None", send("close"))
        if client.wait(timeout=3) != 0:
            raise RuntimeError(f"GTK {backend} client failed")
        keys = [
            line
            for line in s.path.read_text().splitlines()
            if line.startswith("GTK key ")
        ]
        if keys != ["GTK key parent Return", "GTK key dialog a", "GTK key parent a"]:
            raise RuntimeError(f"unexpected keys delivered to GTK: {keys}")
        keyboard.stdin.close()
        if keyboard.wait(timeout=3) != 0:
            raise RuntimeError("test keyboard failed")
        s.wm.terminate()
        if s.wm.wait(timeout=3) != 0:
            raise RuntimeError("manager failed to release control")
        print(
            f"GTK {backend} title rule, resize, dialog, parent focus and close passed"
        )
    except Exception:
        print(s.path.read_text()[-3000:])
        raise
    finally:
        s.cleanup()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument(
        "--client", choices=["managed", "control"], help=argparse.SUPPRESS
    )
    mode.add_argument(
        "--xwayland", action="store_true", help="also test X11 via Xwayland"
    )
    mode.add_argument(
        "--xwayland-control",
        action="store_true",
        help="observe GTK window destruction on private Xwayland without a manager",
    )
    args = parser.parse_args()
    if args.client:
        gtk_client(args.client == "control")
    elif args.xwayland_control:
        private_session(xwayland_control, xwayland=True)
    else:
        private_session(exercise)
        if args.xwayland:
            private_session(exercise, xwayland=True)
