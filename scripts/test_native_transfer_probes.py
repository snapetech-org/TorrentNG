"""Deterministic tests for the diagnostic clock, identity and page collectors."""
import hashlib
from pathlib import Path
import socket
import struct
import sys
import tempfile
import threading
import time
import unittest
from types import SimpleNamespace

sys.path.insert(0, str(Path(__file__).resolve().parent))
import native_download_window_probe as download
import native_seed_trace as trace
import seed_phase_pages as pages


class TransferProbes(unittest.TestCase):
    def test_protocol_identities_and_piece_layers(self):
        data = b"a" * download.MIB + b"b" * download.MIB
        identities = set()
        for kind in ("v1", "hybrid", "v2"):
            outer, digest = download.metainfo(data, kind)
            identities.add(digest)
            wire = download.encode(outer["info"])
            expected = (hashlib.sha256(wire) if kind == "v2"
                        else hashlib.sha1(wire, usedforsecurity=False))
            self.assertEqual(expected.digest(), digest)
            if kind != "v1":
                root = outer["info"]["file tree"]["payload.bin"][""]["pieces root"]
                layer = outer["piece layers"][root]
                self.assertEqual(len(layer), 64)
                self.assertEqual(root, hashlib.sha256(layer).digest())
                self.assertNotEqual(layer[:32], layer[32:])
            self.assertEqual("pieces" in outer["info"], kind != "v2")
        self.assertEqual(len(identities), 3)

    def test_incomplete_merkle_tree_is_rejected(self):
        for leaves in ([], [bytes(32)] * 3):
            with self.assertRaises(RuntimeError):
                download.merkle(leaves)

    def test_cancel_pair_only_targets_future_block(self):
        wire, count, raced = trace.burst(0, 64, 1)
        self.assertTrue(raced)
        self.assertEqual(count, 8)
        self.assertEqual(wire[:34], trace.request(63) + trace.request(63, True))
        self.assertEqual(wire[34:], b"".join(map(trace.request, range(8))))
        wire, count, raced = trace.burst(56, 64, 1)
        self.assertFalse(raced)
        self.assertEqual(wire, b"".join(map(trace.request, range(56, 64))))

    def test_wire_coordinates(self):
        self.assertEqual(struct.unpack(">IBIII", trace.request(65)), (13, 6, 1, 16384, 16384))
        self.assertEqual(struct.unpack(">IBIII", trace.request(1, True)), (13, 8, 0, 16384, 16384))
        self.assertEqual(trace.percentile(list(reversed(range(100))), .99), 98)

    def test_receiver_verifies_reordered_payload_with_cancels(self):
        data = b"".join(bytes([k]) * download.BLOCK for k in range(64))
        expected = hashlib.sha256(data).hexdigest()
        def reply(k):
            return download.frame(7, struct.pack(">II", 0, k * download.BLOCK)
                                  + data[k * download.BLOCK:(k + 1) * download.BLOCK])

        for mode in ("clock", "live"):
            args = SimpleNamespace(mib=1, mode=mode, timeout=4, rate=128, cancel_every=8)
            with tempfile.TemporaryDirectory() as tmp:
                receiver, sender = socket.socketpair()
                with sender, receiver:
                    sender.settimeout(4)
                    receiver.settimeout(4)
                    def respond():
                        download.receive_exact(sender, 66 * 17)
                        sender.sendall(reply(63))
                        for k in range(63):
                            sender.sendall(reply(k))
                    worker = threading.Thread(target=respond)
                    worker.start()
                    row = trace.receive(receiver, args, time.monotonic(), expected, data[-download.BLOCK:],
                                        Path(tmp) / "copy")
                    worker.join(timeout=5)
                    self.assertFalse(worker.is_alive())
                    self.assertTrue(row["verified"])
                    self.assertEqual(row["blocks"], 64)
                    self.assertEqual(row["p99_late_ms"] is None, mode == "live")

    def test_present_bit_and_elf_offset(self):
        mapping = "001000-004000 r-xp 00005000 00:ff 100 /daemon"
        entries = struct.pack("=QQQ", 1 << 63, 1 << 62, (1 << 63) + 12345)
        self.assertEqual(pages.file_pages(mapping, entries, 4096), {5, 7})
        with self.assertRaises(RuntimeError):
            pages.file_pages(mapping, entries[:8], 4096)

    def test_ranges_merge_only_identical_contiguous_members(self):
        result = pages.PhasePages()
        result.members = {2: ["startup", "ready"], 3: ["startup", "ready"],
                          5: ["startup", "ready"], 6: ["ready"]}
        self.assertEqual(result.summary()["file_page_runs"],
                         [[2, 2, ["startup", "ready"]], [5, 1, ["startup", "ready"]], [6, 1, ["ready"]]])


if __name__ == "__main__":
    unittest.main()
