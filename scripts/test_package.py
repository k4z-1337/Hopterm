"""Version boundaries shared by developer builds and release jobs."""

import unittest

from package import package_tag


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
