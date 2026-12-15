#!/usr/bin/env python3
"""TorrentNG operator checks and opt-in, repeatable jobs. No writes by default."""
import argparse
import base64
from collections import Counter
from datetime import datetime, timedelta
import hashlib
import ipaddress
import json
import math
import re
import os
from pathlib import Path
import sqlite3
import sys
import time
import tomllib
from urllib import error, parse, request

V1 = '/api/v1'
LIMITS = V1 + '/transfer/limits'


class NoRedirect(request.HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs):
        return None


def valid_endpoint(url):
    parts = parse.urlsplit(url)
    local = parts.hostname == 'localhost'
    try:
        local |= ipaddress.ip_address(parts.hostname).is_loopback
    except ValueError:
        pass
    if not parts.hostname or parts.username is not None or parts.password is not None or not (
            parts.scheme == 'https' or (local and parts.scheme == 'http')):
        raise ValueError('Use HTTPS or a loopback HTTP endpoint without embedded credentials')
    return parts


class API:
    def __init__(self, url, token):
        self.url = url.rstrip('/')
        parts = valid_endpoint(self.url)
        if not token or parts.query or parts.fragment:
            raise ValueError('Check the server URL and token file')
        self.token = token
        self.http = request.build_opener(request.ProxyHandler({}), NoRedirect())

    def __call__(self, path, method='GET', data=None):
        headers = {'Authorization': 'Bearer ' + self.token, 'Content-Type': 'application/json'}
        body = json.dumps(data).encode() if data is not None else None
        req = request.Request(self.url + path, body, headers, method=method)
        with self.http.open(req, timeout=30) as response:
            buf = response.read(16 * 1024**2 + 1)
            if len(buf) > 16 * 1024**2:
                raise ValueError('Response too large')
            return json.loads(buf) if buf else None

    def catalogue(self):
        rows = {}
        query = {'limit': 500, 'offset': 0}
        while True:
            data = self(V1 + '/torrents?' + parse.urlencode(query))
            query.setdefault('snapshot', data['snapshot'])
            if query['snapshot'] != data['snapshot']:
                raise ValueError('Snapshot changed')
            for row in data['torrents']:
                rows[row['info_hash']] = row
            query['offset'] += len(data['torrents'])
            if query['offset'] >= data['total'] or not data['torrents']:
                break
        if len(rows) != data['total']:
            raise ValueError('Incomplete catalogue. Retry after the library settles.')
        return rows


def doctor(api):
    # Allowlist the output. Never include raw error bodies, tracker URLs,
    # hashes, torrent names, paths, free text or address information.
    report = {}
    probes = {
        'health': ('/health', lambda r: bool(r.get('native_engine'))),
        'library': (V1 + '/torrents?limit=1', lambda r: int(r['total'])),
        'storage': (V1 + '/storage', lambda r: {'roots': len(r['roots']),
                     'unavailable': sum(not root['ok'] or root['readonly'] for root in r['roots'])}),
        'speed_profile_enabled': (LIMITS, lambda r: bool(r['speed_limits_mode'])),
        'qbit_list': ('/api/v2/torrents/info?limit=1', lambda r: isinstance(r, list) and len(r) <= 1),
        'qbit_categories': ('/api/v2/torrents/categories', lambda r: len(r) if isinstance(r, dict) else False),
        'events': (V1 + '/session-events?limit=100', lambda r: dict(Counter(
            e['level'] if e['level'] in ('info', 'warn', 'error', 'warning', 'debug') else 'other' for e in r))),
    }
    for name, (path, project) in probes.items():
        start = time.monotonic()
        try:
            value = project(api(path))
            outcome = 'unexpected' if value is False and name != 'speed_profile_enabled' else 'ok'
        except error.HTTPError as exc:
            outcome, value = 'http_' + str(exc.code), None
        except (OSError, ValueError, KeyError, TypeError, AttributeError):
            outcome, value = 'unavailable', None
        report[name] = {'result': outcome, 'value': value, 'ms': round(1000 * (time.monotonic() - start))}
    return report


def simulate(events, rules):
    """Evaluate only retained evidence. Never combine current state with a past event."""
    if not isinstance(rules, list) or not 1 <= len(rules) <= 64:
        raise ValueError('Provide 1 to 64 proposed rules')
    targets = {'set_location': 'target_path', 'set_category': 'target_category'}
    names = set()
    for rule in rules:
        target = targets.get(rule.get('action'))
        if (not target or set(rule) - {'name', 'action', 'category', 'tracker', target}
                or not rule.get('name') or not rule.get(target) or rule['name'] in names
                or any(not isinstance(v, str) or not v.strip() for v in rule.values())):
            raise ValueError('Check the name, filter and target for each proposed rule')
        names.add(rule['name'])
    totals = {name: {'matched': 0, 'unknown': 0, 'skipped': 0} for name in sorted(names)}
    seen = set()
    repeated = conflicts = missing_size = move_bytes = 0
    pairs = Counter()
    for event in events:
        payload = event.get('payload')
        payload = payload if isinstance(payload, dict) else {}
        effects = {}
        for rule in rules:
            name, action = rule['name'], rule['action']
            filters = [k for k in ('category', 'tracker') if k in rule]
            if any(k in payload and payload[k] != rule[k] for k in filters):
                totals[name]['skipped'] += 1
                continue
            if not event.get('torrent') or any(k not in payload for k in filters):
                totals[name]['unknown'] += 1
                continue
            totals[name]['matched'] += 1
            target = rule[targets[action]]
            effects.setdefault(action, {}).setdefault(target, []).append(name)
        for action, options in effects.items():
            if len(options) > 1:
                conflicts += 1
                pairs[tuple(sorted(n for group in options.values() for n in group))] += 1
            for target, group in options.items():
                identity = (event['torrent'], action, target)
                repeated += len(group) - int(identity not in seen)
                seen.add(identity)
                if action == 'set_location':
                    size = payload.get('total_length')
                    if type(size) is int and size >= 0:
                        move_bytes += size
                    else:
                        missing_size += 1
    return {'rules': totals, 'repeated_intents': repeated, 'conflicting_actions': conflicts,
            'conflicts': [{'rules': group, 'events': n} for group, n in pairs.most_common(32)],
            'known_move_bytes': move_bytes, 'moves_without_size': missing_size}


def replay(api, kind, days, rules=None):
    if days <= 0:
        raise ValueError('Choose a positive history window')
    events = api(V1 + '/session-events?limit=1000&' + parse.urlencode({'kind': kind}))
    cutoff = int(time.time()) - 86400 * days
    matches = [e for e in events if e['timestamp'] >= cutoff and e['kind'] == kind]
    result = {'matching_events': len(matches), 'distinct_torrents': len({e['torrent'] for e in matches if e.get('torrent')}),
            'oldest_returned': min((e['timestamp'] for e in events), default=None),
            'at_query_cap': len(events) == 1000, 'history_coverage': 'retained events only', 'writes': 0}

    if rules is not None:
        result['simulation'] = simulate(matches, rules)
    return result


def commitments(api, config, key, action, now):
    """Read-only preflight. Never substitute elapsed wall time for seed credit."""
    if not re.fullmatch(r'(?:[a-f0-9]{40}|[a-f0-9]{64})', key) or action not in ('stop', 'remove', 'compare'):
        raise ValueError('Check the info hash and action')
    rules = config.get('rule')
    if not isinstance(rules, list) or not rules or set(config) - {'rule', 'credit'}:
        raise ValueError('Provide named rules and optional tracker credit')
    row = api(V1 + '/torrents/' + key)
    if row['info_hash'] != key:
        raise ValueError('Hash mismatch')
    hosts = {parse.urlsplit(url).hostname for url in row['trackers']}
    tags = set(row['tags'])
    results = []
    seen = set()
    def number(value):
        if type(value) not in (int, float) or not math.isfinite(value) or value < 0:
            raise ValueError('Commitment values must be finite and nonnegative')
        return value
    for rule in rules:
        allowed = {'name', 'tracker', 'category', 'tag', 'minimum_ratio', 'minimum_seed_hours',
                   'grace_hours', 'exempt_tag', 'allow_public_comparison', 'credit_max_age_hours'}
        if set(rule) - allowed or not any(rule.get(field) for field in ('tracker', 'category', 'tag')):
            raise ValueError('Unknown setting or missing filter')
        name = rule['name']
        if not isinstance(name, str) or not name or name in seen:
            raise ValueError('Give each rule a unique name')
        seen.add(name)
        for field in ('tracker', 'category', 'tag', 'exempt_tag'):
            if field in rule and (not isinstance(rule[field], str) or not rule[field].strip()):
                raise ValueError('Check rule filters')
        if type(rule.get('allow_public_comparison', False)) is not bool:
            raise ValueError('Comparison permission must be true or false')
        for field in ('minimum_ratio', 'minimum_seed_hours', 'grace_hours', 'credit_max_age_hours'):
            number(rule.get(field, 0))
        if ('tracker' in rule and rule['tracker'].lower() not in hosts
                or 'category' in rule and rule['category'] != row['category']
                or 'tag' in rule and rule['tag'] not in tags):
            continue
        blocked, unknown = [], []
        exempt = rule.get('exempt_tag') in tags
        if action == 'compare':
            if not rule.get('allow_public_comparison', False):
                blocked.append('public_comparison_disabled')
        elif not exempt:
            if row.get('finalizing') or row['state'] == 'checking' or row['amount_left'] != 0:
                blocked.append('transfer_unfinished')
            grace = rule.get('grace_hours', 0)
            if grace:
                if not row.get('completed_at') or row['completed_at'] > now:
                    unknown.append('completion_time')
                elif now - row['completed_at'] < 3600 * grace:
                    blocked.append('grace_period')
            credit = config.get('credit', {}).get(key, {}).get(name, {})
            stamp = number(credit.get('observed_at', 0))
            fresh = stamp > 0 and 0 <= now - stamp <= 3600 * rule.get('credit_max_age_hours', 24)
            for field in ('ratio', 'seed_hours'):
                minimum = rule.get('minimum_' + field, 0)
                if not minimum:
                    continue
                if not fresh or field not in credit:
                    unknown.append(field)
                elif number(credit[field]) < minimum:
                    blocked.append(field)
        results.append({'rule': name, 'exempt': exempt and action != 'compare',
                        'blocked_by': blocked, 'unknown': unknown})
    status = 'clear'
    if not results or any(check['unknown'] for check in results):
        status = 'review'
    if any(check['blocked_by'] for check in results):
        status = 'blocked'
    return {'status': status, 'action': action, 'rules': results, 'writes': 0,
            'basis': 'User-supplied rules and credit. No tracker queried.'}


def priorities(api, ratio, limit):
    rows = []
    for h, t in api.catalogue().items():
        if t['state'] != 'seeding' or t['amount_left'] or t.get('finalizing') or not t['total_length']:
            continue
        remaining = max(0, int(t['total_length'] * ratio) - t['uploaded'])
        rows.append({'hash': h, 'connected_seeds': t['num_seeds'], 'local_ratio_target_bytes': remaining,
                     'peers': t['num_peers']})
    rows.sort(key=lambda x: (x['local_ratio_target_bytes'] == 0, x['connected_seeds'], -x['peers']))
    return {'recommendations': rows[:limit], 'basis': 'Local upload totals and connected peers only', 'writes': 0}


def parse_time(text):
    hour, minute = map(int, text.split(':'))
    if not (0 <= hour <= 23 and 0 <= minute <= 59):
        raise ValueError('Invalid time')
    return 60 * hour + minute


def active(rule, now):
    begin, end = parse_time(rule['start']), parse_time(rule['end'])
    minute = now.hour * 60 + now.minute
    if begin == end:
        raise ValueError('Start and end must differ')
    opening = now - timedelta(days=1) if end < begin and minute < end else now
    if opening.isoweekday() not in rule['days']:
        return False
    return begin <= minute < end if begin < end else minute >= begin or minute < end


def rates(profile):
    values = [profile[k] for k in ('download_kib', 'upload_kib')]
    if any(type(v) is not int or v < 0 or v > 2**40 for v in values):
        raise ValueError('Use nonnegative integer KiB/s limits')
    return {'speed_limits_mode': True, 'download_limit': values[0] * 1024, 'upload_limit': values[1] * 1024}


def schedule(api, config, state, apply, now):
    profile = None
    for item in config.get('window', []):
        if active(item, now):
            profile = item
    if 'playback' in config and Path(config['playback']['flag']).is_file():
        profile = config['playback']
    previous = state.get('active')
    current = api(LIMITS)
    if previous and previous['limits'] != current:
        if current == previous['before'] and previous.get('pending'):
            # Interrupted between journaling and changing the engine.
            previous = None
        else:
            return {'status': 'manual change detected', 'applied': False}
    desired = rates(profile) if profile else (previous['before'] if previous else current)
    result = {'profile': profile.get('name', 'custom') if profile else 'original',
              'limits': desired, 'applied': False}
    if apply:
        original = previous['before'] if previous else current
        if desired != current:
            if api(LIMITS) != current:
                raise ValueError('Limits changed while planning')
            if profile:
                state.set('active', {'before': original, 'limits': desired, 'pending': True})
            api(LIMITS, 'PUT', desired)
            if api(LIMITS) != desired:
                raise ValueError('Engine did not confirm limits')
            result['applied'] = True
        state.set('active', {'before': original, 'limits': desired} if profile else None)
    return result


class Ledger:
    def __init__(self, path, scope, apply):
        self.scope = hashlib.sha256(scope.encode()).hexdigest()
        self.conn = None
        self.read_only = not apply
        if not apply and not path.exists():
            return
        if apply:
            self.conn = sqlite3.connect(path)
            self.conn.execute('CREATE TABLE IF NOT EXISTS records (id TEXT PRIMARY KEY, data TEXT)')
        else:
            self.conn = sqlite3.connect(path.resolve().as_uri() + '?mode=ro', uri=True)

    def get(self, key):
        if self.conn is not None:
            row = self.conn.execute('SELECT data FROM records WHERE id=?', (self.scope+key,)).fetchone()
            if row:
                return json.loads(row[0])
        return None

    def set(self, key, value):
        if self.read_only:
            raise ValueError('Read-only job')
        with self.conn:
            self.conn.execute('INSERT OR REPLACE INTO records VALUES (?,?)', (self.scope+key, json.dumps(value)))

    def close(self):
        if self.conn:
            self.conn.close()


def watch(api, args, state):
    if args.marker is not None and not args.marker.is_file():
        return {'status': 'waiting for the volume marker', 'applied': 0}
    totals = Counter()
    for file in sorted(args.folder.glob('*.torrent')):
        if file.is_symlink() or not file.is_file():
            continue
        before = file.stat()
        if before.st_size > 16 * 1024**2 or before.st_size == 0:
            totals['invalid_size'] += 1
            continue
        if time.time() - before.st_mtime < args.stable:
            totals['settling'] += 1
            continue
        with file.open('rb') as stream:
            data = stream.read(16 * 1024**2 + 1)
        after = file.stat()
        if (before.st_ino, before.st_size, before.st_mtime_ns) != (after.st_ino, len(data), after.st_mtime_ns):
            totals['changed'] += 1
            continue
        key = hashlib.sha256(data).hexdigest()
        old = state.get(key)
        if old and not (old == 'review' and args.retry):
            totals[old] += 1
            continue
        if not args.apply:
            totals['would_add'] += 1
            continue
        if args.marker is not None and not args.marker.is_file():
            totals['missing_volume'] += 1
            break
        try:
            api(V1 + '/torrents', 'POST', {'save_path': args.destination, 'category': args.category,
                'start': args.start, 'torrent_b64': base64.b64encode(data).decode()})
            state.set(key, 'already_added')
            totals['added'] += 1
        except error.HTTPError as exc:
            if exc.code not in (400, 409, 413, 422):
                raise
            state.set(key, 'review')
            totals['review'] += 1
    return dict(totals)


def feed_items(raw):
    from defusedxml import ElementTree
    root = ElementTree.fromstring(raw, forbid_dtd=True)
    for item in root.iter():
        if item.tag.split('}')[-1] not in ('entry', 'item'):
            continue
        title, magnet = '', ''
        for part in item:
            tag = part.tag.split('}')[-1]
            if tag == 'title':
                title = (part.text or '').strip()
            elif tag in ('link', 'enclosure', 'magnetURI'):
                value = (part.get('href') or part.get('url') or part.text or '').strip()
                if value.startswith('magnet:?') and len(value) <= 8192:
                    magnet = value
        if title and magnet:
            yield title, magnet


def feed(api, args, state):
    address = args.address_file.read_text().strip()
    valid_endpoint(address)
    # Never send the daemon's Authorization header to a feed.
    with request.build_opener(request.ProxyHandler({}), NoRedirect()).open(address, timeout=20) as response:
        raw = response.read(4 * 1024**2 + 1)
    if len(raw) > 4 * 1024**2:
        raise ValueError('Feed exceeds 4 MiB')
    results = Counter()
    seen = set()
    for title, link in feed_items(raw):
        xt = parse.parse_qs(parse.urlsplit(link).query).get('xt', [])
        key = hashlib.sha256(str(sorted(xt) or [link]).encode()).hexdigest()
        if key in seen or state.get(key):
            results['duplicate'] += 1
            continue
        seen.add(key)
        sample = {'title': title, 'link': link, 'dry_run': True}
        if not api(V1 + '/rss-rules/test', 'POST', sample)['matches']:
            results['no_match'] += 1
        elif args.apply:
            response = api(V1 + '/rss-rules/apply', 'POST', {**sample, 'dry_run': False})
            if response.get('applied_total', 0) > 0:
                state.set(key, 'added')
                results['added'] += 1
            if response.get('errors_total', 0) or not response.get('applied_total', 0):
                results['review'] += 1
        else:
            results['would_apply'] += 1
    return {'fetched': int(time.time()), **results}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--url', default='http://127.0.0.1:8080')
    parser.add_argument('--token-file', type=Path, required=True, help='Single API token')
    commands = parser.add_subparsers(dest='cmd', required=True)
    commands.add_parser('doctor')
    c = commands.add_parser('commitments')
    c.add_argument('config', type=Path)
    c.add_argument('hash')
    c.add_argument('action', choices=['stop', 'remove', 'compare'])
    r = commands.add_parser('replay')
    r.add_argument('kind')
    r.add_argument('--days', type=int, default=7)
    r.add_argument('--rules', type=Path, help='TOML proposals for this event kind')
    s = commands.add_parser('seeds')
    s.add_argument('--ratio', type=float, default=1)
    s.add_argument('--limit', type=int, default=20)
    for name in ('watch', 'feed', 'schedule'):
        p = commands.add_parser(name)
        p.add_argument('--ledger', required=True, type=Path)
        p.add_argument('--apply', action='store_true')
        if name == 'watch':
            p.add_argument('folder', type=Path)
            p.add_argument('--stable', type=int, default=30)
            p.add_argument('--destination', required=True)
            p.add_argument('--category')
            p.add_argument('--marker', type=Path)
            p.add_argument('--retry', action='store_true')
            p.add_argument('--start', action='store_true')
        elif name == 'schedule':
            p.add_argument('config', type=Path)
        else:
            p.add_argument('address_file', type=Path)
    args = parser.parse_args()
    api = API(args.url, args.token_file.read_text().strip())
    if args.cmd == 'doctor':
        result = doctor(api)
    elif args.cmd == 'commitments':
        result = commitments(api, tomllib.loads(args.config.read_text()), args.hash, args.action, int(time.time()))
    elif args.cmd == 'seeds':
        result = priorities(api, args.ratio, args.limit)
    elif args.cmd == 'replay':
        rules = tomllib.loads(args.rules.read_text())['rule'] if args.rules else None
        result = replay(api, args.kind, args.days, rules)
    else:
        state = Ledger(args.ledger, api.url + '/' + args.cmd, args.apply)
        try:
            if args.cmd == 'schedule':
                result = schedule(api, tomllib.loads(args.config.read_text()), state, args.apply, datetime.now())
            elif args.cmd == 'watch':
                result = watch(api, args, state)
            else:
                result = feed(api, args, state)
        finally:
            state.close()
    print(json.dumps(result, indent=2))
    if args.cmd == 'commitments' and result['status'] != 'clear':
        raise SystemExit(2)
    if args.cmd == 'doctor' and any(step['result'] != 'ok' for step in result.values()):
        raise SystemExit(2)


if __name__ == '__main__':
    try:
        main()
    except error.HTTPError as e:
        sys.exit(f'HTTP {e.code}. Check connection, permissions and server version.')
    except (OSError, ValueError, KeyError, sqlite3.Error) as e:
        sys.exit(f'Job stopped ({type(e).__name__}). Check server, input and local permissions.')
