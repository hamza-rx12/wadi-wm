"""Synthetic OSC 52 producer and delayed PTY reader inside private Foot clients."""
import base64
import os
from pathlib import Path
import sys
import time
import tty

assert os.environ["WLR_BACKENDS"] == "headless"
assert os.environ["WAYLAND_DISPLAY"] == os.environ["WADI_TEST_SOCKET"]
root = Path(sys.argv[1])
tty.setraw(0)
if sys.argv[2] == "source":
    while key := os.read(0, 1):
        size = 512 * 1024 if key == b"c" else 8
        # Foot answers the question at the end once it has copied all of this.
        sys.stdout.buffer.write(b"\033]52;c;" + base64.b64encode(key * size) + b"\007\033[c")
        sys.stdout.flush()
        while os.read(0, 1) != b"c":
            pass
        (root / "copied").touch()
else:
    with (root / "received").open("wb", buffering=0) as out:
        while data := os.read(0, 4096):
            if data.startswith(b"c"):
                time.sleep(0.008)
            out.write(data)
