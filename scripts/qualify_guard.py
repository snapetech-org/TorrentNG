#!/usr/bin/env python3
"""Run as root on a disposable Linux test VM. Creates private network and mount namespaces."""

import argparse
import fcntl
import hashlib
import json
import os
import pwd
import secrets
import socket
import struct
import subprocess
import sys
import tempfile
import time
from contextlib import ExitStack, contextmanager
from pathlib import Path
from urllib.error import HTTPError

import tng_guard as guard
from practice_download import Session, encode


def run(*args, stdin=None):
    return guard.command(*(str(arg) for arg in args), stdin=stdin)


def inside(script):
    return run("ip", "netns", "exec", "tng-test", sys.executable, "-I", "-c", script)


def wait(condition, description, timeout=90):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        if condition():
            return
        time.sleep(0.5)
    raise RuntimeError("timeout waiting for " + description)


@contextmanager
def api_network():
    # This single-threaded test process normally owns the other end of
    # the tunnel. Enter the client namespace only for loopback API calls.
    original = os.open("/proc/self/ns/net", os.O_RDONLY)
    try:
        client = os.open("/run/netns/tng-test", os.O_RDONLY | os.O_NOFOLLOW)
        try:
            guard.call("setns", client, guard.CLONE_NEWNET)
            try:
                yield
            finally:
                guard.call("setns", original, guard.CLONE_NEWNET)
        finally:
            os.close(client)
    finally:
        os.close(original)


def check_host_proxy(proxy, account, api):
    # Match systemd socket activation. Open only the host listener before
    # entering the VPN namespace, then give its descriptor to socket-proxyd.
    activate = """
import os, sys
os.dup2(int(sys.argv[1]), 3, inheritable=True)
os.set_inheritable(3, True)
os.environ.update(LISTEN_FDS="1", LISTEN_PID=str(os.getpid()))
os.execv(sys.argv[2], [sys.argv[2], "--connections-max=128", "--exit-idle-time=60s", sys.argv[3]])
"""
    port, token = api.api_port, api.token
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        listener.listen()
        with api_network():
            fd = listener.fileno()
            proc = subprocess.Popen(
                [sys.executable, "-I", "-c", activate, str(fd), str(proxy), f"127.0.0.1:{port}"],
                pass_fds=(fd,),
                user=account.pw_uid,
                group=account.pw_gid,
                extra_groups=[],
            )
        try:
            api.api_port = listener.getsockname()[1]
            guard.check(isinstance(api.call("/api/v2/torrents/info"), list), "relay failed")
            api.token = "invalid"
            try:
                api.call("/api/v1/torrents")
            except HTTPError as err:
                guard.check(err.code == 401, "unexpected invalid token status")
                err.close()
            else:
                raise RuntimeError("host relay accepted invalid token")
        finally:
            api.api_port, api.token = port, token
            guard.stop(proc)
    print("PASS loopback relay and token rejection", flush=True)


def write_payload(account, path, payload):
    # Use the service identity even on root-squashed exports.
    subprocess.run(
        [
            sys.executable,
            "-I",
            "-c",
            (
                "import os, sys\nwith open(sys.argv[1], 'wb') as f:\n"
                "    f.write(sys.stdin.buffer.read())\n    f.flush()\n    os.fsync(f.fileno())"
            ),
            str(path),
        ],
        user=account.pw_uid,
        group=account.pw_gid,
        extra_groups=[],
        check=True,
        timeout=20,
        input=payload,
    )


def verify_payload(api, uri, remaining):
    api.call(uri + "/recheck", "POST")
    wait(lambda: api.call(uri)["amount_left"] == remaining, "volume recheck")
    files = api.call(uri + "/files")
    guard.check(
        len(files) == 1 and files[0]["verified_bytes"] == files[0]["length"] - remaining,
        "file verification",
    )


@contextmanager
def tun_pair(local, remote):
    # This test only relays IP packets between two private namespaces. It
    # exercises a real Linux TUN interface, without an external VPN service.
    with ExitStack() as stack:
        fds = []
        for name in (local, remote):
            run("ip", "tuntap", "add", "dev", name, "mode", "tun")
            fd = os.open("/dev/net/tun", os.O_RDWR)
            stack.callback(os.close, fd)
            # TUNSETIFF, IFF_TUN | IFF_NO_PI from linux/if_tun.h.
            fcntl.ioctl(
                fd,
                getattr(fcntl, "TUNSETIFF", 0x400454CA),
                struct.pack("16sH22x", name.encode(), 0x1001),
            )
            fds.append(fd)
        pump = subprocess.Popen(
            [
                sys.executable,
                "-I",
                "-c",
                """import errno, os, select, sys
a,b=map(int,sys.argv[1:])
while True:
    for fd in select.select([a,b],[],[])[0]:
        try:
            packet=os.read(fd,65536)
            if not packet:sys.exit(1)
            os.write(b if fd==a else a,packet)
        except OSError as e:
            if e.errno not in (errno.ENETDOWN,errno.EIO):raise
""",
                *map(str, fds),
            ],
            pass_fds=fds,
        )
    try:
        yield pump
    finally:
        guard.stop(pump)


def wireguard_pair(ip):
    keys = {}
    for name in ("wg0", "wg1"):
        ip("link", "add", name, "type", "wireguard")
        private = run("wg", "genkey")
        keys[name] = run("wg", "pubkey", stdin=private).strip()
        run(
            "wg",
            "set",
            name,
            "listen-port",
            45000 + int(name[-1]),
            "private-key",
            "/dev/stdin",
            stdin=private,
        )
    run(
        "wg",
        "set",
        "wg0",
        "peer",
        keys["wg1"],
        "allowed-ips",
        "0.0.0.0/0,::/0",
        "endpoint",
        "127.0.0.1:45001",
    )
    run(
        "wg",
        "set",
        "wg1",
        "peer",
        keys["wg0"],
        "allowed-ips",
        "10.9.0.1/32,fd09::1/128",
        "endpoint",
        "127.0.0.1:45000",
    )


def test(root, args):
    with ExitStack() as stack:
        exercise(root, args, stack)


def exercise(root, args, stack):
    guard.check(not os.path.samefile("/proc/self/ns/net", "/proc/1/ns/net"), "need private network")
    guard.check(not os.path.samefile("/proc/self/ns/mnt", "/proc/1/ns/mnt"), "need private mounts")
    account = pwd.getpwnam(args.user)
    root.chmod(0o755)

    def ip(*params):
        return run("ip", *params)

    def vpn(*params):
        return ip("-n", "tng-test", *params)

    # All mounts and network changes are confined to this disposable process tree.
    run("mount", "-t", "tmpfs", "tmpfs", "/run")
    Path("/run/netns").mkdir()
    ip("link", "set", "lo", "up")
    ip("netns", "add", "tng-test")
    vpn("link", "set", "lo", "up")
    local, remote = ("tun0", "tun1") if args.tun else ("wg0", "wg1")
    if args.tun:
        pair = stack.enter_context(tun_pair(local, remote))
    else:
        wireguard_pair(ip)
    ip("link", "set", local, "netns", "tng-test")
    for fn, name, index in ((ip, remote, 2), (vpn, local, 1)):
        fn("link", "set", name, "up")
        fn("address", "add", f"10.9.0.{index}/24", "dev", name)
        fn("-6", "address", "add", f"fd09::{index}/64", "dev", name, "nodad")
    for family in ("-4", "-6"):
        vpn(family, "route", "add", "default", "dev", local, "metric", "100")
    data, wrong, mount, state = [root / k for k in ("volume", "wrong", "mount", "state")]
    if args.storage:
        data = args.storage / "volume"
    for path in (data, wrong, mount, state):
        path.mkdir()
        if path.stat().st_uid != account.pw_uid:
            os.chown(path, account.pw_uid, account.pw_gid)
    (data / ".id").write_text("original")
    (wrong / ".id").write_text("wrong")
    run("mount", "--bind", data, mount)
    policy = root / "policy"
    policy.write_text(
        json.dumps(
            {
                "volumes": [{"marker": str(mount / ".id"), "expected": "original"}],
                "vpn": {
                    "namespace": "tng-test",
                    "interface": local,
                    "api_port": 18080,
                    "dns": ["10.9.0.2"],
                },
            }
        )
    )
    api = Session(root / "api")
    api.api_port = 18080
    api.data = mount / "payload"
    api.token = secrets.token_hex(32)
    config = root / "config"
    config.write_text(f'''[daemon]
session_dir="{state}"
api_bind="127.0.0.1:18080"
[storage]
download_dir="{mount}/payload"
[dht]
enabled=false
[auth]
api_tokens=["{api.token}"]
''')
    config.chmod(0o640)
    os.chown(config, 0, account.pw_gid)
    proc = subprocess.Popen(
        [
            sys.executable,
            "-I",
            str(Path(guard.__file__).resolve()),
            "--user",
            args.user,
            "--config",
            str(config),
            "--daemon",
            str(args.daemon),
            "--policy",
            str(policy),
            "--interval",
            "1",
        ],
        stdout=subprocess.DEVNULL,
    )

    def daemon():
        guard.check(proc.poll() is None, "supervisor failed")
        for entry in Path("/proc").glob("[0-9]*/comm"):
            try:
                if entry.read_text().strip() == "torrentngd" and os.path.samefile(
                    entry.parent / "ns/net", "/run/netns/tng-test"
                ):
                    return int(entry.parent.name)
            except (FileNotFoundError, PermissionError, ProcessLookupError):
                pass
        return None

    def healthy():
        if not daemon():
            return False
        return (
            inside("""import socket
try:
 with socket.create_connection(('127.0.0.1',18080),3) as sock:
    sock.sendall(b'GET /health HTTP/1.0\\r\\nHost: localhost\\r\\n\\r\\n')
    print('ok' if b'200' in sock.recv(128) else 'wait')
except OSError:print('wait')""").strip()
            == "ok"
        )

    try:
        wait(healthy, "initial daemon")
        first = daemon()
        print("PASS service started in VPN namespace", flush=True)
        if args.proxy:
            check_host_proxy(args.proxy, account, api)
        guard.check(
            f"Uid:\t{account.pw_uid}\t" in Path(f"/proc/{first}/status").read_text(),
            "wrong service UID",
        )
        for family, addr, port in (
            (socket.AF_INET, "10.9.0.2", 53),
            (socket.AF_INET6, "fd09::2", 9053),
        ):
            with socket.socket(family, socket.SOCK_DGRAM) as sock:
                sock.settimeout(8)
                sock.bind((addr, port))
                inside(
                    f"import socket;s=socket.socket({int(family)},socket.SOCK_DGRAM);s.sendto(b'proof',('{addr}',{port}))"
                )
                guard.check(sock.recv(1024) == b"proof", "tunnel payload")
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as resolver:
            resolver.bind(("10.9.0.2", 53))
            resolver.settimeout(15)
            client = subprocess.Popen(
                [
                    "nsenter",
                    "--mount",
                    "--net",
                    "--target",
                    str(first),
                    sys.executable,
                    "-I",
                    "-c",
                    "import socket;raise SystemExit(0 if socket.gethostbyname('test.invalid')=='192.0.2.44' else 1)",
                ]
            )
            try:
                query, peer = resolver.recvfrom(512)
                guard.check(peer[0] == "10.9.0.1" and b"test" in query, "wrong DNS route")
                resolver.sendto(
                    query[:2]
                    + bytes.fromhex("81800001000100000000")
                    + query[12:]
                    + bytes.fromhex("c00c00010001000000010004c000022c"),
                    peer,
                )
                guard.check(client.wait(12) == 0, "DNS response failed")
            finally:
                guard.stop(client)
        print(f"PASS {local} IPv4, DNS resolution and IPv6 transfer", flush=True)
        inside("""import subprocess,socket,errno
def ip(*cmd):subprocess.run(['ip',*cmd],check=True)
import json
def dropped():
 rows=json.loads(subprocess.check_output(["nft","-j","list","chain","inet","torrentng_guard","output"]))["nftables"]
 return sum(x["counter"]["packets"] for item in rows for x in item.get("rule",{}).get("expr",[]) if "counter" in x)
ip('link','add','fallback','type','dummy')
ip('link','set','fallback','up')
ip('addr','add','192.0.2.5/24','dev','fallback')
ip('-6','addr','add','2001:db8::5/64','dev','fallback','nodad')
for family,addr in ((socket.AF_INET,'192.0.2.2'),(socket.AF_INET6,'2001:db8::2')):
 ip('-4' if family==socket.AF_INET else '-6','route','add','default','dev','fallback','metric','1')
 for port in (53,443,6881):
    try:socket.socket(family,socket.SOCK_DGRAM).sendto(b'blocked',(addr,port))
    except OSError as e:
        if e.errno!=errno.EPERM:raise
    else:raise RuntimeError('fallback packet escaped')
    before=dropped()
    with socket.socket(family,socket.SOCK_STREAM) as conn:
        conn.setblocking(False)
        conn.connect_ex((addr,port))
        if dropped() <= before:raise RuntimeError('TCP fallback connection was not filtered')
""")
        vpn("link", "set", local, "down")
        wait(lambda: not daemon(), "tunnel loss")
        print("PASS alternate routes blocked for both families and service stopped", flush=True)
        vpn("link", "del", "fallback")
        vpn("link", "set", local, "up")
        for family in ("-4", "-6"):
            vpn(family, "route", "replace", "default", "dev", local, "metric", "100")
        wait(healthy, "tunnel return")
        second = daemon()
        guard.check(second != first, "expected fresh instance")
        print("PASS tunnel return", flush=True)
        payload = secrets.token_bytes(16384)
        path = api.data / "practice.bin"
        write_payload(account, path, payload)
        torrent = encode(
            {
                "info": {
                    "name": path.name,
                    "length": len(payload),
                    "private": 1,
                    "piece length": 16384,
                    # nosemgrep: python.lang.security.insecure-hash-algorithms.insecure-hash-algorithm-sha1 -- BEP 3 requires SHA-1 for BitTorrent v1 piece hashes or info hashes; this is protocol interoperability, not a security digest.
                    "pieces": hashlib.sha1(payload, usedforsecurity=False).digest(),
                }
            }
        )
        with api_network():
            uri = "/api/v1/torrents/" + api.add(torrent)
            verify_payload(api, uri, 0)
        print("PASS verified torrent on mounted storage", flush=True)
        # Simulate removal even when a probe has the disposable bind mount open.
        run("umount", "-l", mount)
        # The daemon still sees the detached mount during the detection window.
        old = Path(f"/proc/{second}/root") / mount.relative_to("/")
        if old.exists():
            guard.check((old / ".id").read_text() == "original", "private mount was lost")
        run("mount", "--bind", wrong, mount)
        wait(lambda: not daemon(), "storage stop")
        time.sleep(5)
        guard.check(not daemon() and list(wrong.iterdir()) == [wrong / ".id"], "wrong disk used")
        run("umount", "-l", mount)
        guard.check(not list(mount.iterdir()), "underlying directory was written")
        run("mount", "--bind", data, mount)
        run("mount", "-o", "remount,bind,ro", mount)
        time.sleep(5)
        guard.check(not daemon(), "read-only disk used")
        run("mount", "-o", "remount,bind,rw", mount)
        wait(healthy, "correct disk return")
        guard.check(path.read_bytes() == payload, "payload changed across remount")
        with api_network():
            guard.check(api.call(uri)["amount_left"] == 0, "lost verified session on restart")
            write_payload(account, path, bytes([payload[0] ^ 1]) + payload[1:])
            verify_payload(api, uri, len(payload))
            write_payload(account, path, payload)
            verify_payload(api, uri, 0)
        print(
            "PASS restored torrent, detected same-size corruption and verified repair", flush=True
        )
        print(
            "PASS missing, foreign and read-only storage refused and original storage restored",
            flush=True,
        )
        if args.outage_signals:
            # A separate lab fixture owns the server and network. Only
            # coordinate through local files while the mount is unreachable.
            signals = args.outage_signals
            previous = daemon()
            guard.check(previous is not None, "missing daemon before storage fault")
            (signals / "ready").touch(exist_ok=False)
            wait(lambda: (signals / "offline").exists(), "lab storage outage")
            try:
                wait(lambda: not daemon(), "guarded stop during storage outage", 75)
                for _ in range(8):
                    guard.check(not daemon(), "replacement launched on offline volume")
                    time.sleep(0.5)
            finally:
                (signals / "restore").touch(exist_ok=False)
            wait(lambda: (signals / "online").exists(), "lab storage return")
            wait(healthy, "stable storage after outage", 150)
            guard.check(daemon() != previous, "expected a fresh storage session")
            with api_network():
                guard.check(api.call(uri)["amount_left"] == 0, "lost progress after outage")
                verify_payload(api, uri, 0)
            guard.check(path.read_bytes() == payload, "payload changed during outage")
            print("PASS stalled volume stopped service and restored verified session", flush=True)
        if args.tun:
            # Drop the queues while the persistent device and routes remain.
            guard.stop(pair)
            wait(lambda: not daemon(), "TUN carrier loss")
            print("PASS TUN carrier loss with persistent link", flush=True)
    finally:
        guard.stop(proc)
        subprocess.run(["umount", "-l", str(mount)], check=False)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--daemon", type=Path, required=True)
    parser.add_argument("--user", required=True)
    parser.add_argument(
        "--tun", action="store_true", help="Exercise real Linux TUN queues instead of WireGuard"
    )
    parser.add_argument(
        "--storage", type=Path, help="create a disposable volume fixture on this mounted filesystem"
    )
    parser.add_argument(
        "--proxy", type=Path, help="also test an absolute path to systemd-socket-proxyd"
    )
    parser.add_argument(
        "--outage-signals",
        type=Path,
        help="coordinate a lab storage outage via an empty local directory",
    )
    parser.add_argument("--isolated", action="store_true", help=argparse.SUPPRESS)
    opts = parser.parse_args()
    guard.check(
        os.geteuid() == 0 and opts.daemon.is_absolute(), "run as root with an absolute daemon path"
    )
    if not opts.isolated:
        os.execvp(
            "unshare",
            [
                "unshare",
                "--net",
                "--mount",
                "--propagation",
                "private",
                sys.executable,
                *sys.argv,
                "--isolated",
            ],
        )
    if opts.outage_signals:
        control = opts.outage_signals
        guard.check(
            opts.storage
            and control.is_absolute()
            and control.is_dir()
            and not any(control.iterdir())
            and not control.resolve().is_relative_to(opts.storage.resolve()),
            "choose a fresh local signal directory outside the test volume",
        )
    with tempfile.TemporaryDirectory() as folder:
        if opts.storage:
            guard.check(opts.storage.is_absolute(), "use an absolute storage path")
            with tempfile.TemporaryDirectory(dir=opts.storage) as export:
                opts.storage = Path(export)
                test(Path(folder), opts)
        else:
            test(Path(folder), opts)
