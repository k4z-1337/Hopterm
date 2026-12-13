"""Package the native Cargo build. CI sets TARGET, GITHUB_SHA and optional VERSION."""

import hashlib
import json
import os
import plistlib
import re
import shutil
import subprocess
import tempfile
import zipfile
from pathlib import Path

import notices

ROOT = Path(__file__).resolve().parents[1]
TARGETS = {
    "x86_64-pc-windows-msvc": "zip",
    "x86_64-unknown-linux-gnu": "gztar",
    "aarch64-apple-darwin": "gztar",
    "x86_64-apple-darwin": "gztar",
}


def mac_bundle(stage, binary, version):
    """Build an ad hoc signed bundle without a developer identity or notarization."""
    app = stage / "HopTerm.app"
    contents = app / "Contents"
    resources = contents / "Resources"
    resources.mkdir(parents=True)
    (contents / "MacOS").mkdir()
    shutil.copy2(binary, contents / "MacOS" / "hopterm")
    info = {
        "CFBundleExecutable": "hopterm",
        "CFBundleIconFile": "HopTerm.icns",
        "CFBundleIdentifier": "io.github.mclol0.hopterm",
        "CFBundleInfoDictionaryVersion": "6.0",
        "CFBundleName": "HopTerm",
        "CFBundlePackageType": "APPL",
        "CFBundleShortVersionString": version.split("-")[0],
        "CFBundleVersion": os.environ.get("GITHUB_RUN_NUMBER", "1"),
        "NSHighResolutionCapable": True,
    }
    (contents / "Info.plist").write_bytes(plistlib.dumps(info))
    icons = stage.parent / "HopTerm.iconset"
    icons.mkdir()
    for points in (16, 32, 128, 256, 512):
        for scale, suffix in ((1, ""), (2, "@2x")):
            px = str(points * scale)
            output = icons / f"icon_{points}x{points}{suffix}.png"
            subprocess.run(
                ["sips", "-z", px, px, stage / "design/hopterm.png", "--out", output],
                check=True,
            )
    subprocess.run(
        ["iconutil", "-c", "icns", "-o", resources / "HopTerm.icns", icons], check=True
    )
    subprocess.run(["codesign", "--force", "--sign", "-", "--timestamp=none", app], check=True)
    subprocess.run(["codesign", "--verify", "--strict", app], check=True)


NUMBER = r"(?:0|[1-9][0-9]*)"
VERSION = re.compile(rf"{NUMBER}\.{NUMBER}\.{NUMBER}(?:-(?:alpha|beta|rc)\.{NUMBER})?")


def package_tag(version, requested, sha):
    if requested:
        if requested != version or not VERSION.fullmatch(requested):
            raise ValueError("Expected the exact Cargo release version")
        return f"v{version}"
    if not sha or not re.fullmatch(r"[0-9a-f]{40}", sha):
        raise ValueError("Expected a commit SHA")
    return f"snapshot-{sha[:12]}"


def archive(target, version, release_dir, dist):
    kind = TARGETS[target]
    tag = package_tag(version, os.environ.get("VERSION"), os.environ.get("GITHUB_SHA"))
    name = f"hopterm-{tag}-{target}"
    dist.mkdir(parents=True, exist_ok=True)
    ext = ".exe" if kind == "zip" else ""
    desktop = release_dir / f"hopterm{ext}"
    mcp = release_dir / f"hopterm-mcp{ext}"
    for binary in (desktop, mcp):
        if not binary.is_file() or not binary.stat().st_size or not os.access(binary, os.X_OK):
            raise ValueError(f"Missing executable {binary}")

    with tempfile.TemporaryDirectory() as tmp:
        stage = Path(tmp) / name
        (stage / "design").mkdir(parents=True)
        (stage / "docs").mkdir()
        for file in ("LICENSE-MIT", "LICENSE-APACHE", "README.md", "design/hopterm.png",
                     "design/sync.png", "design/sync-restore.png", "design/explorer-settings.png",
                     "design/desktop.png", "design/light.png", "design/split.png", "design/editor.png",
                     "design/tunnels.png", "design/resume.png", "design/copy-to-server.png",
                     "docs/workspace.md", "docs/tunnels.md", "docs/vpn.md", "docs/mcp.md", "docs/backup.md", "docs/security.md",
                     "docs/terminal.md", "docs/transfers.md", "docs/resources.md", "docs/releases.md",
                     "docs/compatibility.md", "docs/architecture.md", "docs/roadmap.md",
                     "docs/mobaxterm.md"):
            shutil.copyfile(ROOT / file, stage / file)
        (stage / notices.FILENAME).write_bytes(notices.generate(target))
        shutil.copy2(mcp, stage)
        if target.endswith("-apple-darwin"):
            mac_bundle(stage, desktop, version)
        else:
            shutil.copy2(desktop, stage)
        portable = Path(shutil.make_archive(str(dist / name), kind, root_dir=tmp, base_dir=name))
        if kind == "zip":
            # The optional admin kit belongs only to the portable ZIP. Keep it
            # out of the per-user installer staging directory entirely.
            with zipfile.ZipFile(portable, "a", zipfile.ZIP_DEFLATED) as archive_file:
                for file in ("hopterm-vpn.exe", "rosenpass.exe", "ROSENPASS-NOTICES.txt"):
                    source = release_dir / file
                    if source.is_symlink() or not source.is_file() or not source.stat().st_size:
                        raise ValueError(f"Invalid Windows VPN kit file: {source}")
                    archive_file.write(source, f"{name}/VPN/{file}")
            from windows_installer import build
            installer = dist / f"{name}-setup.exe"
        else:
            from unix_installer import build
            installer = dist / (name + (".dmg" if target.endswith("darwin") else ".deb"))
        if installer.suffix == ".deb":
            # Install the admin helper in a root-owned system path only.
            shutil.copy2(release_dir / "hopterm-vpn", stage)
        elif installer.suffix == ".dmg":
            # The automatic updater never stages system helpers.
            kit = stage / "VPN"
            kit.mkdir()
            helper = shutil.copy2(release_dir / "hopterm-vpn", kit)
            subprocess.run(["/usr/bin/codesign", "--force", "--sign", "-", helper], check=True)
            for script in ("setup-macos-vpn.py", "rosenpass-macos.py",
                           "rosenpass_loopback.py", "wireguard-macos.py"):
                shutil.copy2(ROOT / "scripts" / script, kit)
        build(stage, installer, version)
        checks = dist / f"{name}.sha256"
        manifest = ""
        for artifact in [portable, installer]:
            if not artifact.is_file() or artifact.stat().st_size == 0:
                raise RuntimeError(f"Empty package: {artifact.name}")
            manifest += f"{hashlib.sha256(artifact.read_bytes()).hexdigest()}  {artifact.name}\n"
        checks.write_bytes(manifest.encode("ascii"))
        return manifest


if __name__ == "__main__":
    metadata = json.loads(subprocess.check_output(
        ["cargo", "+stable", "metadata", "--locked", "--format-version", "1", "--no-deps"],
        cwd=ROOT,
    ))
    desktop = next(p for p in metadata["packages"] if p["name"] == "hopterm")
    binaries = Path(metadata["target_directory"]) / "release"
    print(archive(os.environ["TARGET"], desktop["version"], binaries, ROOT / "dist"))
