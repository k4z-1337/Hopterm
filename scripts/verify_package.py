"""Recheck dist/ on the native runner, using the same environment as package.py."""

import json
import os
from pathlib import Path, PurePosixPath
import plistlib
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile
import zipfile

import notices
from package import ROOT, TARGETS, package_tag
from unix_installer import DESKTOP, _digest, _disk_image, _run, _verify


# Keep an independent inventory so omissions during staging fail the release.
DOCUMENTS = {
    "LICENSE-MIT", "LICENSE-APACHE", "README.md", notices.FILENAME,
    "design/hopterm.png", "design/sync.png", "design/sync-restore.png",
    "design/explorer-settings.png", "design/desktop.png", "design/light.png",
    "design/split.png", "design/editor.png", "design/tunnels.png",
    "design/resume.png", "design/copy-to-server.png",
    "docs/workspace.md", "docs/tunnels.md", "docs/vpn.md", "docs/mcp.md", "docs/backup.md",
    "docs/security.md", "docs/terminal.md", "docs/transfers.md", "docs/resources.md", "docs/releases.md",
    "docs/compatibility.md", "docs/architecture.md", "docs/roadmap.md", "docs/mobaxterm.md",
}
MAC_MAIN = "HopTerm.app/Contents/MacOS/hopterm"
MAC_FILES = {
    MAC_MAIN, "HopTerm.app/Contents/Info.plist", "HopTerm.app/Contents/Resources/HopTerm.icns",
    "HopTerm.app/Contents/_CodeSignature/CodeResources",
}
WINDOWS_VPN_FILES = {"VPN/hopterm-vpn.exe", "VPN/rosenpass.exe", "VPN/ROSENPASS-NOTICES.txt"}


def unpack(archive, root, files, executables):
    """Copy only the expected regular files, without trusting member paths or links."""
    expected = {f"{root.name}/{name}": name for name in files}
    directories = {str(p) for path in expected for p in PurePosixPath(path).parents if str(p) != "."}
    zipped = archive.suffix == ".zip"
    with (zipfile.ZipFile(archive) if zipped else tarfile.open(archive, "r:gz")) as package:
        for entry in (package.infolist() if zipped else package):
            if zipped:
                directory = entry.is_dir()
                name = entry.filename.removesuffix("/") if directory else entry.filename
                kind = stat.S_IFMT(entry.external_attr >> 16)
                if kind not in (0, stat.S_IFDIR if directory else stat.S_IFREG):
                    raise ValueError(f"Unexpected ZIP member type for {name}")
            else:
                directory, name = entry.isdir(), entry.name
                if not directory and not entry.isfile():
                    raise ValueError(f"Unexpected tar member type for {name}")
            if directory and name in directories:
                directories.remove(name)
                continue
            if directory or name not in expected:
                raise ValueError(f"Unexpected or duplicate archive member: {name}")
            relative = expected.pop(name)
            path = root / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            with (package.open(entry) if zipped else package.extractfile(entry)) as src:
                with path.open("xb") as dest:
                    shutil.copyfileobj(src, dest)
            if not zipped:
                if entry.mode & 0o7002 or (relative in executables and not entry.mode & 0o100):
                    raise ValueError(f"Invalid permissions for {name}")
                path.chmod(entry.mode & 0o777)
    if expected:
        raise ValueError(f"Missing archive files: {', '.join(sorted(expected))}")


def verify_windows(root, setup, version):
    # The NSIS sandbox test runs at build time. Never launch the shipping installer.
    for path in (root / "hopterm.exe", root / "hopterm-mcp.exe",
                 root / "VPN/hopterm-vpn.exe", root / "VPN/rosenpass.exe"):
        with path.open("rb") as binary:
            if binary.read(2) != b"MZ":
                raise ValueError(f"Missing DOS header in {path.name}")
            binary.seek(60)
            binary.seek(int.from_bytes(binary.read(4), "little"))
            if binary.read(6) != b"PE\0\0\x64\x86":
                raise ValueError(f"Expected an x86-64 Windows binary: {path.name}")
    licenses = (root / "VPN/ROSENPASS-NOTICES.txt").read_text(encoding="utf-8")
    required = ("Rosenpass 0.2.3 for Windows x64", "512fe426be9281366d92a910d391fe8ddd72bd10",
                "libsodium 1.0.22 ISC license", "License and notice texts", "Open Quantum Safe",
                "Thom Wiggers", "NIST-developed software", "Apache License", "ISC License")
    if not all(term in licenses for term in required):
        raise ValueError("Incomplete Windows Rosenpass notices")
    for path in (root / "hopterm.exe", setup):
        info = subprocess.check_output(
            ["powershell.exe", "-NoProfile", "-NonInteractive", "-Command",
             "$v=[System.Diagnostics.FileVersionInfo]::GetVersionInfo($env:HOPTERM_PE);"
             "$v.ProductName; $v.ProductVersion; $v.FileVersion"],
            env={**os.environ, "HOPTERM_PE": str(path)}, text=True,
        ).splitlines()
        if info != ["HopTerm", version, version]:
            raise ValueError(f"Unexpected Windows version metadata for {path.name}: {info}")


def verify_deb(root, image, version, binaries, helper):
    for key, value in (("Package", "hopterm"), ("Architecture", "amd64"),
                       ("Version", version.replace("-", "~", 1))):
        if _run("dpkg-deb", "--field", image, key) != value:
            raise ValueError(f"Unexpected Debian {key}")
    extracted = root.parent / "deb"
    _run("dpkg-deb", "--extract", image, extracted)
    doc = "usr/share/doc/hopterm"
    files = {f"{doc}/{name}": root / name for name in DOCUMENTS}
    files["usr/share/pixmaps/hopterm.png"] = root / "design/hopterm.png"
    programs = {f"usr/bin/{name}": root / name for name in binaries}
    programs["usr/bin/hopterm-vpn"] = helper
    _verify(files | programs, extracted, programs)
    for name in programs:
        with (extracted / name).open("rb") as stream:
            header = stream.read(20)
        if header[:6] != b"\x7fELF\x02\x01" or header[18:] != b"\x3e\0":
            raise ValueError(f"Expected an x86-64 Linux executable: {name}")
    desktop = extracted / "usr/share/applications/hopterm.desktop"
    _run("desktop-file-validate", desktop)
    if desktop.read_text(encoding="utf-8") != DESKTOP:
        raise ValueError("Incorrect desktop entry in Debian package")
    copyright_text = (extracted / doc / "copyright").read_text(encoding="utf-8")
    for license in ("LICENSE-MIT", "LICENSE-APACHE"):
        if (root / license).read_text(encoding="utf-8") not in copyright_text:
            raise ValueError(f"Debian copyright file missing {license}")


def verify_mac(root, image, version, target, files, binaries, original):
    _run("hdiutil", "verify", image)
    mount = root.parent / "mounted"
    mount.mkdir()
    _run("hdiutil", "attach", "-readonly", "-nobrowse", "-noautoopen",
         "-mountpoint", mount, image)
    try:
        _verify({name: root / name for name in files}, mount, binaries)
        if os.readlink(mount / "Applications") != "/Applications":
            raise ValueError("Missing Applications shortcut")
        for base in (mount, root):
            _run("codesign", "--verify", "--deep", "--strict", base / "HopTerm.app")
        info = plistlib.loads((mount / "HopTerm.app/Contents/Info.plist").read_bytes())
        expected = {
            "CFBundleIdentifier": "io.github.mclol0.hopterm", "CFBundleExecutable": "hopterm",
            "CFBundleShortVersionString": version.split("-")[0], "CFBundlePackageType": "APPL",
            "CFBundleIconFile": "HopTerm.icns", "CFBundleName": "HopTerm",
        }
        for key, value in expected.items():
            if info.get(key) != value:
                raise ValueError(f"Incorrect macOS {key}")
        arch = "arm64" if target.startswith("aarch64") else "x86_64"
        helper = "VPN/hopterm-vpn"
        kit = {f"VPN/{name}": ROOT / "scripts" / name for name in (
            "setup-macos-vpn.py", "wireguard-macos.py", "rosenpass-macos.py", "rosenpass_loopback.py")}
        _verify(kit, mount, [helper])
        _run(sys.executable, "-I", mount / "VPN/setup-macos-vpn.py", "--verify-only")
        for name in [*binaries, helper]:
            if arch not in _run("lipo", "-archs", mount / name).split():
                raise ValueError(f"Missing {arch} architecture in {name}")
        # Ad hoc signing changes the executable but preserves its build UUID.
        for built, packaged in ((original, MAC_MAIN), (original.parent / "hopterm-vpn", helper)):
            uuid = _run("dwarfdump", "--uuid", built).split()
            if len(uuid) < 2 or uuid[:2] != _run("dwarfdump", "--uuid", mount / packaged).split()[:2]:
                raise ValueError(f"macOS {packaged} does not match the Cargo build UUID")
    finally:
        _disk_image("detach", mount)


def verify(target, version, release, dist):
    if target not in TARGETS:
        raise ValueError(f"Unknown target: {target}")
    sha = os.environ.get("GITHUB_SHA")
    requested = os.environ.get("VERSION") or (None if sha else version)
    tag = package_tag(version, requested, sha)
    name = f"hopterm-{tag}-{target}"
    windows = target.endswith("windows-msvc")
    mac = target.endswith("apple-darwin")
    archive = dist / (name + (".zip" if windows else ".tar.gz"))
    image = dist / (name + ("-setup.exe" if windows else ".dmg" if mac else ".deb"))
    manifest = dist / f"{name}.sha256"
    expected = "".join(f"{_digest(p).hex()}  {p.name}\n" for p in (archive, image))
    if manifest.is_symlink() or manifest.read_bytes() != expected.encode("ascii"):
        raise ValueError(f"Checksum or filename mismatch in {manifest.name}")

    extension = ".exe" if windows else ""
    main = MAC_MAIN if mac else "hopterm" + extension
    binaries = {main, "hopterm-mcp" + extension}
    files = DOCUMENTS | binaries | (MAC_FILES if mac else set())
    sources = {name: ROOT / name for name in DOCUMENTS if name != notices.FILENAME}
    sources.update({path: release / path for path in binaries if path != MAC_MAIN})
    if windows:
        files |= WINDOWS_VPN_FILES
        binaries.update(path for path in WINDOWS_VPN_FILES if path.endswith(".exe"))
        sources.update({path: release / Path(path).name for path in WINDOWS_VPN_FILES})
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp) / name
        unpack(archive, root, files, binaries)
        _verify(sources, root, binaries)
        if (root / notices.FILENAME).read_bytes() != notices.generate(target):
            raise ValueError("Third-party notices differ from locked Cargo dependencies")
        if windows:
            verify_windows(root, image, version)
        elif mac:
            verify_mac(root, image, version, target, files, binaries, release / "hopterm")
        else:
            verify_deb(root, image, version, binaries, release / "hopterm-vpn")
    print(f"Verified {archive.name}, {image.name} and {manifest.name}")


if __name__ == "__main__":
    metadata = json.loads(subprocess.check_output(
        ["cargo", "+stable", "metadata", "--locked", "--format-version", "1", "--no-deps"],
        cwd=ROOT,
    ))
    desktop = next(p for p in metadata["packages"] if p["name"] == "hopterm")
    verify(os.environ["TARGET"], desktop["version"], Path(metadata["target_directory"]) / "release",
           ROOT / "dist")
