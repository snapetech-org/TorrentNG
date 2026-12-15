"""Exercise native first-run controls through AT-SPI in an isolated desktop session."""

import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import pyatspi as atspi


def wait_for(test, name, timeout=45):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        result = test()
        if result:
            return result
        time.sleep(0.3)
    raise RuntimeError("Timed out waiting for " + name)


def children(node):
    for child in node:
        yield child
        yield from children(child)


def exercise(binary):
    for prop in ("IsEnabled", "ScreenReaderEnabled"):
        subprocess.run(
            [
                "gdbus",
                "call",
                "--session",
                "--dest",
                "org.a11y.Bus",
                "--object-path",
                "/org/a11y/bus",
                "--method",
                "org.freedesktop.DBus.Properties.Set",
                "org.a11y.Status",
                prop,
                "<true>",
            ],
            check=True,
        )
    with tempfile.TemporaryDirectory() as home:
        env = {
            **os.environ,
            "HOME": home,
            "XDG_CONFIG_HOME": home,
            "XDG_DATA_HOME": home,
            "XDG_STATE_HOME": home,
            "LANG": "C.UTF-8",
            "LIBGL_ALWAYS_SOFTWARE": "1",
        }
        process = subprocess.Popen([binary], env=env)
        try:

            def app():
                if process.poll() is not None:
                    raise RuntimeError("Desktop exited before inspection")
                return next(
                    (
                        a
                        for a in atspi.Registry.getDesktop(0)
                        if a.name == "torrentng-desktop" and a.childCount
                    ),
                    None,
                )

            tree = wait_for(app, "native accessibility tree")

            def find(role, name):
                return next(
                    (
                        node
                        for node in children(tree)
                        if node.getRoleName() == role and node.name == name
                    ),
                    None,
                )

            wait_for(lambda: find("entry", "Download folder"), "named download folder")
            wait_for(lambda: find("button", "Continue"), "Continue button")
            print("PASS local first-run names", flush=True)
            target = "Another machine — connect to a TorrentNG server"
            wait_for(lambda: find("radio button", target), "remote mode")
            window = subprocess.check_output(
                [
                    "xdotool",
                    "search",
                    "--onlyvisible",
                    "--pid",
                    str(process.pid),
                    "--name",
                    "^TorrentNG$",
                ],
                text=True,
            ).splitlines()[0]
            subprocess.run(["xdotool", "windowfocus", "--sync", window], check=True, timeout=15)

            def press(key):
                subprocess.run(["xdotool", "key", "--clearmodifiers", key], check=True)
                time.sleep(0.25)

            def focus():
                return next(
                    (
                        n.name or n.getRoleName()
                        for n in children(tree)
                        if n.getState().contains(atspi.STATE_FOCUSED)
                    ),
                    None,
                )

            for _ in range(12):
                before = focus()
                if before == target:
                    break
                press("Tab")
                wait_for(lambda prev=before: focus() != prev, "a keyboard focus transition", 12)
            else:
                raise RuntimeError("Remote option unreachable by Tab")
            press("space")
            wait_for(lambda: find("entry", "Server URL"), "server address")
            wait_for(lambda: find("password text", "API token"), "protected token")
            print("PASS keyboard navigation, remote server and password roles", flush=True)
        finally:
            process.terminate()
            try:
                process.wait(10)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()


if __name__ == "__main__":
    exercise(Path(sys.argv[1]).resolve(strict=True))
