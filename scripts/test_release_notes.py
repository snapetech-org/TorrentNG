import unittest
import os
from pathlib import Path
import subprocess
import tempfile
import textwrap

from unittest.mock import patch

from scripts.release_notes import parse_release_note, read_release_notes


def release_note(body: str, action: str = "none") -> dict:
    content = f"""---
category: fixed
audience: users, operators
area: storage
action: {action}
breaking: false
---
{body}
"""
    return parse_release_note("release-notes/test.md", content)


class ReleaseNoteValidationTests(unittest.TestCase):
    def test_dispatch_validation_uses_requested_base_and_exact_head(self) -> None:
        root = Path(__file__).resolve().parents[1]
        workflow = (root / ".github/workflows/release-notes.yml").read_text()
        self.assertIn("REQUESTED_BASE_SHA: ${{ inputs.base_sha }}", workflow)
        script = textwrap.dedent(workflow.split("- name: Validate and preview release notes", 1)[1]
                                .split("        run: |\n", 1)[1])
        with tempfile.TemporaryDirectory() as directory:
            repo = Path(directory)
            def git(*args):
                return subprocess.check_output(["git", "-c", "user.name=Test", "-c",
                    "user.email=test@example.invalid", *args], cwd=repo, text=True).strip()
            git("init", "-q", "-b", "main")
            (repo / "scripts").mkdir()
            (repo / "scripts/release_notes.py").write_bytes((root / "scripts/release_notes.py").read_bytes())
            git("add", ".")
            git("commit", "-qm", "base")
            base = git("rev-parse", "HEAD")
            (repo / "release-notes").mkdir()
            (repo / "release-notes/test.md").write_text("""---
category: fixed
audience: users
area: storage
action: none
breaking: false
---
Torrent recovery resumes after the saved download path is changed.
""")
            git("add", ".")
            git("commit", "-qm", "release note")
            head = git("rev-parse", "HEAD")
            result = subprocess.run(["bash", "-c", script], cwd=repo, text=True,
                capture_output=True, env={**os.environ, "GITHUB_SHA": head,
                    "REQUESTED_BASE_SHA": base})
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn("Torrent recovery resumes", result.stdout)

            default_base = subprocess.run(["bash", "-c", script], cwd=repo, text=True,
                capture_output=True, env={**os.environ, "GITHUB_SHA": head,
                    "REQUESTED_BASE_SHA": ""})
            self.assertEqual(default_base.returncode, 0, default_base.stderr)
            self.assertIn("Torrent recovery resumes", default_base.stdout)

            git("checkout", "-qb", "internal", head)
            git("commit", "--allow-empty", "-qm", "ci: adjust workflow\n\nrelease-note: none")
            internal_head = git("rev-parse", "HEAD")
            internal = subprocess.run(["bash", "-c", script], cwd=repo, text=True,
                capture_output=True, env={**os.environ, "GITHUB_SHA": internal_head,
                    "REQUESTED_BASE_SHA": head})
            self.assertEqual(internal.returncode, 0, internal.stderr)
            self.assertIn("Internal-only change: no release note is required.", internal.stdout)

    def test_action_requires_an_object_when_a_change_is_requested(self) -> None:
        body = "Operators can choose a peer name at image build time."
        for action in ("configure", "Configure.", "REPLACE", "Review:"):
            self.assertTrue(release_note(body, action)["errors"])
        for action in ("none", "Restart.", "Configure the port in Settings."):
            self.assertFalse(release_note(body, action)["errors"])

    def test_accepts_valid_note(self) -> None:
        note = release_note(
            "Torrent recovery now resumes from the saved log after the data path changes."
        )

        self.assertEqual(note["errors"], [])

    def test_accepts_brand_styled_rtorrent_at_sentence_start(self) -> None:
        note = release_note(
            "rTorrent log recovery is now recorded consistently when a previously missing log file appears."
        )

        self.assertEqual(note["errors"], [])

    def test_allows_fixing_an_invalid_unreleased_fragment(self) -> None:
        previous_content = f"---\ncategory: fixed\naudience: users, operators\narea: storage\naction: none\nbreaking: false\n---\nTorrent recovery details " + "x" * 390 + ".\n"
        repaired_content = "---\ncategory: fixed\naudience: users, operators\narea: storage\naction: none\nbreaking: false\n---\nTorrent recovery now resumes from the saved log after the data path changes.\n"
        self.assertTrue(parse_release_note("release-notes/test.md", previous_content)["errors"])
        with patch(
            "scripts.release_notes.read_at_ref",
            side_effect=lambda ref, _: previous_content if ref == "base" else repaired_content,
        ):
            notes, errors = read_release_notes(
                [{"status": "M", "file": "release-notes/test.md"}],
                "head",
                "base",
            )

        self.assertEqual(errors, [])
        self.assertEqual(notes, [])
        self.assertEqual(
            parse_release_note("release-notes/test.md", repaired_content)["errors"], []
        )

    def test_valid_fragments_remain_append_only(self) -> None:
        previous_content = "---\ncategory: fixed\naudience: users\narea: storage\naction: none\nbreaking: false\n---\nTorrent recovery now resumes after the saved path changes.\n"
        with patch("scripts.release_notes.read_at_ref", return_value=previous_content):
            notes, errors = read_release_notes(
                [{"status": "M", "file": "release-notes/test.md"}],
                "head",
                "base",
            )

        self.assertEqual(notes, [])
        self.assertEqual(
            errors,
            ["release-notes/test.md: valid fragments are append-only; add a new file"],
        )

    def test_rejects_html_comment_delimiters_in_action(self) -> None:
        for delimiter in ("<!--", "-->"):
            with self.subTest(delimiter=delimiter):
                note = release_note(
                    "Torrent recovery now resumes from the saved log after the data path changes.",
                    f"restart the service {delimiter}",
                )

                self.assertIn(
                    "action contains a placeholder or HTML comment", note["errors"]
                )

    def test_rejects_html_comment_delimiters_in_body(self) -> None:
        for delimiter in ("<!--", "-->"):
            with self.subTest(delimiter=delimiter):
                note = release_note(
                    f"Torrent recovery now resumes from the saved log {delimiter} after the data path changes."
                )

                self.assertIn(
                    "body contains a placeholder or HTML comment", note["errors"]
                )

    def test_rejects_placeholders_case_insensitively(self) -> None:
        action_note = release_note(
            "Torrent recovery now resumes from the saved log after the data path changes.",
            "Complete the TODO item",
        )
        body_note = release_note(
            "Torrent recovery now resumes from the saved log after the TODO is complete."
        )

        self.assertIn(
            "action contains a placeholder or HTML comment", action_note["errors"]
        )
        self.assertIn("body contains a placeholder or HTML comment", body_note["errors"])


if __name__ == "__main__":
    unittest.main()
