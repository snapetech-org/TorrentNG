"""Inspect named native servers, check qBittorrent catalogue parity or send one paused torrent."""

import argparse
import base64
import hashlib
import json
import os
import stat
import subprocess
import sys
import tomllib
from collections import Counter
from pathlib import Path, PurePosixPath, PureWindowsPath
from urllib import error, parse, request

from tng_ops import API, V1, NoRedirect, valid_endpoint

MAX_FILE = 16 * 1024**2


def windows_address(url):
    return "TorrentNG:" + hashlib.sha256(url.encode("utf-8")).hexdigest()


def windows_credentials():
    import ctypes
    from ctypes import wintypes as w

    class Credential(ctypes.Structure):
        _fields_ = [
            ("Flags", w.DWORD), ("Type", w.DWORD), ("TargetName", w.LPWSTR),
            ("Comment", w.LPWSTR), ("LastWritten", w.FILETIME), ("CredentialBlobSize", w.DWORD),
            ("CredentialBlob", w.LPVOID), ("Persist", w.DWORD), ("AttributeCount", w.DWORD),
            ("Attributes", w.LPVOID), ("TargetAlias", w.LPWSTR), ("UserName", w.LPWSTR),
        ]

    return ctypes.WinDLL("advapi32.dll"), Credential


def windows_token(url):
    import ctypes
    from ctypes import wintypes as w

    api, credential = windows_credentials()
    entry = ctypes.POINTER(credential)()
    api.CredReadW.argtypes = [w.LPCWSTR, w.DWORD, w.DWORD, ctypes.POINTER(type(entry))]
    api.CredReadW.restype = w.BOOL
    api.CredFree.argtypes = [w.LPVOID]
    api.CredFree.restype = None
    if not api.CredReadW(windows_address(url), 1, 0, ctypes.byref(entry)) or not entry:
        raise ValueError("Check the Generic Credential for this server")
    try:
        record = entry.contents
        size = record.CredentialBlobSize
        if not record.CredentialBlob or size <= 0 or size > 2560 or size % 2:
            raise ValueError("Invalid Windows credential")
        raw = ctypes.string_at(record.CredentialBlob, size)
        token = raw.decode("utf-16-le").removesuffix("\0")
        if not token or not all(33 <= ord(char) <= 126 for char in token):
            raise ValueError("Expected one API token")
        return token
    finally:
        api.CredFree(entry)


def profile_token(parent, profile, key="token_file"):
    url = profile["url"]
    parts = valid_endpoint(url)
    if parts.query or parts.fragment or "#" in url or "?" in url or "\\" in url:
        raise ValueError("Use an unambiguous server URL without query or fragment")
    if key == "token_file" and profile.get("vault"):
        if profile["vault"] is not True or profile.get("token_file"):
            raise ValueError("Choose a single credential source")
        if sys.platform == "win32":
            return windows_token(url)
        if sys.platform == "darwin":
            cmd = ["/usr/bin/security", "find-generic-password", "-s", "TorrentNG", "-a", url, "-w"]
        elif sys.platform.startswith("linux"):
            cmd = ["/usr/bin/secret-tool", "lookup", "application", "TorrentNG", "server", url]
        else:
            raise ValueError("Use a private token file on this platform")
        try:
            token = subprocess.run(
                cmd,
                stdin=subprocess.DEVNULL,
                stdout=subprocess.PIPE,
                stderr=subprocess.DEVNULL,
                timeout=30,
                check=True,
                text=True,
            ).stdout
        except (OSError, subprocess.SubprocessError) as exc:
            raise ValueError("System credential unavailable") from exc
    else:
        path = parent / profile[key]
        info = path.lstat()
        if (
            not stat.S_ISREG(info.st_mode)
            or info.st_size > 16384
            or (os.name == "posix" and info.st_mode & 0o077)
        ):
            raise ValueError("Expected a small private token file")
        token = path.read_text(encoding="utf8")
    token = token.strip()
    if not token or not token.isascii() or not token.isprintable() or " " in token:
        raise ValueError("Expected one API token")
    return token


def canonical(path):
    # Compare remote path components without resolving them on the machine
    # running this tool. POSIX names containing a backslash are still POSIX.
    cls = PurePosixPath if path.startswith("/") else PureWindowsPath
    value = cls(path)
    if not value.is_absolute() or ".." in value.parts:
        raise ValueError("Use an absolute path")
    return value


def inspect_root(api, destination):
    rows = api(V1 + "/storage")["roots"]
    root = next((item for item in rows if canonical(item["path"]) == canonical(destination)), None)
    if root is None:
        raise ValueError("Destination must be a configured storage root")
    return {
        "available_bytes": root["available_bytes"],
        "writable": bool(root["ok"] and not root["readonly"]),
    }


def survey(api, destination):
    storage = inspect_root(api, destination)
    data = api(V1 + "/torrents?limit=1")
    return {
        "status": "ready" if storage["writable"] else "unavailable",
        "torrents": data["total"],
        **storage,
    }


def compare(api, page_size=500):
    """Count discrepancies without emitting hashes, names, paths or raw responses."""
    native = api.catalogue()
    seen = set()
    counts = Counter()
    offset = 0
    while True:
        params = parse.urlencode({"limit": page_size, "offset": offset, "sort": "hash"})
        rows = api("/api/v2/torrents/info?" + params)
        if not isinstance(rows, list) or len(rows) > page_size:
            raise ValueError("Bad qBittorrent page")
        for row in rows:
            key = row["hash"].lower()
            if key in seen:
                counts["duplicate"] += 1
            seen.add(key)
            if key not in native:
                counts["unexpected"] += 1
                continue
            target = native[key]
            if canonical(target["save_path"]) != canonical(row["save_path"]):
                counts["path_mismatch"] += 1
            if (target.get("category") or "") != row["category"]:
                counts["category_mismatch"] += 1
            if set(target["tags"]) != {v.strip() for v in row["tags"].split(",") if v.strip()}:
                counts["tags_mismatch"] += 1
        offset += len(rows)
        # A server ignoring offsets must not keep us looping forever.
        if len(rows) < page_size or offset > len(native) or counts["duplicate"]:
            break
    if len(native.keys() - seen):
        counts["missing"] = len(native.keys() - seen)
    # qBittorrent pages do not carry a snapshot ID. Detect changes to the
    # fields under comparison to distinguish a moving catalogue from a fault.
    current = api.catalogue()
    if current.keys() != native.keys() or any(
        any(row.get(field) != current[h].get(field) for field in ("save_path", "category", "tags"))
        for h, row in native.items()
    ):
        return {"status": "changed_retry", "writes": 0}
    return {
        "status": "mismatch" if counts else "ok",
        "native": len(native),
        "qbit": len(seen),
        "differences": dict(counts),
        "writes": 0,
    }


def send(reader, writer, destination, source, apply=False, reserve=0):
    import libtorrent as lt

    if reserve < 0 or source.is_symlink() or not source.is_file():
        raise ValueError("Invalid file or reserve")
    with source.open("rb") as handle:
        raw = handle.read(MAX_FILE + 1)
    if not 0 < len(raw) <= MAX_FILE:
        raise ValueError("Invalid metadata size")
    torrent = lt.load_torrent_buffer(raw).ti
    if not torrent:
        raise ValueError("No torrent metadata")
    hashes = torrent.info_hashes()
    identities = set()
    if hashes.has_v1():
        identities.add(str(hashes.v1))
    if hashes.has_v2():
        identities.add(str(hashes.v2))
    if not identities:
        raise ValueError("Missing info hash")
    root = inspect_root(reader, destination)
    result = {
        **root,
        "destination": destination,
        "required_bytes": torrent.total_size(),
        "reserve_bytes": reserve,
        "private": bool(torrent.priv()),
        "writes": 0,
    }
    if not root["writable"] or root["available_bytes"] < torrent.total_size() + reserve:
        return dict(result, status="storage_blocked")
    # The paged library is cached. A just-accepted torrent can already be
    # addressable while it has yet to appear in the next list snapshot.
    for identity in sorted(identities, key=len):
        try:
            existing = reader(V1 + "/torrents/" + identity)
        except error.HTTPError as exc:
            if exc.code != 404:
                raise
        else:
            if existing["info_hash"] not in identities:
                raise ValueError("Unexpected identity")
            return dict(result, status="already_present")
    if not apply:
        return dict(result, status="would_add_paused")
    # Submit exactly once. A lost response must be reconciled against this
    # same address. Never try a second server or automatically start it.
    try:
        response = writer(
            V1 + "/torrents",
            "POST",
            {"save_path": destination, "start": False, "torrent_b64": base64.b64encode(raw).decode()},
        )
        key = response["info_hash"]
        if key not in identities:
            raise ValueError("Unexpected identity")
        actual = reader(V1 + "/torrents/" + key)
        if (
            actual["info_hash"] != key
            or actual["state"] != "paused"
            or canonical(actual["save_path"]) != canonical(destination)
        ):
            raise ValueError("Unconfirmed destination")
    except (OSError, ValueError, KeyError, TypeError):
        return dict(result, status="unconfirmed_check_target", writes=None)
    return dict(result, status="added_paused", writes=1)


def manager_reader(url, key):
    parts = valid_endpoint(url)
    if parts.query or parts.fragment or not key or not key.isascii() or not key.isalnum():
        raise ValueError("Check the manager address and API key")
    http = request.build_opener(request.ProxyHandler({}), NoRedirect())

    def fetch(path):
        req = request.Request(
            url.rstrip("/") + "/api/v3/" + path, headers={"X-Api-Key": key, "Accept": "application/json"}
        )
        with http.open(req, timeout=15) as response:
            body = response.read(8 * 1024**2 + 1)
            if len(body) > 8 * 1024**2:
                raise ValueError("Manager response too large")
            return json.loads(body)

    return fetch


def manager_check(api, get, client_name, host_alias=None):
    """Only read operator-selected hosts. Never connect to a discovered host."""
    product = get("system/status")["appName"].lower()
    if product not in ("sonarr", "radarr"):
        raise ValueError("Expected a Sonarr or Radarr profile")
    configured = [
        c
        for c in get("downloadclient")
        if c["name"] == client_name and c["implementation"].lower() == "qbittorrent"
    ]
    if len(configured) != 1:
        return {"status": "review", "manager": product, "checks": ["choose_one_qbittorrent_client_by_name"]}
    client = configured[0]
    fields = {f["name"]: f.get("value") for f in client["fields"]}
    endpoint = valid_endpoint(api.url)
    host = fields.get("host", "").lower().rstrip(".")
    expected = (host_alias or endpoint.hostname).lower().rstrip(".")
    category = fields.get("tvCategory" if product == "sonarr" else "movieCategory")
    checks = []
    if not client.get("enable"):
        checks.append("enable_download_client")
    if host != expected:
        checks.append("check_host_or_supply_manager_side_alias")
    if int(fields.get("port") or 0) != (endpoint.port or (443 if endpoint.scheme == "https" else 80)):
        checks.append("check_download_client_port")
    if bool(fields.get("useSsl")) != (endpoint.scheme == "https"):
        checks.append("check_download_client_tls")
    if (fields.get("urlBase") or "").strip("/") != endpoint.path.strip("/"):
        checks.append("check_reverse_proxy_base_path")
    categories = api("/api/v2/torrents/categories")
    path = categories.get(category, {}).get("savePath")
    report = {"manager": product, "checks": checks, "alias_supplied": bool(host_alias), "mapped": False}
    if not category or category not in categories:
        checks.append("configure_the_same_category_on_both_servers")
    elif not path:
        checks.append("confirm_inherited_category_folder")
    else:
        remote = canonical(path)
        roots = api(V1 + "/storage")["roots"]
        candidates = [r for r in roots if remote.is_relative_to(canonical(r["path"]))]
        if not candidates:
            checks.append("authorize_the_category_folder")
        else:
            root = max(candidates, key=lambda r: len(canonical(r["path"]).parts))
            if not root["ok"] or root["readonly"] or not root["available_bytes"]:
                checks.append("check_torrent_storage_and_free_space")
        local = remote
        choices = []
        for item in get("remotepathmapping"):
            if item["host"].lower().rstrip(".") != host:
                continue
            prefix = canonical(item["remotePath"])
            if remote.is_relative_to(prefix):
                choices.append(
                    (
                        len(prefix.parts),
                        canonical(item["localPath"]).joinpath(*remote.relative_to(prefix).parts),
                    )
                )
        if choices:
            if len({p for _, p in choices}) > 1:
                checks.append("resolve_overlapping_remote_path_mappings")
            local = max(choices, key=lambda row: row[0])[1]
            report["mapped"] = True
        for folder in get("rootfolder"):
            if folder.get("accessible") is False:
                checks.append("check_manager_library_access")
            library = canonical(folder["path"])
            if local.is_relative_to(library) or library.is_relative_to(local):
                checks.append("separate_download_and_library_folders")
        # Ask the manager to enumerate a parent in its own namespace. No path
        # or name from its reply is included in the diagnostics.
        try:
            params = parse.urlencode(
                {
                    "path": str(local.parent),
                    "includeFiles": "false",
                    "allowFoldersWithoutTrailingSlashes": "true",
                }
            )
            folders = get("filesystem?" + params)["directories"]
            visible = any(canonical(row["path"]) == local for row in folders)
        except (error.HTTPError, KeyError, ValueError, OSError):
            visible = False
        report["manager_sees_folder"] = visible
        if not visible:
            checks.append("verify_manager_mount_permissions_and_remote_path_mapping")
    report["status"] = "review" if checks else "ok"
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("profiles", type=Path)
    commands = parser.add_subparsers(dest="cmd", required=True)
    commands.add_parser("list")
    commands.add_parser("compare").add_argument("target")
    manager = commands.add_parser("manager")
    manager.add_argument("target")
    manager.add_argument("address")
    manager.add_argument("manager_key", type=Path)
    manager.add_argument("client_name")
    manager.add_argument("--alias")
    push = commands.add_parser("send")
    push.add_argument("target")
    push.add_argument("file", type=Path)
    push.add_argument("--apply", action="store_true")
    args = parser.parse_args()
    targets = tomllib.loads(args.profiles.read_text(encoding="utf8"))["target"]
    if not targets:
        raise ValueError("No configured targets")
    report = {}
    names = targets if args.cmd == "list" else [args.target]
    for name in names:
        profile = targets[name]

        def connect(key, profile=profile):
            return API(profile["url"], profile_token(args.profiles.parent, profile, key))

        try:
            api = connect("token_file")
            if args.cmd == "manager":
                get = manager_reader(args.address, args.manager_key.read_text().strip())
                result = manager_check(api, get, args.client_name, args.alias)
            elif args.cmd == "compare":
                result = compare(api)
            elif args.cmd == "list":
                result = survey(api, profile["destination"])
            else:
                writer = connect("inbox_file") if "inbox_file" in profile and args.apply else api
                result = send(
                    api,
                    writer,
                    profile["destination"],
                    args.file,
                    args.apply,
                    profile.get("reserve_bytes", 0),
                )
            if args.cmd not in ("compare", "manager"):
                result["host"] = parse.urlsplit(api.url).netloc
                result["destination"] = profile["destination"]
            report[name] = result
        except error.HTTPError as exc:
            report[name] = {"status": "http_" + str(exc.code)}
        except (OSError, ValueError, KeyError, TypeError, RuntimeError):
            report[name] = {"status": "unavailable_or_invalid_input"}
    print(json.dumps(report, indent=2))
    if any(
        row["status"] not in ("ready", "ok", "would_add_paused", "added_paused", "already_present")
        for row in report.values()
    ):
        return 2
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except ImportError:
        sys.exit("Install the libtorrent Python bindings to send a torrent.")
    except (OSError, ValueError, TypeError, KeyError):
        sys.exit("Check the profile path, server name and configuration.")
