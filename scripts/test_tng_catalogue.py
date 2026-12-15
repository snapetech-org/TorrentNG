"""Exercise real paused rows, qBittorrent listing, sync and a restarted native daemon."""
from collections import Counter
import json
import os
import time
from urllib.request import Request
from pathlib import Path
import tempfile
import unittest

from practice_download import Session, encode, wait_for


@unittest.skipUnless(os.environ.get('TORRENTNGD_BIN'), 'requires TORRENTNGD_BIN')
class Catalogue(unittest.TestCase):
    def test_no_silent_list_or_sync_truncation(self):
        count = int(os.environ.get('TNG_CATALOGUE_ROWS', '201'))
        self.assertTrue(201 <= count <= 50000)
        binary = Path(os.environ['TORRENTNGD_BIN']).resolve(strict=True)
        with tempfile.TemporaryDirectory() as tmp:
            client = Session(Path(tmp))
            with client.config.open('a') as config:
                config.write('\n[memory]\nmetadata_cap_mb=32\n')
            api = client.call
            expected = set()

            def measure(proc, phase):
                if count < 5001:
                    return
                status = Path(f'/proc/{proc.pid}/status')
                peak = next((r for r in status.read_text().splitlines()
                             if r.startswith('VmHWM:')), '') if status.is_file() else ''
                print(f'{phase}: {len(expected)} rows, {time.monotonic() - start:.1f}s, {peak}', flush=True)

            start = time.monotonic()

            def add(index):
                raw = encode({'info': {'length': 16384, 'name': f'row-{index:05}.bin',
                                       'piece length': 16384, 'pieces': bytes(20), 'private': 1}})
                key = client.add(raw)
                self.assertNotIn(key, expected)
                expected.add(key)
                return key

            def reconcile():
                wait_for(lambda: api('/api/v1/torrents?limit=1')['total'] == len(expected),
                         'snapshot refresh')
                for suffix in ('', '?limit=0'):
                    rows = api('/api/v2/torrents/info' + suffix)
                    self.assertEqual(Counter(row['hash'] for row in rows), Counter(expected))
                    del rows
                if len(expected) == 201:
                    # The first page uses live projections. The unbounded
                    # list above switches to streaming at the same size.
                    first = api('/api/v2/torrents/info?sort=name&limit=200')
                    last = api('/api/v2/torrents/info?sort=name&offset=200&limit=200')
                    self.assertEqual((len(first), len(last)), (200, 1))
                    self.assertEqual(Counter(row['hash'] for row in first + last), Counter(expected))
                full = api('/api/v2/sync/maindata?rid=0')
                self.assertTrue(full['full_update'])
                self.assertEqual(set(full['torrents']), expected)
                cursor = full['rid']
                del full
                delta = api('/api/v2/sync/maindata?rid=' + str(cursor))
                self.assertFalse(delta.get('full_update'))
                self.assertFalse(delta.get('torrents'))
                self.assertFalse(delta.get('torrents_removed'))
                return delta['rid']

            with client.run(binary) as daemon:
                for i in range(count):
                    add(i)
                    if i + 1 in (199, 200, 201, 5001, 10000) and i + 1 != count:
                        reconcile()
                        measure(daemon, "checkpoint")
                cursor = reconcile()
                measure(daemon, "full and empty sync")
                # Hold the body open while mutating the catalogue. For a big
                # library the server must handle backpressure and keep the
                # original snapshot stable until the slow reader finishes.
                req = Request(f'http://127.0.0.1:{client.api_port}/api/v2/torrents/info',
                              headers={'Authorization': 'Bearer ' + client.token})
                with client.http.open(req, timeout=30) as slow:
                    prefix = slow.read(1)
                    extra = add(count)
                    original = json.loads(prefix + slow.read())
                    self.assertEqual(Counter(row['hash'] for row in original), Counter(expected - {extra}))
                    del original
                wait_for(lambda: api('/api/v1/torrents?limit=1')['total'] == count + 1, 'one addition')
                delta = api('/api/v2/sync/maindata?rid=' + str(cursor))
                self.assertFalse(delta.get('full_update'))
                self.assertEqual(set(delta['torrents']), {extra})
                removed = next(key for key in expected if key != extra)
                api('/api/v1/torrents/' + removed + '?delete_files=false', 'DELETE')
                expected.remove(removed)
                wait_for(lambda: api('/api/v1/torrents?limit=1')['total'] == count, 'one removal')
                delta = api('/api/v2/sync/maindata?rid=' + str(delta['rid']))
                self.assertFalse(delta.get('full_update'))
                self.assertFalse(delta.get('torrents'))
                self.assertEqual(delta['torrents_removed'], [removed])
                measure(daemon, "slow reader and removal")
            with client.run(binary) as daemon:
                reconcile()
                measure(daemon, "restart")


if __name__ == '__main__':
    unittest.main()
