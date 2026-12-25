"""Run bounded, offline cold boots of a private Wadi lab guest."""
from contextlib import nullcontext
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import tempfile
import time
import tomllib

import heads
import mouse
import seat
from build import HERE, REPO, digest, image


def payload(tmp, profile=None):
    files = tmp / "artifacts"
    files.mkdir()
    shutil.copy(REPO / "target/release/wadi", files)
    subprocess.run(["cc", "-O2", "-Wall", "-Wextra", "-Werror", HERE / "pattern.c",
                    "-lEGL", "-lGLESv2", "-o", files / "pattern"], check=True)
    if profile in ("input", "ipc", "embedded"):
        shutil.copy(REPO / "target/release/wadi-nested", files)
        shutil.copy(REPO / "target/release/examples/test-xdg", files)
        shutil.copy(HERE / "input.sh", files)
        if profile in ("ipc", "embedded"):
            (files / "mode").write_text(profile + "\n")
    if profile == "direct":
        shutil.copy(REPO / "target/release/wadi-direct", files)
        shutil.copy(REPO / "target/release/examples/test-xdg", files)
        shutil.copy(HERE / "direct.sh", files)
    names = sorted(p.name for p in files.iterdir())
    (files / "SHA256SUMS").write_text("".join(
        f"{digest(files / name)}  {name}\n" for name in names))
    image(tmp / "artifacts.raw", files, 32 << 20)
    version = tomllib.loads((REPO / "Cargo.toml").read_text())["package"]["version"]
    return digest(files / "wadi"), version


def connect(path, process):
    deadline = time.monotonic() + 8
    while time.monotonic() < deadline and process.poll() is None:
        sock = socket.socket(socket.AF_UNIX)
        sock.settimeout(5)
        try:
            sock.connect(str(path))
            return sock
        except (FileNotFoundError, ConnectionRefusedError):
            sock.close()
            time.sleep(.05)
    raise RuntimeError(f"cannot connect to {path.name}")


def command(stream, name, **args):
    stream.write(json.dumps(dict(execute=name, arguments=args)).encode() + b"\n")
    stream.flush()
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        reply = json.loads(stream.readline())
        if "event" in reply:
            continue
        if "return" not in reply:
            raise RuntimeError(reply)
        return reply["return"]
    raise TimeoutError(f"QMP timed out: {name}")


def expect(serial, log, marker):
    received = bytearray()
    deadline = time.monotonic() + 30
    while marker not in received:
        serial.settimeout(max(.1, deadline - time.monotonic()))
        data = serial.recv(8192)
        log.write(data)
        received.extend(data)
        if marker == b"LAB INPUT READY" and b"LAB READY" in received:
            raise RuntimeError("rebuild the guest with H02 support in a fresh directory")
        if marker == b"LAB START 1" and b"LAB READY" in received:
            raise RuntimeError("rebuild the guest with H01 support in a fresh directory")
        if not data or len(received) > 1 << 20 or b"LAB FAILED" in received or time.monotonic() >= deadline:
            raise RuntimeError(f"missing {marker!r}: {received[-400:]!r}")
    return received


def client_pixels(color):
    stripe = bytes.fromhex(color) * 320 + bytes(480 * 3)
    return stripe * 240 + bytes(800 * 360 * 3)


def check_pixels(stream, path, rgb):
    expected = b"P6\n800 600\n255\n" + rgb
    for _ in range(25):
        command(stream, "screendump", filename=str(path))
        if path.read_bytes() == expected:
            return
        time.sleep(.1)
    raise RuntimeError(f"unexpected pixels in {path}")


def input_probe(serial, stream, log, logs, address=None, mode=None, profile=None):
    boot = expect(serial, log, b"LAB INPUT READY")

    def control(action):
        serial.sendall(action.encode() + b"\n")
        return expect(serial, log, b"LAB ACK").decode().replace("\r", "")

    def qmp(name, **args):
        return command(stream, name, **args)

    if profile == "mouse":
        mouse.exercise(address, mode, control, qmp, logs)
    elif address:
        heads.exercise(address, mode, control, qmp, logs, profile == "resume")
    else:
        seat.exercise(control, qmp, logs)
    serial.sendall(b"quit\n")
    return boot


def direct_probe(serial, stream, log, logs):
    result = bytearray()
    for n in (1, 2):
        result.extend(expect(serial, log, f"LAB START {n}".encode()))
        serial.sendall(b"start\n")
        start = expect(serial, log, f"LAB BLUE {n}".encode())
        if b"LAB BUSY REJECTED" not in start or b"ResourceBusy" not in start:
            raise RuntimeError("missing acquisition failure")
        result.extend(start)
        check_pixels(stream, logs / f"blue-{n}.ppm", client_pixels("2266aa"))
        for action, marker, color in (("repaint", "PURPLE", "8844dd"),
                                      ("unmap", "UNMAPPED", None),
                                      ("map", "REMAPPED", "8844dd"),
                                      ("close", "CLOSED", None)):
            serial.sendall(f"{action}\n".encode())
            result.extend(expect(serial, log, f"LAB {marker} {n}".encode()))
            rgb = client_pixels(color) if color else bytes(800 * 600 * 3)
            check_pixels(stream, logs / f"{marker.lower()}-{n}.ppm", rgb)
        serial.sendall(b"quit\n")
        released = expect(serial, log, f"LAB RELEASED {n}".encode())
        flips = [line for line in released.splitlines() if line.startswith(b"flip ")]
        if flips != [f"flip callbacks={count}".encode() for count in (0, 1, 1, 0, 1, 0)]:
            raise RuntimeError(f"unexpected completion order: {flips}")
        result.extend(released)
        serial.sendall(b"next\n")
    return result


def probe(process, tmp, logs, kernel, artifact, version, profile, address, exercise):
    with (logs / "serial.log").open("wb", buffering=0) as log, \
            connect(tmp / "serial", process) as serial, connect(tmp / "qmp", process) as qmp, \
            qmp.makefile("rwb") as stream:
        if "QMP" not in json.loads(stream.readline()):
            raise RuntimeError("missing QMP greeting")
        command(stream, "qmp_capabilities")
        if not command(stream, "query-kvm")["enabled"]:
            raise RuntimeError("KVM unavailable")
        command(stream, "cont")
        boot = bytearray()
        if profile == "direct":
            boot = direct_probe(serial, stream, log, logs)
        elif profile == "input" or address:
            boot = input_probe(serial, stream, log, logs, address, profile, exercise)
        boot.extend(expect(serial, log, b"LAB READY"))
        for token in (f"LAB KERNEL {kernel}", f"LAB ARTIFACT {artifact}",
                      "LAB RENDERER llvmpipe", "\tconnected\tVirtual-1", "wadi: OK", "pattern: OK"):
            if token.encode() not in boot:
                raise RuntimeError(f"missing guest evidence: {token}")
        if f"wadi {version}".encode() not in boot.splitlines():
            raise RuntimeError(f"expected Wadi {version}")
        row = bytes.fromhex("ff0000") * 400 + bytes.fromhex("0000ff") * 400
        check_pixels(stream, logs / "pattern.ppm", row * 600)
        serial.sendall(b"blank\n")
        expect(serial, log, b"LAB BLANK")
        check_pixels(stream, logs / "blank.ppm", bytes(800 * 600 * 3))
        serial.sendall(b"disconnect\n")
        expect(serial, log, b"LAB DISPLAY OFFLINE")
        serial.sendall(b"recover\n")
        expect(serial, log, b"LAB EXITED")
        command(stream, "stop")
        if command(stream, "query-status")["status"] != "paused":
            raise RuntimeError("guest did not pause")
        command(stream, "quit")
        if process.wait(timeout=10) != 0:
            raise RuntimeError("unexpected QEMU exit")


def boot(base, manifest, logs, profile=None, exercise=None):
    start = time.monotonic()
    logs.mkdir()
    with tempfile.TemporaryDirectory(prefix="wadi-vm-", dir="/tmp") as work:
        tmp = Path(work)
        artifact, version = payload(tmp, profile)
        subprocess.run(["qemu-img", "create", "-q", "-f", "qcow2", "-F", "qcow2",
                        "-b", base / "base.qcow2", tmp / "run.qcow2"], check=True)
        args = [
            "qemu-system-x86_64", "-no-user-config", "-nodefaults", "-no-reboot", "-S",
            "-machine", "q35,accel=kvm", "-cpu", "host", "-smp", "4", "-m", "4096",
            "-display", "none", "-nic", "none", "-device", "virtio-gpu-pci,xres=800,yres=600",
            "-drive", "if=virtio,format=qcow2,file=run.qcow2",
            "-drive", "if=virtio,format=raw,readonly=on,file=artifacts.raw",
            "-serial", "unix:serial,server=on,wait=off", "-qmp", "unix:qmp,server=on,wait=off",
            "-kernel", base / "vmlinuz", "-append",
            "root=/dev/vda rw rootwait console=ttyS0 vt.global_cursor_default=0 quiet init=/usr/lib/systemd/systemd "
            "systemd.log_target=console systemd.unit=lab.service wadi.lab=1",
        ]
        if profile in ("input", "ipc", "embedded"):
            args.extend(["-device", "virtio-keyboard-pci", "-device",
                         "virtio-mouse-pci" if exercise == "mouse" else "virtio-tablet-pci"])
        multi = profile in ("ipc", "embedded")
        with heads.display(tmp) if multi else nullcontext() as address:
            env = {"PATH": "/usr/bin", "HOME": work}
            if multi:
                args[args.index("-display") + 1] = "dbus,gl=off,addr=" + address
                args[args.index("-device") + 1] += ",id=lab,max_outputs=2"
                if "QEMU_MODULE_DIR" in os.environ:
                    env["QEMU_MODULE_DIR"] = os.environ["QEMU_MODULE_DIR"]
            with (logs / "qemu.log").open("wb") as log, subprocess.Popen(
                    args, cwd=tmp, env=env, stdin=subprocess.DEVNULL,
                    stdout=log, stderr=log) as process:
                try:
                    probe(process, tmp, logs, manifest["kernel"], artifact, version, profile, address, exercise)
                finally:
                    if process.poll() is None:
                        process.kill()
                        process.wait(timeout=5)
    if tmp.exists():
        raise RuntimeError("VM scratch directory still exists")
    print(f"PASS {logs} {time.monotonic()-start:.2f}s {artifact}", flush=True)


def run(base, logs, profile=None):
    if logs.is_relative_to(REPO):
        raise ValueError("keep logs outside the checkout")
    manifest = json.loads((base / "manifest.json").read_text())
    logs.mkdir(mode=0o700)
    for index in (1, 2):
        if digest(base / "base.qcow2") != manifest["base"] or digest(base / "vmlinuz") != manifest["boot"]:
            raise ValueError("guest image changed")
        mode = ("ipc", "embedded")[index-1] if profile in ("outputs", "resume", "mouse") else profile
        boot(base, manifest, logs / str(index), mode, profile)
    if digest(base / "base.qcow2") != manifest["base"]:
        raise ValueError("guest base changed after second boot")
    print("PASS pristine base after two cold boots")


if __name__ == "__main__":
    import argparse
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("base", type=Path)
    parser.add_argument("logs", type=Path)
    modes = parser.add_mutually_exclusive_group()
    for name in ("direct", "input", "outputs", "resume", "mouse"):
        modes.add_argument("--" + name, dest="profile", action="store_const", const=name)
    args = parser.parse_args()
    run(args.base.resolve(), args.logs.resolve(), args.profile)
