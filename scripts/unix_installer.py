"""Build and verify a Debian package or macOS disk image from package.py's stage."""

import hashlib
import os
import plistlib
import re
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path


DESKTOP = """[Desktop Entry]
Type=Application
Name=HopTerm
GenericName=SSH Terminal
Comment=Open a local shell or connect to SSH and SFTP servers
Exec=/usr/bin/hopterm
TryExec=/usr/bin/hopterm
Icon=hopterm
Terminal=false
Categories=System;TerminalEmulator;
Keywords=SSH;SFTP;Terminal;
"""


def _run(*args, cwd=None, stderr=None):
    return subprocess.check_output(args, cwd=cwd, stderr=stderr, text=True).strip()


def _disk_image(action, path, *options):
    # Spotlight and Disk Arbitration can briefly hold the image during
    # creation or detach. Never retry validation, force unmount or reuse
    # an incomplete image from a previous attempt.
    if action not in ("create", "detach"):
        raise ValueError("Expected create or detach")
    for attempt in range(3):
        try:
            if action == "create":
                with tempfile.TemporaryDirectory(dir=path.parent) as directory:
                    output = Path(directory) / path.name
                    _run("hdiutil", action, *options, output, stderr=subprocess.STDOUT)
                    output.replace(path)
            else:
                _run("hdiutil", action, path, stderr=subprocess.STDOUT)
            return
        except subprocess.CalledProcessError as error:
            message = (error.output or "").strip()
            if attempt == 2 or not any(reason in message.lower() for reason in (
                "resource busy", "resource temporarily unavailable", "device busy",
            )):
                raise RuntimeError(f"hdiutil {action} failed: {message}") from error
            print(f"hdiutil {action} busy, retrying: {message}", file=sys.stderr)
            time.sleep(2 ** (attempt + 1))


def _digest(path):
    if path.is_symlink() or not path.is_file() or path.stat().st_size == 0:
        raise ValueError(f"Expected a regular, nonempty file at {path}")
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
    return digest.digest()


def _verify(files, root, executables):
    for relative, source in files.items():
        if _digest(source) != _digest(root / relative):
            raise ValueError(f"Installer changed {relative}")
    for relative in executables:
        if not os.access(root / relative, os.X_OK):
            raise ValueError(f"Missing execute permission on {relative}")


def _dependencies(tmp, binaries):
    # dpkg-shlibdeps reads debian/control, inspects both ELFs and computes
    # minimum versions from the symbol tables of the build host's libraries.
    control = tmp / "debian/control"
    control.parent.mkdir()
    control.write_text(
        "Source: hopterm\nSection: utils\nPriority: optional\n"
        "Maintainer: HopTerm contributors <noreply@github.com>\n\n"
        "Package: hopterm\nArchitecture: amd64\nDescription: HopTerm SSH terminal\n",
        encoding="utf-8",
    )
    result = _run("dpkg-shlibdeps", "-O", *binaries, cwd=tmp)
    depends = next((line.partition("=")[2] for line in result.splitlines()
                    if line.startswith("shlibs:Depends=")), "")
    if not depends:
        raise ValueError("Could not determine the shared library requirements")

    # winit and glutin load these at runtime, outside the ELF dependency list.
    runtime = (
        "libegl1", "libgl1", "libwayland-client0", "libwayland-cursor0",
        "libwayland-egl1", "libx11-6", "libx11-xcb1", "libxcb-xfixes0",
        "libxcursor1", "libxi6", "libxkbcommon0", "libxkbcommon-x11-0", "libxrandr2",
    )
    direct = {item.strip().split()[0] for item in depends.split(",")}
    return ", ".join([depends, *(lib for lib in runtime if lib not in direct)])


def _deb(stage, image, version, tmp):
    root = tmp / "package"
    doc = Path("usr/share/doc/hopterm")
    binaries = [Path("usr/bin") / name for name in ("hopterm", "hopterm-mcp", "hopterm-vpn")]
    files = {path: stage / path.name for path in binaries}
    files[Path("usr/share/pixmaps/hopterm.png")] = stage / "design/hopterm.png"
    for source in stage.rglob("*"):
        if source.is_file() and source.name not in ("hopterm", "hopterm-mcp", "hopterm-vpn"):
            files[doc / source.relative_to(stage)] = source

    for relative, source in files.items():
        dest = root / relative
        dest.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(source, dest)
        dest.chmod(0o755 if relative in binaries else 0o644)
    for binary in binaries:
        with (root / binary).open("rb") as stream:
            header = stream.read(20)
        if header[:6] != b"\x7fELF\x02\x01" or header[18:20] != b"\x3e\x00":
            raise ValueError(f"Expected an x86-64 Linux executable for {binary}")

    desktop = Path("usr/share/applications/hopterm.desktop")
    (root / desktop).parent.mkdir(parents=True)
    (root / desktop).write_text(DESKTOP, encoding="utf-8")
    _run("desktop-file-validate", root / desktop)
    files[desktop] = root / desktop
    copyright_file = doc / "copyright"
    (root / copyright_file).write_text(
        "HopTerm is available under either of the following licenses.\n\n"
        + (stage / "LICENSE-MIT").read_text(encoding="utf-8") + "\n"
        + (stage / "LICENSE-APACHE").read_text(encoding="utf-8"), encoding="utf-8",
    )
    files[copyright_file] = root / copyright_file

    # A tilde sorts before the final version under Debian's version rules.
    deb_version = version.replace("-", "~", 1)
    dependencies = _dependencies(tmp, [root / path for path in binaries])
    control = root / "DEBIAN/control"
    control.parent.mkdir(mode=0o755)
    control.write_text(
        f"Package: hopterm\nVersion: {deb_version}\nArchitecture: amd64\n"
        "Maintainer: HopTerm contributors <noreply@github.com>\n"
        "Section: utils\nPriority: optional\nHomepage: https://github.com/k4z-1337/Hopterm\n"
        f"Depends: {dependencies}\nRecommends: openssh-client, xdg-desktop-portal, xdg-utils\n"
        "Description: Desktop SSH terminal and SFTP file browser\n"
        " HopTerm includes a local terminal, remote monitoring and an optional MCP server.\n",
        encoding="utf-8",
    )
    _run("dpkg-deb", "--root-owner-group", "--build", root, image)
    for key, expected in (("Package", "hopterm"), ("Architecture", "amd64"),
                          ("Version", deb_version), ("Depends", dependencies)):
        actual = _run("dpkg-deb", "--field", image, key)
        if " ".join(actual.split()) != expected:
            raise ValueError(f"Unexpected {key} in the built Debian package")
    extracted = tmp / "extracted"
    _run("dpkg-deb", "--extract", image, extracted)
    _verify(files, extracted, binaries)


def _dmg(stage, image, version, tmp):
    volume = tmp / "volume"
    _run("ditto", stage, volume)
    (volume / "Applications").symlink_to("/Applications", target_is_directory=True)
    _disk_image("create", image, "-volname", "HopTerm", "-srcfolder", volume,
                "-fs", "HFS+", "-format", "UDZO")
    _run("hdiutil", "verify", image)
    mount = tmp / "mounted"
    mount.mkdir()
    _run("hdiutil", "attach", "-readonly", "-nobrowse", "-noautoopen",
         "-mountpoint", mount, image)
    try:
        if os.readlink(mount / "Applications") != "/Applications":
            raise ValueError("Missing Applications shortcut")
        app = mount / "HopTerm.app"
        info = plistlib.loads((app / "Contents/Info.plist").read_bytes())
        if (info.get("CFBundleExecutable") != "hopterm"
                or info.get("CFBundleShortVersionString") != version.split("-")[0]
                or info.get("CFBundlePackageType") != "APPL"
                or info.get("CFBundleIconFile") != "HopTerm.icns"
                or info.get("CFBundleIdentifier") != "io.github.mclol0.hopterm"):
            raise ValueError("Unexpected application bundle metadata")
        _digest(app / "Contents/Resources/HopTerm.icns")
        _run("codesign", "--verify", "--deep", "--strict", app)
        files = {p.relative_to(stage): p for p in stage.rglob("*") if p.is_file()}
        binaries = ["HopTerm.app/Contents/MacOS/hopterm", "hopterm-mcp", "VPN/hopterm-vpn"]
        _verify(files, mount, binaries)
        arch = {"x86_64-apple-darwin": "x86_64", "aarch64-apple-darwin": "arm64"}
        expected = arch.get(os.environ.get("TARGET"))
        for binary in binaries:
            if expected and expected not in _run("lipo", "-archs", mount / binary).split():
                raise ValueError(f"Missing {expected} architecture in {binary}")
    finally:
        _disk_image("detach", mount)


def build(stage: Path, output: Path, version: str) -> Path:
    """Publish only after re-reading the payload from the finished installer."""
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+(?:-(?:alpha|beta|rc)\.[0-9]+)?", version):
        raise ValueError("Invalid HopTerm version")
    builder = {".deb": _deb, ".dmg": _dmg}.get(output.suffix)
    if builder is None:
        raise ValueError(f"Unsupported installer format: {output.suffix}")
    stage = stage.resolve(strict=True)
    for name in ("hopterm-mcp", "README.md", "LICENSE-MIT", "LICENSE-APACHE",
                 "design/hopterm.png", "docs/mcp.md"):
        _digest(stage / name)
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output.parent.resolve()) as directory:
        tmp = Path(directory)
        image = tmp / output.name
        builder(stage, image, version, tmp)
        _digest(image)
        image.replace(output)
    return output
