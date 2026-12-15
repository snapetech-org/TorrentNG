#!/usr/bin/env python3
"""Install or roll back a portable Linux bundle in the current user's home."""
import argparse
import fcntl
import hashlib
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

ROOT = Path.home() / '.local/share/torrentng-desktop-releases'
LAUNCHER = Path.home() / '.local/bin/torrentng-desktop'
FILES = ('torrentng-desktop', 'torrentngd', 'README.txt', 'manage.py',
         'torrentng-desktop.desktop', 'torrentng-desktop.svg',
         *(f'tools/{name}.py' for name in ('practice_download', 'tng_state', 'tng_ops', 'tng_targets',
                                          'tng_library', 'tng_publish', 'tng_finish', 'tng_remote')))
LINK = ROOT / 'current/torrentng-desktop'


def check(condition, message):
    if not condition:
        raise SystemExit(message)


def fingerprint(directory):
    digest = hashlib.sha256()
    check(directory.is_dir() and not directory.is_symlink() and not (directory / 'tools').is_symlink(),
          'Choose an unpacked bundle with a real tools folder.')
    for name in FILES:
        path = directory / name
        check(path.is_file() and not path.is_symlink(), f'Invalid or missing file: {name}')
        digest.update(name.encode() + b'\0')
        with path.open('rb') as f:
            for chunk in iter(lambda: f.read(1024 * 1024), b''):
                digest.update(chunk)
    return digest.hexdigest()


def version(which):
    path = ROOT / which
    if not path.is_symlink():
        check(not path.exists(), f'Refusing to replace {path}')
        return None
    ident = os.readlink(path)
    check(re.fullmatch('[a-f0-9]{64}', ident) and fingerprint(ROOT / ident) == ident,
          'Installation has been modified. Check its files manually.')
    return ident


def link(target, path):
    with tempfile.TemporaryDirectory(dir=path.parent) as tmp:
        pending = Path(tmp) / 'new'
        pending.symlink_to(target)
        os.replace(pending, path)


def menu_content():
    # Desktop Entry strings and quoted Exec arguments have separate escaping.
    # No shell, PATH lookup, or expansion of a file name into a command string.
    launcher = str(LAUNCHER)
    if not launcher.isprintable():
        raise ValueError("The home directory contains unsupported characters.")
    # Give GIO a fixed executable to check before it expands %% in a path.
    escaped = ''.join('\\' + c if c in '\\"$\x60' else c for c in launcher)
    escaped = escaped.replace('\\', '\\\\').replace('%', '%%')
    icon = str(LINK.with_suffix('.svg')).replace('\\', '\\\\')
    return (
        '[Desktop Entry]\nType=Application\nName=TorrentNG\nGenericName=Torrent Client\n'
        f'Exec=/usr/bin/env -- "{escaped}" %U\nIcon={icon}\n'
        'MimeType=application/x-bittorrent;x-scheme-handler/magnet;\n'
        'Terminal=false\nCategories=Network;FileTransfer;P2P;\n'
        'StartupWMClass=torrentng-desktop\n'
    ).encode('utf-8')


def menu(remove=False):
    data = Path(os.environ.get('XDG_DATA_HOME', ''))
    if not data.is_absolute():
        data = Path.home() / '.local/share'
    folder = data / 'applications'
    entry = folder / 'torrentng-desktop-portable.desktop'
    try:
        contents = menu_content()
        if os.path.lexists(entry):
            if (entry.is_symlink() or not entry.is_file() or entry.stat().st_uid != os.getuid()
                    or entry.stat().st_size != len(contents) or entry.read_bytes() != contents):
                print(f'Left an existing or edited menu entry untouched at {entry}.', file=sys.stderr)
                return
            if remove:
                entry.unlink()
        elif remove:
            return
        else:
            folder.mkdir(parents=True, exist_ok=True)
            with tempfile.NamedTemporaryFile(dir=folder) as temp:
                temp.write(contents)
                temp.flush()
                os.fsync(temp.fileno())
                # Exclusive creation also protects a concurrent install or user edit.
                os.link(temp.name, entry)
        refresh = '/usr/bin/update-desktop-database'
        if os.access(refresh, os.X_OK):
            subprocess.run([refresh, str(folder)], check=True, timeout=15)
    except (OSError, ValueError, subprocess.SubprocessError) as exc:
        print(f'Could not refresh the desktop menu at {entry}: {exc}', file=sys.stderr)


def manage(command, no_menu=False):
    check(not ROOT.is_symlink(), 'Refusing a redirected installation directory.')
    if command == 'install':
        ROOT.mkdir(mode=0o700, parents=True, exist_ok=True)
        LAUNCHER.parent.mkdir(parents=True, exist_ok=True)
    check(ROOT.is_dir() and ROOT.stat().st_uid == os.getuid() and not (ROOT.stat().st_mode & 0o022),
          'No private installation directory found.')
    lock = os.open(ROOT, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        fcntl.flock(lock, fcntl.LOCK_EX)
        current, previous = version('current'), version('previous')
        ours = LAUNCHER.is_symlink() and os.readlink(LAUNCHER) == str(LINK)
        check(ours or not os.path.lexists(LAUNCHER), f'Another application owns {LAUNCHER}.')
        if command == 'uninstall':
            # Remove only known files of unchanged builds. Preserve user additions.
            owned = [p for p in ROOT.iterdir() if re.fullmatch('[a-f0-9]{64}', p.name)]
            for folder in owned:
                check(fingerprint(folder) == folder.name, 'A saved build has changed. Review it manually.')
            menu(remove=True)
            if ours:
                LAUNCHER.unlink()
            for name in ('current', 'previous'):
                if (ROOT / name).is_symlink():
                    (ROOT / name).unlink()
            for folder in owned:
                for name in FILES:
                    (folder / name).unlink()
                for sub in (folder / 'tools', folder):
                    if not any(sub.iterdir()):
                        sub.rmdir()
            print('Removed the portable program. Settings, sessions and downloads are unchanged.')
            return
        if command == 'rollback':
            check(previous and previous != current, 'No previous version is available.')
            target = previous
        else:
            bundle = Path(__file__).resolve().parent
            target = fingerprint(bundle)
            path = ROOT / target
            if os.path.lexists(path):
                check(fingerprint(path) == target, 'This saved build has been modified.')
            else:
                with tempfile.TemporaryDirectory(dir=ROOT) as tmp:
                    stage = Path(tmp) / 'bundle'
                    (stage / 'tools').mkdir(parents=True)
                    for name in FILES:
                        shutil.copyfile(bundle / name, stage / name)
                        (stage / name).chmod(0o700 if name in FILES[:2] else 0o600)
                    check(fingerprint(stage) == target, 'The bundle changed during installation.')
                    stage.rename(path)
        if current and current != target:
            link(current, ROOT / 'previous')
        link(target, ROOT / 'current')
        if not ours:
            LAUNCHER.symlink_to(LINK)
        if command == 'install' and not no_menu:
            menu()
        print(f'Installed {target[:12]}. Launch with {LAUNCHER}.')
    finally:
        os.close(lock)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('command', choices=['install', 'rollback', 'uninstall'])
    parser.add_argument('--no-menu', action='store_true', help='Skip the application menu entry on install.')
    args = parser.parse_args()
    manage(args.command, args.no_menu)
