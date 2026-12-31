"""Check in-place seeding without any public swarm or an existing library."""
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import unittest
from http.server import HTTPServer

from practice_download import Session, Tracker, wait_for


@unittest.skipUnless(importlib.util.find_spec('libtorrent') and os.environ.get('TORRENTNGD_BIN'),
                     'set TORRENTNGD_BIN and install the libtorrent Python bindings')
class SeedExisting(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.session = Session(self.root / 'local')
        self.binary = Path(os.environ['TORRENTNGD_BIN']).resolve(strict=True)

    def example(self, kind, port=1):
        import tng_library as library
        folder = self.session.data / kind
        folder.mkdir()
        files = {folder / 'one': os.urandom(42000), folder / 'two': os.urandom(3300)}
        for path, data in files.items():
            path.write_bytes(data)
        meta = self.root / (kind + '.torrent')
        report = library.create(folder, meta, kind, 16, [f'http://127.0.0.1:{port}/private'], True, False)
        return meta, (folder if report['torrentng_save_path'] == 'source directory' else folder.parent), files

    def invoke(self, meta, root, review=None, failure=False):
        command = [sys.executable, str(Path(__file__).with_name('tng_library.py')),
                   'seed', str(meta), str(root), '--desktop-config', str(self.session.config)]
        if review:
            command.extend(['--confirm', review])
        proc = subprocess.run(command, capture_output=True, text=True, timeout=25)
        self.assertEqual(proc.returncode, 2 if failure else 0, proc.stdout + proc.stderr)
        self.assertNotIn('/private', proc.stdout)
        return json.loads(proc.stdout)

    def test_adopt_ambiguous_file_and_download_only_the_missing_bytes(self):
        import tng_library as library
        from tng_ops import API
        seed = Session(self.root / 'seed')
        receiver = self.session
        api = API(f'http://127.0.0.1:{receiver.api_port}', receiver.token)
        with HTTPServer(('127.0.0.1', 0), Tracker) as tracker, seed.run(self.binary), receiver.run(self.binary):
            tracker.peers = {seed.peer: [], receiver.peer: []}
            threading.Thread(target=tracker.serve_forever, daemon=True).start()
            try:
                folder = seed.data / 'Pieces'
                folder.mkdir()
                present, missing = os.urandom(32768), os.urandom(16384)
                (folder / 'a').write_bytes(present)
                (folder / 'b').write_bytes(missing)
                meta = self.root / 'one.torrent'
                library.create(folder, meta, 'v1', 16, [f'http://127.0.0.1:{tracker.server_port}/announce'], True, False)
                key = seed.add(meta.read_bytes())
                uri = '/api/v1/torrents/' + key
                seed.call(uri + '/recheck', 'POST')
                wait_for(lambda: seed.call(uri)['amount_left'] == 0, 'seed verification')
                seed.call(uri + '/start', 'POST')
                source = self.root / 'archive'
                source.mkdir()
                right, wrong = source / 'renamed', source / 'decoy'
                right.write_bytes(present)
                wrong.write_bytes(os.urandom(32768))
                alternatives = library.examine(meta, [source], library.index_paths([source]))['alternatives']
                self.assertEqual(alternatives[0]['wanted'], 'Pieces/a')
                self.assertEqual(set(alternatives[0]['candidates']), {str(right), str(wrong)})
                choices = self.root / 'mapping.toml'
                def run(path, confirm=None):
                    choices.write_text('[files]\n"Pieces/a" = ' + json.dumps(str(path)))
                    return library.recover(meta, [source], receiver.data, api, confirm, choices)
                self.assertRaises(ValueError, run, wrong)
                self.assertRaises(ValueError, run, folder / 'a')
                result = run(right, run(right)['review'])
                self.assertEqual(result['status'], 'adopted_paused')
                self.assertEqual(result['native_verified_bytes'], len(present))
                api(uri + '/start', 'POST')
                wait_for(lambda: api(uri)['amount_left'] == 0, 'completion after adoption')
                wait_for(lambda: any(e == 'completed' for e, _, _ in tracker.peers[receiver.peer]), 'completion report')
                self.assertIn(('completed', 0, len(missing)), tracker.peers[receiver.peer])
                target = Path(result['save_path']) / 'Pieces'
                self.assertEqual((target / 'a').read_bytes(), present)
                self.assertEqual((target / 'b').read_bytes(), missing)
                self.assertEqual(right.read_bytes(), present)
            finally:
                tracker.shutdown()

    def test_adopt_renamed_partial_files_paused(self):
        import tng_library as library
        from tng_ops import API
        api = API('http://127.0.0.1:' + str(self.session.api_port), self.session.token)
        with self.session.run(self.binary):
            for kind in ('hybrid', 'v1', 'v2'):
                with self.subTest(kind=kind):
                    src = self.root / kind
                    src.mkdir()
                    one = src / 'a'
                    one.write_bytes(os.urandom(32768))
                    two = src / 'b'
                    two.write_bytes(os.urandom(22000))
                    meta = self.root / (kind + '.torrent')
                    library.create(src, meta, kind, 16, ['http://127.0.0.1:1/private'], True, False)
                    one = one.rename(src / 'moved')
                    original = one.read_bytes()
                    two.unlink()
                    def invoke(confirm=None):
                        return library.recover(meta, [src], self.session.data, api, confirm)
                    first = invoke()
                    self.assertEqual(first['status'], 'verified_preview')
                    self.assertEqual(len(list(self.session.data.glob('torrentng-recovered-*'))), ('hybrid', 'v1', 'v2').index(kind))
                    one.write_bytes(os.urandom(32768))
                    self.assertRaises(ValueError, invoke, first['review'])
                    one.write_bytes(original)
                    result = invoke(invoke()['review'])
                    self.assertEqual(result['status'], 'adopted_paused', result)
                    self.assertEqual(result['native_verified_bytes'], len(original))
                    self.assertEqual(result['payload_bytes_still_needed'], 22000)
                    self.assertEqual(api('/api/v1/torrents/' + result['info_hash'])['state'], 'paused')
                    self.assertRaises(ValueError, invoke)
                    self.assertEqual(one.read_bytes(), original)
                    self.assertFalse(two.exists())

    def test_seed_all_formats_without_changing_originals_or_adopting_duplicates(self):
        with self.session.run(self.binary):
            for kind in ('v1', 'hybrid', 'v2'):
                with self.subTest(kind=kind):
                    meta, root, files = self.example(kind)
                    before = {p: (p.stat().st_ino, p.stat().st_mtime_ns) for p in files}
                    plan = self.invoke(meta, root)
                    self.assertEqual(plan['status'], 'verified_preview')
                    self.assertEqual(plan['verified_bytes'], 45300)
                    self.assertEqual(plan['files'], 2)
                    self.assertEqual(plan['trackers'], 1)
                    accepted = self.invoke(meta, root, plan['review'])
                    self.assertEqual(accepted['status'], 'seeding')
                    self.assertEqual(self.invoke(meta, root, plan['review'], True)['status'], 'needs_review')
                    self.assertEqual(self.session.call('/api/v1/torrents/' + plan['info_hash'])['state'], 'seeding')
                    for p, data in files.items():
                        self.assertEqual(p.read_bytes(), data)
                        self.assertEqual((p.stat().st_ino, p.stat().st_mtime_ns), before[p])

    def test_v2_aligned_tail_replies_keep_exact_file_boundaries(self):
        import libtorrent as lt
        import socket
        import struct
        from native_seed_cpu_ram_probe import recv_exact
        from time import monotonic

        # Pin the wire shape independently of the Python binding's picker.
        with self.session.run(self.binary), socket.socket() as peer, HTTPServer(('127.0.0.1', 0), Tracker) as tracker:
            peer.settimeout(1)
            peer.bind(('127.0.0.1', 0))
            tracker.peers = {self.session.peer: [], peer.getsockname()[1]: []}
            threading.Thread(target=tracker.serve_forever, daemon=True).start()
            try:
                meta, root, files = self.example('v2', tracker.server_port)
                plan = self.invoke(meta, root)
                self.invoke(meta, root, plan['review'])
                wait_for(lambda: tracker.peers[self.session.peer], 'private tracker approval', 10)
                digest = bytes.fromhex(str(lt.load_torrent_buffer(meta.read_bytes()).ti.info_hashes().v2))[:20]
                peer.connect(('127.0.0.1', self.session.peer))
                peer.sendall(b'\x13BitTorrent protocol' + bytes(7) + b'\x04' + digest + os.urandom(20))
                deadline = monotonic() + 12
                hello = recv_exact(peer, 68, deadline)
                self.assertEqual(hello[28:48], digest)
                self.assertTrue(hello[27] & 4)

                def receive(kinds):
                    while monotonic() < deadline:
                        size, = struct.unpack('!I', recv_exact(peer, 4, deadline))
                        self.assertLessEqual(size, 65536)
                        if size:
                            message = recv_exact(peer, size, deadline)
                            if message[0] in kinds:
                                return message
                    self.fail('Missing v2 response')

                peer.sendall(struct.pack('!IBIB', 1, 15, 1, 2))  # Have None and Interested
                receive({1})  # Unchoke
                first, second = files.values()
                for piece, prefix in ((2, first[32768:]), (3, second)):
                    for size in (16384, len(prefix)):
                        peer.sendall(struct.pack('!IBIII', 13, 6, piece, 0, size))
                        self.assertEqual(receive({7, 16}), struct.pack('!BII', 7, piece, 0)
                                         + prefix.ljust(size, b'\0'))
                # Arbitrary overruns and requests wholly in the gap remain invalid.
                for begin, size in ((0, len(second) + 1), (len(second), 1)):
                    coordinates = struct.pack('!III', 3, begin, size)
                    peer.sendall(struct.pack('!IB', 13, 6) + coordinates)
                    self.assertEqual(receive({7, 16}), bytes([16]) + coordinates)
            finally:
                tracker.shutdown()

    def test_fresh_client_downloads_the_generated_torrents(self):
        import libtorrent as lt
        with self.session.run(self.binary):
            for kind in ('v1', 'hybrid', 'v2'):
                with self.subTest(kind=kind), HTTPServer(('127.0.0.1', 0), Tracker) as tracker:
                    remote = lt.session({
                        'listen_interfaces': '127.0.0.1:0', 'enable_dht': False, 'enable_lsd': False,
                        'enable_upnp': False, 'enable_natpmp': False, 'enable_ip_notifier': False,
                        'enable_outgoing_utp': False, 'enable_incoming_tcp': False,
                        'enable_incoming_utp': False, 'out_enc_policy': int(lt.enc_policy.disabled),
                    })
                    wait_for(lambda: remote.listen_port() > 0, 'loopback listener', 8)
                    tracker.peers = {self.session.peer: [], remote.listen_port(): []}
                    threading.Thread(target=tracker.serve_forever, daemon=True).start()
                    try:
                        meta, root, files = self.example(kind, tracker.server_port)
                        plan = self.invoke(meta, root)
                        self.invoke(meta, root, plan['review'])
                        wait_for(lambda: tracker.peers[self.session.peer], 'private tracker approval', 10)
                        params = lt.add_torrent_params()
                        params.ti = lt.torrent_info(lt.bdecode(meta.read_bytes()))
                        target = self.root / 'received' / kind
                        params.save_path = str(target)
                        handle = remote.add_torrent(params)
                        handle.unset_flags(lt.torrent_flags.auto_managed)
                        handle.resume()
                        handle.connect_peer(('127.0.0.1', self.session.peer))
                        wait_for(lambda: handle.status().is_seeding, 'independent download', 30)
                        for path, data in files.items():
                            received = target / kind / path.name
                            wait_for(lambda: received.is_file() and received.read_bytes() == data,
                                     'exact original bytes', 10)
                        self.assertTrue(all(left == 0 and event != 'completed'
                                            for event, left, _ in tracker.peers[self.session.peer]))
                    finally:
                        remote.pause()
                        tracker.shutdown()

    def test_changed_metadata_or_wrong_bytes_cannot_be_submitted(self):
        with self.session.run(self.binary):
            meta, root, files = self.example('hybrid')
            plan = self.invoke(meta, root)
            original = meta.read_bytes()
            meta.write_bytes(original.replace(b'/private', b'/altered'))
            self.invoke(meta, root, plan['review'], True)
            meta.write_bytes(original)
            first = next(iter(files))
            first.write_bytes(b'x' * len(files[first]))
            self.invoke(meta, root, failure=True)
            self.invoke(meta, root, plan['review'], True)
            self.assertEqual(self.session.call('/api/v1/torrents?limit=1')['total'], 0)

    def test_changed_payload_at_native_recheck_never_starts(self):
        import tng_library as library
        from tng_ops import API
        with self.session.run(self.binary):
            meta, root, files = self.example('v1')
            changed = next(iter(files))
            starts = []

            class ConcurrentChange(API):
                def __call__(self, path, method='GET', data=None):
                    if path.endswith('/recheck'):
                        changed.write_bytes(b'Z' * len(files[changed]))
                    if path.endswith('/start'):
                        starts.append(path)
                    return super().__call__(path, method, data)

            client = ConcurrentChange(f'http://127.0.0.1:{self.session.api_port}', self.session.token)
            plan = library.seed_existing(client, meta, root)
            with self.assertRaisesRegex(ValueError, 'Incomplete verification'):
                library.seed_existing(client, meta, root, plan['review'], timeout=1.0)
            self.assertFalse(starts)
            uri = '/api/v1/torrents/' + plan['info_hash']
            wait_for(lambda: client(uri)['state'] == 'error', 'failed verification held in error', 8)
            self.assertGreater(client(uri)['amount_left'], 0)
            self.assertEqual(changed.read_bytes(), b'Z' * len(files[changed]))

    def test_native_downloads_v2_and_hybrid_from_independent_seed(self):
        import libtorrent as lt
        import tng_library as library
        from unittest.mock import patch
        with patch.dict(os.environ, TNG_UTP_OUTGOING='tcp-only'), self.session.run(self.binary):
            for kind in ('v2', 'hybrid'):
                with self.subTest(kind=kind):
                    folder = self.root / kind
                    folder.mkdir()
                    original = {'first': os.urandom(42000), 'second': os.urandom(3300)}
                    for name, content in original.items():
                        (folder / name).write_bytes(content)
                    meta = self.root / (kind + '.torrent')
                    plan = library.create(folder, meta, kind, 16, progress=False)
                    remote = lt.session({
                        'listen_interfaces': '127.0.0.1:0', 'enable_dht': False, 'enable_lsd': False,
                        'enable_upnp': False, 'enable_natpmp': False, 'enable_ip_notifier': False,
                        'enable_outgoing_tcp': False, 'enable_incoming_utp': False,
                        'enable_outgoing_utp': False, 'in_enc_policy': int(lt.enc_policy.disabled),
                    })
                    try:
                        params = lt.add_torrent_params()
                        params.ti = lt.torrent_info(lt.bdecode(meta.read_bytes()))
                        params.save_path = str(self.root)
                        handle = remote.add_torrent(params)
                        handle.unset_flags(lt.torrent_flags.auto_managed)
                        handle.resume()
                        wait_for(lambda: remote.listen_port() and handle.status().is_seeding,
                                 'independent seed', 12)
                        uri = '/api/v1/torrents/' + self.session.add(meta.read_bytes())
                        call = self.session.call
                        call(uri + '/start', 'POST')
                        wait_for(lambda: call(uri)['state'] == 'downloading', 'download start', 8)
                        call(uri + '/peers', 'POST', {'peers': [f'127.0.0.1:{remote.listen_port()}']})
                        wait_for(lambda: call(uri)['amount_left'] == 0, 'native verification')
                        target = self.session.data
                        if plan['torrentng_save_path'] == 'source parent':
                            target /= kind
                        for name, content in original.items():
                            self.assertEqual((target / name).read_bytes(), content)
                    finally:
                        remote.pause()
