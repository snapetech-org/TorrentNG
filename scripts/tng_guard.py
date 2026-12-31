#!/usr/bin/env python3
"""Supervise one Linux TorrentNG service in dedicated network and mount namespaces."""

import argparse
import ctypes
import fcntl
import ipaddress
import json
import os
import pwd
import re
import secrets
import signal
import stat
import subprocess
import sys
import tempfile
import time
from pathlib import Path

PATH = "/usr/sbin:/usr/bin:/sbin:/bin"
CLONE_NEWNS = 0x00020000
CLONE_NEWNET = 0x40000000


def check(condition, message):
    if not condition:
        raise ValueError(message)


def call(name, *args):
    lib = ctypes.CDLL(None, use_errno=True)
    if getattr(lib, name)(*args) != 0:
        code = ctypes.get_errno()
        raise OSError(code, os.strerror(code))


def command(*args, stdin=None):
    return subprocess.run(
        args,
        check=True,
        env={"PATH": PATH, "LC_ALL": "C"},
        input=stdin,
        stdout=subprocess.PIPE,
        text=True,
        timeout=10,
    ).stdout


def validate(plan):
    check(isinstance(plan, dict) and not set(plan) - {"vpn", "volumes"}, "unknown guard setting")
    vpn = plan.get("vpn")
    volumes = plan.get("volumes", [])
    check(vpn or volumes, "empty guard policy")
    check(isinstance(volumes, list) and len(volumes) <= 128, "invalid volume list")
    for entry in volumes:
        check(set(entry) == {"marker", "expected"}, "each volume needs marker and expected")
        marker = Path(entry["marker"])
        check(
            marker.is_absolute() and marker.parent != Path("/") and ".." not in marker.parts,
            "bad marker",
        )
        check(
            isinstance(entry["expected"], str) and 0 < len(entry["expected"].strip()) <= 1024,
            "bad volume ID",
        )
    if vpn is not None:
        check(
            set(vpn) == {"namespace", "interface", "dns", "api_port"},
            "incomplete VPN configuration",
        )
        for name in (vpn["namespace"], vpn["interface"]):
            check(
                re.fullmatch(r"[A-Za-z0-9_-][A-Za-z0-9_.-]{0,14}", name) and name != "lo",
                "invalid network name",
            )
        check(type(vpn["api_port"]) is int and 1024 <= vpn["api_port"] <= 65535, "invalid API port")
        check(
            isinstance(vpn["dns"], list) and 1 <= len(vpn["dns"]) <= 3,
            "provide one to three VPN nameservers",
        )
        for addr in vpn["dns"]:
            check(isinstance(addr, str) and "%" not in addr, "numeric DNS address required")
            ip = ipaddress.ip_address(addr)
            check(
                not (
                    ip.is_multicast
                    or ip.is_unspecified
                    or ip.is_loopback
                    or ip.is_link_local
                    or getattr(ip, "ipv4_mapped", None)
                ),
                "invalid VPN nameserver",
            )


def rules(index, port):
    # Replace just our table in one transaction. No established-flow exception
    # for another device. A new device with the same name gets another index.
    check(
        type(index) is int and index > 1 and type(port) is int and 1024 <= port <= 65535,
        "invalid interface or port",
    )
    return f"""add table inet torrentng_guard
delete table inet torrentng_guard
table inet torrentng_guard {{
  chain output {{
    type filter hook output priority 100; policy drop;
    meta oif {index} accept
    oifname "lo" tcp dport {port} accept
    oifname "lo" tcp sport {port} ct state established accept
    counter drop
  }}
  chain input {{
    type filter hook input priority 100; policy drop;
    meta iif {index} accept
    iifname "lo" accept
    counter drop
  }}
}}
"""


def check_tunnel(link):
    kind = link.get("linkinfo", {}).get("info_kind")
    flags = set(link.get("flags", []))
    check(kind in {"wireguard", "tun"} and "UP" in flags, "VPN device unavailable")
    # A persistent TUN device can remain administratively up after its
    # userspace process has disconnected. TAP also reports info_kind=tun.
    if kind == "tun":
        check({"LOWER_UP", "POINTOPOINT"} <= flags, "TUN carrier unavailable")


def enter_network(vpn):
    path = Path("/run/netns") / vpn["namespace"]
    # Hold the same namespace descriptor across the identity check and setns.
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW)
    try:
        ns = os.fstat(fd)
        for p in ("/proc/self/ns/net", "/proc/1/ns/net"):
            check(not os.path.samestat(ns, os.stat(p)), "refusing the host network namespace")
        call("setns", fd, CLONE_NEWNET)
    finally:
        os.close(fd)
    links = json.loads(command("ip", "-j", "-d", "link", "show"))
    check(
        {x["ifname"] for x in links} == {"lo", vpn["interface"]},
        "need a dedicated VPN-only namespace",
    )
    link = next(x for x in links if x["ifname"] == vpn["interface"])
    check_tunnel(link)
    for dns in vpn["dns"]:
        routes = json.loads(command("ip", "-j", "route", "get", dns))
        check(routes and routes[0].get("dev") == vpn["interface"], "DNS is not routed via VPN")
    return [ns.st_ino, link["ifindex"]]


def protect_network(vpn, identity, work):
    command("nft", "-f", "-", stdin=rules(identity[1], vpn["api_port"]))
    command("mount", "-t", "sysfs", "-o", "ro,nosuid,nodev,noexec", "sysfs", "/sys")
    # Isolate name service configuration from the host, including nscd.
    for name in ("resolv.conf", "nsswitch.conf"):
        target = "/etc/" + name
        command("mount", "--bind", str(work / name), target)
        command("mount", "-o", "remount,bind,ro", target)
    for path in ("/run/nscd", "/var/cache/nscd"):
        if Path(path).is_dir():
            command("mount", "-t", "tmpfs", "-o", "ro,size=4k,nosuid,nodev,noexec", "none", path)


def drop(account, parent):
    os.setgroups([])
    os.setgid(account.pw_gid)
    os.setuid(account.pw_uid)
    call("prctl", 38, 1, 0, 0, 0)  # PR_SET_NO_NEW_PRIVS
    call("prctl", 1, signal.SIGKILL, 0, 0, 0)  # PR_SET_PDEATHSIG resets on uid changes
    check(os.getppid() == parent, "supervisor exited")
    os.umask(0o077)


def mount_id(fd):
    for line in Path(f"/proc/self/fdinfo/{fd}").read_text().splitlines():
        if line.startswith("mnt_id:"):
            return int(line.split()[1])
    raise ValueError("missing mount ID")


def probe_volume(volume, write):
    marker = Path(volume["marker"])
    root = marker.parent
    check(root.resolve(strict=True) == root, "symlink in volume root")
    fd = os.open(root, os.O_RDONLY | os.O_NOFOLLOW | os.O_DIRECTORY)
    try:
        parent = os.open(root.parent, os.O_PATH | os.O_DIRECTORY)
        try:
            check(mount_id(fd) != mount_id(parent), "marker parent is not a mount point")
        finally:
            os.close(parent)
        file = os.open(marker.name, os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW, dir_fd=fd)
        try:
            meta = os.fstat(file)
            check(stat.S_ISREG(meta.st_mode) and meta.st_size <= 4096, "invalid volume marker")
            check(os.read(file, 4097).decode().strip() == volume["expected"], "wrong volume")
        finally:
            os.close(file)
        check(not os.fstatvfs(fd).f_flag & os.ST_RDONLY, "volume is read-only")
        if write:
            name = ".torrentng-probe-" + secrets.token_hex(12)
            test = os.open(
                name, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600, dir_fd=fd
            )
            try:
                check(os.write(test, b"probe") == 5, "volume write failed")
                os.fsync(test)
            finally:
                os.close(test)
                os.unlink(name, dir_fd=fd)
        return [mount_id(fd), meta.st_dev, meta.st_ino]
    finally:
        os.close(fd)


def run_child(mode, work, parent):
    call("prctl", 1, signal.SIGKILL, 0, 0, 0)
    check(os.getppid() == parent, "supervisor exited")
    settings = json.loads((work / "launch").read_text())
    policy = settings["policy"]
    account = pwd.getpwnam(settings["user"])
    check(account.pw_uid > 0 and account.pw_gid > 0, "a dedicated non-root user is required")
    vpn = policy.get("vpn")
    if mode == "serve":
        # A private snapshot retains mounts even if they detach on the host.
        call("unshare", CLONE_NEWNS)
        command("mount", "--make-rprivate", "/")
    network = enter_network(vpn) if vpn else []
    if vpn and mode == "serve":
        protect_network(vpn, network, work)
    drop(account, parent)
    volumes = [probe_volume(v, mode != "observe") for v in policy.get("volumes", [])]
    if mode != "serve":
        print(json.dumps([network, volumes]))
        return
    # A private mount namespace has new mount IDs. Compare device and marker inode.
    expected = json.loads((work / "ready").read_text())
    check(
        network == expected[0] and [v[1:] for v in volumes] == [v[1:] for v in expected[1]],
        "resource changed during startup",
    )
    env = {
        "PATH": PATH,
        "HOME": account.pw_dir,
        "TORRENTNGD_CONFIG": settings["config"],
        "TORRENTNG_REQUIREMENTS_FILE": str(work / "requirements"),
        **settings["options"],
    }
    os.chdir("/")
    os.execve(settings["daemon"], [settings["daemon"]], env)


def stop(proc):
    if proc is None or proc.poll() is not None:
        return
    proc.terminate()
    try:
        proc.wait(timeout=15)
    except subprocess.TimeoutExpired:
        proc.kill()
        # A process stuck in uninterruptible I/O still owns the session.
        # Don't start a replacement until it has actually exited.
        proc.wait()


def supervise(settings, work, seconds):
    policy = settings["policy"]
    validate(policy)
    vpn = policy.get("vpn")
    (work / "launch").write_text(json.dumps(settings))
    requirement = {"volumes": policy.get("volumes", [])}
    if vpn:
        requirement["isolated_interface"] = vpn["interface"]
        requirement["guarded_api_port"] = vpn["api_port"]
        (work / "resolv.conf").write_text(
            "".join("nameserver " + a + "\n" for a in vpn["dns"]) + "options timeout:2 attempts:2\n"
        )
        lines = Path("/etc/nsswitch.conf").read_text().splitlines()
        (work / "nsswitch.conf").write_text(
            "\n".join(l for l in lines if not re.match(r"^\s*hosts\s*:", l))
            + "\nhosts: files dns\n"
        )
    (work / "requirements").write_text(json.dumps(requirement))
    (work / "ready").touch()
    work.chmod(0o710)
    group = pwd.getpwnam(settings["user"]).pw_gid
    os.chown(work, 0, group)
    for file in work.iterdir():
        if file.name != "launch":
            os.chown(file, 0, group)
            file.chmod(0o640)

    def spawn(mode):
        return subprocess.Popen(
            [
                sys.executable,
                "-I",
                str(Path(__file__).resolve()),
                "--child",
                mode,
                str(work),
                str(os.getpid()),
            ],
            stdin=subprocess.DEVNULL,
            stdout=None if mode == "serve" else subprocess.PIPE,
            env={"PATH": PATH, "LC_ALL": "C"},
            text=True,
            start_new_session=True,
        )

    quitting = False

    def terminate(*_):
        nonlocal quitting
        quitting = True

    signal.signal(signal.SIGTERM, terminate)
    signal.signal(signal.SIGINT, terminate)
    proc = None
    baseline = None
    last_write = 0
    try:
        while not quitting:
            if proc and proc.poll() is not None:
                if proc.returncode == 0:
                    return
                proc = None
                baseline = None
                print("Service exited, checking resources before recovery", file=sys.stderr)
            writing = not proc or time.monotonic() - last_write >= 30
            probe = spawn("probe" if writing else "observe")
            result = None
            try:
                data, _ = probe.communicate(timeout=12)
                if probe.returncode == 0:
                    result = json.loads(data)
                    if writing:
                        last_write = time.monotonic()
            except subprocess.TimeoutExpired:
                probe.kill()
            if result is None or result != baseline:
                if proc:
                    print("Resource changed, stopping service", file=sys.stderr)
                    stop(proc)
                    proc = None
                baseline = result
            elif not proc and not quitting:
                (work / "ready").write_text(json.dumps(result))
                print("Resources stable, starting service", file=sys.stderr)
                proc = spawn("serve")
            probe.wait()
            for _ in range(seconds * 4):
                if quitting:
                    break
                time.sleep(0.25)
    finally:
        stop(proc)


def main():
    check(sys.platform == "linux" and os.geteuid() == 0, "run this Linux launcher as root")
    if len(sys.argv) == 5 and sys.argv[1] == "--child":
        run_child(sys.argv[2], Path(sys.argv[3]), int(sys.argv[4]))
        return
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ("policy", "daemon", "config", "user"):
        parser.add_argument("--" + arg, required=True)
    parser.add_argument("--interval", type=int, default=5, choices=range(1, 61), metavar="SECONDS")
    options = parser.parse_args()
    check(
        all(Path(path).is_absolute() for path in (options.policy, options.daemon, options.config)),
        "use absolute paths",
    )
    policy = json.loads(Path(options.policy).read_text())
    validate(policy)
    account = pwd.getpwnam(options.user)
    check(account.pw_uid > 0 and account.pw_gid > 0, "a dedicated non-root user is required")
    settings = {
        "policy": policy,
        "daemon": options.daemon,
        "config": options.config,
        "user": options.user,
        "options": {
            k: os.environ[k]
            for k in ("TORRENTNG_AUTOMATION_FILE", "TORRENTNG_SCOPED_TOKENS_FILE", "TNG_STATIC_DIR",
                      "TNG_SEED_STAGE", "TNG_SEED_STATUS", "TORRENTNG_QBIT_INFO_MAX_ROWS")
            if k in os.environ
        },
    }
    # Single owner per service user, even while waiting for a remount.
    os.umask(0o077)
    lock = os.open(
        f"/run/torrentng-guard-{account.pw_uid}.lock", os.O_CREAT | os.O_RDWR | os.O_NOFOLLOW, 0o600
    )
    fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    with tempfile.TemporaryDirectory(prefix="tng-", dir="/run") as temp:
        supervise(settings, Path(temp), options.interval)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, subprocess.SubprocessError) as err:
        print("Guard refused operation:", err, file=sys.stderr)
        sys.exit(1)
