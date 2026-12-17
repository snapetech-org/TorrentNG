"""Keep the live accounting check separate from cached compatibility data."""
import struct
import unittest
from unittest.mock import patch

import native_seed_progress_control as probe


class ProgressTests(unittest.TestCase):
    info_hash = bytes(range(20))

    def test_collect_changes_only_notification_batching(self):
        self.assertEqual(probe.progress_environment(False, False), {})
        base = probe.progress_environment(False, True)
        self.assertEqual(base["TNG_STORAGE_SCATTER_READS"], "8")
        self.assertEqual(base["TNG_UPLOAD_TURN_WAKE"], "pulse")
        self.assertNotIn("TNG_UPLOAD_REFILL_WAIT", base)
        self.assertEqual(probe.progress_environment(True, True), dict(base, TNG_UPLOAD_PROGRESS="window"))

    def test_native_detail_waits_for_bytes_and_pause(self):
        original = dict(info_hash=self.info_hash.hex(), state="seeding", uploaded=0)
        pending = dict(original, uploaded=probe.seed.BLOCK)
        paused = dict(pending, state="paused")
        with patch.object(probe.seed, "api_json", side_effect=[original, pending, paused]) as api, \
                patch.object(probe.time, "sleep") as sleep:
            probe.wait_total(123, self.info_hash, probe.seed.BLOCK, paused=True)
            self.assertEqual(sleep.call_count, 2)
            api.assert_called_with(123, "/api/v1/torrents/" + self.info_hash.hex())

    def test_compatibility_snapshot_uses_its_own_schema(self):
        row = dict(hash=self.info_hash.hex(), state="pausedUP", uploaded=42)
        with patch.object(probe.seed, "api_json", return_value=[row]) as api:
            probe.wait_total(123, self.info_hash, 42, paused=True, qbit_snapshot=True)
            api.assert_called_once_with(123, "/api/qb/v2/torrents/info?hashes=" + self.info_hash.hex())

    def test_wrong_torrent_or_impossible_total_is_a_failure(self):
        valid = dict(info_hash=self.info_hash.hex(), state="seeding", uploaded=1)
        for bad in [dict(uploaded=2), dict(uploaded=True), dict(uploaded=-1), dict(info_hash="stale")]:
            with patch.object(probe.seed, "api_json", return_value=dict(valid, **bad)):
                with self.assertRaises(RuntimeError):
                    probe.wait_total(123, self.info_hash, 1)

    def test_block_payload_and_coordinates_are_checked(self):
        content = bytes(probe.seed.BLOCK)
        for body in (bytes([0]), struct.pack(">BII", 7, 0, 1) + content,
                     struct.pack(">BII", 7, 0, 0) + content[:-1] + bytes([1])):
            with patch.object(probe.trace, "read_message", return_value=body):
                with self.assertRaises(RuntimeError):
                    probe.receive(unittest.mock.Mock(), content, 0)


if __name__ == "__main__":
    unittest.main()
