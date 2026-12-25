"""Read and resize a 3D guest's consoles over private VNC sockets.

QEMU cannot take a screendump of a console that the guest's GPU drew.
Only the parts of RFC 6143 that QEMU needs are here.
"""
from contextlib import contextmanager
import socket
import struct
import time


def read(sock, size):
    data = bytearray()
    while len(data) < size:
        part = sock.recv(size - len(data))
        if not part:
            raise RuntimeError("VNC connection closed")
        data += part
    return bytes(data)


@contextmanager
def console(path):
    with socket.socket(socket.AF_UNIX) as sock:
        sock.settimeout(5)
        sock.connect(str(path))
        read(sock, 12)
        sock.sendall(b"RFB 003.008\n")
        if 1 not in read(sock, read(sock, 1)[0]):
            raise RuntimeError("VNC wants a password")
        sock.sendall(b"\1")
        if read(sock, 4) != bytes(4):
            raise RuntimeError("VNC refused the connection")
        sock.sendall(b"\1")
        width, height = struct.unpack(">HH", read(sock, 4))
        read(sock, 16)
        read(sock, struct.unpack(">I", read(sock, 4))[0])
        yield sock, width, height


def capture(path, target):
    """Write one full frame as the PPM that a screendump would produce."""
    with console(path) as (sock, width, height):
        # 32-bit little endian, so each pixel arrives as blue, green, red, 0.
        sock.sendall(struct.pack(">B3x4B3H3B3x", 0, 32, 24, 0, 1, 255, 255, 255, 16, 8, 0))
        sock.sendall(struct.pack(">BxHi", 2, 1, 0))
        sock.sendall(struct.pack(">BBHHHH", 3, 0, 0, 0, width, height))
        frame = bytearray(width * height * 3)
        left = width * height
        while left > 0:
            if read(sock, 1) != b"\0":
                raise RuntimeError("unexpected VNC message")
            for _ in range(struct.unpack(">xH", read(sock, 3))[0]):
                x, y, w, h, encoding = struct.unpack(">HHHHi", read(sock, 12))
                if encoding:
                    raise RuntimeError("unexpected VNC encoding")
                data = read(sock, w * h * 4)
                rgb = bytearray(w * h * 3)
                rgb[0::3], rgb[1::3], rgb[2::3] = data[2::4], data[1::4], data[0::4]
                for row in range(h):
                    start = 3 * ((y + row) * width + x)
                    frame[start:start + 3 * w] = rgb[3 * w * row:3 * w * (row + 1)]
                left -= w * h
    target.write_bytes(b"P6\n%d %d\n255\n" % (width, height) + frame)


def resize(path, width, height):
    """Tell the guest how large this monitor is. Zero unplugs it."""
    with console(path) as (sock, _, _):
        # QEMU ignores a size it already assumes, and it assumes zero at first.
        for w, h in ((800, 600), (width, height)):
            sock.sendall(struct.pack(">BxHHBx", 251, w, h, 1))
            sock.sendall(struct.pack(">IHHHHI", 0, 0, 0, w, h, 0))
            # The guest driver can lose a change that follows too closely.
            time.sleep(.2)
        # A request answered afterwards proves the message was handled.
        sock.sendall(struct.pack(">BBHHHH", 3, 0, 0, 0, 1, 1))
        read(sock, 1)
