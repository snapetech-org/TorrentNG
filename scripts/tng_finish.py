"""Temporarily prioritize a wanted file in one TorrentNG download."""
import argparse
import itertools
import json
import math
import re
import signal
import sqlite3
import sys
import time
from pathlib import Path
from urllib import error

from tng_ops import V1, Ledger, connect, connection_args


def estimate(samples, length):
    """Use only recent consecutive increases in verified file bytes."""
    if len(samples) < 4:
        return None
    rates = []
    for (t0, b0), (t1, b1) in itertools.pairwise(samples):
        if b0 is None or b1 is None or b1 <= b0 or not 2 <= t1 - t0 <= 30:
            return None
        rates.append((b1 - b0) / (t1 - t0))
    left = length - samples[-1][1]
    if left <= 0 or max(rates) > 6 * min(rates):
        return None
    return [math.ceil(left / max(rates)), math.ceil(left / min(rates))]


def observe(api, key, index):
    data = api(V1 + '/torrents/' + key)
    if data['info_hash'] != key:
        raise ValueError('Unexpected identity')
    file = next((f for f in data['files'] if f['file_index'] == index and not f.get('padding')), None)
    if not file:
        raise ValueError('File unavailable')
    return {'added_at': data['added_at'], 'length': file['length'], 'priority': file['priority'],
            'sources': max(data.get('num_peers', 0), data.get('num_seeds', 0)),
            'verified': file.get('verified_bytes'), 'state': data['state']}


def change(api, key, index, priority):
    api(V1 + '/torrents/' + key + '/files', 'PATCH', {'files': [{'index': index, 'priority': priority}]})


def restore(api, ledger, key, index):
    record = ledger.get('boost')
    if not record:
        return 'no_pending_restore'
    current = observe(api, key, index)
    if current['added_at'] != record['added_at'] or current['length'] != record['length']:
        status = 'entry_replaced'
    elif current['priority'] != 2:
        status = 'preserved_manual_change'
    else:
        change(api, key, index, record['priority'])
        if observe(api, key, index)['priority'] != record['priority']:
            raise ValueError('Could not confirm restoration')
        status = 'restored'
    ledger.set('boost', None)
    return status


def run(api, ledger, key, index, seconds, apply=False, emit=print, interrupted=lambda: False,
        clock=time.monotonic, sleep=time.sleep):
    item = observe(api, key, index)
    if ledger.get('boost'):
        return {'status': 'restore_pending'}
    if item['priority'] != 1 or item['state'] != 'downloading' or item['verified'] is None:
        return {'status': 'needs_an_active_normal_priority_file_with_known_progress'}
    if item['verified'] >= item['length']:
        return {'status': 'already_verified'}
    if not apply:
        return {'status': 'would_prioritize', 'seconds': seconds, 'file_index': index, **item}
    # Reserve before changing the server. Preserve a recovery record if the
    # process dies or the connection is lost during the request.
    ledger.conn.execute('BEGIN IMMEDIATE')
    if ledger.get('boost'):
        ledger.conn.rollback()
        return {'status': 'restore_pending'}
    ledger.set('boost', {k: item[k] for k in ('added_at', 'length', 'priority')})
    samples = []
    try:
        change(api, key, index, 2)
        deadline = clock() + seconds
        reason = 'expired'
        while clock() < deadline:
            if interrupted():
                reason = 'cancelled'
                break
            current = observe(api, key, index)
            if current['added_at'] != item['added_at'] or current['length'] != item['length']:
                reason = 'entry_replaced'
                break
            if current['priority'] != 2:
                reason = 'priority_changed'
                break
            if current['verified'] is not None and current['verified'] >= item['length']:
                reason = 'verified'
                break
            if current['state'] != 'downloading':
                reason = 'transfer_inactive'
                break
            samples = (samples + [(clock(), current['verified'])])[-7:]
            emit({'status': 'high', 'seconds_remaining': max(0, math.ceil(deadline - clock())),
                  'verified_bytes': current['verified'], 'eta_seconds_range': estimate(samples, item['length'])})
            sleep(max(0, min(5, deadline - clock())))
    finally:
        cleanup = restore(api, ledger, key, index)
    return {'status': reason, 'cleanup': cleanup}


def managed(api, ledger, key, index, seconds, apply=False, watch=False, emit=print):
    preview = run(api, ledger, key, index, seconds)
    if not apply or preview['status'] != 'would_prioritize':
        return preview
    receipt = api(V1 + '/torrents/' + key + '/boost', 'POST', {'index': index, 'seconds': seconds})
    if receipt.get('managed_by') != 'daemon':
        raise ValueError('Server did not confirm a timer')
    outcome = {'status': 'prioritized', **receipt}
    if not watch:
        return outcome
    emit(outcome)
    deadline = time.monotonic() + seconds
    samples = []
    while time.monotonic() < deadline:
        current = observe(api, key, index)
        if (current['added_at'] != preview['added_at'] or current['priority'] != 2
                or current['state'] != 'downloading' or current['verified'] == current['length']):
            break
        samples = (samples + [(time.monotonic(), current['verified'])])[-7:] if current['sources'] else []
        emit({'status': 'watching', 'verified_bytes': current['verified'], 'sources': current['sources'],
              'eta_seconds_range': estimate(samples, current['length'])})
        time.sleep(max(0, min(5, deadline - time.monotonic())))
    return {'status': 'watch_ended', 'managed_by': 'daemon'}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('hash', help='Native info hash')
    parser.add_argument('index', type=int, help='Original file index from the native files API')
    connection_args(parser)
    parser.add_argument('--ledger', required=True, type=Path)
    parser.add_argument('--minutes', type=int, default=30)
    parser.add_argument('--watch', action='store_true', help='Monitor verified progress after setting a timer')
    parser.add_argument('--foreground', action='store_true', help='Legacy client-managed timer for old daemons')
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument('--apply', action='store_true')
    mode.add_argument('--restore', action='store_true', help='Undo an interrupted run using its ledger')
    args = parser.parse_args()
    key = args.hash.lower()
    if args.watch and (args.foreground or not args.apply):
        parser.error('--watch requires --apply with a daemon-managed timer')
    if not re.fullmatch(r'[a-f0-9]{40}(?:[a-f0-9]{24})?', key) or args.index < 0 or not 1 <= args.minutes <= 1440:
        parser.error('Use a 40 or 64 digit hash, nonnegative index and 1 to 1440 minutes')
    api = connect(args)
    ledger = Ledger(args.ledger, f'{api.scope}/finish/{key}/{args.index}', args.apply or args.restore)
    def emit(row):
        print(json.dumps(row), flush=True)
    cancelled = False
    def cancel(*_):
        nonlocal cancelled
        cancelled = True
    try:
        if args.restore:
            emit({'cleanup': restore(api, ledger, key, args.index)})
        else:
            if args.foreground:
                signal.signal(signal.SIGINT, cancel)
                signal.signal(signal.SIGTERM, cancel)
                outcome = run(api, ledger, key, args.index, args.minutes * 60, args.apply, emit, lambda: cancelled)
            else:
                outcome = managed(api, ledger, key, args.index, args.minutes * 60, args.apply, args.watch, emit)
            emit(outcome)
            if outcome['status'] in ('restore_pending', 'needs_an_active_normal_priority_file_with_known_progress'):
                return 2
    finally:
        ledger.close()
    return 0


if __name__ == '__main__':
    try:
        sys.exit(main())
    except (error.HTTPError, OSError, ValueError, KeyError, TypeError, sqlite3.Error):
        sys.exit('Could not confirm file priority. Check the same server. Use --restore only for a legacy foreground job.')
