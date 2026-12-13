"""Keep the published desktop version consistent across the bundled guides."""

from pathlib import Path
import re
import unittest


ROOT = Path(__file__).resolve().parents[1]


class ReleaseDocsTests(unittest.TestCase):
    def test_stable_desktop_guides(self):
        cargo = (ROOT / "crates/hopterm/Cargo.toml").read_text(encoding="utf-8")
        version = re.search(r'(?m)^version\s*=\s*"([^"]+)"', cargo)[1]
        if "-" in version:
            self.skipTest("Draft builds may still point to the last stable download")
        for path, marker in (
            ("README.md", f"Download HopTerm {version}"),
            ("README.md", f"/releases/tag/v{version}"),
            ("docs/roadmap.md", f"**Desktop {version}**"),
            ("docs/mobaxterm.md", f"## Available in {version}"),
        ):
            with self.subTest(path=path, marker=marker):
                text = (ROOT / path).read_text(encoding="utf-8")
                self.assertIn(marker, text, f"Review {path} for {version}")
        notes = ROOT / f"changelog/v{version}.md"
        self.assertTrue(notes.is_file() and notes.read_text(encoding="utf-8").strip(),
                        f"Missing release notes for {version}")
