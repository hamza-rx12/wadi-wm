"""A GTK 3 window that opens a dialog on Return, for the nested tests.

It prints the keys it gets, so that a test sees which window had the focus.
"""
import os

import gi

gi.require_version("Gtk", "3.0")
gi.require_version("Gdk", "3.0")
from gi.repository import Gdk, Gtk  # noqa: E402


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


def on_key(widget, event):
    if event.keyval == Gdk.KEY_Super_L:  # Of a shortcut, whose other key never comes here.
        return False
    print("parent" if widget == parent else "dialog", Gdk.keyval_name(event.keyval), flush=True)
    if widget != parent or event.keyval != Gdk.KEY_Return:
        return False
    child = window("Wadi test dialog", "22bb33")
    child.set_transient_for(parent)
    child.set_modal(True)
    child.show_all()
    return True


# GTK would quietly take another display than the one under test.
assert os.environ["GDK_BACKEND"] in type(Gdk.Display.get_default()).__name__.lower()
parent = window("Wadi test parent", "aa1122")
parent.connect("destroy", lambda _: Gtk.main_quit())
parent.show_all()
Gtk.main()
