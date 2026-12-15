import sqlite3
import importlib.util
import tempfile
import unittest
from pathlib import Path

import tng_state as state


class StateTests(unittest.TestCase):
    def test_names_are_local(self):
        for path in ('../config.toml', 'torrents/..', '/data', 'fastresume/../x', 'fastresume/..\\file', 'torrents/C:foo'):
            self.assertFalse(state.allowed(path), path)

    def test_paths(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            cfg = root / 'config.toml'
            for path, expected in [('', root / 'state.db'), ('custom.db', root / 'custom.db'),
                                   (str(root.parent / 'other.db'), root.parent / 'other.db')]:
                cfg.write_text(f'[daemon]\nsession_dir=\'{root}\'\n[db]\npath=\'{path}\'\n[auth]\napi_tokens_file="key"')
                self.assertEqual(state.resolve(cfg), (root, expected, root / 'key'))

    @unittest.skipUnless(importlib.util.find_spec('pyrage'), 'pyrage required')
    def test_encrypted_backup_with_wal_and_separate_token(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            cfg = root / 'config.toml'
            session = root / 'session'
            (session / 'torrents').mkdir(parents=True)
            (session / 'torrents/sample.torrent').write_bytes(b'fixture')
            (session / 'peer_id_suffix').write_bytes(b'123456789012')
            (root / 'auth').write_bytes(b'sample')
            cfg.write_text(f'[daemon]\nsession_dir=\'{session}\'\n[auth]\napi_tokens_file="auth"')
            conn = sqlite3.connect(session / 'state.db')
            conn.execute('PRAGMA journal_mode=WAL')
            conn.execute('CREATE TABLE torrents (key TEXT)')
            conn.execute("INSERT INTO torrents VALUES ('fictional')")
            conn.commit()
            import pyrage
            try:
                key = pyrage.x25519.Identity.generate()
                identity = root / 'test.key'
                identity.write_text(str(key))
                archive = root / 'backup.age'
                report = state.create(cfg, archive, str(key.to_public()))
                self.assertEqual(report['torrents'], 1)
                self.assertEqual(state.restore(archive, None, identity)['torrents'], 1)
                self.assertRaises(ValueError, state.restore, archive, session, identity)
                self.assertRaises(ValueError, state.create, cfg, archive, str(key.to_public()))
                restored = root / 'restored'
                state.restore(archive, restored, identity)
                self.assertEqual((restored / 'api_tokens_file').read_bytes(), b'sample')
                self.assertEqual((restored / 'peer_id_suffix').read_bytes(), b'123456789012')
                self.assertEqual((restored / 'torrents/sample.torrent').read_bytes(), b'fixture')
                self.assertFalse((restored / 'config.toml').exists())
                damaged = root / 'bad.age'
                damaged.write_bytes(archive.read_bytes()[:-1])
                self.assertRaises((pyrage.DecryptError, OSError), state.restore, damaged, root / 'bad', identity)
                self.assertFalse((root/'bad').exists())
            finally:
                conn.close()


if __name__ == '__main__':
    unittest.main()
