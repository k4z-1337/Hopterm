"""Build Rosenpass and WireGuard as the current user. Install just four root-owned executables."""
import argparse
import os
from pathlib import Path
import platform
import shutil
import stat
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
PARENT = Path("/Library/PrivilegedHelperTools")
HELPER = PARENT / "io.github.mclol0.hopterm.vpn"
TOOLS = PARENT / "io.github.mclol0.hopterm.vpn-tools"
NAMES = ["wg", "wireguard-go", "rosenpass"]


def check(path, directory):
    info = path.lstat()
    expected = stat.S_ISDIR if directory else stat.S_ISREG
    if (not expected(info.st_mode) or info.st_uid != 0 or info.st_mode & 0o6022
            or not directory and info.st_nlink != 1):
        raise RuntimeError(f"Refusing to use an unsafe installation path: {path}")


def verify(path):
    info = path.lstat()
    if not stat.S_ISREG(info.st_mode) or info.st_mode & 0o6022 or not info.st_mode & 0o100:
        raise RuntimeError(f"Expected a trusted executable at {path}")
    subprocess.run(["/usr/bin/lipo", path, "-verify_arch", platform.machine()], check=True)
    subprocess.run(["/usr/bin/codesign", "--verify", "--strict", path], check=True)


def install(helper, built, ci):
    sudo = ["/usr/bin/sudo"] + (["-n"] if ci else [])
    sources = [(helper, HELPER)] + [(built / name, TOOLS / name) for name in NAMES]
    for src, _ in sources:
        verify(src)
    check(PARENT.parent, True)
    if not ci:
        print("Administrator approval installs the VPN helper and tools in", PARENT)
        print("Disconnect any running HopTerm VPN before continuing.")
        if input("Install for this Mac? [y/N] ").strip().lower() != "y":
            raise SystemExit("Installation cancelled")
    install_command = sudo + ["/usr/bin/install", "-m", "0755", "-o", "root", "-g", "wheel"]
    for path in (PARENT, TOOLS):
        if not os.path.lexists(path):
            subprocess.run(install_command + ["-d", path], check=True)
        check(path, True)
    for _, dest in sources:
        if os.path.lexists(dest):
            check(dest, False)
            if ci:
                raise RuntimeError(f"Expected a fresh test machine, found {dest}")
    subprocess.run(sudo + ["/bin/test", "!", "-e", "/private/var/run/hopterm-vpn/session"],
                   check=True)
    for src, dest in reversed(sources):
        subprocess.run(install_command + [src, dest], check=True)
        check(dest, False)
    print("Ready. Open Tools → WireGuard VPN and select a previously verified Linux SSH session.")


def build(folder):
    for tool in ("cargo", "go", "cmake", "pkg-config", "xcrun"):
        if not shutil.which(tool):
            raise RuntimeError(f"Install {tool} before running setup. See docs/vpn.md.")
    subprocess.run([sys.executable, HERE / "wireguard-macos.py", "--directory", folder], check=True)
    rp = folder / "rosenpass"
    subprocess.run([sys.executable, HERE / "rosenpass-macos.py", "--output", rp], check=True)
    subprocess.run(["/usr/bin/codesign", "--force", "--sign", "-", rp], check=True)


def main():
    if sys.platform != "darwin" or os.geteuid() == 0 or sys.version_info < (3, 11):
        raise SystemExit("Run this on macOS as your regular user with Python 3.11 or later.")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--helper", type=Path, default=HERE / "hopterm-vpn")
    parser.add_argument("--verify-only", action="store_true", help="check the helper without installing")
    parser.add_argument("--ci-built", type=Path, help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.verify_only:
        verify(args.helper.absolute())
        print("VPN helper verified for", platform.machine())
        return
    if args.ci_built:
        if os.environ.get("GITHUB_ACTIONS") != "true":
            raise SystemExit("Prebuilt test inputs are restricted to CI.")
        install(args.helper.absolute(), args.ci_built.resolve(), True)
    else:
        verify(args.helper.absolute())
        print("Building native VPN tools. Nothing is installed until you confirm.")
        with tempfile.TemporaryDirectory(prefix="hopterm-setup-") as temp:
            folder = Path(temp).resolve()
            build(folder)
            install(args.helper.absolute(), folder, False)


if __name__ == "__main__":
    main()
