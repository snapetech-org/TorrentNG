"""Exercise private tracker changes in an isolated Xvfb and D-Bus session."""

import argparse
import json
import os
import subprocess
import tempfile
import time
from pathlib import Path

import pyatspi as atspi
from desktop_atspi import children, enable_accessibility, wait_for
from practice_download import Session, encode, require

OLD = "https://tracker.invalid/oldkey/announce"
NEW = "https://tracker.invalid/newkey/announce"


def tool(*args):
    return subprocess.check_output(["xdotool", *args], text=True, timeout=15).strip()


def drive(process, session, hashes):
    def app():
        require(process.poll() is None, "Desktop exited")
        return next(
            (
                a
                for a in atspi.Registry.getDesktop(0)
                if a is not None and a.name == "torrentng-desktop" and a.childCount
            ),
            None,
        )

    tree = wait_for(app, "library")

    def find(role, name):
        return next(
            (n for n in children(tree) if n.getRoleName() == role and n.name == name),
            None,
        )

    wait_for(lambda: find("button", "Private trackers"), "tracker editor")
    window = tool(
        "search", "--onlyvisible", "--pid", str(process.pid), "--name", "^TorrentNG$"
    ).splitlines()[0]
    tool("windowsize", window, "1660", "945")
    tool("windowmove", window, "0", "0")
    tool("windowfocus", "--sync", window)

    def focus():
        require(
            process.poll() is None and tool("getwindowfocus", "-f") == window,
            "Lost desktop focus",
        )

    def click(role, name):
        item = wait_for(lambda: find(role, name), name)
        rect = item.queryComponent().getExtents(atspi.DESKTOP_COORDS)
        require(rect.width > 0 and rect.height > 0, "Invisible control")
        focus()
        tool(
            "mousemove",
            str(rect.x + rect.width // 2),
            str(rect.y + rect.height // 2),
            "click",
            "1",
        )
        time.sleep(1.6)

    time.sleep(5)
    focus()
    tool("key", "--clearmodifiers", "ctrl+a")
    time.sleep(2)
    click("button", "Private trackers")
    for label, value in [
        ("Current announce URL", OLD),
        ("Replacement announce URL", NEW),
    ]:
        click("password text", label)
        focus()
        tool("type", "--clearmodifiers", "--delay", "45", value)
        wait_for(
            lambda label=label, value=value: (
                find("password text", label).queryText().characterCount == len(value)
            ),
            "keyboard input",
        )
        text = find("password text", label).queryText().getText(0, -1)
        require("key" not in text and "tracker" not in text, "Exposed tracker URL")
        print("PASS masked", label, flush=True)
    click("button", "Review changes")
    wait_for(lambda: find("button", "Apply tracker changes"), "tracker preview")
    names = [n.name or "" for n in children(tree)]
    require(
        all(any(h in n for n in names) for h in hashes), "Incorrect preview selection"
    )
    require(
        not any("oldkey" in n or "newkey" in n for n in names),
        "Exposed tracker in preview",
    )
    click("button", "Apply tracker changes")
    wait_for(lambda: find("button", "Close"), "report")
    # A reverse preview proves both changes without applying another write.
    report = session.call(
        "/api/v1/private-trackers/rotate",
        "POST",
        {"from": NEW, "to": OLD, "hashes": hashes},
    )
    require(
        sorted(row["hash"] for row in report["selection"]) == sorted(hashes),
        "Missing tracker change",
    )
    click("button", "Close")
    print("PASS both private tracker changes confirmed by the daemon", flush=True)


def exercise(desktop, daemon):
    enable_accessibility()
    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder)
        session = Session(root)
        with session.run(daemon):
            hashes = [
                session.add(
                    encode(
                        {
                            "announce": OLD,
                            "info": {
                                "name": name,
                                "private": 1,
                                "length": 16,
                                "piece length": 16384,
                                "pieces": bytes(20),
                            },
                        }
                    )
                )
                for name in ("one", "two")
            ]
            (root / "config.toml").write_text(
                'mode="remote"\nsetup_done=true\nshow_sidebar=false\nshow_detail=false\n[remote]\n'
                f'url="http://127.0.0.1:{session.api_port}"\ntoken={json.dumps(session.token)}\n',
                encoding="utf-8",
            )
            env = {
                **os.environ,
                "HOME": folder,
                "TORRENTNG_DESKTOP_CONFIG_DIR": folder,
                "XDG_CONFIG_HOME": folder,
                "LANG": "C.UTF-8",
                "LIBGL_ALWAYS_SOFTWARE": "1",
            }
            with subprocess.Popen(
                [desktop], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL
            ) as process:
                try:
                    drive(process, session, hashes)
                finally:
                    process.terminate()
                    try:
                        process.wait(timeout=10)
                    except subprocess.TimeoutExpired:
                        process.kill()
                        process.wait()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("desktop", type=Path)
    parser.add_argument("daemon", type=Path)
    args = parser.parse_args()
    os.umask(0o077)
    exercise(args.desktop.resolve(strict=True), args.daemon.resolve(strict=True))
