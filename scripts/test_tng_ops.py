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
    def test_no_private_fields_in_support_report(self):
        report = json.dumps(ops.doctor(Fake()))
        for text in ('sensitive', 'secret', 'private'):
            self.assertNotIn(text, report)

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
