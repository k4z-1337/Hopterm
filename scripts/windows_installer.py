"""Build a per-user NSIS installer after testing an isolated, unregistered variant."""

import filecmp
import os
import re
import shutil
import stat
import subprocess
import tempfile
from pathlib import Path

import notices


SCRIPT = Path(__file__).with_name("installer.nsi").resolve()
FILES = ("hopterm.exe", "hopterm-mcp.exe", "README.md", "LICENSE-MIT", "LICENSE-APACHE",
         notices.FILENAME)


def _compiler() -> Path:
    for root in ("ProgramFiles(x86)", "ProgramFiles"):
        if root in os.environ:
            candidate = Path(os.environ[root]) / "NSIS" / "makensis.exe"
            if candidate.is_file():
                return candidate
    if program := shutil.which("makensis.exe"):
        return Path(program).resolve()
    raise FileNotFoundError("Install NSIS 3 to build the Windows installer")


def _payload(stage: Path, work: Path) -> list[Path]:
    """Generate symmetric File/Delete lists. Never put arbitrary paths into NSIS."""
    paths = [Path(name) for name in FILES]
    paths.extend(sorted(stage_file.relative_to(stage)
                        for pattern in ("docs/*.md", "design/*.png")
                        for stage_file in stage.glob(pattern)))
    install = ["!macro InstallPayload"]
    remove = ["!macro RemovePayload"]
    current = None
    for relative in paths:
        source = stage / relative
        if (not re.fullmatch(r"[a-zA-Z0-9_-][a-zA-Z0-9_.-]*", relative.name)
                or not source.resolve().is_relative_to(stage)
                or not source.is_file() or not source.stat().st_size):
            raise ValueError(f"Invalid installer file: {relative}")
        target = work / "payload" / relative
        target.parent.mkdir(exist_ok=True, parents=True)
        shutil.copyfile(source, target)
        if current != relative.parent:
            current = relative.parent
            suffix = "\\" + str(current) if current.parts else ""
            install.append(f'  SetOutPath "$INSTDIR{suffix}"')
        install.append(f'  File "payload\\{relative}"')
        remove.append(f'  Delete "$INSTDIR\\{relative}"')
    contents = [*install, "!macroend", *remove, "!macroend", ""]
    (work / "payload.nsh").write_text("\n".join(contents), encoding="ascii")
    return paths


def _smoke(work: Path, env: dict[str, str], files: list[Path], version: str) -> None:
    # Only ever run the binary compiled with SMOKE. The distribution build
    # doesn't exist yet. Its registry and shortcut code is absent here.
    setup = work / "test-setup.exe"
    installed = work / "HopTerm Test"
    unrelated = installed / "notes.txt"
    other = installed / "docs" / "my-notes.md"

    def install():
        subprocess.run([setup, "/S"], cwd=work, env=env, check=True, timeout=90)
        for path in files:
            if not filecmp.cmp(work / "payload" / path, installed / path, shallow=False):
                raise RuntimeError(f"Incorrect installed contents for {path}")
        marker = (installed / "HopTerm.install").read_bytes().replace(b"\x00", b"")
        if b"Version=" + version.encode("ascii") not in marker:
            raise RuntimeError("Installer version mismatch")

    install()
    other.parent.mkdir(exist_ok=True)
    for note in (unrelated, other):
        note.write_bytes(b"Unrelated user file")
    (installed / "HopTerm.install").write_text(
        "[HopTerm]\nOwner=io.github.mclol0.hopterm\nVersion=0.0.0\n", encoding="ascii"
    )
    for name in FILES:
        (installed / name).write_bytes(b"Prior version")
    # Simulate a non-writable MCP binary. Setup must check both executables
    # before changing either one, so the previous installation stays usable.
    blocked = installed / "hopterm-mcp.exe"
    blocked.chmod(stat.S_IREAD)
    try:
        refused = subprocess.run([setup, "/S"], cwd=work, env=env, timeout=90)
        if refused.returncode != 2 or any(
            (installed / name).read_bytes() != b"Prior version" for name in FILES
        ):
            raise RuntimeError("Setup did not protect the previous installation")
    finally:
        blocked.chmod(stat.S_IWRITE)
    install()
    # Run a copy with NSIS's synchronous uninstall switch so deletion and
    # process termination have both completed before inspecting the directory.
    runner = work / "test-remove.exe"
    shutil.copyfile(installed / "Uninstall.exe", runner)
    subprocess.run(f'"{runner}" /S _?={installed}', executable=runner, cwd=work,
                   env=env, check=True, timeout=90)
    # After uninstall the directory belongs solely to the user. A fresh
    # installer must refuse this location without touching any of its files.
    refused = subprocess.run([setup, "/S"], cwd=work, env=env, timeout=90)
    if refused.returncode != 3:
        raise RuntimeError("Setup did not reject an unrecognized installation folder")
    remaining = {path for path in installed.rglob("*") if path.is_file()}
    if remaining != {unrelated, other} or any(
        note.read_bytes() != b"Unrelated user file" for note in remaining
    ):
        raise RuntimeError("Setup left package files or changed unrelated data")


def build(stage: Path, output: Path, version: str) -> None:
    """Compile and verify the Windows setup executable. Requires NSIS 3."""
    if os.name != "nt":
        raise OSError("The Windows installer must be built on Windows")
    match = re.fullmatch(r"(\d+)\.(\d+)\.(\d+)(?:-(?:alpha|beta|rc)\.(\d+))?", version, re.ASCII)
    if not match or any(int(value) > 65535 for value in match.groups("0")):
        raise ValueError("Expected a Windows-compatible HopTerm version")
    compiler = _compiler()
    stage = stage.resolve(strict=True)
    output = output.absolute()
    output.parent.mkdir(parents=True, exist_ok=True)

    with tempfile.TemporaryDirectory(prefix="hopterm-nsis-", dir=output.parent) as tmp:
        work = Path(tmp)
        env = dict(os.environ, TEMP=tmp, TMP=tmp, TMPDIR=tmp)
        files = _payload(stage, work)
        args = [compiler, "/NOCONFIG", "/NOCD", "/V2", "/WX", f"/DVERSION={version}",
                "/DNUMERIC_VERSION=" + ".".join(match.groups("0"))]
        # Reuse the multi-size Windows icon emitted by the desktop build.
        target = Path(os.environ.get("CARGO_TARGET_DIR", SCRIPT.parents[1] / "target"))
        icons = [*target.glob("release/build/hopterm-*/out/hopterm.ico"),
                 *target.glob("release/build/hopterm/*/out/hopterm.ico")]
        if icons:
            shutil.copyfile(max(icons, key=lambda p: p.stat().st_mtime), work / "hopterm.ico")
            args.append("/DAPP_ICON")
        subprocess.run([*args, "/DSMOKE", SCRIPT], cwd=work, env=env, check=True, timeout=180)
        _smoke(work, env, files, version)
        subprocess.run([*args, SCRIPT], cwd=work, env=env, check=True, timeout=180)
        (work / "HopTerm-installer.exe").replace(output)
    print(f"Verified isolated install, upgrade and removal. Built {output.name}")
