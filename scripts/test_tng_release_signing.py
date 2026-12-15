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

    def release(self, platform="linux", tag="v1.2.3", **env):
        return subprocess.run(
            [
                DESKTOP / "release.sh",
                platform,
                platform + "-x86_64",
                tag,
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

    @unittest.skipUnless(
        all(shutil.which(tool) for tool in ("openssl", "dpkg-deb", "dpkg"))
        and (shutil.which("fakeroot") or getattr(os, "geteuid", lambda: -1)() == 0),
        "Linux package lifecycle tools",
    )
    def test_linux_upgrade_requires_both_keys_and_restores_the_previous_program(self):
        if subprocess.check_output(["dpkg", "--print-architecture"]).strip() != b"amd64":
            self.skipTest("Linux x86-64 fixture")
        args = [DESKTOP / "check-linux-upgrade.sh"]
        for tag in ("v1.2.2", "v1.2.3"):
            self.dest = self.root / tag
            self.binary.write_text(f'#!/bin/sh\n# {tag}\ntest "$1" = --practice\n')
            key = subprocess.check_output(
                ["openssl", "genpkey", "-algorithm", "EC", "-pkeyopt", "ec_paramgen_curve:P-256"]
            )
            pub = subprocess.check_output(["openssl", "pkey", "-pubout"], input=key)
            verify = self.root / (tag + ".pem")
            verify.write_bytes(pub)
            output = self.release(
                tag=tag, TNG_LINUX_PRIVATE_PEM=key.decode(), TNG_LINUX_VERIFY_PEM=pub.decode()
            )
            self.assertEqual(output.returncode, 0, output.stderr.decode())
            args.extend([self.dest, verify])
        for wrong in (2, 4):
            mismatch = args.copy()
            mismatch[wrong] = args[6 - wrong]
            rejected = subprocess.run(mismatch, capture_output=True, env=self.env, timeout=30)
            self.assertNotEqual(rejected.returncode, 0)
            self.assertNotIn(b"Installed ", rejected.stdout)
            self.assertFalse(list(self.temp.iterdir()))
        result = subprocess.run(args, capture_output=True, env=self.env, timeout=60)
        self.assertEqual(result.returncode, 0, result.stderr.decode())
        self.assertIn(b"downgrade and purge passed", result.stdout)
        self.assertFalse(list(self.temp.iterdir()))

    def test_shared_identity_requires_explicit_source_and_matching_team(self):
        common = dict(
            TNG_MAC_SIGN_IDENTITY="Developer ID Application: Test (AB12345678)",
            TNG_MAC_INSTALL_IDENTITY="Developer ID Installer: Test (AB12345678)",
            TNG_SHARED_MAC_P12_PASSWORD="fixture-password",
            TNG_SHARED_MAC_P12_BASE64="c2FtcGxl",
        )
        for source, team in (("invalid", "AB12345678"), ("shared", "XX12345678"), ("shared", "AB12345678")):
            result = self.release("macos", TNG_SIGNING_SOURCE=source, TNG_SHARED_TEAM_ID=team, **common)
            self.assertNotEqual(result.returncode, 0)
            self.assertNotIn(b"fixture-password", result.stdout + result.stderr)
            if team.startswith("XX"):
                self.assertIn(b"does not match", result.stderr)
            self.assertFalse(self.dest.exists())
            self.assertFalse(list(self.temp.iterdir()))

    def test_mac_delivery_verifies_extracted_executables_before_publishing(self):
        # Linux can exercise the packaging order and failure behavior with
        # fixture tools. Only the native job validates actual Apple signatures.
        commands = self.root / "commands"
        commands.mkdir()
        self.binary.write_text(
            '#!/bin/sh\n[ "$1" = "--version" ] || exit 2\necho checked >> "$HOME/checks"\n'
        )
        fixture = commands / "tool"
        fixture.write_text("""#!/usr/bin/env bash
set -eu
case "$(basename "$0"):$1" in
    hdiutil:create)
        test -d "$5/TorrentNG.app" && test -L "$5/Applications" || exit 3
        echo "$5" > "$HOME/image"
        touch "${!#}" ;;
    hdiutil:attach)
        cp -a "$(cat "$HOME/image")/TorrentNG.app" "$5/"
        if [[ "$BREAK" = disk ]]; then echo altered >> "$5/TorrentNG.app/Contents/MacOS/torrentngd"; fi ;;
    hdiutil:detach) echo detached >> "$HOME/detaches" ;;
    ditto:*) cp -a "$1" "$2" ;;
    xcrun:notarytool) if [[ "$BREAK" = notarize ]]; then exit 4; fi ;;
    pkgbuild:*) echo "$2" > "$HOME/installer"; touch "${!#}" ;;
    pkgutil:--expand-full)
        mkdir "$3"
        cp -a "$(cat "$HOME/installer")" "$3/"
        if [[ "$BREAK" = package ]]; then echo altered >> "$3/TorrentNG.app/Contents/MacOS/torrentng-desktop"; fi ;;
    codesign:*|plutil:*|spctl:*|xcrun:stapler|pkgutil:--check-signature) ;;
    *) exit 5 ;;
esac
""")
        fixture.chmod(0o755)
        for name in ("hdiutil", "ditto", "codesign", "plutil", "xcrun", "pkgutil", "pkgbuild", "spctl"):
            (commands / name).symlink_to(fixture)

        for fault in ("notarize", "disk", "package", ""):
            with self.subTest(fault=fault):
                checks = self.root / "checks"
                checks.unlink(missing_ok=True)
                result = subprocess.run(
                    [
                        DESKTOP / "package.sh",
                        "macos",
                        "macos-aarch64",
                        "v1.2.3",
                        self.binary,
                        self.binary,
                        self.dest,
                    ],
                    env={
                        **self.env,
                        "PATH": f"{commands}:{self.env['PATH']}",
                        "TNG_REQUIRE_SIGNING": "1",
                        "TNG_NOTARY_PROFILE": "fixture",
                        "TNG_MAC_SIGN_IDENTITY": "Developer ID Application: Fixture (AB12345678)",
                        "TNG_MAC_INSTALL_IDENTITY": "Developer ID Installer: Fixture (AB12345678)",
                        "BREAK": fault,
                    },
                    capture_output=True,
                    check=False,
                )
                if fault:
                    self.assertNotEqual(result.returncode, 0)
                    self.assertFalse(list(self.dest.iterdir()))
                else:
                    self.assertEqual(result.returncode, 0, result.stderr.decode())
                    self.assertEqual({p.suffix for p in self.dest.iterdir()}, {".dmg", ".pkg"})
                    self.assertEqual(checks.read_text().splitlines(), ["checked", "checked"])
                self.assertFalse(list(self.temp.iterdir()))
        self.assertEqual((self.root / "detaches").read_text().splitlines(), ["detached"] * 3)

    @unittest.skipUnless(shutil.which("makensis"), "requires NSIS")
    def test_installer_compiles_and_keeps_zip(self):
        result = self.release("windows", TNG_REQUIRE_SIGNING="0", TNG_WINDOWS_INSTALLER="1")
        self.assertEqual(result.returncode, 0, result.stderr.decode())
        self.assertTrue(next(self.dest.glob("*-install.exe")).read_bytes().startswith(b"MZ"))
        self.assertTrue(next(self.dest.glob("*.zip")).is_file())


if __name__ == "__main__":
    unittest.main()
