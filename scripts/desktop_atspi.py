"""Exercise native first-run controls through AT-SPI in an isolated desktop session."""

import argparse
import os
import re
import subprocess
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
        # AT-SPI can expose an empty child slot while a frame is replaced.
        if child is None:
            continue
        yield child
        yield from children(child)


TOKEN_FIXTURE = "tngprivate438"
# Older AT-SPI versions call this role "push button".
BUTTON_ROLE = getattr(atspi, "ROLE_BUTTON", None) or atspi.ROLE_PUSH_BUTTON


def enable_accessibility():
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


def exercise(binary, screen_reader=False, large_text=False):
    enable_accessibility()
    with tempfile.TemporaryDirectory() as home:
        env = {
            **os.environ,
            "HOME": home,
            "TORRENTNG_DESKTOP_CONFIG_DIR": home,
            "XDG_CONFIG_HOME": home,
            "XDG_DATA_HOME": home,
            "XDG_STATE_HOME": home,
            "LANG": "C.UTF-8",
            "LIBGL_ALWAYS_SOFTWARE": "1",
        }
        if large_text:
            (Path(home) / "config.toml").write_text("zoom_percent = 200\n", encoding="utf-8")
        process = subprocess.Popen([binary], env=env)
        try:

            def app():
                if process.poll() is not None:
                    raise RuntimeError("Desktop exited before inspection")
                return next(
                    (
                        a
                        for a in atspi.Registry.getDesktop(0)
                        if a is not None and a.name == "torrentng-desktop" and a.childCount
                    ),
                    None,
                )

            tree = wait_for(app, "native accessibility tree")

            def find(role, name):
                return next(
                    (node for node in children(tree) if node.getRole() == role and node.name == name),
                    None,
                )

            wait_for(lambda: find(atspi.ROLE_ENTRY, "Download folder"), "named download folder")
            wait_for(lambda: find(BUTTON_ROLE, "Continue"), "Continue button")
            print("PASS local first-run names", flush=True)
            target = "Another machine — connect to a TorrentNG server"
            wait_for(lambda: find(atspi.ROLE_RADIO_BUTTON, target), "remote mode")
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
            if large_text:
                subprocess.run(["xdotool", "windowsize", window, "760", "420"], check=True, timeout=15)
                subprocess.run(["xdotool", "windowmove", window, "0", "0"], check=True, timeout=15)
            subprocess.run(["xdotool", "windowfocus", "--sync", window], check=True, timeout=15)

            def check_visible(role, label):
                if not large_text:
                    return

                def in_view():
                    item = find(role, label)
                    if not item or not item.getState().contains(atspi.STATE_FOCUSED):
                        return False
                    rect = item.queryComponent().getExtents(atspi.DESKTOP_COORDS)
                    return (rect.width > 0 and rect.height > 0 and rect.x >= 0 and rect.y >= 0
                            and rect.x + rect.width <= 761 and rect.y + rect.height <= 421)

                wait_for(in_view, "entire focused control at 200%: " + label, 15)
                print("PASS 200% zoom, visible " + label, flush=True)

            def press(key):
                subprocess.run(["xdotool", "key", "--clearmodifiers", key], check=True)
                # Give a screen reader time to handle focus events between
                # controls even on a slow software-rendered test machine.
                time.sleep(2.4 if screen_reader else 0.25)

            def focus():
                return next(
                    (
                        n.name or n.getRoleName()
                        for n in children(tree)
                        if n.getState().contains(atspi.STATE_FOCUSED)
                    ),
                    None,
                )

            def tab_to(label):
                for _ in range(12):
                    before = focus()
                    if before == label:
                        return
                    press("Tab")
                    wait_for(lambda prev=before: focus() != prev, "a keyboard focus transition", 12)
                raise RuntimeError(f"{label} unreachable by Tab")

            if screen_reader:
                # Leave time for window activation on software-rendered displays.
                time.sleep(6)
            tab_to(target)
            press("space")
            wait_for(lambda: find(atspi.ROLE_ENTRY, "Server URL"), "server address")
            wait_for(lambda: find(atspi.ROLE_PASSWORD_TEXT, "API token"), "protected token")
            print("PASS keyboard navigation, remote server and password roles", flush=True)
            tab_to("Server URL")
            check_visible(atspi.ROLE_ENTRY, "Server URL")
            tab_to("API token")
            check_visible(atspi.ROLE_PASSWORD_TEXT, "API token")
            fixture = TOKEN_FIXTURE
            subprocess.run(
                ["xdotool", "type", "--clearmodifiers", "--delay", "90", fixture],
                check=True,
                timeout=15,
            )
            field = find(atspi.ROLE_PASSWORD_TEXT, "API token")
            text = field.queryText()
            wait_for(lambda: text.characterCount == len(fixture), "masked token entry", 20)
            if fixture in text.getText(0, -1) or fixture in field.name:
                raise RuntimeError("Token exposed by accessibility bridge")
            print("PASS masked token entry through the keyboard", flush=True)
            # Burst through multiple fields without waiting for each speech
            # prompt. Focus must converge and the accessible text stay masked.
            subprocess.run(
                ["xdotool", "key", "--clearmodifiers", "--delay", "100", "Tab", "Tab"],
                check=True,
                timeout=15,
            )
            wait_for(lambda: focus() == "Continue", "rapid forward keyboard traversal", 30)
            print("PASS rapid forward keyboard traversal", flush=True)
            # Keep Shift held over the whole reverse burst, as on a keyboard.
            subprocess.run(
                [
                    "xdotool",
                    "keydown",
                    "Shift_L",
                    "key",
                    "--delay",
                    "100",
                    "Tab",
                    "Tab",
                    "Tab",
                    "keyup",
                    "Shift_L",
                ],
                check=True,
                timeout=15,
            )
            wait_for(lambda: focus() == "Server URL", "rapid reverse keyboard traversal", 30)
            press("Tab")
            wait_for(lambda: focus() == "API token", "return to protected field")
            protected = find(atspi.ROLE_PASSWORD_TEXT, "API token").queryText()
            if (
                protected.characterCount != len(fixture)
                or fixture in protected.getText(0, -1)
                or any(fixture in (node.name or "") for node in children(tree))
            ):
                raise RuntimeError("Credential lost or exposed during rapid focus changes")
            print("PASS rapid navigation and password protection after refocus", flush=True)
            tab_to("Try a practice download…")
            check_visible(BUTTON_ROLE, "Try a practice download…")
            tab_to("Continue")
            check_visible(BUTTON_ROLE, "Continue")
            print("PASS keyboard access to practice and Continue", flush=True)
            if screen_reader:
                time.sleep(3)
        finally:
            process.terminate()
            try:
                process.wait(10)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()


def run_orca(binary, large_text=False):
    # Use only on an isolated Xvfb and D-Bus session. Orca logs UI activity.
    with tempfile.TemporaryDirectory() as profile:
        log = Path(profile) / "speech.log"
        env = {**os.environ, "HOME": profile, "LANG": "C.UTF-8", "GSETTINGS_BACKEND": "memory"}
        for key in ("CONFIG", "DATA", "STATE"):
            env[f"XDG_{key}_HOME"] = str(Path(profile) / key.lower())
        reader = subprocess.Popen(["orca", f"--debug-file={log}"], env=env)

        def ready():
            if reader.poll() is not None:
                raise RuntimeError("Orca exited during startup")
            return log.is_file() and "SPEECH OUTPUT:" in log.read_text(errors="replace")

        try:
            wait_for(ready, "Orca speech startup", 60)
            exercise(binary, screen_reader=True, large_text=large_text)
            if reader.poll() is not None:
                raise RuntimeError("Orca exited during the setup check")
        finally:
            reader.terminate()
            try:
                reader.wait(timeout=15)
            except subprocess.TimeoutExpired:
                reader.kill()
                reader.wait()
                raise

        # Orca buffers its debug stream. Check the complete utterances after
        # shutdown so a late flush cannot hide an announcement or token echo.
        speech = [
            line.split("SPEECH OUTPUT:", 1)[1].strip().lower()
            for line in log.read_text(errors="replace").splitlines()
            if "SPEECH OUTPUT:" in line
        ]
        for name in ("another machine", "server url", "api token password"):
            if not any(name in msg for msg in speech):
                raise RuntimeError(f"Orca did not announce {name}")
        utterances = [msg.split("'")[1] for msg in speech if msg.startswith("'")]
        if TOKEN_FIXTURE in re.sub("[^a-z0-9]", "", "".join(utterances)):
            raise RuntimeError("Token appeared in screen reader speech")
        print("PASS Orca announcements for remote mode and both fields", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--orca", action="store_true", help="run Orca in this isolated test session")
    parser.add_argument("--large-text", action="store_true", help="exercise a 760×420 window at 200% zoom")
    args = parser.parse_args()
    program = args.binary.resolve(strict=True)
    if args.orca:
        run_orca(program, args.large_text)
    else:
        exercise(program, large_text=args.large_text)
