"""Deterministic tests for the diagnostic clock, identity and page collectors."""
from concurrent.futures import ThreadPoolExecutor
import copy
import hashlib
import json
import os
from pathlib import Path
import socket
import struct
import sys
import tempfile
import threading
import time
import unittest
from unittest.mock import patch
from types import SimpleNamespace

sys.path.insert(0, str(Path(__file__).resolve().parent))
import native_download_window_probe as download
import native_seed_trace as trace
import native_seed_sweep as sweep
import native_seed_stall as stall
import native_seed_refill_control as refill
import seed_trace_report as live
import seed_phase_pages as pages
import seed_phase_symbols as symbols


class TransferProbes(unittest.TestCase):
    def test_refill_cli_preserves_the_socket_receiver_for_each_policy(self):
        receiver = refill.receive
        self.assertTrue(callable(receiver))

        def check_trial(options, _folder):
            self.assertIs(refill.receive, receiver)
            self.assertTrue(options.next_turn)
            self.assertIs(options.turn_cycle, flag == "--credit-refill")
            self.assertIs(options.turn_pulse, flag != "--credit-refill")
            self.assertIs(options.pair_frames, flag == "--credit-refill")
            self.assertIs(options.credit_refill, flag == "--credit-refill")
            self.assertEqual(options.rcvlowat, 8)
            self.assertIs(options.gather_refill, flag == "--gather-refill")
            self.assertIs(options.overlap_refill, flag == "--overlap-refill")
            return {}

        with tempfile.TemporaryDirectory() as path:
            for flag in (None, "--gather-refill", "--overlap-refill", "--credit-refill"):
                args = ["probe", sys.executable, path, "--rcvlowat", "8",
                        "--turn-cycle" if flag == "--credit-refill" else "--turn-pulse"]
                if flag == "--credit-refill":
                    args.extend(["--pair-frames", "--scatter", "16"])
                if flag:
                    args.append(flag)
                with patch.object(sys, "argv", args), patch("builtins.print"), patch.object(
                        refill, "trial", side_effect=check_trial) as run:
                    refill.main()
                    run.assert_called_once()

    def test_multiple_shrinking_windows_preserve_each_receiver(self):
        size = refill.fixture_size(32)
        first = dict(verified=True, sha256="expected", verified_bytes=size, window=32,
                     cancels=7, late_replies=1, fragments=7, serial=32, serial_max_ms=9.5, half_close=True)
        other = dict(first, serial_max_ms=19.0, late_replies=0)
        result = refill.combine([first, other], "expected", size, 32)
        self.assertEqual([result[k] for k in ("active_peers", "verified_bytes", "cancels", "late_replies",
                                             "fragments", "serial", "serial_max_ms")],
                         [2, size * 2, 14, 1, 14, 64, 19.0])
        self.assertEqual(result["receivers"], [first, other])
        self.assertEqual(first["serial"], 32)
        for override in (dict(sha256="wrong"), dict(half_close=False), dict(verified=False), dict(verified_bytes=size-1),
                         dict(fragments=6), dict(serial=31), dict(cancels=6), dict(late_replies=8)):
            with self.assertRaises(ValueError):
                refill.combine([first, {**other, **override}], "expected", size, 32)

    def test_split_refill_rejects_valid_bytes_from_unsent_half(self):
        sent = []
        peer = SimpleNamespace(sendall=sent.append)
        half = refill.WINDOW // 2
        block = refill.seed.BLOCK
        reply = struct.pack(">BII", 7, 0, half * block) + bytes(block)
        with patch.object(trace, "read_message", return_value=reply):
            with self.assertRaisesRegex(ValueError, "Unsolicited"):
                refill.exercise(peer, bytes(refill.fixture_size(refill.WINDOW)), time.monotonic() + 10, split_refill=True)
        self.assertEqual(sent, [b"".join(trace.request(i) for i in range(half))])

    def test_split_refill_allows_out_of_order_replies_after_second_burst(self):
        sent = []
        peer = SimpleNamespace(sendall=sent.append)
        half = refill.WINDOW // 2
        block = refill.seed.BLOCK
        replies = [struct.pack(">BII", 7, 0, index * block) + bytes(block) for index in (1, half, 1)]
        with patch.object(trace, "read_message", side_effect=replies):
            with self.assertRaisesRegex(ValueError, "repeated"):
                refill.exercise(peer, bytes(refill.fixture_size(refill.WINDOW)), time.monotonic() + 10, split_refill=True)
        self.assertEqual(len(sent), 3)
        self.assertEqual(sent[1], b"".join(trace.request(i) for i in range(half, refill.WINDOW - 1))
                         + trace.request(refill.ROUNDS * refill.WINDOW))
        self.assertEqual(sent[2], trace.request(refill.ROUNDS * refill.WINDOW, cancel=True))

    def test_paired_control_separates_neighbors_and_keeps_spare_last(self):
        sent = []
        with patch.object(refill, "receive", side_effect=TimeoutError), self.assertRaises(TimeoutError):
            refill.exercise(SimpleNamespace(sendall=sent.append), bytes(refill.fixture_size(32)),
                            time.monotonic() + 10, pair_frames=True)
        indices = [*range(0, 31, 2), *range(1, 31, 2), refill.ROUNDS * 32]
        self.assertEqual(sent, [b"".join(trace.request(i) for i in indices)])

    def test_deep_refill_cancels_the_spare_across_a_piece_boundary(self):
        sent = []
        peer = SimpleNamespace(sendall=sent.append)
        window = 96
        size = refill.fixture_size(window)
        self.assertEqual(size, 11 * trace.MIB)
        self.assertEqual(refill.fixture_size(refill.WINDOW), 4 * trace.MIB)
        # First half drain, a reply from the second piece, then a duplicate.
        block = refill.seed.BLOCK
        replies = [struct.pack(">BII", 7, piece, offset) + bytes(block)
                   for piece, offset in [(0, 0), (1, block), (1, block)]]
        with patch.object(trace, "read_message", side_effect=replies):
            with self.assertRaisesRegex(ValueError, "repeated"):
                refill.exercise(peer, bytes(size), time.monotonic() + 10,
                                split_refill=True, window=window)
        spare = refill.ROUNDS * window
        self.assertEqual(sent, [
            b"".join(trace.request(i) for i in range(48)),
            b"".join(trace.request(i) for i in range(48, 95)) + trace.request(spare),
            trace.request(spare, cancel=True),
        ])
        with self.assertRaisesRegex(ValueError, "Fixture"):
            refill.exercise(peer, bytes(4 * trace.MIB), time.monotonic() + 10, window=window)

    def test_stall_requires_the_matching_servers_transmit_queue(self):
        client = SimpleNamespace(getsockname=lambda: ("127.0.0.1", 0xb),
                                 getpeername=lambda: ("127.0.0.1", 0xc))
        rows = ("sl local_address rem_address st tx_queue:rx_queue\n"
                "0: 0100007F:000B 0100007F:000C 01 000000FF:00000010\n"
                "1: 0100007F:000C 0100007F:000A 01 00000001:00000003\n")
        with patch.object(Path, "read_text", return_value=rows):
            with self.assertRaises(RuntimeError):
                stall.server_backlog(client)
        rows += "2: 0100007F:000C 0100007F:000B 01 00003000:00000010\n"
        with patch.object(Path, "read_text", return_value=rows):
            self.assertEqual(stall.server_backlog(client), 12288)

    def test_spread_pieces_wraps_once_without_missing_or_repeating_blocks(self):
        for pieces, peers in [(4, 4), (13, 3), (16, 4)]:
            starts = [trace.first_piece(i, peers, pieces) for i in range(peers)]
            self.assertEqual(len(set(starts)), peers)
            total = pieces * trace.seed.PIECE // trace.seed.BLOCK
            for piece in starts:
                order = []
                for sent in range(0, total, trace.BURST):
                    index = (piece * trace.seed.PIECE // trace.seed.BLOCK + sent) % total
                    wire, count, race = trace.burst(index, total, 0)
                    self.assertEqual(count, trace.BURST)
                    self.assertFalse(race)
                    for _, _, p, off, _ in struct.iter_unpack(">IBIII", wire):
                        order.append((p * trace.seed.PIECE + off) // trace.seed.BLOCK)
                self.assertEqual(sorted(order), list(range(total)))
        with self.assertRaises(ValueError):
            trace.first_piece(0, 5, 4)


    def test_global_cap_requires_active_mode_even_when_stored_value_matches(self):
        item = {"api_port": 1234}
        with patch.object(trace.urllib.request, "urlopen") as put, patch.object(trace.seed, "api_json") as read:
            read.return_value = dict(upload_limit=4096, speed_limits_mode=False)
            with self.assertRaisesRegex(RuntimeError, "not enabled"):
                trace.set_limit(item, 4096, None)
            self.assertEqual(json.loads(put.call_args.args[0].data),
                             dict(upload_limit=4096, speed_limits_mode=True))
            read.return_value["speed_limits_mode"] = True
            trace.set_limit(item, 4096, None)
            read.return_value = dict(upload_limit=4096)
            trace.set_limit(item, 4096, "ab" * 20)
            self.assertEqual(json.loads(put.call_args.args[0].data), dict(upload_limit=4096))

    def test_observed_rates_drop_partial_and_transition_intervals(self):
        rows = [dict(seconds=1.26, quarter_blocks=[32, 10, 128, 77, 32, 1])] * 2
        changes = [dict(at_s=.25, confirmed_s=.26, mib_s=16), dict(at_s=.875, confirmed_s=.90, mib_s=4)]
        phases = trace.observed_rates(rows, changes, 4)
        self.assertEqual([p["delivered_mib_s"] for p in phases], [4, 16, 4])
        self.assertEqual([p["complete_intervals"] for p in phases], [1, 1, 1])
        changes[0]["confirmed_s"] = .55
        self.assertIsNone(trace.observed_rates(rows, changes, 4)[1]["delivered_mib_s"])

    def test_live_summary_preserves_idle_quarters_and_checks_rounds(self):
        peers = [dict(verified=True, blocks=64, seconds=.56, quarter_blocks=[31, 32, 1], p99_ms=9),
                 dict(verified=True, blocks=64, seconds=.75, quarter_blocks=[0, 24, 35, 5], p99_ms=15)]
        rows = [dict(client=label, kind="torrentngd", binary_sha256=label, fixture_sha256="test",
                     ready_together=True, mode="live", limit=4, mib=1, join_ms=0, cancel_every=0,
                     changes=[], anon=False, share=False, paced=False, fair=False, client_cpus="1-4",
                     verified=True, peers=copy.deepcopy(peers), common_service=trace.common_service(peers),
                     session_cpu_ns=125000000, session_cpu_s_gib=64)
                for label in ("old", "new", "new", "old")]
        labels = ["old", "new"]
        # A stable new mode is valid, a mislabeled switch in any round is not.
        for mode in ("turn_round", "turn_batch", "turn_pulse"):
            trial = copy.deepcopy(rows)
            for row in trial:
                if row["client"] == "new":
                    row.update(next_turn=True, **{mode: True})
            live.report(trial, labels, 2)
            for change in ({mode: False}, {mode: 1}, {"turn_deadline": True},
                           {"next_turn": False}, {"window_progress": True},
                           {"turn_batch": True, "turn_round": True}):
                broken = copy.deepcopy(trial)
                broken[1].update(change)
                with self.assertRaises(ValueError):
                    live.report(broken, labels, 2)
        found = live.report(rows, labels, 2)["clients"]["new"]
        self.assertEqual((found["gaps"], found["intervals"], found["worst_peer_p99_ms"]), (2, 4, 15))
        for patch in (dict(rcvlowat=4), dict(rcvlowat=True), dict(rcvlowat=5),
                      dict(overlap_refill=True), dict(overlap_refill=1),
                      dict(gather_refill=1), dict(gather_refill=True, overlap_refill=True),
                      dict(refill_wait=True), dict(refill_wait=1), dict(scatter=8), dict(scatter=True),
                      dict(hybrid_nowait=True), dict(miss_prefetch=True),
                      dict(join_ms=1), dict(request_lag_ms=100), dict(torrent_limit=True),
                      dict(limit=16), dict(client="new"), dict(fair=True),
                      dict(verified=False), dict(unpaced=True), dict(wide=True), dict(process={}),
                      dict(next_turn=True), dict(next_turn=True, wide=True),
                      dict(turn_deadline=True), dict(next_turn=True, turn_deadline=1),
                      dict(seed_slots=True), dict(retained=True), dict(drain=True), dict(handoff="wake"), dict(handoff=True),
                      dict(scatter_nowait=True), dict(scatter_nowait=1), dict(resident=True), dict(recent=True), dict(spread_pieces=True), dict(common_service=[]), dict(session_cpu_ns=1),
                      dict(fixture_sha256="changed"), dict(client_cpus="0"), dict(mode="clock")):
            broken = copy.deepcopy(rows)
            broken[0].update(patch)
            with self.assertRaises(ValueError):
                live.report(broken, labels, 2)
        rows[0]["peers"][0]["quarter_blocks"][1] = 30
        with self.assertRaises(ValueError):
            live.report(rows, labels, 2)

    def test_live_ratios_pair_rotated_clients_and_separate_collective_pauses(self):
        peers = [dict(verified=True, blocks=64, seconds=.76, quarter_blocks=[0, 25, 32, 7], p99_ms=7),
                 dict(verified=True, blocks=64, seconds=.78, quarter_blocks=[0, 0, 35, 29], p99_ms=18)]
        rows = [dict(client=label, kind="torrentngd", binary_sha256=label, fixture_sha256="test",
                     ready_together=True, mode="live", limit=4, mib=1, join_ms=0, cancel_every=0,
                     changes=[], anon=False, share=False, paced=False, fair=False, client_cpus="1-4",
                     verified=True, peers=peers, common_service=trace.common_service(peers),
                     session_cpu_ns=ns, session_cpu_s_gib=ns * 1e-9 * 512)
                for label, ns in [("old", 10000), ("new", 20000), ("new", 10000), ("old", 40000)]]
        result = live.report(rows, ["old", "new"], 2, candidate="new")
        cpu = result["candidate_over"]["old"]["cpu_s_gib"]
        self.assertEqual(cpu["median_ratio"], 1.125)
        self.assertEqual((cpu["below_one"], cpu["above_one"]), (1, 1))
        self.assertIsNone(cpu["simultaneous_95"])
        self.assertEqual(result["family"], 3)
        self.assertEqual(result["clients"]["new"]["gaps"], 4)
        self.assertEqual(result["clients"]["new"]["silent_intervals"], 2)
        with self.assertRaisesRegex(ValueError, "Unknown candidate"):
            live.report(rows, ["old", "new"], 2, candidate="missing")

    def test_steal_counters_only_use_requested_cpus_and_ignore_guest_ticks(self):
        records = ["cpu 10 20 30 40 50 60 70 80 90 100", "cpu0 1 2 3 4 5 6 7 500",
                   "cpu1 1 2 3 4 5 6 7 0 99 10", "cpu11 8 7 6 5 4 3 2 17", "ctxt 48"]
        self.assertEqual(sweep.steal_counters({1, 11}, records), {1: 0, 11: 17})
        delta = sweep.steal_delta((80, {1: 0, 11: 17}), (300, {1: 0, 11: 19}))
        self.assertEqual(delta["ticks_by_cpu"], {1: 0, 11: 2})
        self.assertEqual(delta["elapsed_ns"], 220)
        self.assertGreater(delta["ticks_per_second"], 0)

    def test_steal_samples_reject_incomplete_or_changing_cpu_sets(self):
        row = "cpu2 1 2 3 4 5 6 7 9"
        for lines in ([], [row, row], [row[:-2]], [row[:-1] + "-1"], [row.replace("cpu2", "cpu3")]):
            with self.assertRaises(ValueError):
                sweep.steal_counters({2}, lines)
        for end in ((7, {2: 1}), (9, {2: 0}), (9, {3: 1}), (9, {2: 1, 3: 1})):
            with self.assertRaises(ValueError):
                sweep.steal_delta((7, {2: 1}), end)

    def test_thread_delta_excludes_reused_ids_and_keeps_signed_residual(self):
        def task(cpu):
            return dict(cpu_ns=cpu, runqueue_ns=cpu, voluntary=cpu, involuntary=0)
        before = {("1", 12, "disk"): task(12), ("2", 20, "disk"): task(30),
                  ("3", 42, "other"): task(1000)}
        after = {("1", 12, "disk"): task(14), ("2", 20, "disk"): task(35),
                 ("3", 48, "other"): task(3)}
        observed = sweep.thread_delta((before, 1, 4), (after, 0, 5), 6)
        self.assertEqual(observed, dict(groups={"disk": dict(count=2, **task(7))},
                                        residual_ns=-1, sample_ns=9, unmatched=3))
        self.assertEqual(sweep.thread_class("tng-disk-11"), "disk")
        self.assertEqual(sweep.thread_class("user supplied)"), "other")
        with self.assertRaises(ValueError):
            sweep.thread_delta((before, 0, 0), ({}, 0, 0), 1)
        after["1", 12, "disk"] = task(10)
        with self.assertRaises(ValueError):
            sweep.thread_delta((before, 0, 0), (after, 0, 0), 1)

    def test_counters_are_process_deltas_and_reject_disappearing_or_reversed_data(self):
        self.assertEqual(sweep.process_delta({"syscw": 40}, {"syscw": 42}), {"syscw": 2})
        for after in ({}, {"syscw": 39}, {"syscw": 41, "syscr": 1}):
            with self.assertRaises(ValueError):
                sweep.process_delta({"syscw": 40}, after)

    def test_upload_histograms_count_partial_writes_and_short_grants(self):
        def event(op, n, size, **extra):
            return json.dumps(dict(target="torrentng::upload_batches",
                                   fields=dict(operation=op, blocks=n, wire_bytes=size, **extra)))

        events = [event("storage_read", 4, 65536, boundary="piece"),
                  event("funded", 3, 49152, unfunded=1),
                  event("prepared", 3, 49152, withheld=1),
                  event("socket_write", 2, 32768),
                  event("sent", 1, 17000, failed=True)]
        stats = trace.batch_histogram(events, 16384)
        self.assertEqual(stats["extra_sent_bytes"], 616)
        self.assertEqual(stats["phases"]["funded"]["blocks"], {3: 1})
        self.assertEqual(stats["boundaries"], {"piece": 1})
        self.assertEqual(stats["counts"], {"unfunded_blocks": 1, "withheld_blocks": 1,
                                           "write_failures": 1, "vectored_write_attempts": 1})
        for width in (9, 16):
            size = width * 16384
            wide = [event("storage_read", width, size, boundary="turn"),
                    event("funded", width, size, unfunded=0),
                    event("prepared", width, size, withheld=0),
                    event("sent", width, size, failed=False)]
            histogram = trace.batch_histogram(wide, size)
            self.assertEqual(histogram["phases"]["funded"]["blocks"], {width: 1})
            for phase in range(4):
                bad = wide.copy()
                bad[phase] = bad[phase].replace(f'"blocks": {width}', '"blocks": 17')
                with self.assertRaises(ValueError):
                    trace.batch_histogram(bad, size)
        for partial in ([], events[:2], events[1:], events[:1] + events[2:],
                        events + [event("sent", 17, 18000, failed=False)]):
            with self.assertRaises(ValueError):
                trace.batch_histogram(partial, 16384)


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
                        # nosemgrep: python.lang.security.insecure-hash-algorithms.insecure-hash-algorithm-sha1 -- BEP 3 requires SHA-1 for BitTorrent v1 piece hashes or info hashes; this is protocol interoperability, not a security digest.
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

    @unittest.skipUnless(sys.platform.startswith("linux"), "Linux smaps")
    def test_mapping_costs_distinguish_main_library_payload_and_anonymous_pages(self):
        exe = SimpleNamespace(st_dev=os.makedev(8, 16), st_ino=42)
        text = """1000-2000 r-xp 0000 08:10 42 /private path/daemon
Pss: 3 kB
Pss_Dirty: 1 kB
2000-3000 r--p 0000 08:10 42 /private path/daemon
Pss: 4 kB
3000-4000 r-xp 0000 08:11 42 /private/libfoo.so.1 (deleted)
Pss: 12 kB
4000-5000 r--s 0000 08:10 43 /seed/payload.bin
Pss: 2 kB
5000-6000 rw-p 0000 00:00 0 [heap]
Pss: 6 kB
6000-7000 rw-p 0000 00:00 0
Pss: 7 kB
7000-8000 r--p 0000 08:11 46 /other/db
Pss: 9 kB
"""
        self.assertEqual(pages.mapping_pss(text.splitlines(), exe),
                         dict(main_code=3, main_other=4, libraries=12, payload=2,
                              heap=6, other_unbacked=7, other_files=9))
        for lines in [[], ["Pss: 1 kB"]]:
            with self.assertRaises(ValueError):
                pages.mapping_pss(lines, exe)

    def test_ranges_merge_only_identical_contiguous_members(self):
        result = pages.PhasePages()
        result.members = {2: ["startup", "ready"], 3: ["startup", "ready"],
                          5: ["startup", "ready"], 6: ["ready"]}
        self.assertEqual(result.summary()["file_page_runs"],
                         [[2, 2, ["startup", "ready"]], [5, 1, ["startup", "ready"]], [6, 1, ["ready"]]])


if __name__ == "__main__":
    unittest.main()
