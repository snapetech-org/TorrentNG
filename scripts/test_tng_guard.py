"""Guard validation without elevated privileges. See qualify_guard.py for live tests."""

import sys
import tempfile
import unittest
from pathlib import Path

if sys.platform == "linux":
    import tng_guard as guard


@unittest.skipUnless(sys.platform == "linux", "Linux namespaces")
class Policy(unittest.TestCase):
    def test_tun_requires_carrier_and_point_to_point(self):
        tun = {"linkinfo": {"info_kind": "tun"}}
        guard.check_tunnel({**tun, "flags": ["UP", "LOWER_UP", "POINTOPOINT"]})
        for flags in (
            ["UP", "POINTOPOINT"],
            ["UP", "BROADCAST", "LOWER_UP"],
            ["POINTOPOINT", "LOWER_UP"],
        ):
            with self.assertRaises(ValueError):
                guard.check_tunnel({**tun, "flags": flags})
        guard.check_tunnel({"linkinfo": {"info_kind": "wireguard"}, "flags": ["UP"]})

    def test_unsafe_network_policy_rejected(self):
        vpn = {"namespace": "tng", "interface": "wg0", "api_port": 8080, "dns": ["10.9.0.1"]}
        guard.validate({"vpn": vpn})
        for change in (
            {"interface": "lo"},
            {"interface": "wg0;quit"},
            {"dns": ["::1"]},
            {"namespace": "../host"},
            {"dns": ["::ffff:127.0.0.1"]},
            {"api_port": "80"},
        ):
            with self.assertRaises(ValueError):
                guard.validate({"vpn": {**vpn, **change}})
        with self.assertRaises(ValueError):
            guard.validate({})

    def test_index_and_no_broad_connection_exception(self):
        script = guard.rules(57, 8080)
        self.assertIn("meta oif 57 accept", script)
        self.assertIn("table inet torrentng_guard", script)
        self.assertEqual(script.count("policy drop"), 2)
        self.assertTrue(
            all('oifname "lo"' in line for line in script.splitlines() if "established" in line)
        )
        with self.assertRaises(ValueError):
            guard.rules(1, 8080)

    def test_a_valid_marker_on_an_unmounted_directory_is_insufficient(self):
        with tempfile.TemporaryDirectory() as name:
            marker = Path(name) / ".id"
            marker.write_text("expected")
            with self.assertRaisesRegex(ValueError, "mount point"):
                guard.probe_volume({"marker": str(marker), "expected": "expected"}, True)
            self.assertEqual(list(marker.parent.iterdir()), [marker])


if __name__ == "__main__":
    unittest.main()
