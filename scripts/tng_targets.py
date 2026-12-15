#!/usr/bin/env python3
"""Inspect named native servers, check qBittorrent catalogue parity or send one paused torrent."""
import argparse
import base64
from collections import Counter
import json
from pathlib import Path, PurePosixPath, PureWindowsPath
import sys
import tomllib
from urllib import error, parse

from tng_ops import API, V1

MAX_FILE = 16 * 1024**2


def canonical(path):
    # Compare remote path components without resolving them on the machine
    # running this tool. POSIX names containing a backslash are still POSIX.
    cls = PurePosixPath if path.startswith('/') else PureWindowsPath
    value = cls(path)
    if not value.is_absolute() or '..' in value.parts:
        raise ValueError('Use an absolute path')
    return value


def inspect_root(api, destination):
    rows = api(V1 + '/storage')['roots']
    root = next((item for item in rows if canonical(item['path']) == canonical(destination)), None)
    if root is None:
        raise ValueError('Destination must be a configured storage root')
    return {'available_bytes': root['available_bytes'], 'writable': bool(root['ok'] and not root['readonly'])}


def survey(api, destination):
    storage = inspect_root(api, destination)
    data = api(V1 + '/torrents?limit=1')
    return {'status': 'ready' if storage['writable'] else 'unavailable',
            'torrents': data['total'], **storage}


def compare(api, page_size=500):
    """Count discrepancies without emitting hashes, names, paths or raw responses."""
    native = api.catalogue()
    seen = set()
    counts = Counter()
    offset = 0
    while True:
        params = parse.urlencode({'limit': page_size, 'offset': offset, 'sort': 'hash'})
        rows = api('/api/v2/torrents/info?' + params)
        if not isinstance(rows, list) or len(rows) > page_size:
            raise ValueError('Bad qBittorrent page')
        for row in rows:
            key = row['hash'].lower()
            if key in seen:
                counts['duplicate'] += 1
            seen.add(key)
            if key not in native:
                counts['unexpected'] += 1
                continue
            target = native[key]
            if canonical(target['save_path']) != canonical(row['save_path']):
                counts['path_mismatch'] += 1
            if (target.get('category') or '') != row['category']:
                counts['category_mismatch'] += 1
            if set(target['tags']) != {v.strip() for v in row['tags'].split(',') if v.strip()}:
                counts['tags_mismatch'] += 1
        offset += len(rows)
        # A server ignoring offsets must not keep us looping forever.
        if len(rows) < page_size or offset > len(native) or counts['duplicate']:
            break
    if len(native.keys() - seen):
        counts['missing'] = len(native.keys() - seen)
    # qBittorrent pages do not carry a snapshot ID. Detect changes to the
    # fields under comparison to distinguish a moving catalogue from a fault.
    current = api.catalogue()
    if current.keys() != native.keys() or any(
            any(row.get(field) != current[h].get(field) for field in ('save_path', 'category', 'tags'))
            for h, row in native.items()):
        return {'status': 'changed_retry', 'writes': 0}
    return {'status': 'mismatch' if counts else 'ok', 'native': len(native), 'qbit': len(seen),
            'differences': dict(counts), 'writes': 0}


def send(reader, writer, destination, source, apply=False, reserve=0):
    import libtorrent as lt
    if reserve < 0 or source.is_symlink() or not source.is_file():
        raise ValueError('Invalid file or reserve')
    with source.open('rb') as handle:
        raw = handle.read(MAX_FILE + 1)
    if not 0 < len(raw) <= MAX_FILE:
        raise ValueError('Invalid metadata size')
    torrent = lt.load_torrent_buffer(raw).ti
    if not torrent:
        raise ValueError('No torrent metadata')
    hashes = torrent.info_hashes()
    identities = set()
    if hashes.has_v1():
        identities.add(str(hashes.v1))
    if hashes.has_v2():
        identities.add(str(hashes.v2))
    if not identities:
        raise ValueError('Missing info hash')
    root = inspect_root(reader, destination)
    result = {**root, 'destination': destination, 'required_bytes': torrent.total_size(),
              'reserve_bytes': reserve, 'private': bool(torrent.priv()), 'writes': 0}
    if not root['writable'] or root['available_bytes'] < torrent.total_size() + reserve:
        return dict(result, status='storage_blocked')
    # The paged library is cached. A just-accepted torrent can already be
    # addressable while it has yet to appear in the next list snapshot.
    for identity in sorted(identities, key=len):
        try:
            existing = reader(V1 + '/torrents/' + identity)
        except error.HTTPError as exc:
            if exc.code != 404:
                raise
        else:
            if existing['info_hash'] not in identities:
                raise ValueError('Unexpected identity')
            return dict(result, status='already_present')
    if not apply:
        return dict(result, status='would_add_paused')
    # Submit exactly once. A lost response must be reconciled against this
    # same address. Never try a second server or automatically start it.
    try:
        response = writer(V1 + '/torrents', 'POST', {
            'save_path': destination, 'start': False, 'torrent_b64': base64.b64encode(raw).decode()})
        key = response['info_hash']
        if key not in identities:
            raise ValueError('Unexpected identity')
        actual = reader(V1 + '/torrents/' + key)
        if (actual['info_hash'] != key or actual['state'] != 'paused'
                or canonical(actual['save_path']) != canonical(destination)):
            raise ValueError('Unconfirmed destination')
    except (OSError, ValueError, KeyError, TypeError):
        return dict(result, status='unconfirmed_check_target', writes=None)
    return dict(result, status='added_paused', writes=1)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('profiles', type=Path)
    commands = parser.add_subparsers(dest='cmd', required=True)
    commands.add_parser('list')
    commands.add_parser('compare').add_argument('target')
    push = commands.add_parser('send')
    push.add_argument('target')
    push.add_argument('file', type=Path)
    push.add_argument('--apply', action='store_true')
    args = parser.parse_args()
    targets = tomllib.loads(args.profiles.read_text(encoding='utf8'))['target']
    if not targets:
        raise ValueError('No configured targets')
    report = {}
    names = targets if args.cmd == 'list' else [args.target]
    for name in names:
        profile = targets[name]
        def connect(key):
            token = args.profiles.parent / profile[key]
            return API(profile['url'], token.read_text().strip())
        try:
            api = connect('token_file')
            if args.cmd == 'compare':
                result = compare(api)
            elif args.cmd == 'list':
                result = survey(api, profile['destination'])
            else:
                writer = connect('inbox_file') if 'inbox_file' in profile and args.apply else api
                result = send(api, writer, profile['destination'], args.file, args.apply,
                              profile.get('reserve_bytes', 0))
            if args.cmd != 'compare':
                result['host'] = parse.urlsplit(api.url).netloc
                result['destination'] = profile['destination']
            report[name] = result
        except error.HTTPError as exc:
            report[name] = {'status': 'http_' + str(exc.code)}
        except (OSError, ValueError, KeyError, TypeError, RuntimeError):
            report[name] = {'status': 'unavailable_or_invalid_input'}
    print(json.dumps(report, indent=2))
    if any(row['status'] not in ('ready', 'ok', 'would_add_paused', 'added_paused', 'already_present')
           for row in report.values()):
        return 2
    return 0


if __name__ == '__main__':
    try:
        sys.exit(main())
    except ImportError:
        sys.exit('Install the libtorrent Python bindings to send a torrent.')
    except (OSError, ValueError, TypeError, KeyError):
        sys.exit('Check the profile path, server name and configuration.')
