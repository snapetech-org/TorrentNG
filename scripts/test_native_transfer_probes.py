"""Deterministic tests for the diagnostic clock, identity and page collectors."""
from concurrent.futures import ThreadPoolExecutor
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
import seed_phase_symbols as symbols


class TransferProbes(unittest.TestCase):
    def test_daemon_ports_are_distinct_and_avoid_active_listeners(self):
        with socket.socket() as other, tempfile.TemporaryDirectory() as tmp:
            other.bind(("127.0.0.1", 0))
            listener = other.getsockname()[1]
            session = download.Session(Path(tmp) / "client")
            self.assertEqual(len({listener, session.peer, session.api_port}), 3)
            self.assertEqual(len({listener, *trace.seed.client_ports()}), 3)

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

    def test_seed_serves_retries_after_last_distinct_block(self):
        verified = threading.Event()
        ih = b"h" * 20
        data = b"x" * (8 * download.MIB)
        count = len(data) // download.BLOCK
        with socket.socket() as listen, socket.socket() as peer:
            listen.bind(("127.0.0.1", 0))
            listen.listen(1)
            peer.settimeout(8)
            peer.connect(listen.getsockname())
            conn, _ = listen.accept()
            with conn, ThreadPoolExecutor(max_workers=1) as pool:
                deadline = time.monotonic() + 10
                result = pool.submit(download.serve, conn, data, ih, 0, 32, deadline, verified.is_set)
                peer.sendall(b"\x13BitTorrent protocol" + bytes(8) + ih + b"p" * 20)
                self.assertEqual(download.receive_exact(peer, 68)[28:48], ih)
                for kind in [5, 20, 1]:
                    self.assertEqual(trace.read_message(peer, deadline)[0], kind)
                for start in range(0, count, 8):
                    peer.sendall(trace.burst(start, count, 0)[0])
                    for _ in range(8):
                        self.assertEqual(trace.read_message(peer, deadline)[0], 7)
                peer.sendall(trace.request(0))
                self.assertEqual(trace.read_message(peer, deadline)[9:], data[:download.BLOCK])
                verified.set()
                row = result.result(timeout=5)
                self.assertEqual(row["requests_after_full_send"], 1)
                self.assertEqual(row["requests"], count + 1)

    def test_present_bit_and_elf_offset(self):
        mapping = "001000-004000 r-xp 00005000 00:ff 100 /daemon"
        entries = struct.pack("=QQQ", 1 << 63, 1 << 62, (1 << 63) + 12345)
        self.assertEqual(pages.file_pages(mapping, entries, 4096), {5, 7})
        with self.assertRaises(RuntimeError):
            pages.file_pages(mapping, entries[:8], 4096)

    def test_fairness_excludes_partial_final_window_and_reports_stalls(self):
        rows = [dict(seconds=1.1, quarter_blocks=[10, 10, 0, 3, 7]),
                dict(seconds=1.8, quarter_blocks=[10, 0, 0, 1, 7, 1, 1, 1])]
        result = trace.common_service(rows)
        self.assertEqual([r["jain"] for r in result], [1.0, .5, None, .8])
        self.assertEqual([r["idle_peers"] for r in result], [0, 1, 2, 0])
        self.assertEqual(trace.common_service([dict(seconds=.249, quarter_blocks=[1])]), [])

    def test_elf_load_bias_and_symbol_aliases_do_not_double_count(self):
        headers = " LOAD 0x2000 0x3000 0x3000 0x5000 0x5000 R E 0x1000"
        table = "3000 1a00 T top::main\n3000 1200 t other::alias\n4900 0100 t other::tail"
        spans = list(symbols.symbol_spans(table, list(symbols.executable_segments(headers))))
        self.assertEqual(spans, [(0x2000, 0x3a00, "top::main")])
        result = symbols.coverage(dict(page_size=4096, distinct_pages=2,
            file_page_runs=[[2, 1, ["start"]], [3, 1, ["end"]]],
            samples={"start": {"new_pages": 1}, "end": {"new_pages": 1}}), spans)
        self.assertEqual(result["start"]["symbol_bytes"], 4096)
        self.assertEqual(result["end"]["symbol_bytes"], 0xa00)

    def test_ranges_merge_only_identical_contiguous_members(self):
        result = pages.PhasePages()
        result.members = {2: ["startup", "ready"], 3: ["startup", "ready"],
                          5: ["startup", "ready"], 6: ["ready"]}
        self.assertEqual(result.summary()["file_page_runs"],
                         [[2, 2, ["startup", "ready"]], [5, 1, ["startup", "ready"]], [6, 1, ["ready"]]])


if __name__ == "__main__":
    unittest.main()
