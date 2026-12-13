"""Negative release checks using temporary fixtures, without installing anything."""

import io
import os
from pathlib import Path
import stat
import tarfile
import tempfile
import unittest
from unittest.mock import patch
import zipfile

from verify_package import unpack, verify


class PackageIntegrityTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.dist = Path(temp.name)
        self.root = self.dist / "portable"

    def test_zip_rejects_unexpected_paths_and_links(self):
        archive = self.dist / "test.zip"
        link = zipfile.ZipInfo("portable/hopterm.exe")
        link.external_attr = (stat.S_IFLNK | 0o777) << 16
        for entry in ("portable/../outside", "wrong/hopterm.exe", link):
            with self.subTest(entry=entry):
                with zipfile.ZipFile(archive, "w") as output:
                    output.writestr(entry, b"unexpected")
                with self.assertRaisesRegex(ValueError, "Unexpected"):
                    unpack(archive, self.root, {"hopterm.exe"}, set())
                self.assertFalse((self.dist / "outside").exists())

    def test_zip_requires_all_files(self):
        archive = self.dist / "test.zip"
        with zipfile.ZipFile(archive, "w") as output:
            output.writestr("portable/README.md", b"hello")
        with self.assertRaisesRegex(ValueError, "Missing archive files: portable/LICENSE-MIT"):
            unpack(archive, self.root, {"README.md", "LICENSE-MIT"}, set())

    def test_tar_requires_regular_executables(self):
        archive = self.dist / "test.tar.gz"
        for kind, mode in ((tarfile.SYMTYPE, 0o755), (tarfile.LNKTYPE, 0o755),
                           (tarfile.REGTYPE, 0o644), (tarfile.REGTYPE, 0o777),
                           (tarfile.REGTYPE, 0o4755), (tarfile.REGTYPE, 0o755)):
            with self.subTest(kind=kind, mode=mode):
                entry = tarfile.TarInfo("portable/hopterm")
                entry.type, entry.mode, entry.size = kind, mode, 4
                with tarfile.open(archive, "w:gz") as output:
                    output.addfile(entry, io.BytesIO(b"test"))
                root = self.dist / str(mode) / "portable"
                if kind == tarfile.REGTYPE and mode == 0o755:
                    unpack(archive, root, {"hopterm"}, {"hopterm"})
                    self.assertEqual((root / "hopterm").read_bytes(), b"test")
                else:
                    with self.assertRaises(ValueError):
                        unpack(archive, root, {"hopterm"}, {"hopterm"})

    @patch.dict(os.environ, VERSION="1.0.0")
    def test_hashes_checked_before_extraction(self):
        target = "x86_64-pc-windows-msvc"
        name = f"hopterm-v1.0.0-{target}"
        for suffix in (".zip", "-setup.exe", ".sha256"):
            (self.dist / (name + suffix)).write_bytes(b"invalid")
        with self.assertRaisesRegex(ValueError, "Checksum or filename mismatch"):
            verify(target, "1.0.0", self.dist, self.dist)


if __name__ == "__main__":
    unittest.main()
