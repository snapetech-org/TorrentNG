"""Exercise isolated native migration with actual qBittorrent and Transmission field layouts."""

import hashlib
import json
import os
import sqlite3
import subprocess
import tempfile
import tomllib
import unittest
from contextlib import closing
from pathlib import Path

from practice_download import Session, encode, wait_for


@unittest.skipUnless(os.environ.get("TORRENTNGD_BIN"), "set TORRENTNGD_BIN")
class Staging(unittest.TestCase):
    def test_policy_and_nonreplacement(self):
        for client in ("qbittorrent", "transmission"):
            with self.subTest(client=client), tempfile.TemporaryDirectory() as temp:
                root = Path(temp)
                source, stage, report = root / "old", root / "new", root / "report.json"
                source.mkdir()
                (root / "data").mkdir()
                info = {
                    "name": "practice",
                    "length": 1,
                    "piece length": 16384,
                    "private": 1,
                    # nosemgrep: python.lang.security.insecure-hash-algorithms.insecure-hash-algorithm-sha1 -- BEP 3 requires SHA-1 for BitTorrent v1 piece hashes or info hashes; this is protocol interoperability, not a security digest.
                    "pieces": hashlib.sha1(b"x", usedforsecurity=False).digest(),
                }
                (source / "sample.torrent").write_bytes(encode({"info": info}))
                if client == "qbittorrent":
                    ext = "fastresume"
                    fields = {
                        "qBt-category": "films",
                        "qBt-ratioLimit": 2350,
                        "qBt-tags": ["practice"],
                        "seeding_time": 35,
                        "download_rate_limit": 500000,
                        "file_priority": [1],
                    }
                else:
                    ext = "resume"
                    fields = {
                        "dnd": [0],
                        "priority": [0],
                        "labels": ["practice"],
                        "seeding-time-seconds": 35,
                        "speed-limit-down": {"speed-Bps": 500000, "use-speed-limit": 1},
                        "ratio-limit": {"ratio-limit": "2.350000", "ratio-mode": 1},
                    }
                (source / ("sample." + ext)).write_bytes(
                    encode({**fields, "paused": 0, "destination": str(root / "data")})
                )
                old = {f: f.read_bytes() for f in source.iterdir()}
                cmd = [
                    os.environ["TORRENTNGD_BIN"],
                    "migrate",
                    "--source",
                    client,
                    "--from",
                    str(source),
                    "--apply",
                    "--yes",
                    "--stage",
                    str(stage),
                ]
                for extra in (
                    [],
                    ["--storage-root", str(source)],
                    ["--storage-root", str(root)],
                ):
                    rejected = subprocess.run(cmd + extra, capture_output=True, check=False)
                    self.assertNotEqual(rejected.returncode, 0)
                    self.assertIn(b"--storage-root", rejected.stderr)
                    self.assertFalse(stage.exists())
                if os.name == "posix":
                    link = root / "data/escape"
                    link.symlink_to(source, target_is_directory=True)
                    escaped = subprocess.run(
                        cmd + ["--storage-root", str(root / "data"), "--remap", f"{root / 'data'}={link}"],
                        capture_output=True,
                        check=False,
                    )
                    self.assertNotEqual(escaped.returncode, 0)
                    self.assertIn(b"--storage-root", escaped.stderr)
                    self.assertFalse(stage.exists())
                cmd += ["--storage-root", str(root / "data")]
                subprocess.run(
                    cmd + ["--report-json", str(report)],
                    check=True,
                    capture_output=True,
                )
                row = json.loads(report.read_text())["torrents"][0]
                self.assertFalse(row["paused"])
                self.assertEqual(row["target_state"], "stopped")
                self.assertEqual(row["tags"], ["practice"])
                self.assertTrue(row["files"][0]["wanted"])
                config = (stage / "torrentng.toml").read_bytes()
                self.assertNotEqual(subprocess.run(cmd, capture_output=True, check=False).returncode, 0)
                self.assertEqual((stage / "torrentng.toml").read_bytes(), config)
                with closing(sqlite3.connect(stage / "session/state.db")) as db:
                    self.assertEqual(
                        db.execute("""SELECT state,download_limit,seed_ratio_limit,active_ms,
                        wanted FROM torrents JOIN torrent_limits USING(info_hash)
                        JOIN torrent_seed_clock USING(info_hash) JOIN torrent_files USING(info_hash)""").fetchall(),
                        [("stopped", 500000, 2.35, 35000, 1)],
                    )
                # Boot the generated configuration on disposable ports. Verify that
                # both API projections survive loading the session from storage.
                instance = Session(root / "instance")
                instance.token = tomllib.loads(config.decode())["auth"]["api_tokens"][0]
                instance.config.write_text(
                    config.decode().replace("127.0.0.1:8080", f"127.0.0.1:{instance.api_port}")
                    + f"\n[network]\nlisten_port={instance.peer}\n"
                )
                for _ in range(2):
                    with instance.run(Path(os.environ["TORRENTNGD_BIN"])):
                        (item,) = wait_for(
                            lambda instance=instance: instance.call("/api/v2/torrents/info"),
                            "staged torrent",
                            seconds=6,
                        )
                        self.assertEqual(item["hash"], row["info_hash"])
                        self.assertIn(item["state"], ("pausedDL", "stoppedDL"))
                        self.assertEqual(item["tags"], "practice")
                        self.assertEqual(Path(item["save_path"]), root / "data")
                        limits = instance.call(f"/api/v1/torrents/{item['hash']}/limits")
                        self.assertEqual(limits["seed_ratio_limit"], 2.35)
                        self.assertEqual(limits["download_limit"], 500000)
                self.assertEqual({f: f.read_bytes() for f in source.iterdir()}, old)


if __name__ == "__main__":
    unittest.main()
