import importlib.util
import os
import signal
import subprocess
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

from practice_download import Session, wait_for


@unittest.skipUnless(sys.platform.startswith('linux') and importlib.util.find_spec('libtorrent')
                     and os.environ.get('TORRENTNGD_BIN'), 'requires Linux, libtorrent and TORRENTNGD_BIN')
class MediaHandoff(unittest.TestCase):
    def setUp(self):
        import tng_publish as media
        self.media = media
        self.root = self.temporary()
        self.server = Session(self.root / 'client')
        self.bin = Path(os.environ['TORRENTNGD_BIN']).resolve(strict=True)

    def temporary(self, parent=None):
        temp = tempfile.TemporaryDirectory(dir=parent)
        self.addCleanup(temp.cleanup)
        return Path(temp.name)

    def check_copy(self, folder, kind):
        api = self.server.call
        source = self.server.data
        inbox, stage = self.temporary(folder), self.temporary(folder)
        movie = source / 'Show'
        movie.mkdir()
        payload = movie / 'Film.mkv'
        payload.write_bytes(b'F' * 33001)
        sub = movie / 'Film.srt'
        sub.write_bytes(b'S' * 21)
        metadata = self.root / 'show.torrent'
        self.media.library.create(movie, metadata, kind, 16, ['http://127.0.0.1:1/announce'], True, False)
        with self.server.run(self.bin):
            key = self.server.add(metadata.read_bytes())
            uri = '/api/v1/torrents/' + key
            api(uri + '/recheck', 'POST')
            wait_for(lambda: api(uri)['amount_left'] == 0, 'media verification', 10)
            args = (api, metadata, source, stage, inbox)
            plan = self.media.publish(*args)
            self.assertTrue(plan['fits'])
            self.assertEqual(plan['writes'], 0)
            self.assertEqual(plan['same_device'], source.stat().st_dev == stage.stat().st_dev)
            self.assertEqual(list(inbox.iterdir()), [])
            with self.assertRaises(ValueError):
                self.media.publish(*args, apply=True, reserve=plan['free_bytes'])
            with patch.object(self.media, 'sync_directory', side_effect=OSError('simulated write error')):
                with self.assertRaises(OSError):
                    self.media.publish(*args, apply=True)
            self.assertEqual(list(inbox.iterdir()), [])
            self.assertEqual(list(stage.iterdir()), [])
            if not plan['same_device']:
                # Kill a separate writer just after the first file is durable.
                # No Python finally blocks run. Never automatically remove or
                # promote an old staging tree on a subsequent invocation.
                program = """
import os, signal, sys
from argparse import Namespace
from pathlib import Path
import tng_ops, tng_publish
metadata, source, stage, inbox, config = map(Path, sys.argv[1:])
api = tng_ops.connect(Namespace(desktop_config=config))
sync = os.fsync
def interrupt(fd):
    sync(fd)
    os.kill(os.getpid(), signal.SIGKILL)
os.fsync = interrupt
tng_publish.publish(api, metadata, source, stage, inbox, apply=True)
"""
                child = subprocess.run([sys.executable, '-c', program, metadata, source, stage, inbox,
                                        self.server.config], cwd=Path(__file__).parent,
                                       capture_output=True, timeout=30)
                self.assertEqual(child.returncode, -signal.SIGKILL, child.stderr)
                self.assertFalse(list(inbox.iterdir()))
                abandoned, = stage.iterdir()
                self.assertTrue(abandoned.name.startswith('.tng-'))
                self.assertEqual(len([f for f in abandoned.rglob('*') if f.is_file()]), 1)
                self.assertEqual(payload.read_bytes(), b'F' * 33001)
            sub.write_bytes(b'?' * 21)
            with self.assertRaises(ValueError):
                self.media.publish(*args, apply=True)
            self.assertEqual(list(inbox.iterdir()), [])
            sub.write_bytes(b'S' * 21)
            report = self.media.publish(*args, apply=True)
            self.assertEqual(report['status'], 'ready_for_import')
            target = Path(report['path']) / 'Show'
            self.assertEqual((target / payload.name).read_bytes(), payload.read_bytes())
            self.assertFalse((target / payload.name).samefile(payload))
            self.assertEqual((target / sub.name).read_bytes(), sub.read_bytes())
            self.assertRaises(FileExistsError, self.media.publish, *args, apply=True)
            self.assertEqual(list(stage.iterdir()), [] if plan['same_device'] else [abandoned])

    def test_local_hybrid(self):
        self.check_copy(self.root, 'hybrid')

    def test_copy_between_filesystems(self):
        shm = Path('/dev/shm')
        if not os.access(shm, os.W_OK) or shm.stat().st_dev == self.root.stat().st_dev:
            self.skipTest('needs a second writable filesystem')
        self.check_copy(shm, 'v1')

    def test_atomic_rename_refuses_an_empty_concurrent_destination(self):
        source, target = self.temporary(self.root), self.temporary(self.root)
        before = target.stat().st_ino
        (source / 'file').touch()
        self.assertRaises(FileExistsError, self.media.atomic_install, source, target)
        self.assertEqual(target.stat().st_ino, before)
        self.assertTrue((source / 'file').is_file())
