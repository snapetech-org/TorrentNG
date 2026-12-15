"""PF rules and preflight invariants. The Darwin-only test invokes Apple's parser."""

import ipaddress
import os
import subprocess
import sys
import unittest
from unittest.mock import patch

import tng_macos_vpn as vpn

TUNNEL = """utun32: flags=8051<UP,POINTOPOINT,RUNNING,MULTICAST> mtu 1420
    inet 10.0.1.2 --> 10.0.1.1 netmask 0xffffffff
    inet6 fe80::321%utun32 prefixlen 64
    inet6 2001:db8::17 prefixlen 128
"""


class MacBoundary(unittest.TestCase):
    def test_reject_unusable_or_injected_adapter(self):
        for text in [
            TUNNEL.replace("UP,", ""),
            TUNNEL.splitlines()[0],
            TUNNEL.replace("utun32", "en1"),
        ]:
            with self.assertRaises(ValueError):
                vpn.tunnel("utun32", text)
        for adapter in ["en1", "utun2\npass all", "utun", "utun-1"]:
            with self.assertRaises(ValueError):
                vpn.rules(500, adapter, [])
        with self.assertRaises(ValueError):
            vpn.rules(0, "utun1", [])

    def test_only_restricts_dedicated_user_and_pins_addresses(self):
        ips = vpn.tunnel("utun32", TUNNEL)
        self.assertEqual([str(ip) for ip in ips], ["10.0.1.2", "2001:db8::17"])
        lines = vpn.rules(502, "utun32", ips).splitlines()
        self.assertEqual(len(lines), 16)
        self.assertTrue(
            all(
                line.startswith("block drop ") and line.endswith("user = 502")
                for line in lines
            )
        )
        self.assertEqual(sum("on ! utun32" in line for line in lines), 8)
        self.assertEqual(sum("2001:db8::17" in line for line in lines), 4)
        self.assertIn(
            "block drop out quick on utun32 inet proto tcp from ! 10.0.1.2 to any user = 502",
            lines,
        )
        self.assertIn(
            "block drop in quick on utun32 inet6 proto udp from any to ! 2001:db8::17 user = 502",
            lines,
        )
        self.assertNotIn("{", "\n".join(lines))
        self.assertIn(
            "on utun32 inet6 proto udp from any to any",
            vpn.rules(502, "utun32", ips[:1]),
        )
        with self.assertRaises(ValueError):
            vpn.rules(502, "utun32", [*ips, ipaddress.ip_address("10.0.1.3")])

    def test_no_shadowing_or_disabled_pf(self):
        for status, rules in [
            ("Disabled", 'anchor "org.torrentng" quick all'),
            ("Enabled", 'pass all\nanchor "org.torrentng" quick all'),
            ("Enabled", 'anchor "org.torrentng" all'),
            ("Enabled", 'anchor "org.torrentng" quick on en0 all'),
            ("Enabled", 'anchor "org.torrentng"'),
            ("Enabled", 'anchor "org.torrentng/*" quick all'),
        ]:
            with (
                patch.object(vpn, "command", side_effect=["Status: " + status, rules]),
                self.assertRaises(RuntimeError),
            ):
                vpn.preflight()

    def test_unconditional_quick_anchor_must_be_first(self):
        for suffix in ("quick", "all quick", "quick all"):
            rules = f'anchor "org.torrentng" {suffix}\npass all'
            with patch.object(vpn, "command", side_effect=["Status: Enabled", rules]):
                vpn.preflight()

    @unittest.skipUnless(
        sys.platform == "darwin" and os.getuid() == 0,
        "requires a privileged macOS runner",
    )
    def test_pfctl_parses_both_families_without_installing(self):
        # Only synthetic fixtures are included in failure diagnostics.
        # Never load the candidate policy or modify the runner firewall.
        for scenario, args, source in [
            ("root", [], f'anchor "{vpn.ANCHOR}" quick\n'),
            *[
                (
                    count,
                    ["-a", vpn.ANCHOR],
                    vpn.rules(502, "utun32", vpn.tunnel("utun32", TUNNEL)[:count]),
                )
                for count in (1, 2)
            ],
        ]:
            with self.subTest(scenario=scenario):
                try:
                    vpn.command(vpn.PF, "-n", *args, "-f", "-", source=source)
                except subprocess.CalledProcessError as error:
                    self.fail(
                        f"pfctl rejected fixture {scenario}: {error.stderr}\n{source}"
                    )
