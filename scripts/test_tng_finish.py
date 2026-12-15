import os
from pathlib import Path
import tempfile
import unittest

from practice_download import Session, encode, wait_for
from tng_finish import estimate, observe, restore, run
from tng_ops import API, Ledger


class Sample:
    def __init__(self):
        self.changes = []
        self.file = {'file_index': 3, 'priority': 1, 'length': 1000, 'verified_bytes': 0}
        self.state = 'downloading'
        self.now = 0

    def __call__(self, path, method='GET', body=None):
        if method == 'PATCH':
            priority = body['files'][0]['priority']
            self.file['priority'] = priority
            self.changes.append(priority)
        return {'state': self.state, 'info_hash': 'sample', 'added_at': 7, 'files': [self.file]}

    def sleep(self, seconds):
        self.now += seconds
        self.file['verified_bytes'] += 100


class Finish(unittest.TestCase):
    def setUp(self):
        self.root = tempfile.TemporaryDirectory()
        self.addCleanup(self.root.cleanup)
        self.api = Sample()
        self.state = Ledger(Path(self.root.name) / 'state.db', 'one', True)
        self.addCleanup(self.state.close)

    def test_estimate_withholds_stalled_and_unstable_samples(self):
        self.assertIsNone(estimate([(0, 1)], 1000))
        self.assertIsNone(estimate([(0, 0), (5, 25), (10, 25), (15, 75)], 1000))
        self.assertIsNone(estimate([(0, 0), (5, 25), (10, 225), (15, 250)], 1000))
        self.assertEqual(estimate([(0, 0), (5, 50), (10, 150), (15, 250)], 1000), [38, 75])

    def test_preview_expiry_and_completion(self):
        api = self.api
        stream = []
        run(api, self.state, 'sample', 3, 5)
        self.assertEqual(api.changes, [])
        outcome = run(api, self.state, 'sample', 3, 21, True, stream.append, clock=lambda: api.now, sleep=api.sleep)
        self.assertEqual(outcome, {'status': 'expired', 'cleanup': 'restored'})
        self.assertEqual(stream[3]['eta_seconds_range'], [35, 35])
        outcome = run(api, self.state, 'sample', 3, 100, True, stream.append, clock=lambda: api.now, sleep=api.sleep)
        self.assertEqual(outcome, {'status': 'verified', 'cleanup': 'restored'})
        self.assertEqual(api.changes, [2, 1, 2, 1])
        self.assertIsNone(self.state.get('boost'))

    def test_pause_manual_change_and_interruption(self):
        api = self.api
        def pause(seconds):
            api.state = 'paused'
        outcome = run(api, self.state, 'sample', 3, 5, True, lambda x: None, sleep=pause)
        self.assertEqual(outcome, {'status': 'transfer_inactive', 'cleanup': 'restored'})
        api.state = 'downloading'
        def manual(seconds):
            api.file['priority'] = 0
        outcome = run(api, self.state, 'sample', 3, 5, True, lambda x: None, sleep=manual)
        self.assertEqual(outcome['cleanup'], 'preserved_manual_change')
        self.assertEqual(api.file['priority'], 0)
        self.state.set('boost', {'added_at': 7, 'priority': 1, 'length': 1000})
        api.file['priority'] = 2
        self.assertEqual(restore(api, self.state, 'sample', 3), 'restored')
        self.assertEqual(api.file['priority'], 1)

    @unittest.skipUnless(os.environ.get('TORRENTNGD_BIN'), 'Requires a native daemon')
    def test_active_native_torrent(self):
        session = Session(Path(self.root.name) / 'client')
        api = API(f'http://127.0.0.1:{session.api_port}', session.token)
        with session.run(Path(os.environ['TORRENTNGD_BIN']).resolve(strict=True)):
            raw = encode({'info': {'length': 16384, 'name': 'sample.bin', 'piece length': 16384,
                                    'pieces': bytes(20), 'private': 1}})
            key = session.add(raw)
            session.call('/api/v1/torrents/' + key + '/start', 'POST')
            wait_for(lambda: observe(api, key, 0)['state'] == 'downloading', 'download state', 6)
            self.assertEqual(observe(api, key, 0)['priority'], 1)
            samples = []
            result = run(api, self.state, key, 0, 1, True, samples.append)
            self.assertEqual(result, {'status': 'expired', 'cleanup': 'restored'})
            self.assertEqual(samples[0]['status'], 'high')
            self.assertEqual(observe(api, key, 0)['priority'], 1)
