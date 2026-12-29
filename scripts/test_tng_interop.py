"""Exercise the daemon against an independent libtorrent session on loopback."""
import hashlib
import os
from pathlib import Path
import secrets
import tempfile
import threading
import unittest
from http.server import HTTPServer
from unittest.mock import patch

from practice_download import Session, Tracker, encode, wait_for

try:
    import libtorrent as lt
except ImportError:
    lt = None


@unittest.skipUnless(lt and os.environ.get('TORRENTNGD_BIN'),
                     'set TORRENTNGD_BIN and install the optional Python libtorrent bindings')
class PeerTransfer(unittest.TestCase):
    def exchange(self, utp, incoming, root, tracker):
        # TorrentNG deliberately uses TCP for outgoing private torrents.
        # For uTP use unlisted public metadata with DHT, LSD and trackers off.
        # For private inbound TCP a loopback tracker supplies the allowed peer.
        chunk = 16384
        content = secrets.token_bytes(chunk * 16 + 17)
        info = {'name': 'sample.bin', 'private': int(not utp), 'length': len(content),
                'piece length': chunk,
                # nosemgrep: python.lang.security.insecure-hash-algorithms.insecure-hash-algorithm-sha1 -- BEP 3 requires SHA-1 for BitTorrent v1 piece hashes or info hashes; this is protocol interoperability, not a security digest.
                'pieces': b''.join(hashlib.sha1(content[i:i + chunk], usedforsecurity=False).digest()
                                   for i in range(0, len(content), chunk))}
        raw = encode({'info': info})
        native = Session(root / 'native')
        other = root / 'other'
        other.mkdir()
        source, target = (native.data, other) if incoming else (other, native.data)
        (source / 'sample.bin').write_bytes(content)
        configured = {
            'listen_interfaces': '127.0.0.1:0', 'enable_dht': False, 'enable_lsd': False,
            'enable_upnp': False, 'enable_natpmp': False, 'enable_ip_notifier': False,
            'enable_outgoing_tcp': not utp, 'enable_incoming_tcp': not utp and not incoming,
            'enable_outgoing_utp': utp, 'enable_incoming_utp': utp and not incoming,
            'in_enc_policy': int(lt.enc_policy.disabled), 'out_enc_policy': int(lt.enc_policy.disabled),
        }
        remote = lt.session(configured)
        params = lt.add_torrent_params()
        params.ti = lt.torrent_info(lt.bdecode(raw))
        params.save_path = str(other)
        handle = remote.add_torrent(params)
        try:
            handle.unset_flags(lt.torrent_flags.auto_managed)
            handle.resume()
            wait_for(lambda: remote.listen_port() > 0, 'independent listener', 8)
            if not incoming:
                wait_for(lambda: handle.status().is_seeding, 'independent seeder', 12)
            with patch.dict(os.environ, TNG_UTP_INCOMING='1' if utp else '0',
                            TNG_UTP_OUTGOING='utp-only' if utp else 'tcp-only'), \
                    native.run(Path(os.environ['TORRENTNGD_BIN']).resolve(strict=True)):
                if incoming and not utp:
                    tracker.peers = {native.peer: [], remote.listen_port(): []}
                    raw = encode({'info': info, 'announce': f'http://127.0.0.1:{tracker.server_port}/announce'})
                path = '/api/v1/torrents/' + native.add(raw)
                if incoming:
                    native.call(path + '/recheck', 'POST')
                    wait_for(lambda: native.call(path)['amount_left'] == 0, 'native seed verification', 10)
                native.call(path + '/start', 'POST')
                wait_for(lambda: native.call(path)['state'] in ('downloading', 'seeding'), 'native start', 8)
                if incoming:
                    if not utp:
                        wait_for(lambda: tracker.peers[native.peer], 'private tracker registration', 10)
                    handle.connect_peer(('127.0.0.1', native.peer))
                    wait_for(lambda: handle.status().is_seeding, 'independent download', 30)
                    counters = native.call('/api/v1/engine')['backend']['inbound_handshakes']
                    self.assertGreater(counters['utp4' if utp else 'tcp4'], 0)
                    self.assertEqual(counters['tcp4' if utp else 'utp4'], 0)
                else:
                    native.call(path + '/peers', 'POST', {'peers': [f'127.0.0.1:{remote.listen_port()}']})
                    wait_for(lambda: native.call(path)['amount_left'] == 0, 'native download', 30)
                file = target / 'sample.bin'
                wait_for(lambda: file.is_file() and file.read_bytes() == content, 'exact payload', 12)
        finally:
            remote.remove_torrent(handle)
            remote.pause()

    def run_case(self, utp, incoming):
        with tempfile.TemporaryDirectory() as tmp, HTTPServer(('127.0.0.1', 0), Tracker) as tracker:
            threading.Thread(target=tracker.serve_forever, daemon=True).start()
            try:
                self.exchange(utp, incoming, Path(tmp), tracker)
            finally:
                tracker.shutdown()

    def test_tcp_inbound(self):
        self.run_case(False, True)

    def test_tcp_outbound(self):
        self.run_case(False, False)

    def test_utp_inbound(self):
        self.run_case(True, True)

    def test_utp_outbound(self):
        self.run_case(True, False)
