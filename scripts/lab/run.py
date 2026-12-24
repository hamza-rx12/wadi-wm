"""Run bounded, offline cold boots of a private Wadi lab guest."""
import json
from pathlib import Path
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import tomllib

from build import HERE, REPO, digest, image


def payload(tmp):
    files = tmp / "artifacts"
    files.mkdir()
    shutil.copy(REPO / "target/release/wadi", files)
    subprocess.run(["cc", "-O2", "-Wall", "-Wextra", "-Werror", HERE / "pattern.c",
                    "-lEGL", "-lGLESv2", "-o", files / "pattern"], check=True)
    (files / "SHA256SUMS").write_text("".join(
        f"{digest(files / name)}  {name}\n" for name in ("wadi", "pattern")))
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
        if not data or len(received) > 1 << 20 or b"LAB FAILED" in received or time.monotonic() >= deadline:
            raise RuntimeError(f"missing {marker!r}: {received[-400:]!r}")
    return received


def check_pixels(stream, path, blank):
    row = bytes(2400) if blank else bytes.fromhex("ff0000") * 400 + bytes.fromhex("0000ff") * 400
    expected = b"P6\n800 600\n255\n" + row * 600
    for _ in range(25):
        command(stream, "screendump", filename=str(path))
        if path.read_bytes() == expected:
            return
        time.sleep(.1)
    raise RuntimeError(f"unexpected pixels in {path}")


def probe(process, tmp, logs, kernel, artifact, version):
    with (logs / "serial.log").open("wb", buffering=0) as log, \
            connect(tmp / "serial", process) as serial, connect(tmp / "qmp", process) as qmp, \
            qmp.makefile("rwb") as stream:
        if "QMP" not in json.loads(stream.readline()):
            raise RuntimeError("missing QMP greeting")
        command(stream, "qmp_capabilities")
        if not command(stream, "query-kvm")["enabled"]:
            raise RuntimeError("KVM unavailable")
        command(stream, "cont")
        boot = expect(serial, log, b"LAB READY")
        for token in (f"LAB KERNEL {kernel}", f"LAB ARTIFACT {artifact}",
                      "LAB RENDERER llvmpipe", "\tconnected\tVirtual-1", "wadi: OK", "pattern: OK"):
            if token.encode() not in boot:
                raise RuntimeError(f"missing guest evidence: {token}")
        if f"wadi {version}".encode() not in boot.splitlines():
            raise RuntimeError(f"expected Wadi {version}")
        check_pixels(stream, logs / "pattern.ppm", False)
        serial.sendall(b"blank\n")
        expect(serial, log, b"LAB BLANK")
        check_pixels(stream, logs / "blank.ppm", True)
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


def boot(base, manifest, logs):
    start = time.monotonic()
    logs.mkdir()
    with tempfile.TemporaryDirectory(prefix="wadi-vm-", dir="/tmp") as work:
        tmp = Path(work)
        artifact, version = payload(tmp)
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
            "root=/dev/vda rw rootwait console=ttyS0 quiet init=/usr/lib/systemd/systemd "
            "systemd.log_target=console systemd.unit=lab.service wadi.lab=1",
        ]
        with (logs / "qemu.log").open("wb") as log, subprocess.Popen(
                args, cwd=tmp, env={"PATH": "/usr/bin", "HOME": work}, stdin=subprocess.DEVNULL,
                stdout=log, stderr=log) as process:
            try:
                probe(process, tmp, logs, manifest["kernel"], artifact, version)
            finally:
                if process.poll() is None:
                    process.kill()
                    process.wait(timeout=5)
    if tmp.exists():
        raise RuntimeError("VM scratch directory still exists")
    print(f"PASS {logs} {time.monotonic()-start:.2f}s {artifact}", flush=True)


def run(base, logs):
    if logs.is_relative_to(REPO):
        raise ValueError("keep logs outside the checkout")
    manifest = json.loads((base / "manifest.json").read_text())
    logs.mkdir(mode=0o700)
    for index in (1, 2):
        if digest(base / "base.qcow2") != manifest["base"] or digest(base / "vmlinuz") != manifest["boot"]:
            raise ValueError("guest image changed")
        boot(base, manifest, logs / str(index))
    if digest(base / "base.qcow2") != manifest["base"]:
        raise ValueError("guest base changed after second boot")
    print("PASS pristine base after two cold boots")


if __name__ == "__main__":
    run(*(Path(arg).resolve() for arg in sys.argv[1:]))
