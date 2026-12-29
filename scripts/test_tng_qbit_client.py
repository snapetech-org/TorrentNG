"""Rehearse a media import with a real qBittorrent API client and two disposable daemons."""
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import secrets
import shutil
import tempfile
import threading
import unittest
from http.server import HTTPServer
from unittest.mock import patch
from urllib.request import Request

from practice_download import Session, Tracker, encode, wait_for


@unittest.skipUnless(importlib.util.find_spec('qbittorrentapi') and os.environ.get('TORRENTNGD_BIN'),
                     'set TORRENTNGD_BIN and install qbittorrent-api')
class ClientIntegration(unittest.TestCase):
    def test_queued_add_download_import_and_remove(self):
        import qbittorrentapi
        with tempfile.TemporaryDirectory() as temp, HTTPServer(('127.0.0.1', 0), Tracker) as tracker:
            threading.Thread(target=tracker.serve_forever, daemon=True).start()
            try:
                self.rehearse(Path(temp), tracker, qbittorrentapi)
            finally:
                tracker.shutdown()

    def rehearse(self, root, tracker, qb):
        daemon = Path(os.environ['TORRENTNGD_BIN']).resolve(strict=True)
        seed, receiver = Session(root / 'seed'), Session(root / 'receiver')
        tracker.peers = {seed.peer: [], receiver.peer: []}
        category = 'test-import'
        target = receiver.data / 'incoming'
        target.mkdir()
        name, size = 'sample.bin', 16384
        payload = secrets.token_bytes(size * 3 + 101)
        info = {'name': name, 'length': len(payload), 'piece length': size, 'private': 1,
                # nosemgrep: python.lang.security.insecure-hash-algorithms.insecure-hash-algorithm-sha1 -- BEP 3 requires SHA-1 for BitTorrent v1 piece hashes or info hashes; this is protocol interoperability, not a security digest.
                'pieces': b''.join(hashlib.sha1(payload[i:i+size], usedforsecurity=False).digest()
                                   for i in range(0, len(payload), size))}
        raw = encode({'announce': f'http://127.0.0.1:{tracker.server_port}/announce', 'info': info})
        (seed.data / name).write_bytes(payload)
        with seed.run(daemon), receiver.run(daemon), patch.dict(os.environ, {
                'NO_PROXY': '127.0.0.1', 'no_proxy': '127.0.0.1', 'QBITTORRENTAPI_API_KEY': ''}):
            key = seed.add(raw)
            uri = '/api/v1/torrents/' + key
            seed.call(uri + '/recheck', 'POST')
            wait_for(lambda: seed.call(uri)['amount_left'] == 0, 'seed recheck')
            seed.call(uri + '/start', 'POST')
            wait_for(lambda: tracker.peers[seed.peer], 'local tracker registration')
            client = qb.Client(host=f'http://127.0.0.1:{receiver.api_port}',
                               username='test', password=receiver.token, FORCE_SCHEME_FROM_HOST=True,
                               REQUESTS_ARGS={'timeout': 8, 'allow_redirects': False})
            client.auth_log_in()
            self.assertFalse(client.torrents_info())
            client.torrents_create_category(name=category, save_path=str(target))
            self.assertEqual(Path(client.torrents_categories()[category]['savePath']), target)
            result = client.torrents_add(torrent_files={'sample.torrent': raw}, category=category,
                                         save_path=str(target), is_stopped=True, tags=['rehearsal'])
            self.assertEqual(result, 'Ok.')

            def lookup():
                return client.torrents_info(category=category, torrent_hashes=[key])

            item = wait_for(lookup, 'new category entry')[0]
            self.assertEqual(item.hash, key)
            self.assertEqual(item.tags, 'rehearsal')
            self.assertIn(item.state, ('pausedDL', 'stoppedDL'))
            self.assertFalse((target / name).exists())
            client.torrents_start(torrent_hashes=[key])

            def finished():
                rows = lookup()
                if rows and rows[0].progress == 1 and rows[0].amount_left == 0:
                    return rows[0]

            row = wait_for(finished, 'compatibility client completion')
            self.assertEqual(Path(row.save_path), target)
            self.assertEqual(Path(row.content_path), target / name)
            properties = client.torrents_properties(torrent_hash=key)
            self.assertEqual((properties.total_size, properties.piece_size), (len(payload), size))
            self.assertEqual((properties.pieces_have, properties.pieces_num), (4, 4))
            tracker_url = f'http://127.0.0.1:{tracker.server_port}/announce'
            self.assertTrue(any(row.url == tracker_url for row in client.torrents_trackers(key)))
            self.assertEqual(list(client.torrents_piece_states(key)), [2] * 4)
            self.assertEqual(list(client.torrents_piece_hashes(key)),
                             [info['pieces'][i:i+20].hex() for i in range(0, 80, 20)])
            self.assertIn(key, client.torrents_download_limit([key]))
            self.assertIn(key, client.torrents_upload_limit([key]))
            self.assertEqual(client.torrents_export(key), raw)
            self.assertIn(key, client.sync_maindata(rid=0)['torrents'])
            files = client.torrents_files(torrent_hash=key)
            self.assertEqual([(file.name, file.size, file.progress) for file in files], [(name, len(payload), 1)])
            # Simulate an importer that reads the API's reported path. Only
            # operate on the exact disposable source checked above.
            imported = root / 'imported.bin'
            shutil.copyfile(row.content_path, imported)
            self.assertEqual(imported.read_bytes(), payload)
            # Save the native compatibility extension for a pinned page.
            # The consumer uses the ordinary unpinned POST after removal.
            endpoint = f'http://127.0.0.1:{receiver.api_port}/api/v2/torrents/info?limit=1'
            headers = {'Authorization': 'Bearer ' + receiver.token}
            with receiver.http.open(Request(endpoint, headers=headers), timeout=8) as response:
                revision = int(response.headers['x-torrentng-snapshot'])
                self.assertEqual(json.load(response)[0]['hash'], key)
            client.torrents_delete(torrent_hashes=[key], delete_files=False)
            wait_for(lambda: not client.torrents_info(torrent_hashes=[key]), 'removal')
            pinned = receiver.call(f'/api/v2/torrents/info?limit=1&snapshot={revision}')
            self.assertEqual([entry['hash'] for entry in pinned], [key])
            self.assertEqual((target / name).read_bytes(), payload)
            self.assertEqual(imported.read_bytes(), payload)
            self.assertEqual((seed.data / name).read_bytes(), payload)
            client.auth_log_out()
