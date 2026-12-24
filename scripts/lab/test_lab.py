"""Offline checks. None opens a device or starts a virtual machine."""
from io import BytesIO
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import heads
import run
import seat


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

    def test_direct_requires_updated_guest(self):
        with patch.object(run.socket, "socket") as serial:
            serial.recv.return_value = b"LAB READY"
            with self.assertRaisesRegex(RuntimeError, "rebuild the guest"):
                run.direct_probe(serial, None, BytesIO(), None)
            serial.sendall.assert_not_called()

    def test_second_host_must_fail_for_busy_device(self):
        with patch.object(run.socket, "socket") as serial:
            serial.recv.side_effect = (b"LAB START 1", b"LAB BUSY REJECTED\nLAB BLUE 1")
            with self.assertRaisesRegex(RuntimeError, "acquisition failure"):
                run.direct_probe(serial, None, BytesIO(), None)

    def test_input_requires_updated_guest(self):
        with patch.object(run.socket, "socket") as serial:
            serial.recv.return_value = b"LAB READY"
            with self.assertRaisesRegex(RuntimeError, "H02"):
                run.input_probe(serial, None, BytesIO(), None)
            serial.sendall.assert_not_called()

    def test_focus_transfer_and_seat_reactivation_differ(self):
        self.assertTrue(seat.focused(["focus 4"]))
        self.assertFalse(seat.focused(["focus 4"], fresh=True))
        self.assertTrue(seat.focused(["focus 4", "blur", "focus 0"], fresh=True))
        self.assertFalse(seat.focused(["focus 0", "blur"]))

    def test_tap_rejects_leaks_and_repeats(self):
        tap = ["key Pressed", "key Released"]
        seat.check_tap([[], []], [tap, []], 0)
        for after in ([tap, tap], [tap * 2, []], [tap[:1], []], [[], tap]):
            with self.assertRaisesRegex(RuntimeError, "unexpected keyboard"):
                seat.check_tap([[], []], after, 0)

    def test_display_changes_stay_on_private_bus(self):
        with patch.object(heads.subprocess, "run") as call:
            heads.connector("unix:path=/tmp/lab/display", 1, False)
            args = call.call_args.args[0]
            self.assertIn("--address=unix:path=/tmp/lab/display", args)
            self.assertIn("/org/qemu/Display1/Console_1", args)
            self.assertEqual(args[-2:], ["0", "0"])

    def test_fullscreen_rejects_stale_borders_and_bad_dimensions(self):
        header = b"P6\n800 600\n255\n"
        blue = bytes.fromhex("2266aa") * (800 * 600)
        self.assertTrue(heads.pixels_match("full", header + blue))
        self.assertFalse(heads.pixels_match("full", header + blue[:-3]))
        self.assertFalse(heads.pixels_match("full", header + bytes.fromhex("70cac0") + blue[3:]))

    def test_qmp_events_do_not_count_as_confirmation(self):
        with patch.object(run.socket, "socket") as stream:
            stream.readline.side_effect = (b'{"event":"STOP"}', b'{"error":"failed"}')
            with self.assertRaisesRegex(RuntimeError, "failed"):
                run.command(stream, "stop")


if __name__ == "__main__":
    unittest.main()
