import importlib.util
import tempfile
import unittest
from pathlib import Path


@unittest.skipUnless(importlib.util.find_spec('libtorrent'), 'requires optional libtorrent bindings')
class LocalLibrary(unittest.TestCase):
    def test_create_find_verify_and_reject_changed_content(self):
        import tng_library as library
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            source = root / 'album'
            source.mkdir()
            for kind in ('v1', 'hybrid', 'v2'):
                with self.subTest(kind=kind):
                    a = source / 'track.flac'
                    a.write_bytes(b'x' * 39999)
                    b = source / 'cover.jpg'
                    b.write_bytes(b'y' * 11000)
                    output = root / (kind + '.torrent')
                    result = library.create(source, output, kind, 16, ['https://example.test/secret'], kind=='v2', False)
                    self.assertNotIn('secret', str(result))
                    self.assertEqual('magnet' in result, kind != 'v2')
                    self.assertEqual(library.examine(output, [root], verify=True)['status'], 'verified')
                    changed = a.rename(source / 'renamed.flac')
                    self.assertEqual(library.examine(output, [root])['status'], 'incomplete')
                    index = library.index_paths([source])
                    self.assertEqual(library.examine(output, [root], index, True)['status'], 'verified')
                    changed.write_bytes(b'j' * 39999)
                    self.assertEqual(library.examine(output, [root], index, True)['status'], 'mismatch')
                    changed.unlink()


if __name__ == '__main__':
    unittest.main()
