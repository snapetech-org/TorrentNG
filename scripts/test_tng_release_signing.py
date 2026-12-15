"""Signing gate and package checks use ephemeral service keys."""

import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

DESKTOP = Path(__file__).resolve().parents[1] / "packaging/desktop"


@unittest.skipUnless(sys.platform == "linux", "Linux build host")
class TrustedDesktop(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.binary = self.root / "fixture"
        self.binary.write_bytes(b"application")
        self.dest = self.root / "packages"
        self.temp = self.root / "tmp"
        self.temp.mkdir()
        self.env = {"PATH": os.environ["PATH"], "HOME": tmp.name, "TMPDIR": str(self.temp)}
        if "NSISDIR" in os.environ:
            self.env["NSISDIR"] = os.environ["NSISDIR"]

    def release(self, platform="linux", **env):
        return subprocess.run(
            [
                DESKTOP / "release.sh",
                platform,
                platform + "-x86_64",
                "v1.2.3",
                self.binary,
                self.binary,
                self.dest,
            ],
            env={**self.env, "TNG_REQUIRE_SIGNING": "1", **env},
            capture_output=True,
            check=False,
        )

    def test_missing_credentials_and_unknown_mode_never_publish(self):
        for platform in ("linux", "macos", "windows"):
            self.assertNotEqual(self.release(platform).returncode, 0)
        self.assertNotEqual(self.release(TNG_REQUIRE_SIGNING="true").returncode, 0)
        self.assertFalse(self.dest.exists())
        self.assertFalse(list(self.temp.iterdir()))

    @unittest.skipUnless(shutil.which("openssl") and shutil.which("dpkg-deb"), "Linux build tools")
    def test_release_signatures_and_private_file_cleanup(self):
        key = subprocess.check_output(
            ["openssl", "genpkey", "-algorithm", "EC", "-pkeyopt", "ec_paramgen_curve:P-256"]
        )
        pub = subprocess.check_output(["openssl", "pkey", "-pubout"], input=key)
        result = self.release(TNG_LINUX_PRIVATE_PEM=key.decode(), TNG_LINUX_VERIFY_PEM=pub.decode())
        self.assertEqual(result.returncode, 0, result.stderr.decode())
        self.assertNotIn(b"PRIVATE KEY", result.stdout + result.stderr)
        self.assertFalse(list(self.temp.iterdir()))
        self.assertEqual(len(list(self.dest.glob("*.sig"))), 2)
        self.assertEqual(len(list(self.dest.iterdir())), 4)
        control = subprocess.check_output(["dpkg-deb", "--contents", next(self.dest.glob("*.deb"))])
        self.assertIn(b"drwxr-xr-x", control)

    @unittest.skipUnless(shutil.which("makensis"), "requires NSIS")
    def test_installer_compiles_and_keeps_zip(self):
        result = self.release("windows", TNG_REQUIRE_SIGNING="0", TNG_WINDOWS_INSTALLER="1")
        self.assertEqual(result.returncode, 0, result.stderr.decode())
        self.assertTrue(next(self.dest.glob("*-install.exe")).read_bytes().startswith(b"MZ"))
        self.assertTrue(next(self.dest.glob("*.zip")).is_file())


if __name__ == "__main__":
    unittest.main()
