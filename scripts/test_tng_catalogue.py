"""Exercise real paused rows, qBittorrent listing, sync and a restarted native daemon."""
from collections import Counter
import os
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

            with client.run(binary):
                for i in range(count):
                    add(i)
                    if i + 1 in (199, 200, 201, 5001, 10000) and i + 1 != count:
                        reconcile()
                cursor = reconcile()
                extra = add(count)
                wait_for(lambda: api('/api/v1/torrents?limit=1')['total'] == count + 1, 'one addition')
                delta = api('/api/v2/sync/maindata?rid=' + str(cursor))
                self.assertFalse(delta.get('full_update'))
                self.assertEqual(set(delta['torrents']), {extra})
            with client.run(binary):
                reconcile()


if __name__ == '__main__':
    unittest.main()
