"""Supervise a dedicated macOS TorrentNG account under a predeclared PF anchor."""

import argparse
import ipaddress
import os
import re
import signal
import subprocess
import sys
import time
import tomllib
from pathlib import Path

ANCHOR = "org.torrentng"
PF = "/sbin/pfctl"
ENV = {"PATH": "/usr/bin:/bin:/usr/sbin:/sbin", "LC_ALL": "C"}


def command(*argv, source=None):
    return subprocess.run(
        argv,
        input=source,
        timeout=4,
        check=True,
        text=True,
        env=ENV,
        capture_output=True,
    ).stdout.strip()


def tunnel(name, text):
    if not re.fullmatch(r"utun[0-9]{1,5}", name) or not text.startswith(name + ":"):
        raise ValueError("Expected an existing utun interface")
    flags = text.splitlines()[0].split("<", 1)[-1].split(">", 1)[0].split(",")
    if not {"UP", "POINTOPOINT", "RUNNING"}.issubset(flags):
        raise ValueError("Tunnel is down")
    ips = set()
    for raw in re.findall(r"^\s+inet6?\s+(\S+)", text, re.MULTILINE):
        addr = ipaddress.ip_address(raw.split("%")[0])
        if not (
            addr.is_link_local
            or addr.is_unspecified
            or addr.is_loopback
            or addr.is_multicast
        ):
            ips.add(addr)
    if not ips:
        raise ValueError("No usable tunnel address")
    return sorted(ips, key=lambda x: (x.version, int(x)))


def rules(uid, name, ips):
    if (
        not isinstance(uid, int)
        or uid <= 0
        or not re.fullmatch(r"utun[0-9]{1,5}", name)
    ):
        raise ValueError("Unsafe PF parameters")
    lines = []
    for family, version, loop in [("inet", 4, "127.0.0.0/8"), ("inet6", 6, "::1")]:
        addresses = [str(a) for a in ips if a.version == version]
        for proto in ["tcp", "udp"]:
            for direction in ["out", "in"]:
                common = f"block drop {direction} quick"
                opposite = (
                    f"from any to ! {loop}"
                    if direction == "out"
                    else f"from ! {loop} to any"
                )
                # No pass directives. Other firewall restrictions remain effective.
                lines.append(
                    f"{common} on ! {name} {family} proto {proto} {opposite} user = {uid}"
                )
                # A reused utun number with another address must not silently work.
                # A missing IP family blocks the whole family on this tunnel.
                match = "any" if not addresses else "! { " + ", ".join(addresses) + " }"
                # A negated PF address list expands to separate rules. Require a
                # single address per family to avoid blocking every valid source.
                if len(addresses) > 1:
                    raise ValueError("Expected a single VPN address per family")
                pin = (
                    f"from {match} to any"
                    if direction == "out"
                    else f"from any to {match}"
                )
                lines.append(
                    f"{common} on {name} {family} proto {proto} {pin} user = {uid}"
                )
    return "\n".join(lines) + "\n"


def preflight():
    if not re.search(r"^Status:\s+Enabled\b", command(PF, "-si"), re.MULTILINE):
        raise RuntimeError("PF is disabled")
    root = command(PF, "-sr").splitlines()
    if not root or not re.fullmatch(
        r'anchor "org\.torrentng"(?: quick(?: all)?| all quick)', root[0]
    ):
        raise RuntimeError(
            "Install the quick TorrentNG anchor before every filter rule"
        )


def readback():
    actual = command(PF, "-a", ANCHOR, "-sr")
    lines = actual.splitlines()
    if len(lines) != 16 or any(
        not line.startswith("block ") or "quick" not in line or "user" not in line
        for line in lines
    ):
        raise RuntimeError("Expected sixteen dedicated user block rules")
    return actual


def supervise(args):
    if sys.platform != "darwin" or os.getuid() != 0:
        raise RuntimeError("Run only as root on a dedicated macOS service host")
    import pwd

    account = pwd.getpwnam("_torrentng")
    if account.pw_uid == 0 or 80 in os.getgrouplist(account.pw_name, account.pw_gid):
        raise RuntimeError("Use an unprivileged _torrentng account")
    for path in (args.config, args.daemon):
        if not path.is_absolute() or path.resolve() != path or not path.is_file():
            raise RuntimeError("Use canonical absolute files")
        for component in (path, *path.parents):
            info = component.stat()
            if info.st_uid != 0 or info.st_mode & 0o022:
                raise RuntimeError(
                    "Use root-owned configuration, executable and directories"
                )
    network = tomllib.loads(args.config.read_text(encoding="utf-8"))["network"]
    name = network["vpn_interface"]
    if not network["vpn_dns_https"] or not re.fullmatch(r"utun[0-9]{1,5}", name):
        raise RuntimeError("Set a VPN interface and numeric HTTPS resolver")
    if (
        subprocess.run(
            ["/usr/bin/pgrep", "-u", str(account.pw_uid)],
            env=ENV,
            check=False,
            capture_output=True,
            timeout=4,
        ).returncode
        != 1
    ):
        raise RuntimeError("The service account must have no existing processes")
    preflight()
    ips = tunnel(name, command("/sbin/ifconfig", name))
    source = rules(account.pw_uid, name, ips)
    command(PF, "-n", "-a", ANCHOR, "-f", "-", source=source)
    if args.check:
        return
    command(PF, "-a", ANCHOR, "-f", "-", source=source)
    installed = readback()
    preflight()
    child = subprocess.Popen(
        [str(args.daemon)],
        cwd="/",
        user=account.pw_uid,
        group=account.pw_gid,
        extra_groups=[],
        umask=0o077,
        start_new_session=True,
        stdin=subprocess.PIPE,
        env={
            **ENV,
            "HOME": account.pw_dir,
            "TNG_PF_SUPERVISED": name,
            "TORRENTNGD_CONFIG": str(args.config),
        },
    )
    try:
        child.stdin.write(b"PF1\n")
        child.stdin.flush()
        while child.poll() is None:
            time.sleep(1)
            preflight()
            if (
                installed != readback()
                or tunnel(name, command("/sbin/ifconfig", name)) != ips
            ):
                raise RuntimeError("VPN or PF changed")
        return child.returncode
    finally:
        # Leave block rules installed even after a crash or signal.
        child.stdin.close()
        if child.poll() is None:
            child.terminate()
            try:
                child.wait(timeout=10)
            except subprocess.TimeoutExpired:
                child.kill()
                child.wait()


def stop(_signal, _frame):
    raise SystemExit(1)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("daemon", type=Path)
    parser.add_argument("config", type=Path)
    parser.add_argument("--check", action="store_true")
    signal.signal(signal.SIGTERM, stop)
    try:
        sys.exit(supervise(parser.parse_args()))
    except (ValueError, KeyError, RuntimeError, OSError, subprocess.SubprocessError):
        sys.exit(
            "VPN supervision stopped. Check the dedicated account, first PF anchor, tunnel, rules and file permissions."
        )
