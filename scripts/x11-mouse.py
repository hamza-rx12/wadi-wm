"""An X11 window that captures the mouse as older games do.

"confine" grabs the pointer into the window. "aim" hides the cursor and puts it
back in the middle after every movement. Prints each movement from the middle.
"""
import ctypes
import sys

x = ctypes.CDLL("libX11.so.6")
P, L, I, U = ctypes.c_void_p, ctypes.c_ulong, ctypes.c_int, ctypes.c_uint
for name, result, *args in (
        ("XOpenDisplay", P, ctypes.c_char_p),
        ("XDefaultRootWindow", L, P),
        ("XCreateSimpleWindow", L, P, L, I, I, U, U, U, L, L),
        ("XSelectInput", I, P, L, ctypes.c_long),
        ("XMapWindow", I, P, L),
        ("XNextEvent", I, P, P),
        ("XCreateBitmapFromData", L, P, L, ctypes.c_char_p, U, U),
        ("XCreatePixmapCursor", L, P, L, L, P, P, U, U),
        ("XGrabPointer", I, P, L, I, U, I, I, L, L, L),
        ("XWarpPointer", I, P, L, L, I, I, U, U, I, I),
        ("XFlush", I, P)):
    f = getattr(x, name)
    f.restype, f.argtypes = result, args


class Motion(ctypes.Structure):
    _fields_ = [("type", I), ("serial", L), ("send_event", I), ("display", P), ("window", L),
                ("root", L), ("subwindow", L), ("time", L), ("x", I), ("y", I),
                ("x_root", I), ("y_root", I), ("state", U)]


PRESS, MOTION, W, H = 4, 6, 400, 300
aim = sys.argv[1] == "aim"
display = x.XOpenDisplay(None)
window = x.XCreateSimpleWindow(display, x.XDefaultRootWindow(display), 0, 0, W, H, 0, 0, 0xAA1122)
x.XSelectInput(display, window, 1 << 2 | 1 << 6)
x.XMapWindow(display, window)
bits = x.XCreateBitmapFromData(display, window, b"\0", 1, 1)
color = ctypes.create_string_buffer(16)
hidden = x.XCreatePixmapCursor(display, bits, bits, color, color, 0, 0)
event = ctypes.create_string_buffer(192)
grabbed = False


def middle():
    x.XWarpPointer(display, 0, window, 0, 0, 0, 0, W // 2, H // 2)
    x.XFlush(display)


while True:
    x.XNextEvent(display, event)
    motion = Motion.from_buffer(event)
    if motion.type == PRESS and not grabbed:
        result = x.XGrabPointer(display, window, 1, 1 << 2 | 1 << 6, 1, 1, window,
                                hidden if aim else 0, 0)
        grabbed = result == 0
        print("grab", result, flush=True)
        if aim:
            middle()
    elif motion.type == MOTION and grabbed:
        dx, dy = motion.x - W // 2, motion.y - H // 2
        print("moved", dx, dy, flush=True)
        if aim and (dx or dy):
            middle()
