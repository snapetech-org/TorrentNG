"""The server-only test needs an independent restoration signal."""

import errno
import json
import os
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import qualify_power as testbed


class Power(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.local = Path(work.name)
        self.volume = self.local / "volume"
        self.volume.mkdir()
        self.data = bytes(262144)

    def run_scratch(self, live=True):
        testbed.scratch(self.local, self.volume, self.data, live)

    def test_invalid_checkpoint_rejected_before_opening_volume(self):
        record = {
            "name": "tng-power-" + "a" * 24,
            "hash": "0" * 40,
            "payload": "1" * 64,
        }
        (self.local / "ready").touch()
        for field, value in [
            ("name", ".."),
            ("name", "/"),
            ("name", "elsewhere"),
            ("hash", "a/b"),
            ("payload", None),
        ]:
            (self.local / "checkpoint.json").write_text(
                json.dumps({**record, field: value})
            )
            with (
                self.subTest(field=field, value=value),
                self.assertRaisesRegex(RuntimeError, "Invalid checkpoint"),
            ):
                testbed.recover(None, self.local, self.volume)

    @unittest.skipUnless(os.name == "posix", "Linux lab symlink checks")
    def test_valid_checkpoint_cannot_redirect_through_symlink(self):
        name = "tng-power-" + "e" * 24
        (self.local / "ready").touch()
        testbed.checkpoint(self.local, name, "f" * 40, b"example")
        (self.volume / name).symlink_to(self.local, target_is_directory=True)
        with self.assertRaisesRegex(RuntimeError, "Unexpected share"):
            testbed.recover(None, self.local, self.volume)

    def test_refuses_stale_acknowledgement(self):
        (self.local / "restored").touch()
        with self.assertRaisesRegex(RuntimeError, "Unexpected restoration"):
            self.run_scratch()
        self.assertFalse((self.local / "ready").exists())

    def test_neither_mode_can_pass_by_timeout(self):
        for live in (True, False):
            with (
                self.subTest(live=live),
                patch.object(testbed.time, "monotonic", side_effect=[0, 1, 302]),
                patch.object(testbed.time, "sleep"),
                self.assertRaisesRegex(RuntimeError, "No confirmed restoration"),
            ):
                self.run_scratch(live)
            (self.volume / "uncommitted.bin").unlink()
            (self.local / "ready").unlink()

    def test_interrupted_scratch_handle_still_requires_restoration(self):
        def fail_after_ready(_fd):
            if (self.local / "ready").exists():
                raise OSError(errno.EAGAIN, "interrupted handle")

        def ack(_seconds):
            self.assertTrue((self.local / "ready").exists())
            (self.local / "restored").touch()

        with (
            patch.object(
                testbed, "synced", side_effect=lambda p, value: p.write_bytes(value)
            ),
            patch.object(testbed.os, "fsync", side_effect=fail_after_ready),
            patch.object(testbed.time, "sleep", side_effect=ack) as signal,
        ):
            self.run_scratch()
            signal.assert_called_once()
