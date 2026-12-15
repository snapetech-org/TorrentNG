"""Back up configured TorrentNG state and restore only into a new staging directory."""

import argparse
import hashlib
import json
import os
import re
import shutil
import sqlite3
import stat
import tempfile
import tomllib
import zipfile
from contextlib import ExitStack, contextmanager
from pathlib import Path

FORMAT = 1
SESSION_FILES = ("peer_id_suffix", "auth-settings.json", "bootstrap-password")
EXTRA_FILES = {"config.toml", "state.db", "api_tokens_file", *SESSION_FILES}


def resolve(config, use_selection=True):
    config = config.absolute()
    data = tomllib.loads(config.read_text("utf8"))
    default = (
        Path(os.environ["HOME"]) / ".local/share/torrentngd"
        if "HOME" in os.environ
        else Path("/var/lib/torrentngd")
    )
    session = Path(data.get("daemon", {}).get("session_dir", default)).absolute()
    database = session / (data.get("db", {}).get("path") or "state.db")
    selector = session / ".tng-current.json"
    if use_selection and (selector.exists() or selector.is_symlink()):
        stamp(selector)
        selection = json.loads(selector.read_text("utf8"))
        target = Path(selection["session"])
        if (
            selection.get("version") != 1
            or selection["original"] != str(session)
            or not target.is_absolute()
            or target == session
            or target.resolve(strict=True) != target
        ):
            raise ValueError("Invalid session selector")
        session, database = target, target / "state.db"
    tokens = data.get("auth", {}).get("api_tokens_file")
    return session, database, config.parent / tokens if tokens else None


def regular(path):
    return stat.S_ISREG(path.lstat().st_mode)


def inventory(config):
    session, database, tokens = resolve(config)
    if not regular(database) or not regular(config):
        raise ValueError("Expected a regular database and configuration file")
    files = {"config.toml": config}
    if tokens:
        files["api_tokens_file"] = tokens
    for name in SESSION_FILES:
        path = session / name
        if path.exists():
            files[name] = path
    for folder in ("torrents", "fastresume"):
        directory = session / folder
        if directory.is_symlink():
            raise ValueError("Refusing to follow a linked state directory")
        if directory.is_dir():
            for item in directory.iterdir():
                if item.name == "quarantine" and not item.is_symlink() and item.is_dir():
                    continue
                if item.is_symlink() or not regular(item):
                    raise ValueError("Unexpected item in " + folder)
                files[folder + "/" + item.name] = item
    result = {}
    for name, path in files.items():
        if not regular(path):
            raise ValueError("Not a regular state file")
        s = path.stat()
        result[name] = (path, s.st_size, s.st_mtime_ns, s.st_ino)
    return session, database, result


def db_check(path):
    with context_db(path) as conn:
        if conn.execute("PRAGMA quick_check").fetchall() != [("ok",)]:
            raise ValueError("Session database failed quick_check")
        return conn.execute("SELECT count(*) FROM torrents").fetchone()[0]


def context_db(path):
    from contextlib import closing

    return closing(sqlite3.connect(path.absolute().as_uri() + "?mode=ro", uri=True, timeout=5))


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def create(config, output, recipient):
    if output.exists():
        raise ValueError("Choose a new archive name")
    session, db, items = inventory(config)
    if output.resolve().is_relative_to(session.resolve()):
        raise ValueError("Store the archive outside the session directory")
    with tempfile.TemporaryDirectory(dir=output.parent) as temp:
        root = Path(temp)
        database = root / "state.db"
        with context_db(db) as source:
            version = source.execute("PRAGMA data_version").fetchone()
            dest = sqlite3.connect(database)
            try:
                source.backup(dest)
            finally:
                dest.close()
            count = db_check(database)
            manifest = {"format": FORMAT, "torrents": count, "files": {}}
            archive = root / "state.zip"
            with zipfile.ZipFile(archive, "x", zipfile.ZIP_DEFLATED) as z:
                for name, (p, *_) in [*items.items(), ("state.db", (database,))]:
                    manifest["files"][name] = digest(p)
                    z.write(p, name)
                z.writestr("manifest.json", json.dumps(manifest))
            if source.execute("PRAGMA data_version").fetchone() != version or inventory(config)[2] != items:
                raise ValueError("Session changed. Stop the daemon and retry.")
        encrypted = root / "state.age"
        import pyrage

        pyrage.encrypt_file(str(archive), str(encrypted), [pyrage.x25519.Recipient.from_str(recipient)])
        encrypted.chmod(0o600)
        # Same filesystem, exclusive publish. A concurrent backup cannot be overwritten.
        os.link(encrypted, output)
        return {
            "format": FORMAT,
            "torrents": count,
            "files": len(manifest["files"]),
            "sha256": digest(output),
        }


def allowed(name):
    if name in EXTRA_FILES:
        return True
    parts = name.split("/")
    return (
        len(parts) == 2
        and parts[0] in ("torrents", "fastresume")
        and parts[1] not in ("", ".", "..")
        and not set("\\:\0").intersection(name)
        and not Path(name).is_absolute()
        and not Path(name).is_reserved()
    )


def unpack(archive, root):
    with zipfile.ZipFile(archive) as z:
        names = z.namelist()
        if len(names) != len(set(names)) or z.getinfo("manifest.json").file_size > 64 * 1024 * 1024:
            raise ValueError("Archive manifest invalid")
        manifest = json.loads(z.read("manifest.json"))
        if manifest["format"] != FORMAT or set(names) != set(manifest["files"]) | {"manifest.json"}:
            raise ValueError("Unexpected archive version or contents")
        if not {"config.toml", "state.db"}.issubset(manifest["files"]):
            raise ValueError("Required state missing")
        needed = sum(entry.file_size for entry in z.infolist())
        if needed > shutil.disk_usage(root).free:
            raise ValueError("Not enough space for restored state")
        for name, sha in manifest["files"].items():
            if not allowed(name):
                raise ValueError("Invalid state file name")
            path = root / name
            path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
            with z.open(name) as src, path.open("xb") as dst:
                shutil.copyfileobj(src, dst)
            path.chmod(0o600)
            if digest(path) != sha:
                raise ValueError("Restored file checksum mismatch")
        if db_check(root / "state.db") != manifest["torrents"]:
            raise ValueError("Restored torrent count mismatch")
        # Never leave a runnable production configuration in staging.
        (root / "config.toml").rename(root / "original-config.toml.txt")
        return {"format": FORMAT, "torrents": manifest["torrents"], "files": len(manifest["files"])}


def restore(archive, target, identity):
    import pyrage

    keys = [
        pyrage.x25519.Identity.from_str(line.strip())
        for line in identity.read_text().splitlines()
        if line.strip() and not line.lstrip().startswith("#")
    ]
    if not keys:
        raise ValueError("An age identity is required")
    if target is not None and (target.exists() or target.is_symlink()):
        raise ValueError("Restore requires a new staging directory")
    with tempfile.TemporaryDirectory(dir=target.parent if target else None) as temp:
        root = Path(temp)
        plain = root / "state.zip"
        pyrage.decrypt_file(str(archive), str(plain), keys)
        staging = root / "staging"
        staging.mkdir(mode=0o700)
        report = unpack(plain, staging)
        if target is not None:
            staging.rename(target)
        return report


def stamp(path):
    st = path.lstat()
    if not stat.S_ISREG(st.st_mode) or path.resolve(strict=True) != path.absolute():
        raise ValueError("Refusing a link or special file")
    return st.st_dev, st.st_ino, st.st_size, st.st_mtime_ns, st.st_ctime_ns


def review(value):
    return hashlib.sha256(json.dumps(value, sort_keys=True).encode()).hexdigest()


def snapshot(source, target):
    """Capture only client metadata. Recheck membership and digests after the copy."""

    def scan():
        records = {}
        for current, folders, names in os.walk(source, onerror=fail_scan):
            folder = Path(current)
            for name in folders:
                if (folder / name).is_symlink():
                    raise ValueError("Linked source directory")
            for name in sorted(names):
                path = folder / name
                if not (
                    name.lower().endswith(
                        (
                            ".torrent",
                            ".fastresume",
                            ".resume",
                            ".rtorrent",
                            ".libtorrent",
                            ".state",
                            ".conf",
                            ".benc",
                            ".dat",
                            ".json",
                            ".ini",
                            ".xml",
                        )
                    )
                    or name in ("torrents.fastresume", "session", "rtorrent.rc")
                ):
                    continue
                before = stamp(path)
                if before[2] > 128 * 1024 * 1024:
                    raise ValueError("Resume file exceeds the metadata limit")
                records[str(path.relative_to(source))] = (before, digest(path))
        return records

    def fail_scan(error):
        raise error

    records = scan()
    for relative, (_, checksum) in records.items():
        output = target / relative
        output.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        shutil.copyfile(source / relative, output)
        if digest(output) != checksum:
            raise ValueError("Resume metadata changed during copy")
    if scan() != records:
        raise ValueError("Source changed. Stop the old client and retry")
    return review(records)


def stage(args):
    import subprocess

    source, root, target = (
        args.source.resolve(strict=True),
        args.root.resolve(strict=True),
        args.target.absolute(),
    )
    if (
        not source.is_dir()
        or not root.is_dir()
        or target.exists()
        or target.is_symlink()
        or target.is_relative_to(source)
    ):
        raise ValueError("Use existing source and storage folders and a fresh separate stage")
    with tempfile.TemporaryDirectory() as tmp:
        tmp = Path(tmp)
        if tmp.is_relative_to(source):
            raise ValueError("Choose a client metadata folder")
        copy = tmp / "source"
        copy.mkdir()
        metadata = snapshot(source, copy)
        report = tmp / "comparison.json"
        common = [
            str(args.daemon.resolve(strict=True)),
            "migrate",
            "--source",
            args.client,
            "--policy",
            "verify",
            "--default-save-path",
            str(root),
        ]
        if args.remap:
            common.extend(["--remap", args.remap])

        def invoke(folder, *options):
            result = subprocess.run(
                [*common, "--from", str(folder), "--report-json", str(report), *options],
                stdin=subprocess.DEVNULL,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                check=False,
            )
            if result.returncode:
                raise ValueError("Migration refused. Check source, paths, permissions and available space")
            return json.loads(report.read_text())

        original = invoke(source)
        frozen = invoke(copy)

        def fields(plan):
            return [
                {k: v for k, v in entry.items() if k not in ("torrent_path", "resume_path", "warnings")}
                for entry in plan["torrents"]
            ]

        if not original["torrent_count"] or fields(original) != fields(frozen):
            raise ValueError("No stable, equivalent metadata snapshot")
        receipt = review([metadata, str(source), str(target), common, fields(original)])
        if args.confirm:
            if args.confirm != receipt:
                raise ValueError("Source or settings changed. Preview again")
            # Apply to the original to keep native source-lock detection. Recheck
            # both the plan and the snapshot before declaring the stage ready.
            applied = invoke(
                source, "--apply", "--yes", "--stage", str(target), "--storage-root", str(root)
            )

            def paused(plan):
                return [dict(t, target_state="paused") for t in fields(plan)]

            if paused(original) != paused(applied) or snapshot(source, tmp / "again") != metadata:
                (target / "torrentng.toml").rename(target / "changed-source.toml.txt")
                raise ValueError("Source changed. Discard the unused stage and preview again")
        return {
            "review": receipt,
            "staged": bool(args.confirm),
            "torrents": original["torrent_count"],
            "with_resume": sum(t["resume_path"] is not None for t in original["torrents"]),
            "warnings": sum(len(t["warnings"]) for t in original["torrents"]),
            "comparison": [
                {
                    "hash": t["info_hash"],
                    "was_paused": t["paused"],
                    "target": "paused",
                    "files": len(t["files"]),
                    "selected": sum(f["wanted"] for f in t["files"]),
                    "tags": len(t["tags"]),
                    "has_category": bool(t["category"]),
                }
                for t in original["torrents"][:100]
            ],
        }


@contextmanager
def lease(path):
    if path.parent.resolve(strict=True) != path.parent.absolute() or path.is_symlink():
        raise ValueError("Linked lease path")
    with open(
        path, "a+b", opener=lambda p, f: os.open(p, f | getattr(os, "O_NOFOLLOW", 0), 0o600)
    ) as handle:
        if os.name == "nt":
            import msvcrt

            handle.seek(0)
            msvcrt.locking(handle.fileno(), msvcrt.LK_NBLCK, 1)
        else:
            import fcntl

            fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
        yield


def reconcile(session):
    from tng_library import lt, verified_subset

    database = session / "state.db"
    stamp(database)
    count = db_check(database)
    stamps = {}
    verified = needed = conflicts = missing = 0
    references = {}
    entries = []
    with context_db(database) as db:
        for key, root, state in db.execute(
            "select info_hash,save_path,state from torrents order by info_hash"
        ):
            if not re.fullmatch(r"[a-f0-9]{40}(?:[a-f0-9]{24})?", key) or state not in (
                "paused",
                "stopped",
            ):
                raise ValueError("Stage must contain only paused or stopped torrents")
            meta = session / "torrents" / (key + ".torrent")
            stamps[meta] = stamp(meta)
            ti = lt.load_torrent_buffer(meta.read_bytes()).ti
            if key not in (str(ti.info_hashes().v1), str(ti.info_hashes().v2)):
                raise ValueError("Wrong torrent metadata")
            fs = ti.files()
            root = Path(root)
            if not root.is_absolute() or not root.is_dir() or root.resolve(strict=True) != root:
                raise ValueError("Reconnect the original storage root")
            rows = list(
                db.execute(
                    "select file_index,path,length,wanted from torrent_files where info_hash=? order by file_index",
                    (key,),
                )
            )
            if not rows:
                raise ValueError("File list unavailable")
            candidates = {}
            wanted = set()
            for i, name, size, selected in rows:
                if i < 0 or i >= ti.num_files() or size != fs.file_size(i):
                    raise ValueError("File layout changed")
                if fs.file_flags(i) & fs.flag_pad_file:
                    continue
                part = Path(name)
                if part.is_absolute() or ".." in part.parts or not part.parts or part.drive:
                    raise ValueError("Unsafe file mapping")
                path = root / part
                if path.resolve(strict=False) != path:
                    raise ValueError("Linked payload path")
                if selected:
                    wanted.add(i)
                    needed += size
                if not path.exists():
                    missing += int(bool(selected))
                    continue
                stamps[path] = stamp(path)
                identity = stamps[path][:2]
                if identity in references and references[identity] != (key, i):
                    conflicts += 1
                references[identity] = (key, i)
                if stamps[path][2] == size:
                    candidates[i] = path
            good = verified_subset(ti, candidates)
            verified += sum(fs.file_size(i) for i in wanted & good)
            entries.append((key, str(root), state, rows, sorted(good)))
    if any(stamp(path) != before for path, before in stamps.items()):
        raise ValueError("Payload or metadata changed during reconciliation")
    return {
        "torrents": count,
        "wanted_bytes": needed,
        "verified_existing_bytes": verified,
        "unverified_bytes": needed - verified,
        "missing_files": missing,
        "shared_files": conflicts,
        "evidence": review([entries, sorted((str(k), v) for k, v in stamps.items())]),
    }


def sync_dir(directory):
    if os.name == "posix":
        fd = os.open(directory, os.O_RDONLY | os.O_DIRECTORY)
        try:
            os.fsync(fd)
        finally:
            os.close(fd)


def switch(config, target=None, confirm=None):
    original, old_db, _ = resolve(config, use_selection=False)
    selector = original / ".tng-current.json"
    rollback = target is None
    explicit = tomllib.loads(config.read_text("utf8")).get("daemon", {}).get("session_dir", "")
    if not Path(explicit).is_absolute() or not original.is_dir() or not old_db.is_file():
        raise ValueError("Choose an initialized configuration with an explicit absolute session directory")
    with ExitStack() as guards:
        guards.enter_context(lease(original / ".tng-owner.lock"))
        guards.enter_context(lease(Path(str(old_db) + ".tng-lock")))
        if rollback:
            session, _, _ = resolve(config)
            if session == original:
                raise ValueError("No active cutover")
        else:
            if selector.exists() or selector.is_symlink():
                raise ValueError("Roll back the current selection first")
            session = target.absolute()
            if (session / "torrentng.toml").is_file():
                session = session / "session"
            if (session / ".tng-current.json").exists() or session == original:
                raise ValueError("Nested selection refused")
        guards.enter_context(lease(session / ".tng-owner.lock"))
        guards.enter_context(lease(session / "state.db.tng-lock"))
        before = db_check(old_db)
        data = {"version": 1, "session": str(session), "original": str(original)}
        result = {"action": "rollback" if rollback else "cutover", "original_torrents": before}
        if rollback:
            result["selected_torrents"] = db_check(session / "state.db")
        else:
            result.update(reconcile(session))
        receipt = review([result, data, str(old_db), digest(config)])
        if confirm:
            if confirm != receipt:
                raise ValueError("Review no longer matches")
            if rollback:
                selector.unlink()
            else:
                with tempfile.TemporaryDirectory(dir=original) as work:
                    pending = Path(work) / "selection"
                    with open(pending, "x", opener=lambda p, f: os.open(p, f, 0o600)) as out:
                        json.dump(data, out)
                        out.flush()
                        os.fsync(out.fileno())
                    os.replace(pending, selector)
            sync_dir(original)
        return {**result, "review": receipt, "applied": bool(confirm)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="action", required=True)
    keygen = sub.add_parser("keygen")
    keygen.add_argument("identity", type=Path)
    for command in ("inspect", "backup", "verify", "restore"):
        p = sub.add_parser(command)
        if command in ("inspect", "backup"):
            p.add_argument("config", type=Path)
        if command != "inspect":
            p.add_argument("archive", type=Path)
        if command == "backup":
            p.add_argument("--recipient", required=True, help="Your public age1… recipient")
        if command in ("restore", "verify"):
            p.add_argument("--identity", required=True, type=Path)
        if command == "restore":
            p.add_argument("target", type=Path)
    migration = sub.add_parser("stage")
    migration.add_argument("daemon", type=Path)
    migration.add_argument(
        "client",
        choices=(
            "qbittorrent",
            "transmission",
            "rtorrent",
            "deluge",
            "utorrent",
            "biglybt",
            "tixati",
            "generic",
        ),
    )
    migration.add_argument("source", type=Path)
    migration.add_argument("root", type=Path)
    migration.add_argument("target", type=Path)
    migration.add_argument("--remap")
    migration.add_argument("--confirm")
    for command in ("cutover", "rollback"):
        p = sub.add_parser(command)
        p.add_argument("config", type=Path)
        if command == "cutover":
            p.add_argument("target", type=Path)
        p.add_argument("--confirm")
    args = parser.parse_args()
    if args.action == "keygen":
        import pyrage

        key = pyrage.x25519.Identity.generate()
        with open(args.identity, "x", opener=lambda path, flags: os.open(path, flags, 0o600)) as f:
            f.write(str(key) + "\n")
        result = {"recipient": str(key.to_public())}
    elif args.action == "inspect":
        session, db, items = inventory(args.config)
        result = {
            "session": str(session),
            "database": str(db),
            "torrents": db_check(db),
            "files": len(items) + 1,
            "includes_external_token_file": "api_tokens_file" in items,
        }
    elif args.action == "stage":
        result = stage(args)
    elif args.action in ("cutover", "rollback"):
        result = switch(args.config, getattr(args, "target", None), args.confirm)
    elif args.action == "backup":
        result = create(args.config, args.archive, args.recipient)
    else:
        result = restore(args.archive, getattr(args, "target", None), args.identity)
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
