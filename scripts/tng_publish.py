#!/usr/bin/env python3
"""Verify an entire local torrent before publishing a separate copy to a media inbox."""
import argparse
import ctypes
import json
from itertools import combinations
import os
from pathlib import Path
import shutil
import stat
import sys
import tempfile
from urllib.error import HTTPError

import tng_library as library
from tng_ops import API, V1


def sync_directory(path):
    descriptor = os.open(path, os.O_DIRECTORY | os.O_NOFOLLOW | os.O_RDONLY)
    try:
        os.fsync(descriptor)
    finally:
        os.close(descriptor)


def atomic_install(staged, target):
    # No check-then-rename fallback. A destination created during the copy
    # must survive, even if it is an empty directory.
    rename = getattr(ctypes.CDLL(None, use_errno=True), 'renameat2', None)
    if rename is None:
        raise ValueError('This platform lacks no-replace directory renames')
    rename.argtypes = [ctypes.c_int, ctypes.c_char_p, ctypes.c_int, ctypes.c_char_p, ctypes.c_uint]
    rename.restype = ctypes.c_int
    if rename(-100, os.fsencode(staged), -100, os.fsencode(target), 1):  # AT_FDCWD, RENAME_NOREPLACE
        code = ctypes.get_errno()
        raise OSError(code, os.strerror(code))


def open_source(root, relative):
    parent = os.open(root, os.O_DIRECTORY | os.O_RDONLY | os.O_NOFOLLOW)
    try:
        for part in relative.parts[:-1]:
            child = os.open(part, os.O_DIRECTORY | os.O_RDONLY | os.O_NOFOLLOW, dir_fd=parent)
            os.close(parent)
            parent = child
        descriptor = os.open(relative.name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=parent)
    finally:
        os.close(parent)
    if not stat.S_ISREG(os.fstat(descriptor).st_mode):
        os.close(descriptor)
        raise ValueError('Expected a regular payload file')
    return os.fdopen(descriptor, 'rb')


def publish(api, metadata, source, staging, inbox, apply=False, reserve=0):
    if not sys.platform.startswith('linux'):
        raise ValueError('This handoff requires Linux')
    if reserve < 0 or library.file_stamp(metadata)[2] > 16 * 1024**2:
        raise ValueError('Check the reserve and metadata size')
    source, staging, inbox = (p.resolve(strict=True) for p in (source, staging, inbox))
    folders = (source, staging, inbox)
    if any(not folder.is_dir() for folder in folders):
        raise ValueError('Select existing directories')
    if any(a.is_relative_to(b) or b.is_relative_to(a) for a, b in combinations(folders, 2)):
        raise ValueError('Choose separate source, staging and inbox directories')
    if staging.stat().st_dev != inbox.stat().st_dev:
        raise ValueError('The staging directory must be on the inbox filesystem')
    raw = metadata.read_bytes()
    torrent = library.lt.load_torrent_buffer(raw).ti
    hashes = torrent.info_hashes()
    key = str(hashes.v1 if hashes.has_v1() else hashes.v2)
    target = inbox / key
    if target.is_symlink() or target.exists():
        raise FileExistsError('Inbox already contains the target')
    names = library.native_paths(torrent, raw)
    fs = torrent.files()
    expected = {str(path): fs.file_size(i) for i, path in names.items()}
    size = sum(expected.values())
    if not size:
        raise ValueError('Empty torrent')

    def require_complete():
        row = api(V1 + '/torrents/' + key)
        if (row['info_hash'] != key or row['amount_left'] != 0 or row.get('finalizing')
                or row['state'] not in ('seeding', 'paused', 'stopped')
                or Path(row['save_path']).resolve(strict=True) != source):
            raise ValueError('The transfer is unfinished, unavailable or at a different source')
        files = [f for f in row['files'] if not f.get('padding')]
        if (len(files) != len(expected) or {f['path']: f['length'] for f in files} != expected
                or any(f.get('verified_bytes') != f['length'] for f in files)):
            raise ValueError('Files are incomplete, renamed or missing verification evidence')

    require_complete()
    sources = {i: source / path for i, path in names.items()}
    stamps = {i: library.file_stamp(path) for i, path in sources.items()}
    if any(p.resolve(strict=True) != p or stamps[i][2] != fs.file_size(i) for i, p in sources.items()):
        raise ValueError('File path or size mismatch')
    if library.verified_subset(torrent, sources) != set(names):
        raise ValueError('Payload failed verification')
    free = shutil.disk_usage(staging).free
    plan = {'files': len(names), 'bytes': size, 'free_bytes': free, 'fits': free >= size + reserve,
            'same_device': all(s[0] == staging.stat().st_dev for s in stamps.values()),
            'method': 'independent_copy', 'writes': 0}
    if not apply:
        return dict(plan, status='preview')
    if not plan['fits']:
        raise ValueError('Insufficient space after reserve')

    staged = Path(tempfile.mkdtemp(prefix='.tng-', dir=staging))
    installed = False
    try:
        copies = {}
        for i, path in names.items():
            output = staged / path
            output.parent.mkdir(parents=True, mode=0o700, exist_ok=True)
            with open_source(source, path) as src, output.open('xb') as dst:
                left = fs.file_size(i)
                while left:
                    block = src.read(min(left, 1024 * 1024))
                    if not block:
                        raise ValueError('Source truncated')
                    dst.write(block)
                    left -= len(block)
                if src.read(1):
                    raise ValueError('Source grew')
                dst.flush()
                os.fsync(dst.fileno())
            copies[i] = output
        if library.verified_subset(torrent, copies) != set(names):
            raise ValueError('Staged copy failed verification')
        if any(library.file_stamp(p) != stamps[i] for i, p in sources.items()):
            raise ValueError('Source changed during copying')
        for folder, _, _ in os.walk(staged, topdown=False):
            sync_directory(folder)
        require_complete()
        atomic_install(staged, target)
        installed = True
        sync_directory(inbox)
        sync_directory(staging)
        return dict(plan, status='ready_for_import', path=str(target), writes=len(names))
    finally:
        if not installed:
            shutil.rmtree(staged)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('torrent', type=Path)
    parser.add_argument('--source', type=Path, required=True)
    parser.add_argument('--staging', type=Path, required=True)
    parser.add_argument('--inbox', type=Path, required=True)
    parser.add_argument('--reserve-bytes', type=int, default=0)
    parser.add_argument('--url', default='http://127.0.0.1:8080')
    parser.add_argument('--token-file', type=Path, required=True)
    parser.add_argument('--apply', action='store_true')
    args = parser.parse_args()
    api = API(args.url, args.token_file.read_text().strip())
    print(json.dumps(publish(api, args.torrent, args.source, args.staging, args.inbox, args.apply, args.reserve_bytes)))


if __name__ == '__main__':
    try:
        main()
    except HTTPError as exc:
        sys.exit(f'Server returned HTTP {exc.code}. Check the transfer and read permissions.')
    except ValueError as exc:
        sys.exit(str(exc))
    except (OSError, RuntimeError, KeyError) as exc:
        sys.exit(f'No import confirmation ({type(exc).__name__}). Inspect the inbox and staging directory before retrying.')
