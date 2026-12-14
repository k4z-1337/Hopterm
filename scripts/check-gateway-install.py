"""Exercise the packaged gateway in a disposable GitHub-hosted Ubuntu VM."""

import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import stat
import subprocess
import sys
import tempfile


ROOT = Path(__file__).resolve().parents[1]
SCRIPTS = ROOT / "crates/hopterm-ssh/src/gateway"
PACKAGE_URL = ("https://github.com/mclol0/Hopterm/releases/download/v1.6.2/"
               "hopterm-v1.6.2-x86_64-unknown-linux-gnu.deb")
PRIVATE = Path("/usr/lib/hopterm/gateway")
HELPER = PRIVATE / "hopterm-vpn"
STAMP = PRIVATE / "helper.sha256"
ROSENPASS = PRIVATE / "rosenpass"
ROSE_HASH = "76eab37359084d11c4abd4f3ed9d0e1994db5b6b3bdf7b4744f082ec410a103b"
GLOBAL = (Path("/usr/bin/hopterm-vpn"), Path("/usr/local/bin/rosenpass"))
FORWARDING = Path("/proc/sys/net/ipv4/ip_forward")


def run(label, *command, timeout=30):
    # Keep embedded commands, identity data and remote diagnostics out of CI logs.
    try:
        result = subprocess.run(command, capture_output=True, text=True,
                                stdin=subprocess.DEVNULL, timeout=timeout)
    except subprocess.TimeoutExpired:
        raise RuntimeError(f"{label} timed out") from None
    if result.returncode:
        raise RuntimeError(f"{label} exited {result.returncode}")
    return result.stdout


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def package():
    override = os.getenv("HOPTERM_TEST_PACKAGE")
    if override:
        path = Path(override)
    else:
        path, = (ROOT / "dist").glob("hopterm-*-x86_64-unknown-linux-gnu.deb")
    if not path.is_absolute() or path.is_symlink() or not path.is_file() or path.suffix != ".deb":
        raise RuntimeError("Expected a local .deb with an absolute path")
    return path


def fixture(deb):
    # Test this build before publication. Only this in-memory copy can fetch a
    # file URL. Redirects stay HTTPS-only and the real Rosenpass download runs.
    source = (SCRIPTS / "install.sh").read_text()
    if source.count(PACKAGE_URL) != 1 or source.count("--proto '=https'") != 1:
        raise RuntimeError("Review the gateway download fixture after installer changes")
    source = source.replace(PACKAGE_URL, deb.as_uri()).replace("--proto '=https'", "--proto '=https,file'")
    with tempfile.TemporaryDirectory() as directory:
        run("Extract package", "dpkg-deb", "--extract", deb, directory)
        helper = Path(directory) / "usr/bin/hopterm-vpn"
        if not stat.S_ISREG(helper.lstat().st_mode):
            raise RuntimeError("Expected a regular packaged helper")
        return source, digest(deb), digest(helper)


def install(script, checksum, expected="installed"):
    output = run("Setup", "sudo", "-n", "/bin/bash", "-c",
                 script, "hopterm-install", "keep", checksum, timeout=360)
    if output != expected + "\n":
        code = output.strip() if re.fullmatch(r"error [A-Z_]+\n", output) else "unexpected reply"
        raise RuntimeError(f"Expected {expected}, got {code}")


def preflight(installed, forwarding):
    script = (SCRIPTS / "check.sh").read_text()
    route = run("Route", "/bin/sh", "-c", script, "hopterm-route")
    if route != ("private\n" if installed else "missing\n"):
        raise RuntimeError(f"Wrong gateway route (installed={installed})")
    output = run("Preflight", "/bin/sh", "-c", script)
    present = str(int(installed))
    wg, nft, ip = (int(installed or bool(shutil.which(tool, path="/usr/sbin:/usr/bin")))
                   for tool in ("wg", "nft", "ip"))
    # The disposable host runs no other WireGuard or Rosenpass listener, and
    # the freshly installed helper answers the unprivileged capability probe.
    flags = f"{present} {wg} {present} {nft} {ip} {forwarding} 1 {present} - {present}"
    if output != f"ready ubuntu-24.04 {flags}\n":
        safe = re.fullmatch(r"(?:ready ubuntu-24\.04(?: [01]){8} (?:-|518[2-9][0-9](?:,518[2-9][0-9])*) [01]|error [A-Za-z_]+)\n", output)
        detail = output.strip() if safe else "unexpected reply"
        raise RuntimeError(f"Incorrect preflight (installed={installed}): {detail}")


def snapshot(path, expected, mode=0o755):
    info = path.lstat()
    if (not stat.S_ISREG(info.st_mode) or info.st_uid != 0 or info.st_gid != 0
            or stat.S_IMODE(info.st_mode) != mode or digest(path) != expected):
        raise RuntimeError(f"Unexpected content or permissions at {path}")
    return info.st_ino, info.st_mtime_ns


def verify(helper_hash):
    stamp_hash = hashlib.sha256((helper_hash + "\n").encode()).hexdigest()
    files = (snapshot(HELPER, helper_hash), snapshot(ROSENPASS, ROSE_HASH),
             snapshot(STAMP, stamp_hash, 0o644))
    if run("Status", "sudo", "-n", HELPER, "gateway-status") != "Stopped\n":
        raise RuntimeError("Installing software must not start a tunnel")
    identity = json.loads(run("Prepare keys", "sudo", "-n", HELPER, "gateway-identity"))
    if set(identity) != {"wg", "rp"} or (len(identity["wg"]), len(identity["rp"])) != (44, 698880):
        raise RuntimeError("Unexpected public identity format")
    return files, identity


def isolated_runner(deb):
    # Match a server with UNKNOWN:UNKNOWN, mode 0755 on /usr/local/bin.
    # All mounts vanish with the namespace. Never change the host directory.
    import grp
    import pwd
    for lookup in (pwd.getpwuid, grp.getgrgid):
        try:
            lookup(219876)
        except KeyError:
            continue
        raise RuntimeError("Fixture UID or GID is already assigned")
    subprocess.run([
        "sudo", "-n", "unshare", "--mount", "--propagation", "private", "/bin/bash", "-ec",
        'mount -t tmpfs -o uid=219876,gid=219876,mode=0755,nodev,nosuid tmpfs /usr/local/bin; '
        'exec sudo -u "$SUDO_USER" env GITHUB_ACTIONS=true RUNNER_ENVIRONMENT=github-hosted '
        'HOPTERM_TEST_GATEWAY_INSTALL=1 HOPTERM_GATEWAY_NAMESPACE=1 HOPTERM_TEST_PACKAGE="$1" '
        '/usr/bin/python3 scripts/check-gateway-install.py',
        "hopterm-ci", deb,
    ], cwd=ROOT, check=True)


def main():
    if (os.getenv("GITHUB_ACTIONS") != "true" or os.getenv("RUNNER_ENVIRONMENT") != "github-hosted"
            or os.getenv("HOPTERM_TEST_GATEWAY_INSTALL") != "1" or sys.platform != "linux"
            or platform.machine() != "x86_64" or os.geteuid() == 0):
        raise RuntimeError("Requires a disposable GitHub-hosted x86_64 Linux runner")
    deb = package()
    if os.getenv("HOPTERM_GATEWAY_NAMESPACE") != "1":
        return isolated_runner(deb)
    info = Path("/usr/local/bin").lstat()
    if (info.st_uid, info.st_gid, stat.S_IMODE(info.st_mode)) != (219876, 219876, 0o755):
        raise RuntimeError("Missing unknown-owner fixture")
    if any(os.path.lexists(p) for p in (*GLOBAL, PRIVATE, "/etc/hopterm-vpn", "/run/hopterm-vpn")):
        raise RuntimeError("Expected a fresh machine")
    script, checksum, helper_hash = fixture(deb)
    forwarding = FORWARDING.read_text().strip()
    preflight(False, forwarding)
    install(script, "0" * 64, "error HASH")
    if any(os.path.lexists(p) for p in (HELPER, STAMP, ROSENPASS)):
        raise RuntimeError("Bad package checksum left a partial installation")
    print("::notice::Package digest rejected before publishing any executable")

    run("Stage directory", "sudo", "-n", "install", "-d", "-m", "0755", PRIVATE)
    marker = "/run/hopterm-installer-dangling-test"
    run("Stage symlink", "sudo", "-n", "ln", "-sT", marker, HELPER)
    install(script, checksum, "error HELPER_TYPE")
    if not HELPER.is_symlink() or os.readlink(HELPER) != marker:
        raise RuntimeError("Setup replaced a conflicting symlink")
    run("Remove test symlink", "sudo", "-n", "unlink", HELPER)

    sentinel = Path("/usr/bin/false")
    sentinel_hash = digest(sentinel)
    for path in (*GLOBAL, HELPER):
        run("Stage sentinel", "sudo", "-n", "install", "-m", "0755", sentinel, path)
    before = {path: snapshot(path, sentinel_hash) for path in (*GLOBAL, HELPER)}
    # Provide the expected stamp so this exercises a digest mismatch, not an
    # incomplete installation that lacks its stamp.
    with tempfile.NamedTemporaryFile() as stamp:
        stamp.write((helper_hash + "\n").encode())
        stamp.flush()
        run("Stage test stamp", "sudo", "-n", "install", "-m", "0644", stamp.name, STAMP)
    install(script, checksum, "error HELPER_HASH")
    if snapshot(HELPER, sentinel_hash) != before[HELPER]:
        raise RuntimeError("Setup replaced an unrecognized helper")
    run("Remove private sentinel", "sudo", "-n", "unlink", HELPER)
    run("Remove test stamp", "sudo", "-n", "unlink", STAMP)
    run("Remove empty test directory", "sudo", "-n", "rmdir", PRIVATE)
    print("::notice::Gateway setup rejected a dangling symlink and incorrect helper hash")

    preflight(False, forwarding)
    install(script, checksum)
    preflight(True, forwarding)
    first = verify(helper_hash)
    for path in GLOBAL:
        if snapshot(path, sentinel_hash) != before[path]:
            raise RuntimeError("Gateway setup changed a global tool")
        run("Remove global sentinel", "sudo", "-n", "unlink", path)
    print("::notice::Private gateway worked with conflicting global files and unknown directory owner")

    install(script, checksum)
    preflight(True, forwarding)
    if verify(helper_hash) != first or any(os.path.lexists(p) for p in GLOBAL):
        raise RuntimeError("Repeated setup replaced a file or changed a public identity")
    if FORWARDING.read_text().strip() != forwarding or Path("/sys/class/net/ht-vpn0").exists():
        raise RuntimeError("Setup changed forwarding or created a VPN interface")
    print("::notice::Verified private hashes, status, repeat setup and key reuse without global tools")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, RuntimeError) as error:
        message = str(error).replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")
        print(f"::error title=Gateway installation::{message}", file=sys.stderr)
        sys.exit(1)
