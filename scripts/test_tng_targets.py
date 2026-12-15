import importlib.util
import os
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from practice_download import Session, encode, wait_for
from tng_ops import API
from tng_targets import compare, profile_token, send, survey


class FakeCatalogue:
    def __init__(self):
        self.native = {'a': {'category': 'private', 'save_path': '/media', 'tags': ['sensitive']}}
        self.qbit = [{'category': 'private', 'save_path': '/media/', 'tags': 'sensitive', 'hash': 'a'}]

    def catalogue(self):
        return self.native

    def __call__(self, path):
        if '/storage' in path:
            return {'roots': [{'path': '/media', 'available_bytes': 0, 'ok': False, 'readonly': True}]}
        return self.qbit


class Targets(unittest.TestCase):
    def test_vault_is_endpoint_bound_and_never_substituted_for_inbox(self):
        with tempfile.TemporaryDirectory() as tmp, patch('tng_targets.subprocess.run') as lookup, \
                patch('tng_targets.sys.platform', 'linux'):
            root = Path(tmp)
            profile = {'url': 'https://example.invalid/test', 'vault': True, 'inbox_file': 'inbox.key'}
            lookup.return_value.stdout = 'sample-admin\n'
            self.assertEqual(profile_token(root, profile), 'sample-admin')
            self.assertEqual(lookup.call_args.args[0][-1], profile['url'])
            key = root / profile['inbox_file']
            key.write_text('sample-inbox')
            key.chmod(0o600)
            self.assertEqual(profile_token(root, profile, 'inbox_file'), 'sample-inbox')
            if os.name == 'posix':
                key.chmod(0o644)
                with self.assertRaises(ValueError):
                    profile_token(root, profile, 'inbox_file')
            for url in ('http://nas.example', 'https://nas.example?query', 'https://user@nas.example'):
                with self.assertRaises(ValueError):
                    profile_token(root, dict(profile, url=url))
            lookup.assert_called_once()

    def test_generic_credential_uses_the_desktop_address_and_respects_case(self):
        from tng_targets import windows_address
        url = 'https://example.invalid/Team'
        self.assertEqual(windows_address(url),
                         'TorrentNG:f5123a9bc5f47eb107ec3d5a95a9b7dca74c04cb53c631b68a907ae4fad098c2')
        self.assertNotEqual(windows_address(url), windows_address(url.lower()))
        with patch('tng_targets.sys.platform', 'win32'), patch('tng_targets.windows_token') as get:
            get.return_value = 'fixture'
            self.assertEqual(profile_token(Path('.'), {'url': url, 'vault': True}), 'fixture')
            get.assert_called_once_with(url)
            get.side_effect = ValueError('missing')
            with self.assertRaises(ValueError):
                profile_token(Path('.'), {'url': url, 'vault': True})
            with self.assertRaises(ValueError):
                profile_token(Path('.'), {'url': url, 'vault': True, 'token_file': 'ignored'})

    def test_compare_rejects_partial_or_conflicting_catalogues(self):
        api = FakeCatalogue()
        self.assertEqual(compare(api)['status'], 'ok')
        api.qbit[0].update(save_path='/media/moved', category='', tags='')
        result = compare(api)
        self.assertEqual(result['differences'], {'path_mismatch': 1, 'category_mismatch': 1, 'tags_mismatch': 1})
        self.assertNotIn('private', str(result))
        self.assertNotIn('sensitive', str(result))
        api.qbit = []
        self.assertEqual(compare(api)['differences'], {'missing': 1})

    @unittest.skipUnless(os.environ.get('TORRENTNGD_BIN') and importlib.util.find_spec('libtorrent'),
                         'Requires a native daemon and libtorrent')
    def test_targeted_send_and_full_catalogue(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            binary = Path(os.environ['TORRENTNGD_BIN']).resolve(strict=True)
            first = Session(root / 'first')
            second = Session(root / 'second')
            local = API(f'http://127.0.0.1:{first.api_port}', first.token)
            remote = API(f'http://127.0.0.1:{second.api_port}', second.token)
            source = root / 'sample.torrent'
            source.write_bytes(encode({'info': {'length': 16384, 'name': 'sample.bin', 'piece length': 16384,
                                                'pieces': bytes(20), 'private': 1}}))
            dest = str(second.data)
            with first.run(binary), second.run(binary):
                self.assertEqual(survey(remote, dest)['torrents'], 0)
                self.assertEqual(send(remote, remote, dest, source)['status'], 'would_add_paused')
                self.assertEqual(send(remote, remote, dest, source, True, 2**62)['status'], 'storage_blocked')
                self.assertEqual(survey(remote, dest)['torrents'], 0)
                self.assertEqual(send(remote, remote, dest, source, True)['status'], 'added_paused')
                self.assertEqual(send(remote, remote, dest, source, True)['status'], 'already_present')
                self.assertEqual(len(local.catalogue()), 0)
                wait_for(lambda: survey(remote, dest)['torrents'] == 1, 'library refresh', 5)
                self.assertEqual(compare(remote, 1), {'native': 1, 'qbit': 1, 'differences': {}, 'writes': 0, 'status': 'ok'})
            with self.assertRaises(OSError):
                send(remote, remote, dest, source, True)


if __name__ == '__main__':
    unittest.main()
