#!/usr/bin/env python3
"""Back up configured TorrentNG state and restore only into a new staging directory."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import sqlite3
import stat
import tempfile
import tomllib
import zipfile

FORMAT = 1
SESSION_FILES = ('peer_id_suffix', 'auth-settings.json', 'bootstrap-password')
EXTRA_FILES = {'config.toml', 'state.db', 'api_tokens_file', *SESSION_FILES}


def resolve(config):
    config = config.absolute()
    data = tomllib.loads(config.read_text('utf8'))
    default = Path(os.environ['HOME']) / '.local/share/torrentngd' if 'HOME' in os.environ else Path('/var/lib/torrentngd')
    session = Path(data.get('daemon', {}).get('session_dir', default)).absolute()
    database = session / (data.get('db', {}).get('path') or 'state.db')
    tokens = data.get('auth', {}).get('api_tokens_file')
    return session, database, config.parent / tokens if tokens else None


def regular(path):
    return stat.S_ISREG(path.lstat().st_mode)


def inventory(config):
    session, database, tokens = resolve(config)
    if not regular(database) or not regular(config):
        raise ValueError('Expected a regular database and configuration file')
    files = {'config.toml': config}
    if tokens:
        files['api_tokens_file'] = tokens
    for name in SESSION_FILES:
        path = session / name
        if path.exists():
            files[name] = path
    for folder in ('torrents', 'fastresume'):
        directory = session / folder
        if directory.is_symlink():
            raise ValueError('Refusing to follow a linked state directory')
        if directory.is_dir():
            for item in directory.iterdir():
                if item.name == "quarantine" and not item.is_symlink() and item.is_dir():
                    continue
                if item.is_symlink() or not regular(item):
                    raise ValueError('Unexpected item in ' + folder)
                files[folder + '/' + item.name] = item
    result = {}
    for name, path in files.items():
        if not regular(path):
            raise ValueError('Not a regular state file')
        s = path.stat()
        result[name] = (path, s.st_size, s.st_mtime_ns, s.st_ino)
    return session, database, result


def db_check(path):
    with context_db(path) as conn:
        if conn.execute('PRAGMA quick_check').fetchall() != [('ok',)]:
            raise ValueError('Session database failed quick_check')
        return conn.execute('SELECT count(*) FROM torrents').fetchone()[0]


def context_db(path):
    from contextlib import closing
    return closing(sqlite3.connect(path.absolute().as_uri() + '?mode=ro', uri=True, timeout=5))


def digest(path):
    with path.open('rb') as f:
        return hashlib.file_digest(f, 'sha256').hexdigest()


def create(config, output, recipient):
    if output.exists():
        raise ValueError('Choose a new archive name')
    session, db, items = inventory(config)
    if output.resolve().is_relative_to(session.resolve()):
        raise ValueError('Store the archive outside the session directory')
    with tempfile.TemporaryDirectory(dir=output.parent) as temp:
        root = Path(temp)
        database = root / 'state.db'
        with context_db(db) as source:
            version = source.execute('PRAGMA data_version').fetchone()
            dest = sqlite3.connect(database)
            try:
                source.backup(dest)
            finally:
                dest.close()
            count = db_check(database)
            manifest = {'format': FORMAT, 'torrents': count, 'files': {}}
            archive = root / 'state.zip'
            with zipfile.ZipFile(archive, 'x', zipfile.ZIP_DEFLATED) as z:
                for name, (p, *_) in [*items.items(), ('state.db', (database,))]:
                    manifest['files'][name] = digest(p)
                    z.write(p, name)
                z.writestr('manifest.json', json.dumps(manifest))
            if source.execute('PRAGMA data_version').fetchone() != version or inventory(config)[2] != items:
                raise ValueError('Session changed. Stop the daemon and retry.')
        encrypted = root / 'state.age'
        import pyrage
        pyrage.encrypt_file(str(archive), str(encrypted), [pyrage.x25519.Recipient.from_str(recipient)])
        encrypted.chmod(0o600)
        # Same filesystem, exclusive publish. A concurrent backup cannot be overwritten.
        os.link(encrypted, output)
        return {'format': FORMAT, 'torrents': count, 'files': len(manifest['files']),
                'sha256': digest(output)}


def allowed(name):
    if name in EXTRA_FILES:
        return True
    parts = name.split('/')
    return (len(parts) == 2 and parts[0] in ('torrents', 'fastresume') and
            parts[1] not in ('', '.', '..') and not set('\\:\0').intersection(name)
            and not Path(name).is_absolute() and not Path(name).is_reserved())


def unpack(archive, root):
    with zipfile.ZipFile(archive) as z:
        names = z.namelist()
        if len(names) != len(set(names)) or z.getinfo('manifest.json').file_size > 64 * 1024 * 1024:
            raise ValueError('Archive manifest invalid')
        manifest = json.loads(z.read('manifest.json'))
        if manifest['format'] != FORMAT or set(names) != set(manifest['files']) | {'manifest.json'}:
            raise ValueError('Unexpected archive version or contents')
        if not {'config.toml', 'state.db'}.issubset(manifest['files']):
            raise ValueError('Required state missing')
        needed = sum(entry.file_size for entry in z.infolist())
        if needed > shutil.disk_usage(root).free:
            raise ValueError('Not enough space for restored state')
        for name, sha in manifest['files'].items():
            if not allowed(name):
                raise ValueError('Invalid state file name')
            path = root / name
            path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
            with z.open(name) as src, path.open('xb') as dst:
                shutil.copyfileobj(src, dst)
            path.chmod(0o600)
            if digest(path) != sha:
                raise ValueError('Restored file checksum mismatch')
        if db_check(root / 'state.db') != manifest['torrents']:
            raise ValueError('Restored torrent count mismatch')
        # Never leave a runnable production configuration in staging.
        (root / 'config.toml').rename(root / 'original-config.toml.txt')
        return {'format': FORMAT, 'torrents': manifest['torrents'], 'files': len(manifest['files'])}


def restore(archive, target, identity):
    import pyrage
    keys = [pyrage.x25519.Identity.from_str(line.strip()) for line in identity.read_text().splitlines()
            if line.strip() and not line.lstrip().startswith('#')]
    if not keys:
        raise ValueError('An age identity is required')
    if target is not None and (target.exists() or target.is_symlink()):
        raise ValueError('Restore requires a new staging directory')
    with tempfile.TemporaryDirectory(dir=target.parent if target else None) as temp:
        root = Path(temp)
        plain = root / 'state.zip'
        pyrage.decrypt_file(str(archive), str(plain), keys)
        staging = root / 'staging'
        staging.mkdir(mode=0o700)
        report = unpack(plain, staging)
        if target is not None:
            staging.rename(target)
        return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest='action', required=True)
    keygen = sub.add_parser('keygen')
    keygen.add_argument('identity', type=Path)
    for command in ('inspect', 'backup', 'verify', 'restore'):
        p = sub.add_parser(command)
        if command in ('inspect', 'backup'):
            p.add_argument('config', type=Path)
        if command != 'inspect':
            p.add_argument('archive', type=Path)
        if command == 'backup':
            p.add_argument('--recipient', required=True, help='Your public age1… recipient')
        if command in ('restore', 'verify'):
            p.add_argument('--identity', required=True, type=Path)
        if command == 'restore':
            p.add_argument('target', type=Path)
    args = parser.parse_args()
    if args.action == 'keygen':
        import pyrage
        key = pyrage.x25519.Identity.generate()
        with args.identity.open('x', opener=lambda path, flags: os.open(path,flags,0o600)) as f:
            f.write(str(key) + '\n')
        result = {'recipient': str(key.to_public())}
    elif args.action == 'inspect':
        session, db, items = inventory(args.config)
        result = {'session': str(session), 'database': str(db), 'torrents': db_check(db),
                  'files': len(items) + 1, 'includes_external_token_file': 'api_tokens_file' in items}
    elif args.action == 'backup':
        result = create(args.config, args.archive, args.recipient)
    else:
        result = restore(args.archive, getattr(args, 'target', None), args.identity)
    print(json.dumps(result, indent=2))


if __name__ == '__main__':
    main()
