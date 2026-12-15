#!/usr/bin/env python3
"""Create torrent files and rehearse a library migration without assuming ownership of the data."""
from collections import defaultdict
import argparse
import hashlib
import json
import os
from pathlib import Path
import stat
import shutil
import time
import sys
import tempfile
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
    entries = [lt.create_file_entry(p.relative_to(source.parent).as_posix(), s[2]) for p, s in stamps.items()]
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
    result = {'format': kind, 'files': len(entries), 'piece_bytes': ti.piece_length(), 'private': bool(ti.priv())}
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
    paths, mapping, stamps = [], [], {}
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
            'private': ti.priv(), 'status': outcome, 'paths': mapping}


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


def recover(metafile, roots, destination=None):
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
    stamps = {i: file_stamp(path) for i, path in found.items()}
    if any(stamps[i][2] != fs.file_size(i) for i in found):
        raise ValueError('Candidate size changed')
    good = verified_subset(ti, found)
    if any(file_stamp(path) != stamps[i] for i, path in found.items()):
        raise ValueError('Candidates changed while verifying')
    size = sum(fs.file_size(i) for i in good)
    report = {'verified_files': len(good), 'verified_bytes': size, 'unresolved_files': len(names) - len(good),
              'ambiguous_files': result['ambiguous_files'], 'copied_bytes': 0,
              'verification_seconds': round(time.monotonic() - start, 3)}
    if destination is None or not good:
        return report
    destination = destination.resolve(strict=True)
    if any(destination.is_relative_to(r) for r in roots):
        raise ValueError('Select a staging directory outside the source trees')
    if shutil.disk_usage(destination).free < size:
        raise ValueError('Insufficient free space')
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
    return report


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
            result.pop('source')
        counts[result['status']] += 1
        print(json.dumps({'index': n, **result}), flush=True)
    print(json.dumps({'logical_bytes': total, 'counts': dict(counts), 'read_only': True}))
    if set(counts) - {'verified', 'size_match_only'}:
        raise SystemExit(2)


if __name__ == '__main__':
    main()
