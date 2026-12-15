"""Run against an unpacked daemon via TORRENTNGD_BIN. No existing config is read."""
import copy
import os
import base64
import json
import secrets
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch
from urllib.error import HTTPError

from practice_download import Session, encode


@unittest.skipUnless(os.environ.get('TORRENTNGD_BIN'), 'point TORRENTNGD_BIN to a built daemon')
class NativeControls(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.addCleanup(self.dir.cleanup)
        self.root = Path(self.dir.name)
        self.binary = Path(os.environ['TORRENTNGD_BIN']).resolve(strict=True)
        self.admin = Session(self.root / 'admin')

    def rejected(self, code, api, *args):
        with self.assertRaises(HTTPError) as caught:
            api.call(*args)
        self.assertEqual(caught.exception.code, code)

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
