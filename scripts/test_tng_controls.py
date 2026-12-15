"""Run against an unpacked daemon via TORRENTNGD_BIN. No existing config is read."""
import copy
import os
import base64
import json
import importlib.util
import secrets
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch
from urllib.error import HTTPError

from practice_download import Session, encode, wait_for


@unittest.skipUnless(os.environ.get('TORRENTNGD_BIN'), 'point TORRENTNGD_BIN to a built daemon')
class NativeControls(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.addCleanup(self.dir.cleanup)
        self.root = Path(self.dir.name)
        self.binary = Path(os.environ['TORRENTNGD_BIN']).resolve(strict=True)
        self.admin = Session(self.root / 'admin')

    def test_listener_evidence_and_separate_install_identity(self):
        import socket
        env = {'TORRENTNG_PEER_ID': '', 'TNG_PEER_ID': ''}
        with patch.dict(os.environ, env):
            with self.admin.run(self.binary):
                def snapshot():
                    return self.admin.call('/api/v1/engine')['backend']['inbound_handshakes']
                start = snapshot()
                self.assertEqual(start['listen_port'], self.admin.peer)
                self.assertEqual(start['tcp4'], 0)
                suffix = (self.root / 'admin/state/peer_id_suffix').read_bytes()
                self.assertEqual(len(suffix), 12)
                identity = self.admin.call('/api/v1/settings/user-agent')
                self.assertNotIn(suffix.decode(), json.dumps(identity))
                # A well-formed peer greeting to this fixture's own listener.
                with socket.create_connection(('127.0.0.1', self.admin.peer), timeout=3) as peer:
                    peer.sendall(b'\x13BitTorrent protocol' + bytes(8) + secrets.token_bytes(40))
                wait_for(lambda: snapshot()['tcp4'] == 1, 'local incoming observation', 6)
                self.assertEqual(snapshot()['utp4'], 0)
                self.assertNotIn('127.0.0.1', json.dumps(snapshot()))
            with self.admin.run(self.binary):
                self.assertEqual(snapshot()['tcp4'], 0)
                self.assertNotEqual(start['since_ms'], snapshot()['since_ms'])
                self.assertEqual(suffix, (self.root / 'admin/state/peer_id_suffix').read_bytes())
            with Session(self.root / 'second').run(self.binary):
                self.assertNotEqual(suffix, (self.root / 'second/state/peer_id_suffix').read_bytes())

    def rejected(self, code, api, *args):
        with self.assertRaises(HTTPError) as caught:
            api.call(*args)
        self.assertEqual(caught.exception.code, code)

    @unittest.skipUnless(importlib.util.find_spec('libtorrent'), 'requires optional libtorrent bindings')
    def test_v2_file_progress_recheck_corruption_and_restart(self):
        from tng_library import create

        target = self.root / 'sample.torrent'
        first = self.admin.data / 'cover'
        second = self.admin.data / 'track'
        first.write_bytes(b'a' * 11000)
        second.write_bytes(b'b' * 39999)
        create(self.admin.data, target, 'v2', 16, ['http://127.0.0.1:1/announce'], True, False)
        api = self.admin.call

        def totals():
            return {f['path']: f['verified_bytes'] for f in api(uri + '/files')}

        with self.admin.run(self.binary):
            key = self.admin.add(target.read_bytes())
            uri = '/api/v1/torrents/' + key
            api(uri + '/recheck', 'POST')
            wait_for(lambda: api(uri)['amount_left'] == 0, 'pure v2 initial recheck', 8)
            self.assertEqual(totals(), {'cover': 11000, 'track': 39999})
        with self.admin.run(self.binary):
            self.assertEqual(totals(), {'cover': 11000, 'track': 39999})
            # Keep a valid copy under the old name. The recheck must follow
            # the stored path and reject the same-size impostor there.
            (self.admin.data / 'new').write_bytes(b'x' * 39999)
            api(uri + '/files', 'PATCH', {'files': [{'index': 1, 'path': 'new'}]})
            api(uri + '/recheck', 'POST')
            wait_for(lambda: api(uri)['amount_left'] == 39999, 'pure v2 renamed file recheck', 8)
            self.assertEqual(totals(), {'cover': 11000, 'new': 0})
        with self.admin.run(self.binary):
            self.assertEqual(totals(), {'cover': 11000, 'new': 0})

    def test_duplicate_add_has_specific_error_and_preserves_paused_state(self):
        raw = encode({'info': {'length': 16384, 'name': 'duplicate.bin', 'piece length': 16384,
                               'pieces': bytes(20), 'private': 1}})
        with self.admin.run(self.binary):
            key = self.admin.add(raw)
            with self.assertRaises(HTTPError) as error:
                self.admin.add(raw)
            self.assertEqual(error.exception.code, 409)
            body = json.loads(error.exception.read())
            self.assertEqual(body.get('error', body)['code'], 'ALREADY_ADDED')
            self.assertEqual(self.admin.call('/api/v1/torrents/' + key)['state'], 'paused')

    def test_bulk_ownership_review(self):
        api = self.admin.call
        route = '/api/v1/torrents/removal-impact'
        with self.admin.run(self.binary):
            hashes = [self.admin.add(encode({'info': {'length': 16384, 'name': name,
                      'piece length': 16384, 'pieces': bytes([i]) * 20, 'private': 1}}))
                      for i, name in enumerate(['same.bin', 'same.bin', 'other.bin'])]
            view = api(route, 'POST', {'hashes': [hashes[0], hashes[2], hashes[2]]})
            self.assertEqual(view['other_torrents'], [hashes[1]])
            self.assertEqual((view['shared_files'], view['logical_bytes']), (1, 32768))
            view = api(route, 'POST', {'hashes': hashes})
            self.assertEqual(view['shared_with_selection'], 1)
            self.assertFalse(view['other_torrents'])
            self.rejected(400, self.admin, route, 'POST', {'hashes': []})
            self.rejected(400, self.admin, route, 'POST', {'hashes': [hashes[0]] * 1025})
            self.rejected(400, self.admin, route, 'POST', {'hashes': hashes + ['c' * 40]})

    def test_sequential_and_share_limits_survive_restart(self):
        raw = encode({'info': {'length': 16384, 'name': 'order.bin', 'piece length': 16384,
                               'pieces': bytes(20), 'private': 1}})
        api = self.admin.call
        with self.admin.run(self.binary):
            path = '/api/v1/torrents/' + self.admin.add(raw) + '/limits'
            api(path, 'PUT', {'seed_ratio_limit': 3.5, 'seed_idle_limit': 100})
            self.assertIs(api(path)['sequential_download'], False)
            api(path, 'PUT', {'sequential_download': True})
            api(path, 'PUT', {'seed_ratio_limit': 4.25})
        with self.admin.run(self.binary):
            self.assertIs(api(path)['sequential_download'], True)
            api(path, 'PUT', {'sequential_download': False})
        with self.admin.run(self.binary):
            saved = api(path)
            self.assertIs(saved['sequential_download'], False)
            self.assertEqual(saved['seed_ratio_limit'], 4.25)
            self.assertEqual(saved['seed_idle_limit'], 100)
            api(path, 'PUT', {'seed_ratio_limit': None})
            self.assertIsNone(api(path)['seed_ratio_limit'])
            self.assertEqual(api(path)['seed_idle_limit'], 100)

    def test_qbit_separate_clocks_patch_and_restart(self):
        from urllib import request, parse
        raw = encode({'info': {'length': 16384, 'name': 'elapsed.bin', 'piece length': 16384,
                               'pieces': bytes(20), 'private': 1}})
        api = self.admin.call

        def update(**changes):
            req = request.Request(f'http://127.0.0.1:{self.admin.api_port}/api/v2/torrents/setShareLimits',
                data=parse.urlencode(dict(hashes=key, **changes)).encode(),
                headers={'Authorization': 'Bearer ' + self.admin.token})
            with self.admin.http.open(req, timeout=10) as response:
                self.assertEqual(response.status, 200)

        with self.admin.run(self.binary):
            key = self.admin.add(raw)
            path = '/api/v1/torrents/' + key + '/limits'
            update(seedingTimeLimit=120, inactiveSeedingTimeLimit=15)
            update(ratioLimit=3.5)
            self.assertEqual(api(path)['seed_idle_limit'], 15)
            self.assertEqual(api(path)['seed_time_limit'], 120)
            self.rejected(400, self.admin, path, 'PUT', {'seed_time_limit': -3})
            api(path, 'PUT', {'seed_idle_limit': 22})
        with self.admin.run(self.binary):
            row = api('/api/v2/torrents/info')[0]
            self.assertEqual((row['ratio_limit'], row['seeding_time_limit'],
                              row['inactive_seeding_time_limit']), (3.5, 120, 22))
            update(seedingTimeLimit=-2, inactiveSeedingTimeLimit=-1)
            self.assertEqual(api(path)['seed_time_limit'], -2)
            self.assertIsNone(api(path)['seed_idle_limit'])
            self.assertEqual(api(path)['seed_ratio_limit'], 3.5)

    def test_token_scope_through_both_auth_layers(self):
        roles = []
        inbox = self.admin.data / 'inbox'
        inbox.mkdir()

        def user(role):
            client = copy.copy(self.admin)
            client.token = secrets.token_hex(32)
            roles.append({'actor': role, 'role': role, 'token': client.token})
            return client

        viewer = user('viewer')
        operator = user('operator')
        intake = user('inbox')
        roles[-1]['destination'] = str(inbox)
        roles_file = self.root / 'roles.json'
        roles_file.write_text(json.dumps(roles))
        api = '/api/v1/torrents'
        raw = encode({'info': {'length': 16384, 'name': 'sample.bin', 'piece length': 16384,
                               'pieces': bytes(20), 'private': 1}})
        add = {'torrent_b64': base64.b64encode(raw).decode(), 'start': True, 'save_path': ''}
        with patch.dict(os.environ, {'TORRENTNG_SCOPED_TOKENS_FILE': str(roles_file)}), self.admin.run(self.binary):
            self.rejected(403, intake, api, 'POST', dict(add, save_path=str(self.admin.data)))
            key = intake.call(api, 'POST', add)['info_hash']
            item = api + '/' + key
            row = self.admin.call(item)
            self.assertEqual(row['state'], 'paused')
            self.assertEqual(Path(row['save_path']), inbox)
            self.rejected(403, intake, api)
            viewer.call(api)
            self.rejected(403, viewer, item + '/stop', 'POST')
            operator.call(item + '/stop', 'POST')
            for client in (viewer, operator, intake):
                self.rejected(403, client, item, 'DELETE')
                self.rejected(403, client, '/api/v1/auth/settings')
                self.rejected(403, client, '/api/v2/torrents/info')

    def test_revoke_and_restore_native_access_without_restart(self):
        client = copy.copy(self.admin)
        client.token = secrets.token_hex(32)
        path = self.root / 'access.json'
        access = json.dumps([dict(role='viewer', token=client.token, actor='reader')])
        path.write_text(access)
        route = '/api/v1/torrents'

        def accepted():
            try:
                client.call(route)
                return True
            except HTTPError as error:
                self.assertIn(error.code, (401, 403))
                return False

        with patch.dict(os.environ, {'TORRENTNG_SCOPED_TOKENS_FILE': str(path)}), self.admin.run(self.binary):
            self.assertTrue(accepted())
            for content in ('[]', '{', None):
                if content is None:
                    path.unlink()
                else:
                    path.write_text(content)
                wait_for(lambda: not accepted(), 'withdraw access', 5)
                self.admin.call(route)
                path.write_text(access)
                wait_for(accepted, 'restore access', 5)

    def test_required_volume_at_boot_and_during_operation(self):
        marker = self.root / 'volume'
        requirements = self.root / 'requirements.json'
        requirements.write_text(json.dumps({'volumes': [{'marker': str(marker), 'expected': 'my-pool'}]}))
        with patch.dict(os.environ, {'TORRENTNG_REQUIREMENTS_FILE': str(requirements)}):
            env = dict(os.environ, TORRENTNGD_CONFIG=str(self.admin.config))
            for value in (None, 'wrong'):
                if value:
                    marker.write_text(value)
                run = subprocess.run([str(self.binary)], env=env, timeout=10, capture_output=True)
                self.assertNotEqual(run.returncode, 0)
                self.assertFalse((self.admin.config.parent / 'state/library.db').exists())
            marker.write_text('my-pool')
            with self.admin.run(self.binary) as proc:
                marker.unlink()
                self.assertNotEqual(proc.wait(timeout=15), 0)


if __name__ == '__main__':
    unittest.main()
