"""Exercise the real CLI and Desktop vault adapters on a disposable test host."""

import argparse
import os
import secrets
import subprocess
import sys
from contextlib import contextmanager
from pathlib import Path

from tng_targets import profile_token, windows_address, windows_credentials

FIXTURE = "fixture-token"


@contextmanager
def windows_entry(url):
    import ctypes
    from ctypes import wintypes as w

    api, record = windows_credentials()
    api.CredWriteW.argtypes = [ctypes.POINTER(record), w.DWORD]
    api.CredWriteW.restype = w.BOOL
    api.CredDeleteW.argtypes = [w.LPCWSTR, w.DWORD, w.DWORD]
    api.CredDeleteW.restype = w.BOOL
    name = windows_address(url)
    data = FIXTURE.encode("utf-16-le")
    blob = ctypes.create_string_buffer(data)
    # CRED_TYPE_GENERIC, CRED_PERSIST_SESSION. Only a unique synthetic test key.
    entry = record(Type=1, TargetName=name, UserName="fixture", Persist=1,
                   CredentialBlobSize=len(data), CredentialBlob=ctypes.addressof(blob))
    if not api.CredWriteW(ctypes.byref(entry), 0):
        raise RuntimeError("Could not create the temporary Generic Credential")
    try:
        yield
    finally:
        if not api.CredDeleteW(name, 1, 0):
            raise RuntimeError("Could not remove the temporary Generic Credential")


@contextmanager
def mac_entry(url):
    # A random .invalid account and a public fixture password only. Never
    # update an existing record or change the user's keychain search list.
    tool = "/usr/bin/security"
    attrs = ["-s", "TorrentNG", "-a", url]
    subprocess.run([tool, "add-generic-password", *attrs, "-w", FIXTURE], check=True, timeout=30)
    try:
        yield
    finally:
        subprocess.run([tool, "delete-generic-password", *attrs], check=True, timeout=30,
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


@contextmanager
def linux_entry(url):
    tool = "/usr/bin/secret-tool"
    attrs = ["application", "TorrentNG", "server", url]
    subprocess.run([tool, "store", "--label=TorrentNG fixture", *attrs],
                   input=FIXTURE, text=True, timeout=30, check=True)
    try:
        yield
    finally:
        subprocess.run([tool, "clear", *attrs], check=True, timeout=30)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--test-binary", type=Path)
    args = parser.parse_args()
    url = f"https://fixture.invalid/{secrets.token_hex(16)}/Team"
    env = dict(os.environ, TORRENTNG_VAULT_FIXTURE=url)
    if sys.platform == "win32":
        provision = windows_entry
    elif sys.platform == "darwin":
        provision = mac_entry
    elif sys.platform.startswith("linux"):
        provision = linux_entry
    else:
        raise SystemExit("Use a disposable Linux, macOS or Windows test account.")
    with provision(url):
        def token(address):
            return profile_token(Path("."), {"url": address, "vault": True})

        if token(url) != FIXTURE:
            raise RuntimeError("The CLI did not resolve the test entry")
        try:
            token(url.lower())
        except ValueError:
            pass
        else:
            raise RuntimeError("A different server path resolved the same credential")
        cmd = [str(args.test_binary.resolve())] if args.test_binary else [
            "cargo", "test", "--locked", "--lib", "--manifest-path",
            "crates/torrentng-desktop/Cargo.toml", "--"
        ]
        result = subprocess.run(
            [*cmd, "--ignored", "--exact", "profiles::tests::platform_vault_fixture"],
            env=env, check=True, text=True, stdout=subprocess.PIPE, timeout=900
        )
        if "1 passed" not in result.stdout:
            raise RuntimeError("Desktop did not run the credential fixture")
    print("Credential lookup and endpoint separation passed in the CLI and Desktop.")


if __name__ == "__main__":
    main()
