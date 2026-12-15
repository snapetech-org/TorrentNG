"""Checks for the four-torrent, same-daemon memory comparison."""
from contextlib import redirect_stderr
import io
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import native_seed_multitorrent as probe


def transfer(start, end):
    return dict(first_payload_sample=dict(monotonic=start, cpu_ns=start * 100),
                payload_complete_sample=dict(monotonic=end, cpu_ns=end * 100))


class MultiTorrent(unittest.TestCase):
    def test_cpu_spans_union_but_memory_counts_only_common_payload(self):
        rows = [transfer(2, 5), transfer(3, 7), transfer(0, 6), transfer(1, 9)]
        samples = [(1, {"Pss": 90}), (3, {"Pss": 18}), (4, {"Pss": 22}), (8, {"Pss": 75})]
        self.assertEqual(probe.active_window(rows, samples), (0, 9, 900, 2, [18, 22]))

    def test_no_partial_or_serial_service_as_concurrent_memory(self):
        rows = [transfer(1, 6)] * 3
        samples = [(2, {"Pss": 90})]
        for transfers in (rows, rows + [transfer(7, 9)], rows + [transfer(3, 5)]):
            with self.assertRaises(RuntimeError):
                probe.active_window(transfers, samples)

    def test_requires_balanced_rounds_and_three_distinct_executables(self):
        with tempfile.TemporaryDirectory() as scratch, redirect_stderr(io.StringIO()):
            root = Path(scratch)
            args = [str(root / "measurements.jsonl")]
            for name in ("ordinary", "ordered", "rtorrent"):
                path = root / name
                path.touch(mode=0o700)
                args.extend(["--" + name, str(path)])
            self.assertEqual(probe.parse_args(args).repeats, 4)
            self.assertFalse(probe.parse_args(args).lean)
            self.assertTrue(probe.parse_args(args + ["--lean"]).lean)
            for invalid in (args + ["--repeats", "6"], args[:-1] + [args[2]], args[:-1] + [scratch]):
                with self.assertRaises(SystemExit):
                    probe.parse_args(invalid)
            Path(args[0]).touch()
            with self.assertRaises(SystemExit):
                probe.parse_args(args)


if __name__ == "__main__":
    unittest.main()
