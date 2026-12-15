from datetime import datetime
import importlib.util
import json
from pathlib import Path
import tempfile
import types
import unittest

import tng_ops as ops


class Fake:
    def __init__(self):
        self.limits = {'download_limit': 123, 'upload_limit': 456, 'speed_limits_mode': False}
        self.jobs = []

    def __call__(self, path, method='GET', data=None):
        if path == ops.LIMITS:
            if method == 'PUT':
                self.limits = dict(data)
            return self.limits
        if method == 'POST':
            self.jobs.append(data)
        if 'session-events' in path:
            return [{'kind': 'sensitive', 'level': 'secret', 'message': 'private'}]
        return {'total': 2, 'roots': [], 'sensitive': 'secret'}


class Operations(unittest.TestCase):
    def test_desktop_login_stays_on_loopback_and_port_rotation_keeps_history(self):
        with tempfile.TemporaryDirectory() as d:
            config = Path(d) / 'private.toml'
            opts = types.SimpleNamespace(desktop_config=config, url='https://outside.example', token_file=None)
            def connect(bound):
                config.write_text(f'[daemon]\napi_bind="{bound}"\nsession_dir="local"\n[auth]\napi_tokens=["secret"]')
                return ops.connect(opts)
            api = connect('127.0.0.1:9999')
            self.assertEqual(api.url, 'http://127.0.0.1:9999')
            self.assertEqual(api.scope, connect('127.0.0.1:1234').scope)
            for bound in ['0.0.0.0:80', '127.0.0.1:1@external.test', '127.0.0.1:80000', 'localhost:777']:
                with self.assertRaises(ValueError):
                    connect(bound)

    def test_no_private_fields_in_support_report(self):
        report = json.dumps(ops.doctor(Fake()))
        for text in ('sensitive', 'secret', 'private'):
            self.assertNotIn(text, report)

    def test_support_report_excludes_nested_errors_and_malformed_replies(self):
        def reply(path):
            if 'session-events' in path:
                return [{'level': {'detail': 'private'}, 'message': ['secret']}]
            if 'storage' in path:
                return {'roots': [{'error': {'path': '/private'}}]}
            if 'categories' in path:
                return {'private': {'savePath': '/secret'}}
            if path == ops.LIMITS:
                raise OSError('/private/token')
            raise ops.error.HTTPError(path, 403, 'secret', {}, None)
        data = ops.doctor(reply)
        self.assertEqual(data['library']['result'], 'http_403')
        self.assertEqual(data['storage']['result'], 'unavailable')
        self.assertEqual(data['speed_profile_enabled']['result'], 'unavailable')
        self.assertEqual(data['events']['value'], {'other': 1})
        self.assertEqual(data['qbit_categories']['value'], 1)
        for text in ('private', 'secret', 'token', '/api/'):
            self.assertNotIn(text, json.dumps(data))

    def test_commitment_rules_require_fresh_credit_and_all_applicable_checks(self):
        key = 'a' * 40
        row = {'info_hash': key, 'state': 'seeding', 'amount_left': 0, 'ratio': 100,
               'trackers': ['https://private.example/secret'], 'category': 'archive',
               'tags': ['keep'], 'completed_at': 1000}
        calls = []
        def server(path):
            calls.append(path)
            return row
        ratio = {'name': 'ratio', 'tracker': 'private.example', 'minimum_ratio': 1.5, 'minimum_seed_hours': 72,
                 'credit_max_age_hours': 1, 'allow_public_comparison': True}
        grace = {'name': 'grace', 'category': 'archive', 'tag': 'keep', 'grace_hours': 1, 'exempt_tag': 'release'}
        config = {'rule': [ratio, grace]}
        def run(action='remove', now=5000):
            return ops.commitments(server, config, key, action, now)
        result = run()
        self.assertEqual(result['status'], 'review')
        self.assertEqual(result['rules'][0]['unknown'], ['ratio', 'seed_hours'])
        self.assertNotIn('secret', str(result))
        self.assertEqual(run('compare')['status'], 'blocked')
        self.assertEqual(run(now=2000)['rules'][1]['blocked_by'], ['grace_period'])
        credit = {'observed_at': 4500, 'ratio': 1, 'seed_hours': 82}
        config['credit'] = {key: {'ratio': credit}}
        self.assertEqual(run('stop')['rules'][0]['blocked_by'], ['ratio'])
        credit['ratio'] = 2
        self.assertEqual(run()['status'], 'clear')
        self.assertEqual(run(now=9000)['status'], 'review')
        row['tags'].append('release')
        self.assertTrue(run()['rules'][1]['exempt'])
        self.assertEqual(run('compare')['status'], 'blocked')
        ratio['minimim_ratio'] = 1
        self.assertRaises(ValueError, run)
        self.assertEqual(set(calls), {ops.V1 + '/torrents/' + key})
        self.assertRaises(ValueError, ops.commitments, server, config, '../bad', 'remove', 5000)

    def test_replay_preserves_unknowns_and_reports_competing_targets_without_writes(self):
        rows = [{'torrent': 'private', 'kind': 'labels_updated', 'timestamp': int(ops.time.time()),
                 'payload': {'category': 'New', 'total_length': 1024}} for _ in range(2)]
        rows.append(dict(rows[0], payload={}))
        queries = []
        def api(path):
            queries.append(path)
            return rows
        rule = {'name': 'first', 'action': 'set_category', 'category': 'New', 'target_category': 'archive'}
        move = {'name': 'move', 'action': 'set_location', 'target_path': '/private'}
        report = ops.replay(api, 'labels_updated', 7, [rule, dict(rule, name='second', target_category='hold'), move])
        plan = report['simulation']
        self.assertEqual((plan['conflicting_actions'], plan['repeated_intents']), (2, 4))
        self.assertEqual(plan['rules']['first'], {'matched': 2, 'unknown': 1, 'skipped': 0})
        self.assertEqual((plan['known_move_bytes'], plan['moves_without_size']), (2048, 1))
        self.assertNotIn('private', str(report))
        self.assertEqual(len(queries), 1)
        self.assertEqual(report['writes'], 0)
        self.assertRaises(ValueError, ops.simulate, rows, [dict(rule, action='script')])

    def test_ordered_replay_links_kinds_and_stops_cycles_without_disclosing_paths(self):
        now = int(ops.time.time())
        rows = [{'id': 2, 'kind': 'checked', 'timestamp': now, 'torrent': 'private', 'payload': {'total_length': 50}},
                {'id': 1, 'kind': 'added', 'timestamp': now, 'torrent': 'private', 'payload': {'category': 'start'}},
                {'id': 3, 'kind': 'checked', 'timestamp': now, 'torrent': 'elsewhere', 'payload': {}},
                {'id': 4, 'kind': 'unrelated', 'timestamp': now, 'torrent': 'private', 'payload': {}}]
        rules = [{'name': 'label', 'kind': 'added', 'category': 'start', 'action': 'set_category', 'target_category': 'stage'},
                 {'name': 'copy', 'kind': 'checked', 'category': 'stage', 'action': 'set_location', 'target_path': '/private'},
                 {'name': 'cycle', 'save_path': '/private', 'action': 'set_category', 'target_category': 'start'}]
        result = ops.replay(lambda path: rows, 'added,checked', 1, rules)
        ordered = result['simulation']['ordered']
        self.assertEqual(result['matching_events'], 3)
        self.assertEqual(ordered['rules']['copy']['changes'], 1)
        self.assertEqual(ordered['rules']['copy']['unknown'], 1)
        self.assertEqual(ordered['rules']['cycle']['cycles_blocked'], 1)
        self.assertEqual(ordered['destinations'][0]['known_bytes'], 50)
        self.assertTrue(any(e['from_rule'] == 'copy' and e['blocked'] for e in ordered['chains']))
        self.assertEqual(result['writes'], 0)
        self.assertNotIn('private', str(result))
        rows[0]['payload']['category'] = 'changed'
        self.assertEqual(ops.simulate(rows, rules)['ordered']['rules']['copy']['changes'], 0)

    def test_endpoint(self):
        ops.valid_endpoint('http://127.0.0.1:8080')
        ops.valid_endpoint('https://nas.invalid')
        for address in ('file:///etc/', 'http://server.test', 'https://user:token@example.org'):
            self.assertRaises(ValueError, ops.valid_endpoint, address)

    def test_schedule_rollover_restore_and_manual_override(self):
        window = {'start': '21:00', 'end': '03:30', 'days': [1], 'download_kib': 100, 'upload_kib': 0}
        active = datetime(2026, 12, 15, 3, 29)
        inactive = active.replace(minute=30)
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            marker = root / 'playing'
            state = ops.Ledger(root / 'ledger', 'home', True)
            config = {'window': [window], 'playback': dict(window, flag=str(marker), download_kib=17)}
            api = Fake()
            original = api.limits
            ops.schedule(api, config, state, False, active)
            self.assertEqual(api.limits, original)
            ops.schedule(api, config, state, True, active)
            self.assertEqual(api.limits['download_limit'], 102400)
            marker.touch()
            ops.schedule(api, config, state, True, active)
            self.assertEqual(api.limits['download_limit'], 17408)
            marker.unlink()
            ops.schedule(api, config, state, True, inactive)
            self.assertEqual(original, api.limits)
            ops.schedule(api, config, state, True, active)
            api.limits['download_limit'] = 300
            ops.schedule(api, config, state, True, inactive)
            self.assertEqual(api.limits['download_limit'], 300)
            state.close()

    def test_dst_and_marker_precedence(self):
        from datetime import timezone
        rule = dict(days=[7], start='01:30', end='02:30', download_kib=100, upload_kib=5)
        schedule = dict(timezone='America/New_York', window=[rule])
        utc = datetime(2026, 3, 8, 6, 45, tzinfo=timezone.utc)
        self.assertEqual(ops.schedule_view(schedule, utc)[1]['next_window_change'], '2026-03-08T03:00-04:00')
        utc = datetime(2026, 11, 1, 5, 45, tzinfo=timezone.utc)
        self.assertEqual(ops.schedule_view(schedule, utc)[1]['next_window_change'], '2026-11-01T01:00-05:00')
        with tempfile.TemporaryDirectory() as d:
            marker = Path(d) / 'meter'
            marker.touch()
            schedule.update(playback=dict(rule,flag=str(marker)),metered=dict(rule,flag=str(marker)))
            self.assertEqual(ops.schedule_view(schedule,utc)[1]['override'], 'metered')

    def test_lost_reply_requires_explicit_reconciliation_before_retry(self):
        with tempfile.TemporaryDirectory() as d:
            folder = Path(d)
            (folder/'case.torrent').write_bytes(b'case')
            state = ops.Ledger(folder/'history','watch',True)
            other = ops.Ledger(folder/'history','watch',True)
            self.addCleanup(state.close)
            self.addCleanup(other.close)
            args=types.SimpleNamespace(folder=folder, marker=None, destination='/data', category=None,
                                       start=False, stable=0,apply=True,retry=True)
            def timeout(*args):
                raise TimeoutError
            with self.assertRaises(TimeoutError):
                ops.watch(timeout,args,state)
            api = Fake()
            after = ops.watch(api,args,other)
            self.assertEqual(after['unconfirmed'],1)
            key, = after['receipts']
            self.assertFalse(other.reserve(key,True))
            self.assertFalse(api.jobs)
            other.resolve(key,'retry')
            self.assertEqual(ops.watch(api,args,state),{'added':1})
            with self.assertRaises(ValueError):
                other.resolve(key,'retry')

    def test_watch_deduplication_and_volume_gate(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            state = ops.Ledger(root / 'ledger', 'test', True)
            args = types.SimpleNamespace(folder=root, category='TV', marker=root/'volume', destination='/data',
                                         start=False, stable=0, apply=False, retry=False)
            (root / 'example.torrent').write_bytes(b'sample')
            api = Fake()
            self.assertIn('waiting', ops.watch(api, args, state)['status'])
            args.marker.touch()
            self.assertEqual(ops.watch(api, args, state), {'would_add': 1})
            self.assertEqual(len(api.jobs), 0)
            args.apply = True
            self.assertEqual(ops.watch(api, args, state), {'added': 1})
            self.assertFalse(api.jobs[0]['start'])
            self.assertEqual(ops.watch(api, args, state), {'already_added': 1})
            self.assertEqual(len(api.jobs), 1)
            state.close()

    @unittest.skipUnless(importlib.util.find_spec('defusedxml'), 'Requires defusedxml')
    def test_feed(self):
        sample = b'<rss><item><title>Example</title><link>magnet:?xt=abc</link></item></rss>'
        self.assertEqual(list(ops.feed_items(sample)), [('Example', 'magnet:?xt=abc')])
        self.assertEqual(list(ops.feed_items(sample.replace(b'magnet:', b'http:'))), [])


if __name__ == '__main__':
    unittest.main()
