"""Offline checks. None opens a device or starts a virtual machine."""
from io import BytesIO
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import run


class Lab(unittest.TestCase):
    def test_changed_image_never_launches(self):
        with TemporaryDirectory() as tmp, patch.object(run, "boot") as boot:
            base = Path(tmp)
            image = base / "base.qcow2"
            image.write_bytes(b"clean")
            (base / "manifest.json").write_text(json.dumps({"base": run.digest(image)}))
            image.write_bytes(b"modified")
            with self.assertRaisesRegex(ValueError, "image changed"):
                run.run(base, base / "logs")
            boot.assert_not_called()

    def test_failed_boot_reaps_child_and_discards_overlay(self):
        with TemporaryDirectory() as tmp, patch.object(run, "payload", return_value=("hash", "version")), \
                patch.object(run.subprocess, "run"), patch.object(run.subprocess, "Popen") as launch, \
                patch.object(run, "probe", side_effect=TimeoutError):
            child = launch.return_value.__enter__.return_value
            child.poll.return_value = None
            root = Path(tmp)
            with self.assertRaises(TimeoutError):
                run.boot(root, {"kernel": "test"}, root / "logs")
            child.kill.assert_called_once()
            child.wait.assert_called_once()
            self.assertFalse(launch.call_args.kwargs["cwd"].exists())
            self.assertTrue((root / "logs/qemu.log").is_file())

    def test_serial_failure_is_logged(self):
        with patch.object(run.socket, "socket") as serial:
            serial.recv.return_value = b"LAB FAILED 10\n"
            log = BytesIO()
            with self.assertRaisesRegex(RuntimeError, "LAB FAILED"):
                run.expect(serial, log, b"LAB READY")
            self.assertEqual(log.getvalue(), serial.recv.return_value)

    def test_qmp_events_do_not_count_as_confirmation(self):
        with patch.object(run.socket, "socket") as stream:
            stream.readline.side_effect = (b'{"event":"STOP"}', b'{"error":"failed"}')
            with self.assertRaisesRegex(RuntimeError, "failed"):
                run.command(stream, "stop")


if __name__ == "__main__":
    unittest.main()
