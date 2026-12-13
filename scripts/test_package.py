"""Version boundaries shared by developer builds and release jobs."""

from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

from package import package_tag
from unix_installer import _disk_image


class DiskImageTests(unittest.TestCase):
    @patch("unix_installer.time.sleep")
    def test_busy_create_never_reuses_a_partial_image(self, sleep):
        outputs = []

        def create(*args, **kwargs):
            output = args[-1]
            self.assertFalse(output.exists())
            outputs.append(output)
            if len(outputs) == 1:
                output.write_bytes(b"partial")
                raise subprocess.CalledProcessError(1, args, "create failed - Resource busy")
            output.write_bytes(b"complete")

        with tempfile.TemporaryDirectory() as folder, patch("unix_installer._run", create):
            image = Path(folder) / "test.dmg"
            _disk_image("create", image, "-volname", "HopTerm")
            self.assertEqual(image.read_bytes(), b"complete")
            self.assertNotEqual(outputs[0], outputs[1])
            self.assertEqual(list(image.parent.iterdir()), [image])
        sleep.assert_called_once_with(2)

    @patch("unix_installer.time.sleep")
    def test_busy_detach_stops_after_three_attempts(self, sleep):
        busy = subprocess.CalledProcessError(1, "hdiutil", "Resource busy")
        with patch("unix_installer._run", side_effect=busy) as run:
            with self.assertRaisesRegex(RuntimeError, "Resource busy"):
                _disk_image("detach", Path("mounted"))
            self.assertEqual(run.call_count, 3)
            self.assertEqual(sleep.call_count, 2)

    def test_other_errors_stop_immediately(self):
        failure = subprocess.CalledProcessError(1, "hdiutil", "Permission denied")
        with patch("unix_installer._run", side_effect=failure) as run:
            with self.assertRaisesRegex(RuntimeError, "Permission denied"):
                _disk_image("detach", Path("mounted"))
            run.assert_called_once()


class PackageVersionTests(unittest.TestCase):
    def test_releases(self):
        for version in ("1.0.0", "12.10.2", "0.2.0-alpha.1", "1.1.0-beta.2", "1.2.3-rc.10"):
            with self.subTest(version=version):
                self.assertEqual(package_tag(version, version, None), "v" + version)

    def test_reject_mismatches(self):
        with self.assertRaises(ValueError):
            package_tag("1.0.0-rc.6", "1.0.0", "1" * 40)

    def test_reject_malformed_releases(self):
        for version in ("v1.0.0", "1.0", "1.0.0-rc", "1.0.0-rc.01", "1.00.0", "1.0.0+dev",
                        "../1.0.0", "1.0.0\n", "1.0.0-branch.1"):
            with self.subTest(version=version), self.assertRaises(ValueError):
                package_tag(version, version, "1" * 40)

    def test_snapshots_require_a_commit(self):
        self.assertEqual(package_tag("1.0.0", "", "a" * 40), "snapshot-" + "a" * 12)
        for sha in (None, "0" * 39, "../" + "0" * 37, "xyz"):
            with self.subTest(sha=sha), self.assertRaises(ValueError):
                package_tag("1.0.0", None, sha)
