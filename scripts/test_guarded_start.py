"""Exercise guarded daemon startup without changing host routing or firewall rules."""

import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path

from practice_download import Session


@unittest.skipUnless(os.environ.get("TORRENTNGD_BIN"), "build the native daemon")
class GuardStartup(unittest.TestCase):
    def test_refuses_system_dns_and_missing_firewall(self):
        with tempfile.TemporaryDirectory() as tmp:
            session = Session(Path(tmp).resolve())
            original = session.config.read_text()
            for keys in [
                {"vpn_dns_https": "https://resolver.invalid/query"},
                {"vpn_dns_https": "http://192.0.2.1/query"},
                {"vpn_interface": "Missing-TNG-Test-Adapter"},
                {
                    "vpn_interface": "Missing-TNG-Test-Adapter",
                    "vpn_dns_https": "https://192.0.2.1/query",
                },
            ]:
                cfg = "\n".join(
                    f"{key}={json.dumps(value)}" for key, value in keys.items()
                )
                session.config.write_text(
                    original.replace("[network]", "[network]\n" + cfg)
                )
                result = subprocess.run(
                    [os.environ["TORRENTNGD_BIN"]],
                    env={**os.environ, "TORRENTNGD_CONFIG": str(session.config)},
                    capture_output=True,
                    timeout=15,
                    check=False,
                )
                self.assertNotEqual(result.returncode, 0)
                self.assertNotIn(session.token.encode(), result.stderr)
                self.assertFalse((Path(tmp) / "state" / "peer_id_suffix").exists())
            session.config.write_text(
                original.replace(
                    "[network]", '[network]\nvpn_dns_https="https://192.0.2.1/query"'
                )
            )
            with session.run(Path(os.environ["TORRENTNGD_BIN"])):
                self.assertEqual(session.call("/api/v1/torrents")["total"], 0)
