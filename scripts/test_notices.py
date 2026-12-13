"""Check notice generation without requiring a Cargo cache."""

from pathlib import Path
import tempfile
import unittest

from notices import render


class NoticesTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.package = {
            "name": "demo", "version": "1.2.3", "license": "MIT/Apache-2.0",
            "license_file": None, "repository": "https://example.org/demo",
            "homepage": None, "manifest_path": str(self.root / "Cargo.toml"),
        }

    def test_deterministic_and_deduplicated(self):
        (self.root / "LICENSE").write_bytes(b"Shared terms\r\n")
        (self.root / "NOTICE.txt").write_text("Attribution", encoding="utf-8")
        (self.root / "fonts").mkdir()
        (self.root / "fonts" / "Hack-Regular.txt").write_text("Font terms", encoding="utf-8")
        second = dict(self.package, name="other")
        data = render("example", [second, self.package])
        self.assertEqual(data, render("example", [self.package, second]))
        text = data.decode()
        self.assertEqual(text.count("Shared terms"), 1)
        self.assertEqual(text.count("[1] LICENSE"), 2)
        self.assertNotIn(str(self.root), text)
        for fragment in ("https://example.org/demo", "MIT OR Apache-2.0", "Attribution",
                         "crates.io/api/v1/crates/demo/1.2.3/download", "Font terms"):
            self.assertIn(fragment, text)

    def test_custom_license_file(self):
        (self.root / "terms").write_text("Custom terms", encoding="utf-8")
        custom = dict(self.package, license=None, license_file="terms")
        self.assertIn(b"Custom terms", render("example", [custom]))
        with self.assertRaises(ValueError):
            render("example", [dict(custom, license_file="../outside")])
        with self.assertRaises(ValueError):
            render("example", [dict(custom, license_file=None)])
