"""The server-only test needs an independent restoration signal."""

import errno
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
