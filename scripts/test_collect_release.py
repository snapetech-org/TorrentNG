"""Keep the shipped launcher aligned with the measured eight-block control."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]


@unittest.skipUnless(sys.platform == "linux", "Linux release launcher")
class CollectRelease(unittest.TestCase):
    def test_settings_and_arguments(self):
        profiles = ROOT / "certification/reports/seed-pulse-20261217/profiles.json"
        expected = json.loads(profiles.read_text())["runtime"]["collect"]
        expected["TNG_STORAGE_BACKEND"] = "pread"
        with tempfile.TemporaryDirectory(prefix="collect test ") as directory:
            root = Path(directory).resolve()
            launcher = root / "torrentngd-collect"
            shutil.copy2(ROOT / "scripts/torrentngd-collect", launcher)
            binary = root / "torrentngd"
            binary.write_text("#!/usr/bin/env python3\nimport json,os,sys\nprint(json.dumps([dict(os.environ),sys.argv[1:]]))\n")
            binary.chmod(0o700)
            env = dict(PATH=os.environ["PATH"], TNG_UPLOAD_REFILL_WAIT="credit",
                       TNG_UPLOAD_PROGRESS="window", TNG_STORAGE_SCATTER_FRAMES="pair",
                       TORRENTNGD_CONFIG="/test folder/config.toml")
            args = [str(launcher), "one argument", "--version"]
            def launch():
                return json.loads(subprocess.check_output(args, env=env))
            actual, forwarded = launch()
            self.assertEqual(forwarded, args[1:])
            self.assertEqual(actual["TORRENTNGD_CONFIG"], env["TORRENTNGD_CONFIG"])
            self.assertEqual(actual["TNG_STATIC_DIR"], str(root / "webui"))
            self.assertEqual({k: v for k, v in actual.items()
                              if k in expected or k.startswith("TNG_") and k != "TNG_STATIC_DIR"}, expected)
            env.update(GLIBC_TUNABLES="glibc.malloc.trim_threshold=1024:glibc.malloc.tcache_count=7",
                       TNG_STATIC_DIR="/custom")
            actual, _ = launch()
            self.assertEqual(actual["GLIBC_TUNABLES"], "glibc.malloc.tcache_count=1:glibc.malloc.trim_threshold=1024")
            self.assertEqual(actual["TNG_STATIC_DIR"], "/custom")
