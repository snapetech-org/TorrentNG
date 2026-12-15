#!/usr/bin/env python3
"""Exercise two disposable TorrentNG sessions with a local tracker and known data.

No installed configuration, public trackers or real downloads are used. Call
with a packaged daemon to test the executable you plan to run. The two peer
listeners use the daemon's normal binding policy and temporary port numbers.
"""
import argparse
import base64
import contextlib
import hashlib
import json
import os
from pathlib import Path
import secrets
import socket
import struct
import subprocess
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, HTTPServer
from urllib import error, parse, request


def encode(item):
    if isinstance(item, bytes):
        return str(len(item)).encode() + b':' + item
    if isinstance(item, str):
        return encode(item.encode())
    if isinstance(item, int):
        return b'i%d' % item + b'e'
    if isinstance(item, list):
        return b'l' + b''.join(map(encode, item)) + b'e'
    return b'd' + b''.join(encode(k) + encode(v) for k, v in sorted(item.items())) + b'e'


def wait_for(condition, description, seconds=30):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        result = condition()
        if result:
            return result
        time.sleep(.2)
    raise RuntimeError('Timed out waiting for ' + description)


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def port():
    with socket.socket() as s:
        s.bind(('127.0.0.1', 0))
        return s.getsockname()[1]


class Tracker(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        if self.path.startswith('/scrape'):
            body = encode({'files': {}})
        else:
            q = parse.parse_qs(parse.urlsplit(self.path).query)
            peer = int(q['port'][0])
            if peer not in self.server.peers:
                self.send_error(404)
                return
            other = next(p for p in self.server.peers if p != peer)
            record = (q.get('event', [''])[0], int(q['left'][0]), int(q['downloaded'][0]))
            self.server.peers[peer].append(record)
            body = encode({'interval': 30, 'complete': 1, 'incomplete': 1,
                           'peers': struct.pack('!IH', 0x7f000001, other)})
        self.send_response(200)
        self.send_header('Content-Length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)


class Session:
    def __init__(self, root):
        self.data = root / 'data'
        self.data.mkdir(parents=True)
        state = root / 'state'
        state.mkdir()
        # Hold the first socket while choosing the second port.
        with socket.socket() as api:
            api.bind(('127.0.0.1', 0))
            self.api_port = api.getsockname()[1]
            self.peer = port()
        self.token = secrets.token_hex(32)
        self.http = request.build_opener(request.ProxyHandler({}))
        self.config = root / 'test.toml'
        self.config.write_text(f'''[daemon]
api_bind="127.0.0.1:{self.api_port}"
session_dir={json.dumps(str(state))}
[storage]
download_dir={json.dumps(str(self.data))}
[db]
path={json.dumps(str(state / "library.db"))}
[network]
listen_port={self.peer}
[dht]
enabled=false
bootstrap_nodes=[]
[tracker]
allow_loopback_egress=true
[auth]
api_tokens=["{self.token}"]
''', encoding='utf8')

    def call(self, path, method='GET', body=None, form=False):
        headers = {'Authorization': 'Bearer ' + self.token}
        data = None
        if form:
            boundary = secrets.token_hex(16)
            data = ''.join(f'--{boundary}\r\nContent-Disposition: form-data; name="{k}"\r\n\r\n{v}\r\n'
                           for k, v in body.items()).encode() + f'--{boundary}--\r\n'.encode()
            headers['Content-Type'] = 'multipart/form-data; boundary=' + boundary
        elif body is not None:
            data = json.dumps(body).encode()
            headers['Content-Type'] = 'application/json'
        req = request.Request(f'http://127.0.0.1:{self.api_port}' + path, data, headers, method=method)
        with self.http.open(req, timeout=10) as response:
            raw = response.read()
            return json.loads(raw) if raw else None

    def add(self, torrent):
        return self.call('/api/v1/torrents', 'POST', {
            'save_path': str(self.data), 'start': False,
            'torrent_b64': base64.b64encode(torrent).decode()})['info_hash']

    @contextlib.contextmanager
    def run(self, daemon):
        proc = subprocess.Popen([str(daemon)], env={**os.environ, 'TORRENTNGD_CONFIG': str(self.config)},
                                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        try:
            def ready():
                require(proc.poll() is None, 'Could not start disposable daemon')
                try:
                    return self.call('/health')
                except error.URLError:
                    return False
            wait_for(ready, 'local daemon')
            yield proc
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=12)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait()


def practice(daemon, root, tracker, magnet, delay, restart_partial=False):
    seed, client = Session(root / 'seed'), Session(root / 'client')
    require(len({seed.peer, seed.api_port, client.peer, client.api_port}) == 4,
            'Port collision. Run again.')
    tracker.peers = {seed.peer: [], client.peer: []}
    url = f'http://127.0.0.1:{tracker.server_port}/announce'
    piece = 16384
    a = secrets.token_bytes(2 * piece)
    b = secrets.token_bytes(piece)
    info = {'name': 'Practice', 'piece length': piece, 'private': 1,
            'files': [{'length': len(a), 'path': ['a.bin']}, {'length': len(b), 'path': ['b.bin']}],
            # nosemgrep: python.lang.security.insecure-hash-algorithms.insecure-hash-algorithm-sha1
            'pieces': b''.join(hashlib.sha1(x, usedforsecurity=False).digest() for x in [a[:piece], a[piece:], b])}
    torrent = encode({'announce': url, 'info': info})
    # nosemgrep: python.lang.security.insecure-hash-algorithms.insecure-hash-algorithm-sha1
    key = hashlib.sha1(encode(info), usedforsecurity=False).hexdigest()
    uri = '/api/v1/torrents/' + key
    source = seed.data / 'Practice'
    source.mkdir()
    (source / 'a.bin').write_bytes(a)
    (source / 'b.bin').write_bytes(b)
    first = client.data / 'Practice/a.bin'
    last = client.data / 'Practice/b.bin'
    with seed.run(daemon):
        require(seed.add(torrent) == key, 'Unexpected seed hash')
        seed.call(uri + '/recheck', 'POST')
        wait_for(lambda: seed.call(uri)['amount_left'] == 0, 'seed verification')
        seed.call(uri + '/start', 'POST')
        wait_for(lambda: seed.call(uri)['state'] == 'seeding', 'seed availability')
        print('1/5  Seed verified. Starting a separate empty library.', flush=True)
        with contextlib.ExitStack() as running:
            running.enter_context(client.run(daemon))
            if magnet:
                link = 'magnet:?xt=urn:btih:' + key + '&tr=' + parse.quote(url, safe='')
                client.call('/api/v1/torrents', 'POST', {
                    'magnet': link, 'start': 'false', 'metadata_only': 'true'}, form=True)
                wait_for(lambda: len(client.call(uri + '/files')) == 2, 'magnet metadata')
            else:
                require(client.add(torrent) == key, 'Unexpected receiver hash')
            require(client.call(uri)['state'] == 'paused' and not first.exists() and not last.exists(),
                    'Payload started before selection')
            client.call(uri + '/files', 'PATCH', {'files': [{'index': 1, 'priority': 0}]})
            client.call(uri + '/start', 'POST')
            wait_for(lambda: first.exists() and first.read_bytes() == a
                     and client.call(uri)['amount_left'] == 0, 'first file')
            time.sleep(delay)
            events = tracker.peers[client.peer]
            require(not last.exists() and not any(x[0] == 'completed' for x in events),
                    'Skipped file transferred or completion announced too early')
            if restart_partial:
                running.close()
                running.enter_context(client.run(daemon))
                wait_for(lambda: client.call(uri)['amount_left'] == 0, 'selected files after restart')
                require([file['priority'] for file in client.call(uri + '/files')] == [1, 0],
                        'Restart changed file priorities')
                require(not last.exists() and not any(x[0] == 'completed' for x in events),
                        'Restart ignored the selection or announced completion')
            print('2/5  First file verified. Skipped file is absent.', flush=True)
            client.call(uri + '/files', 'PATCH', {'files': [{'index': 1, 'priority': 1}]})
            wait_for(lambda: last.exists() and last.read_bytes() == b, 'newly wanted file')
            wait_for(lambda: any(x[0] == 'completed' for x in events), 'completed announce')
            require([x for x in events if x[0] == 'completed'] == [('completed', 0, len(a+b))],
                    'Incorrect completion counters or duplicate event')
            require(any(x[0] == 'started' for x in events), 'Missing started event')
            require(not any(x[0] == 'completed' for x in tracker.peers[seed.peer]),
                    'Existing seed claimed a new completion')
            print('3/5  All bytes verified. Tracker observed one completion with nothing left.', flush=True)
        with client.run(daemon):
            wait_for(lambda: client.call(uri)['amount_left'] == 0, 'resume state')
            require(first.read_bytes() == a and last.read_bytes() == b, 'Restart changed data')
            require(len([x for x in events if x[0] == 'completed']) == 1,
                    'Restart duplicated completion')
            print('4/5  Restart preserved the selected data.', flush=True)
            other = client.add(encode({'announce': url, 'info': dict(info, source='Second')}))
            impact = client.call(uri + '/removal-impact')
            require(other in impact['other_torrents'] and impact['shared_files'] == 2,
                    'Shared owner missing from deletion preview')
            try:
                client.call(uri + '?delete_files=true', 'DELETE')
            except error.HTTPError as exc:
                require(exc.code in [400, 409], 'Unexpected deletion status')
            else:
                raise RuntimeError('Unsafe removal accepted')
            require(first.read_bytes() == a and last.read_bytes() == b, 'Shared data lost')
            print('5/5  Shared deletion blocked. Both files survived.', flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('daemon', type=Path)
    parser.add_argument('--magnet', action='store_true', help='Request metadata before choosing files')
    parser.add_argument('--delay', type=float, default=4, help='Seconds to leave a file skipped')
    parser.add_argument('--restart-partial', action='store_true', help='Restart with the second file skipped')
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix='tng-practice-') as tmp, HTTPServer(('127.0.0.1', 0), Tracker) as tracker:
        threading.Thread(target=tracker.serve_forever, daemon=True).start()
        try:
            practice(args.daemon.resolve(strict=True), Path(tmp).resolve(), tracker, args.magnet, args.delay, args.restart_partial)
        finally:
            tracker.shutdown()


if __name__ == '__main__':
    main()
