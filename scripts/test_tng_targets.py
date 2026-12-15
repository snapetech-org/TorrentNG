import importlib.util
import os
from pathlib import Path
import tempfile
import unittest

from practice_download import Session, encode, wait_for
from tng_ops import API
from tng_targets import compare, send, survey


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
