#!/usr/bin/env python3
"""Create torrent files and rehearse a library migration without assuming ownership of the data."""
from collections import defaultdict
import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import stat
import shutil
import time
import sys
import tempfile
import tomllib
from urllib.error import HTTPError
from urllib.parse import urlsplit

import libtorrent as lt


def file_stamp(path):
    s = path.lstat()
    if not stat.S_ISREG(s.st_mode):
        raise ValueError('Only regular files are supported')
    return s.st_dev, s.st_ino, s.st_size, s.st_mtime_ns


def inventory(root):
    if root.is_symlink():
        raise ValueError('Choose the original path, not a symlink')
    if root.is_file():
        yield root
        return
    if not root.is_dir():
        raise ValueError('Missing source directory')
    def fail(e):
        raise e
    for parent, dirs, names in os.walk(root, onerror=fail):
        for name in dirs:
            if (Path(parent) / name).is_symlink():
                raise ValueError('Refusing to traverse symlinked directories')
        for name in names:
            yield Path(parent) / name


def create(source, output, kind, piece_kib, tiers=(), private=False, progress=True):
    source = source.absolute()
    if output.exists() or output.is_symlink() or output.resolve().is_relative_to(source.resolve()):
        raise ValueError('Use a new output file outside the source')
    if private and not tiers:
        raise ValueError('A private torrent needs a tracker')
    if piece_kib and (piece_kib < 16 or piece_kib > 16384 or piece_kib & (piece_kib - 1)):
        raise ValueError('Piece size must be a power of two from 16 to 16384 KiB')
    stamps = {p: file_stamp(p) for p in sorted(inventory(source))}
    if not any(s[2] for s in stamps.values()):
        raise ValueError('No nonempty files')
    # libtorrent 2.0 takes a file_storage by reference. Keep it alive through
    # hashing and generation, with the same validated order as the 2.1 list.
    files = ((p.relative_to(source.parent).as_posix(), s[2]) for p, s in stamps.items())
    if hasattr(lt, 'create_file_entry'):
        entries = [lt.create_file_entry(name, size) for name, size in files]
    else:
        entries = lt.file_storage()
        for name, size in files:
            entries.add_file(name, size)
    flags = {'v1': lt.create_torrent.v1_only, 'hybrid': 0, 'v2': lt.create_torrent.v2_only}[kind]
    torrent = lt.create_torrent(entries, piece_kib * 1024, flags)
    torrent.set_priv(private)
    torrent.set_creator('TorrentNG library tools')
    for tier, line in enumerate(tiers):
        for address in line.split():
            parsed = urlsplit(address)
            if parsed.scheme not in ('http', 'https', 'udp') or not parsed.hostname:
                raise ValueError('Invalid tracker URL')
            torrent.add_tracker(address, tier)
    last = -1
    def show(index):
        nonlocal last
        percent = min(100, 100 * (index + 1) // max(1, torrent.num_pieces()))
        if progress and percent > last:
            print(f'Hashing {percent}%', file=sys.stderr, end='\r')
            last = percent
    lt.set_piece_hashes(torrent, str(source.parent), show)
    if stamps != {p: file_stamp(p) for p in inventory(source)}:
        raise ValueError('Source changed while hashing')
    data = lt.bencode(torrent.generate())
    if len(data) > 16 * 1024**2:
        raise ValueError('Metadata exceeds upload limit. Try larger pieces or split the source.')
    ti = lt.load_torrent_buffer(data).ti
    with tempfile.TemporaryDirectory(dir=output.parent) as tmp:
        staged = Path(tmp) / 'new.torrent'
        staged.write_bytes(data)
        os.link(staged, output)
    hashes = ti.info_hashes()
    result = {'format': kind, 'files': len(stamps), 'piece_bytes': ti.piece_length(), 'private': bool(ti.priv())}
    # Pure v2 uses file-tree paths verbatim in TorrentNG. Other clients
    # may prepend the advisory name, which changes the correct save root.
    result['torrentng_save_path'] = 'source parent'
    if kind == 'v2' and source.is_dir():
        tree = lt.bdecode(data)[b'info'][b'file tree']
        def leaves(node, parent):
            if b'' in node:
                yield parent
                return
            for k, v in node.items():
                yield from leaves(v, parent / k.decode('utf8'))
        paths = set(leaves(tree, Path()))
        if paths == {p.relative_to(source) for p in stamps}:
            result['torrentng_save_path'] = 'source directory'
        elif paths != {p.relative_to(source.parent) for p in stamps}:
            result['torrentng_save_path'] = 'check file layout manually'
    if not ti.priv():
        # Never copy tracker URLs or passkeys into a public magnet.
        parts = []
        if hashes.has_v1():
            parts.append('xt=urn:btih:' + str(hashes.v1))
        if hashes.has_v2():
            parts.append('xt=urn:btmh:1220' + str(hashes.v2))
        result['magnet'] = 'magnet:?' + '&'.join(parts)
    return result


def v2_root(path):
    # Fold the BEP 52 file tree with O(log n) memory. A missing leaf is 32
    # zero bytes, not the SHA256 of a zero-filled block.
    levels = {}
    def push(node):
        level = 0
        while level in levels:
            node = hashlib.sha256(levels.pop(level) + node).digest()
            level += 1
        levels[level] = node
    leaves = 0
    with path.open('rb') as f:
        while block := f.read(16384):
            push(hashlib.sha256(block).digest())
            leaves += 1
    if not leaves:
        return None
    for _ in range((1 << (leaves - 1).bit_length()) - leaves):
        push(bytes(32))
    return next(iter(levels.values())).hex()


def check_v1(ti, paths):
    # Keep piece boundaries across files, including virtual padding in hybrids.
    # nosemgrep: python.lang.security.insecure-hash-algorithms.insecure-hash-algorithm-sha1
    digest, count, index = hashlib.sha1(usedforsecurity=False), 0, 0
    size = ti.piece_length()
    for path, length, _ in paths:
        remaining = length
        f = path.open('rb') if path else None
        try:
            while remaining:
                n = min(size - count, remaining, 262144)
                chunk = f.read(n) if f else bytes(n)
                if len(chunk) != n:
                    return False
                digest.update(chunk)
                count += n
                remaining -= n
                if count == size:
                    if digest.digest() != ti.hash_for_piece(index):
                        return False
                    # nosemgrep: python.lang.security.insecure-hash-algorithms.insecure-hash-algorithm-sha1
                    digest, count, index = hashlib.sha1(usedforsecurity=False), 0, index + 1
        finally:
            if f:
                f.close()
    if count:
        if digest.digest() != ti.hash_for_piece(index):
            return False
        index += 1
    return index == ti.num_pieces()


def index_paths(roots):
    by_size = defaultdict(list)
    for root in roots:
        for path in inventory(root):
            if not path.is_symlink() and path.is_file():
                by_size[path.stat().st_size].append(path)
    return by_size


def examine(metafile, roots, index=None, verify=False):
    if file_stamp(metafile)[2] > 16 * 1024**2:
        raise ValueError('Metadata exceeds 16 MiB')
    ti = lt.load_torrent_buffer(metafile.read_bytes()).ti
    fs = ti.files()
    paths, mapping, stamps, alternatives = [], [], {}, []
    total = missing = ambiguous = 0
    for i in range(ti.num_files()):
        n = fs.file_size(i)
        if fs.file_flags(i) & fs.flag_pad_file:
            paths.append((None, n, i))
            continue
        name = Path(fs.file_path(i))
        if name.is_absolute() or '..' in name.parts or fs.file_flags(i) & fs.flag_symlink:
            raise ValueError('Invalid path in torrent')
        total += n
        choices = []
        for root in roots:
            p = root / name
            if p.is_file() and not p.is_symlink() and p.resolve().is_relative_to(root) and p.stat().st_size == n:
                choices.append(p)
        if not choices and index is not None:
            candidates = index.get(n, [])
            named = [p for p in candidates if p.name == name.name]
            choices = named or candidates
        if len(choices) != 1:
            if choices:
                ambiguous += 1
                if len(alternatives) < 50:
                    alternatives.append({'wanted': name.as_posix(), 'candidate_count': len(choices),
                                         'candidates': [str(p) for p in choices[:8]]})
            else:
                missing += 1
            continue
        p = choices[0]
        if p in stamps:
            ambiguous += 1
            continue
        stamps[p] = file_stamp(p)
        paths.append((p, n, i))
        mapping.append({'wanted': str(name), 'found': str(p)})
    outcome = 'incomplete' if missing or ambiguous else 'size_match_only'
    if verify and outcome == 'size_match_only':
        hashes = ti.info_hashes()
        ok = not hashes.has_v1() or check_v1(ti, paths)
        if ok and hashes.has_v2():
            ok = all(not p or n == 0 or v2_root(p) == str(fs.root(i)) for p, n, i in paths)
        outcome = 'verified' if ok else 'mismatch'
        if any(file_stamp(p) != before for p, before in stamps.items()):
            outcome = 'changed_during_check'
    return {'source': metafile.name, 'bytes': total, 'missing_files': missing, 'ambiguous_files': ambiguous,
            'private': ti.priv(), 'status': outcome, 'paths': mapping, 'alternatives': alternatives}


def native_paths(ti, raw):
    # BEP 52-only torrents can have an extra advisory root in libtorrent.
    fs = ti.files()
    paths = {i: Path(fs.file_path(i)) for i in range(ti.num_files()) if not fs.file_flags(i) & fs.flag_pad_file}
    if not ti.info_hashes().has_v1():
        def leaves(node, parent):
            if b'' in node:
                yield parent
                return
            for key, child in node.items():
                yield from leaves(child, parent / key.decode('utf8'))
        tree = set(leaves(lt.bdecode(raw)[b'info'][b'file tree'], Path()))
        if tree != set(paths.values()):
            paths = {i: p.relative_to(ti.name()) for i, p in paths.items()}
            if tree != set(paths.values()):
                raise ValueError('Unsupported file tree layout')
    for i, path in paths.items():
        if (path.is_absolute() or path.drive or not path.parts or '..' in path.parts
                or any(':' in s or '\\' in s for s in path.parts) or fs.file_flags(i) & fs.flag_symlink):
            raise ValueError('Unsupported file path')
    if len(set(paths.values())) != len(paths):
        raise ValueError('Duplicate file paths')
    return paths


def verified_subset(ti, candidates):
    """Require every piece touching a candidate and every applicable v2 root."""
    fs, hashes = ti.files(), ti.info_hashes()
    good = set(candidates)
    if hashes.has_v1():
        for i in range(ti.num_pieces()):
            parts = ti.map_block(i, 0, ti.piece_size(i))
            owners = {s.file_index for s in parts if not fs.file_flags(s.file_index) & fs.flag_pad_file}
            if not (good & owners):
                continue
            if not owners.issubset(candidates):
                good -= owners
                continue
            # nosemgrep: python.lang.security.insecure-hash-algorithms.insecure-hash-algorithm-sha1
            sha = hashlib.sha1(usedforsecurity=False)
            for part in parts:
                source = candidates[part.file_index].open('rb') if part.file_index in owners else None
                try:
                    if source:
                        source.seek(part.offset)
                    left = part.size
                    while left:
                        size = min(left, 262144)
                        chunk = source.read(size) if source else bytes(size)
                        if len(chunk) != size:
                            raise ValueError('Candidate changed')
                        sha.update(chunk)
                        left -= size
                finally:
                    if source:
                        source.close()
            if sha.digest() != ti.hash_for_piece(i):
                good -= owners
    if hashes.has_v2():
        good = {i for i in good if not fs.file_size(i) or v2_root(candidates[i]) == str(fs.root(i))}
    return good


def require_absent(api, uri):
    if urlsplit(api.url).hostname != '127.0.0.1':
        raise ValueError('Choose the local engine on 127.0.0.1')
    try:
        api(uri)
    except HTTPError as exc:
        if exc.code != 404:
            raise
    else:
        raise ValueError('Already in this library. Review the existing transfer instead.')


def adopt_copies(api, raw, key, stage, expected, report, timeout=86400):
    """Keep the new transfer paused, including after a failed or partial check."""
    uri = '/api/v1/torrents/' + key
    require_absent(api, uri)

    def inspect():
        row = api(uri)
        files = [f for f in row['files'] if not f.get('padding')]
        if (row['info_hash'] != key or Path(row['save_path']).resolve(strict=True) != stage
                or len(files) != len(expected)
                or {Path(f['path']).as_posix(): f['length'] for f in files} != expected):
            raise ValueError('Check the saved transfer and its data folder')
        return row, files

    def receipts():
        # The active jobs list loses fast checks before the first read.
        events = api('/api/v1/session-events?limit=16&kind=check_requested&torrent=' + key)
        return {e['payload']['job_id'] for e in events if e['torrent'] == key
                and e['kind'] == 'check_requested' and e.get('payload', {}).get('job_id')}

    created = api('/api/v1/torrents', 'POST',
                  {'save_path': str(stage), 'start': False, 'recover_missing': True, 'torrent_b64': base64.b64encode(raw).decode()})
    if created['info_hash'] != key or inspect()[0]['state'] != 'paused':
        raise ValueError('Unexpected response. Check the library.')
    prior = receipts()
    api(uri + '/recheck', 'POST')
    deadline = time.monotonic() + timeout
    discovery = time.monotonic() + 15
    fresh = set()
    while time.monotonic() < deadline:
        if not fresh:
            fresh = receipts() - prior
        if len(fresh) > 1 or (not fresh and time.monotonic() >= discovery):
            break
        if fresh:
            job_id = next(iter(fresh))
            if not job_id.startswith('recheck-' + key + '-') or not job_id.replace('-', '').isalnum():
                break
            job = api('/api/v1/jobs/' + job_id)
            if job['job_id'] != job_id or job['kind'] != 'recheck_torrent' or key not in job['affected_torrents']:
                break
            if job['state'] in ('failed', 'cancelled'):
                break
            if job['state'] == 'completed':
                row, files = inspect()
                if row['state'] == 'paused':
                    verified = sum(min(f['length'], max(0, f.get('verified_bytes', 0))) for f in files)
                    return dict(report, status='adopted_paused', job_id=job['job_id'],
                                native_verified_bytes=verified, payload_bytes_still_needed=sum(expected.values()) - verified)
                if row['state'] != 'checking':
                    break
        time.sleep(0.25 if not fresh else 1)
    raise ValueError('Could not confirm completed recheck. Inspect the local transfer.')


def recover(metafile, roots, destination=None, api=None, confirm=None, matches=None):
    """Verify a partial library. Publish only independent copies in a new private directory."""
    start = time.monotonic()
    before = file_stamp(metafile)
    result = examine(metafile, roots, index_paths(roots))
    raw = metafile.read_bytes()
    if before != file_stamp(metafile):
        raise ValueError('Metadata changed')
    ti = lt.load_torrent_buffer(raw).ti
    fs = ti.files()
    names = native_paths(ti, raw)
    mapping = {row['wanted']: Path(row['found']) for row in result['paths']}
    found = {i: mapping[str(Path(fs.file_path(i)))] for i in names if str(Path(fs.file_path(i))) in mapping}
    if matches is not None:
        if file_stamp(matches)[2] > 1024 * 1024:
            raise ValueError('Choose a mapping file up to 1 MiB')
        config = tomllib.loads(matches.read_text(encoding='utf8'))
        replacements = config.get('files')
        if set(config) != {'files'} or not isinstance(replacements, dict) or not replacements:
            raise ValueError('Expected a nonempty files table')
        indexed = {str(Path(fs.file_path(i)).as_posix()): i for i in names}
        for wanted, actual in replacements.items():
            if wanted not in indexed or not isinstance(actual, str):
                raise ValueError('Check the expected name and the mapped path')
            candidate = Path(actual)
            if (not candidate.is_absolute() or candidate.resolve(strict=True) != candidate
                    or not any(candidate.is_relative_to(root) for root in roots)):
                raise ValueError('Mapped files must be regular files under the selected roots')
            found[indexed[wanted]] = candidate
        if len(set(found.values())) != len(found):
            raise ValueError('Map each original file to only one destination')
    stamps = {i: file_stamp(path) for i, path in found.items()}
    if any(stamps[i][2] != fs.file_size(i) for i in found):
        raise ValueError('Candidate size changed')
    good = verified_subset(ti, found)
    if any(file_stamp(path) != stamps[i] for i, path in found.items()):
        raise ValueError('Candidates changed while verifying')
    if matches is not None and not {indexed[w] for w in replacements}.issubset(good):
        raise ValueError('One or more explicit choices failed piece verification')
    size = sum(fs.file_size(i) for i in good)
    report = {'verified_files': len(good), 'verified_bytes': size, 'unresolved_files': len(names) - len(good),
              'ambiguous_files': result['ambiguous_files'], 'copied_bytes': 0,
              'verification_seconds': round(time.monotonic() - start, 3)}
    if matches is not None:
        report['mapped_files'] = len(replacements)
        report['ambiguous_before_choices'] = report.pop('ambiguous_files')
    if api and (not destination or not size):
        raise ValueError('Choose a separate staging folder and verify at least one non-empty file')
    if destination is None or not good:
        return report
    destination = destination.resolve(strict=True)
    if any(destination.is_relative_to(r) for r in roots):
        raise ValueError('Select a staging directory outside the source trees')
    if shutil.disk_usage(destination).free < size:
        raise ValueError('Insufficient free space')
    if api:
        hashes = ti.info_hashes()
        key = str(hashes.v1 if hashes.has_v1() else hashes.v2)
        require_absent(api, '/api/v1/torrents/' + key)
        expected = {name.as_posix(): fs.file_size(i) for i, name in names.items()}
        folder = destination.stat()
        signature = [api.scope, api.url, str(destination), folder.st_dev, folder.st_ino,
                     [str(r) for r in roots], sorted(good), {i: str(p) for i, p in found.items()}, stamps]
        digest = hashlib.sha256(raw)
        digest.update(json.dumps(signature, sort_keys=True).encode())
        report.update(info_hash=key, private=bool(ti.priv()), staging_parent=str(destination),
                      payload_bytes=sum(expected.values()), potential_reuse_bytes=size)
        if confirm is None:
            return dict(report, status='verified_preview', review=digest.hexdigest())
        if digest.hexdigest() != confirm:
            raise ValueError('Recovery inputs changed. Review a fresh preview.')
    stage = Path(tempfile.mkdtemp(prefix='torrentng-recovered-', dir=destination))
    try:
        staged = {}
        for i in sorted(good):
            target = stage / names[i]
            target.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
            with found[i].open('rb') as src, target.open('xb') as out:
                left = fs.file_size(i)
                while left:
                    block = src.read(min(left, 262144))
                    if not block:
                        raise ValueError('Source truncated during copy')
                    out.write(block)
                    left -= len(block)
            staged[i] = target
        # A valid file can share a boundary piece with another candidate
        # whose other pieces failed. Use that original only for the boundary.
        if not good.issubset(verified_subset(ti, {**found, **staged})):
            raise ValueError('Staged files failed verification')
        if any(file_stamp(path) != stamps[i] for i, path in found.items()):
            raise ValueError('Candidates changed during copy')
        report.update(copied_bytes=size, save_path=str(stage))
    except BaseException:
        shutil.rmtree(stage)
        raise
    if api:
        # No cleanup or retries after contacting the engine. A lost response
        # could leave a valid paused transfer pointing at this directory.
        try:
            return adopt_copies(api, raw, key, stage, expected, report)
        except (OSError, ValueError, RuntimeError, KeyError, TypeError):
            return dict(report, status='inspect_library', next='Check the transfer and staged copies before retrying.')
    return report


def seed_existing(api, metafile, root, confirm=None, timeout=24 * 3600):
    """Verify an exact layout and explicitly adopt it into a local engine."""
    if urlsplit(api.url).hostname != '127.0.0.1':
        raise ValueError('Choose the local engine on 127.0.0.1')
    if file_stamp(metafile)[2] > 16 * 1024**2:
        raise ValueError('Metadata exceeds upload limit')
    with metafile.open('rb') as source:
        raw = source.read(16 * 1024**2 + 1)
    if not raw or len(raw) > 16 * 1024**2:
        raise ValueError('Invalid metadata size')
    metadata = lt.load_torrent_buffer(raw)
    torrent = metadata.ti
    if not torrent:
        raise ValueError('Missing metadata')
    root = root.resolve(strict=True)
    if not root.is_dir() or str(root) != str(root).strip():
        raise ValueError('Choose the exact save folder')
    hashes = torrent.info_hashes()
    key = str(hashes.v1 if hashes.has_v1() else hashes.v2)
    uri = '/api/v1/torrents/' + key
    require_absent(api, uri)
    names = native_paths(torrent, raw)
    paths = {i: root / name for i, name in names.items()}
    fs = torrent.files()
    expected = {name.as_posix(): fs.file_size(i) for i, name in names.items()}
    size = sum(expected.values())
    if not size:
        raise ValueError('No payload to share')

    def inspect():
        stamps = {}
        for i, path in paths.items():
            if path.resolve(strict=True) != path:
                raise ValueError('A file or folder is a link')
            stamp = file_stamp(path)
            if stamp[2] != fs.file_size(i):
                raise ValueError('File size mismatch')
            stamps[i] = stamp
        return stamps

    stamps = inspect()
    # Pin the entire metainfo (including trackers), destination, local server
    # and source identities to what was reviewed, including on repeated runs.
    digest = hashlib.sha256(raw)
    digest.update(json.dumps([api.scope, api.url, str(root), stamps], sort_keys=True).encode())
    review = digest.hexdigest()
    if confirm is not None and confirm != review:
        raise ValueError('The preview changed. Check the new files and preview again.')
    if verified_subset(torrent, paths) != set(names) or inspect() != stamps:
        raise ValueError('One or more files changed or failed verification')
    plan = {'files': len(names), 'verified_bytes': size, 'private': bool(torrent.priv()),
            'trackers': len(metadata.trackers), 'save_path': str(root), 'info_hash': key}
    if confirm is None:
        return dict(plan, status='verified_preview', review=review)

    def readback():
        row = api(uri)
        files = [item for item in row['files'] if not item.get('padding')]
        if (row['info_hash'] != key or Path(row['save_path']).resolve(strict=True) != root
                or len(files) != len(expected)
                or {Path(f['path']).as_posix(): f['length'] for f in files} != expected):
            raise ValueError('Check the saved transfer and its data folder')
        complete = row['amount_left'] == 0 and not row.get('finalizing') and all(
            f.get('verified_bytes') == f['length'] for f in files)
        return row['state'], complete

    # Never retry an ambiguous submission, remove data, or start an existing
    # torrent. Only a new, paused addition is eligible for the second check.
    created = api('/api/v1/torrents', 'POST',
                  {'save_path': str(root), 'start': False, 'torrent_b64': base64.b64encode(raw).decode()})
    if created['info_hash'] != key or readback()[0] != 'paused':
        raise ValueError('Unexpected new transfer. Check the library.')
    api(uri + '/recheck', 'POST')
    deadline = time.monotonic() + timeout
    idle_deadline = time.monotonic() + 10
    while True:
        state, complete = readback()
        if state == 'paused' and complete:
            break
        if state == 'error':
            raise ValueError('Incomplete verification. Inspect the protected transfer.')
        if state not in ('checking', 'checking_resume_data', 'queued_checking', 'paused'):
            raise ValueError('Recheck interrupted. Inspect the transfer.')
        # A successful request can return before the cached paused row
        # changes. Give it a bounded grace period both before and after work.
        if state != 'paused':
            idle_deadline = time.monotonic() + 10
        if time.monotonic() >= min(deadline, idle_deadline):
            raise ValueError('Incomplete verification. Inspect the paused transfer.')
        time.sleep(0.25 if state == 'paused' else 2)
    if inspect() != stamps or readback() != ('paused', True):
        raise ValueError('The transfer or files changed before starting.')
    api(uri + '/start', 'POST')
    for _ in range(30):
        state, complete = readback()
        if complete and state == 'seeding':
            return dict(plan, status='seeding')
        if state == 'error':
            break
        time.sleep(0.25)
    return dict(plan, status='start_requested_check_library')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    cmds = parser.add_subparsers(dest='cmd', required=True)
    c = cmds.add_parser('create')
    c.add_argument('source', type=Path)
    c.add_argument('output', type=Path)
    c.add_argument('--format', choices=['v1', 'hybrid', 'v2'], default='hybrid')
    c.add_argument('--private', action='store_true')
    c.add_argument('--trackers', type=Path, help='One tier per line with space-separated URLs')
    c.add_argument('--piece-kib', type=int, default=0)
    seed = cmds.add_parser('seed', help='Verify existing files and optionally start seeding on this computer')
    seed.add_argument('source', type=Path, help='The .torrent file')
    seed.add_argument('root', type=Path, help='Exact save folder for the native engine')
    seed.add_argument('--desktop-config', type=Path, required=True, help='Local engine-config.toml')
    seed.add_argument('--confirm', help='Start sharing only if this preview digest still matches')
    a = cmds.add_parser('adopt', help='Verify and stage renamed or partial files for a paused transfer')
    a.add_argument('source', type=Path)
    a.add_argument('roots', type=Path, nargs='+')
    a.add_argument('--staging', type=Path, required=True)
    a.add_argument('--matches', type=Path, help='Optional TOML file of reviewed path choices')
    a.add_argument('--desktop-config', type=Path, required=True)
    a.add_argument('--confirm', help='Only stage and add if this preview digest still matches')
    r = cmds.add_parser('recover')
    r.add_argument('source', type=Path, help='A single torrent file')
    r.add_argument('roots', type=Path, nargs='+')
    r.add_argument('--copy-to', type=Path, help='Place verified copies in a new folder under this directory')
    e = cmds.add_parser('rehearse')
    e.add_argument('source', type=Path, help='Torrent file or directory containing torrent files')
    e.add_argument('roots', type=Path, nargs='+')
    e.add_argument('--scan', action='store_true', help='Index the chosen roots for moved files')
    e.add_argument('--verify', action='store_true', help='Read full payloads and verify v1 pieces and/or v2 roots')
    e.add_argument('--sample', type=int, help='Limit the number of torrent files examined')
    e.add_argument('--paths', action='store_true', help='Include potentially sensitive file paths')
    args = parser.parse_args()
    if args.cmd in ('seed', 'adopt'):
        from tng_ops import connect
        try:
            if args.cmd == 'adopt':
                roots = [p.resolve(strict=True) for p in args.roots]
                result = recover(args.source, roots, args.staging, connect(args), args.confirm, args.matches)
            else:
                result = seed_existing(connect(args), args.source, args.root, args.confirm)
        except (ValueError, RuntimeError, OSError, KeyError, TypeError) as exc:
            message = str(exc) if type(exc) is ValueError else 'Check the metadata, local files and running engine.'
            print(json.dumps({'status': 'needs_review', 'reason': message,
                              'next': 'Check the library before retrying.' if args.confirm else 'No changes submitted.'}))
            raise SystemExit(2) from None
        print(json.dumps(result))
        if result['status'] in ('start_requested_check_library', 'inspect_library'):
            raise SystemExit(2)
        return
    if args.cmd == 'create':
        tiers = [line.strip() for line in args.trackers.read_text().splitlines() if line.strip()] if args.trackers else []
        print(json.dumps(create(args.source, args.output, args.format, args.piece_kib, tiers, args.private)))
        return
    roots = [p.resolve(strict=True) for p in args.roots]
    if args.cmd == 'recover':
        report = recover(args.source, roots, args.copy_to)
        print(json.dumps(report))
        if report['unresolved_files']:
            raise SystemExit(2)
        return
    torrents = sorted(args.source.glob('*.torrent')) if args.source.is_dir() else [args.source]
    if not torrents or (args.sample is not None and args.sample < 1):
        parser.error('Choose at least one torrent')
    index = index_paths(roots) if args.scan else None
    total = 0
    counts = defaultdict(int)
    for n, path in enumerate(torrents[:args.sample], 1):
        try:
            result = examine(path, roots, index, args.verify)
            total += result['bytes']
        except (RuntimeError, ValueError, OSError):
            result = {'source': path.name, 'status': 'unreadable'}
        if not args.paths:
            result.pop('paths', None)
            result.pop('alternatives', None)
            result.pop('source')
        counts[result['status']] += 1
        print(json.dumps({'index': n, **result}), flush=True)
    print(json.dumps({'logical_bytes': total, 'counts': dict(counts), 'read_only': True}))
    if set(counts) - {'verified', 'size_match_only'}:
        raise SystemExit(2)


if __name__ == '__main__':
    main()
