"""Use placeholders and temporary signing keys. No installed client is modified."""
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest
import zipfile

SCRIPT = Path(__file__).resolve().parents[1] / 'packaging' / 'desktop' / 'package.sh'


@unittest.skipUnless(sys.platform == 'linux' and shutil.which('dpkg-deb'), 'requires dpkg-deb on Linux')
class Packages(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name)
        self.bin = self.home / 'placeholder'
        self.bin.write_text('one')
        self.out = self.home / 'dist'
        self.env = dict(HOME=tmp.name, PATH=os.environ['PATH'], TMPDIR=tmp.name,
                        DPKG_DEB_THREADS_MAX='1')

    def package(self, kind='linux', ok=True, **options):
        result = subprocess.run([SCRIPT, kind, kind+'-x86_64', 'v1.2.3', self.bin, self.bin, self.out],
                                env={**self.env, **options}, capture_output=True)
        self.assertEqual(result.returncode == 0, ok, result.stderr.decode())

    def test_installs_switches_and_uninstalls_only_managed_files(self):
        self.package()
        with tarfile.open(next(self.out.glob('*.tar.gz'))) as bundle:
            bundle.extractall(self.home, filter='data')
        directory = self.home / 'torrentng-desktop-v1.2.3-linux-x86_64'
        launcher = self.home / '.local/bin/torrentng-desktop'
        config = self.home / '.config/torrentng-desktop/config.toml'
        config.parent.mkdir(parents=True)
        config.write_text('settings')

        def change(cmd, ok=True):
            result = subprocess.run([sys.executable, '-I', directory / 'manage.py', cmd],
                                    env=self.env, capture_output=True)
            self.assertEqual(result.returncode == 0, ok, result.stderr.decode())
        change('install')
        change('install')
        self.assertEqual(launcher.read_text(), 'one')
        (directory / 'torrentng-desktop').write_text('two')
        change('install')
        self.assertEqual(launcher.read_text(), 'two')
        change('rollback')
        self.assertEqual(launcher.read_text(), 'one')
        launcher.write_text('unexpected edit')
        change('uninstall', False)
        self.assertEqual(launcher.read_text(), 'unexpected edit')
        launcher.write_text('one')
        change('uninstall')
        self.assertFalse(os.path.lexists(launcher))
        self.assertEqual(config.read_text(), 'settings')
        launcher.write_text('other program')
        change('install', False)
        self.assertEqual(launcher.read_text(), 'other program')

    def test_fail_closed_and_windows_contents(self):
        for kind in ['windows', 'macos', 'linux']:
            self.package(kind, False, TNG_REQUIRE_SIGNING='1')
        self.package('macos', False, TNG_NOTARY_PROFILE='test')
        self.package('windows', False, TNG_WINDOWS_CERT_SHA1='x')
        self.assertFalse(self.out.exists())
        self.package('windows')
        with zipfile.ZipFile(next(self.out.glob('*.zip'))) as bundle:
            self.assertIn('tools/practice_download.py', bundle.namelist())
            self.assertEqual(bundle.read('TorrentNG.exe'), b'one')
            self.assertEqual(bundle.read('torrentngd.exe'), b'one')

    @unittest.skipUnless(shutil.which('openssl'), 'requires OpenSSL')
    def test_linux_artifacts_have_verifiable_detached_signatures(self):
        def keypair(name):
            key = self.home / name
            public = key.with_suffix('.pub')
            subprocess.run(['openssl', 'genpkey', '-algorithm', 'EC', '-pkeyopt', 'ec_paramgen_curve:P-256',
                            '-out', key], env=self.env, check=True, capture_output=True)
            subprocess.run(['openssl', 'pkey', '-in', key, '-pubout', '-out', public],
                           env=self.env, check=True, capture_output=True)
            return key, public
        key, public = keypair('test')
        _, other = keypair('other')
        self.package(ok=False, TNG_LINUX_SIGNING_KEY=key, TNG_LINUX_PUBLIC_KEY=other)
        self.assertEqual(list(self.out.iterdir()), [])
        self.package(TNG_REQUIRE_SIGNING='1', TNG_LINUX_SIGNING_KEY=key, TNG_LINUX_PUBLIC_KEY=public)
        signatures = list(self.out.glob('*.sig'))
        self.assertEqual(len(signatures), 2)
        for signature in signatures:
            subprocess.run(['openssl', 'dgst', '-sha256', '-verify', public, '-signature', signature,
                            signature.with_suffix('')], env=self.env, check=True, capture_output=True)
