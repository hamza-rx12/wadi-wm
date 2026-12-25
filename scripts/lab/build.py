"""Build a small, offline Arch appliance from verified package files."""
import gzip
import hashlib
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[1]
KERNEL = "7.3.6-arch1-2"
MODULES = Path("/usr/lib/modules") / KERNEL


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def output(*args):
    return subprocess.check_output(args, text=True).strip()


def sources():
    files = {Path("/usr/bin") / name for name in
             "bash kmod mkfifo udevadm stty sleep mount modetest sha256sum sync uname seatd setpriv".split()}
    files.update(Path("/usr/lib") / name for name in (
        "systemd/systemd", "systemd/systemd-executor", "libEGL.so.1", "libGLESv2.so.2", "libEGL_mesa.so.0",
        "dri/swrast_dri.so", "libinput.so.10", "libseat.so.1", "libxkbcommon.so.0",
        "libgbm.so.1", "gbm/dri_gbm.so", "dri/virtio_gpu_dri.so"))
    files.update(Path("/usr/lib").glob("libgallium-*.so"))
    for path in list(files):
        for line in output("ldd", path).splitlines():
            if "not found" in line:
                raise RuntimeError(line)
            match = re.search(r"(/\S+) \(0x", line)
            if match:
                dep = Path(match[1])
                files.add(dep.parent.resolve() / dep.name)
    files.update([Path("/usr/lib/os-release"), Path("/usr/share/glvnd/egl_vendor.d/50_mesa.json"),
                  MODULES / "vmlinuz"])
    for line in output("modprobe", "-S", KERNEL, "--show-depends", "virtio_gpu").splitlines():
        if line.startswith("insmod "):
            files.add(Path(line.split()[1]).resolve())
    files.add(Path("/usr/lib/udev/rules.d/60-input-id.rules"))
    for folder in ("libinput", "xkeyboard-config-2"):
        files.update(p for p in (Path("/usr/share") / folder).rglob("*") if p.is_file())
    files.add(MODULES / "kernel/drivers/virtio/virtio_input.ko.zst")
    return files


def verify(files):
    # Trust the local pacman database, never arbitrary host configs or home files.
    paths = {p.resolve(strict=True) for p in files}
    if any(not p.is_relative_to("/usr") for p in paths):
        raise ValueError("unexpected source outside /usr")
    owners = sorted(set(output("pacman", "-Qqo", *paths).splitlines()))
    packages = output("pacman", "-Q", *owners).splitlines()
    expected = {}
    for package in packages:
        db = Path("/var/lib/pacman/local") / package.replace(" ", "-")
        with gzip.open(db / "mtree", "rt") as mtree:
            for line in mtree:
                if "sha256digest=" in line:
                    expected[line.split()[0][1:]] = line.split("sha256digest=")[1].split()[0]
    for path in paths:
        if digest(path) != expected.get(str(path)):
            raise ValueError(f"pacman digest mismatch: {path}")
    return packages


def image(path, root, size):
    with path.open("xb") as disk:
        disk.truncate(size)
    subprocess.run(["mkfs.ext4", "-q", "-F", "-d", root, path], check=True)


def build(dest):
    if dest.is_relative_to(REPO):
        raise ValueError("keep guest images outside the checkout")
    files = sources()
    packages = verify(files)
    dest.mkdir(mode=0o700, parents=True)
    with tempfile.TemporaryDirectory(dir=dest) as tmp:
        root = Path(tmp) / "root"
        for name in ("dev", "proc", "sys", "run", "tmp", "root", "var", "payload", "etc/systemd/system"):
            (root / name).mkdir(parents=True, exist_ok=True)
        for name, target in (("lib", "usr/lib"), ("lib64", "usr/lib"), ("bin", "usr/bin"),
                             ("usr/lib/systemd/systemd-udevd", "../../bin/udevadm"),
                             ("usr/share/X11/xkb", "../xkeyboard-config-2"),
                             ("usr/lib64", "lib"), ("usr/bin/sh", "bash"), ("usr/bin/insmod", "kmod")):
            (root / name).parent.mkdir(parents=True, exist_ok=True)
            (root / name).symlink_to(target)
        for source in files:
            target = root / source.relative_to("/") if source.name != "vmlinuz" else dest / "vmlinuz"
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(source, target)
            target.chmod(0o755 if source.stat().st_mode & 0o111 else 0o644)
        (root / "tmp").chmod(0o1777)
        (root / "etc/passwd").write_text("root:x:0:0:root:/root:/bin/bash\n"
                                       "wadi:x:1000:1000:wadi:/tmp:/bin/bash\n")
        (root / "etc/group").write_text("root:x:0:\nwadi:x:1000:\n")
        (root / "etc/machine-id").touch()
        shutil.copyfile(HERE / "guest.sh", root / "guest.sh")
        shutil.copyfile(HERE / "lab.service", root / "etc/systemd/system/lab.service")
        raw = Path(tmp) / "base.raw"
        image(raw, root, 24 << 30)
        subprocess.run(["qemu-img", "convert", "-f", "raw", "-O", "qcow2",
                        raw, dest / "base.qcow2"], check=True)
    (dest / "base.qcow2").chmod(0o400)
    info = dict(kernel=KERNEL, packages=packages, boot=digest(dest / "vmlinuz"),
                base=digest(dest / "base.qcow2"))
    (dest / "manifest.json").write_text(json.dumps(info, indent=2) + "\n")
    print(dest, info["base"])


if __name__ == "__main__":
    build(Path(sys.argv[1]).resolve())
