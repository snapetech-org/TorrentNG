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
                    # Hybrid/v2 padding inserted by the builder is not a source file.
                    self.assertEqual(result['files'], 2)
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


    def test_recover_copies_only_verified_files_and_preserves_originals(self):
        import tng_library as library
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            dest = root / 'recovery'
            dest.mkdir()
            for kind in ('v1', 'hybrid', 'v2'):
                with self.subTest(kind=kind):
                    src = root / kind
                    src.mkdir()
                    first = src / 'a'
                    first.write_bytes(b'a' * 32768)
                    second = src / 'b'
                    second.write_bytes(b'b' * 20000)
                    meta = root / (kind + '.torrent')
                    library.create(src, meta, kind, 16, progress=False)
                    original = first.rename(src / 'renamed')
                    second.write_bytes(b'x' * 20000)
                    preview = library.recover(meta, [src])
                    self.assertEqual((preview['verified_bytes'], preview['copied_bytes']), (32768, 0))
                    report = library.recover(meta, [src], dest)
                    self.assertEqual(report['unresolved_files'], 1)
                    self.assertEqual(report['copied_bytes'], 32768)
                    stage = Path(report['save_path'])
                    data = stage if kind == 'v2' else stage / kind
                    self.assertEqual((data / 'a').read_bytes(), original.read_bytes())
                    self.assertFalse((data / 'b').exists())
                    (data / 'a').write_bytes(b'replaced')
                    self.assertEqual(original.read_bytes(), b'a' * 32768)
                    second.unlink()
                    self.assertEqual(library.recover(meta, [src])['verified_bytes'], 32768)
                    self.assertRaises(ValueError, library.recover, meta, [src], src)

    def test_v1_missing_boundary_piece_prevents_adoption(self):
        import tng_library as library
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            src = root / 'files'
            src.mkdir()
            (src / 'a').write_bytes(b'a' * 18000)
            (src / 'b').write_bytes(b'b' * 9999)
            meta = root / 'sample.torrent'
            library.create(src, meta, 'v1', 16, progress=False)
            self.assertEqual(library.recover(meta, [src])['verified_files'], 2)
            (src / 'b').unlink()
            self.assertEqual(library.recover(meta, [src])['verified_files'], 0)


if __name__ == '__main__':
    unittest.main()
