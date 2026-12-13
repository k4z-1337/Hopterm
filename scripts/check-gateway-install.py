"""Check the real gateway installer on a clean GitHub-hosted Ubuntu VM only."""

import hashlib
import json
import os
from pathlib import Path
import platform
import re
import stat
import shutil
import subprocess
import sys


SCRIPTS = Path(__file__).resolve().parents[1] / "crates/hopterm-ssh/src/gateway"
HELPER = Path("/usr/bin/hopterm-vpn")
ROSENPASS = Path("/usr/local/bin/rosenpass")
FORWARDING = Path("/proc/sys/net/ipv4/ip_forward")
# Pin the extracted binaries independently of the installer and its downloads.
EXPECTED = {
    HELPER: "d8c7a33d95d0dc5e15ce541de6ef7885c2fb7ec1066f49684afb5eac6193b1b1",
    ROSENPASS: "76eab37359084d11c4abd4f3ed9d0e1994db5b6b3bdf7b4744f082ec410a103b",
}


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


def install(expected="installed"):
    output = run("Setup", "sudo", "-n", "/bin/bash", "-c",
                 (SCRIPTS / "install.sh").read_text(), "hopterm-install", "keep", timeout=360)
    if output != expected + "\n":
        code = output.strip() if re.fullmatch(r"error [A-Z_]+\n", output) else "unexpected reply"
        raise RuntimeError(f"Expected {expected}, got {code}")


def preflight(installed, forwarding):
    output = run("Preflight", "/bin/sh", "-c", (SCRIPTS / "check.sh").read_text())
    present = str(int(installed))
    def tool(name):
        path = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"
        return 1 if installed or shutil.which(name, path=path) else 0
    flags = f"{present} {tool('wg')} {present} {tool('nft')} {tool('ip')} {forwarding} 1 {present}"
    if output != f"ready ubuntu-24.04 {flags}\n":
        safe = re.fullmatch(r"(?:ready ubuntu-24\.04(?: [01]){8}|error [a-z_]+)\n", output)
        detail = output.strip() if safe else "unexpected reply"
        raise RuntimeError(f"Incorrect preflight (installed={installed}): {detail}")


def verify():
    files = []
    for path, digest in EXPECTED.items():
        info = path.lstat()
        if (not stat.S_ISREG(info.st_mode) or info.st_uid != 0 or info.st_gid != 0
                or stat.S_IMODE(info.st_mode) != 0o755
                or hashlib.sha256(path.read_bytes()).hexdigest() != digest):
            raise RuntimeError(f"Unexpected gateway binary or permissions at {path}")
        files.append((info.st_ino, info.st_mtime_ns))
    if run("Status", "sudo", "-n", HELPER, "gateway-status") != "Stopped\n":
        raise RuntimeError("Installing software must not start a tunnel")
    identity = json.loads(run("Prepare keys", "sudo", "-n", HELPER, "gateway-identity"))
    if set(identity) != {"wg", "rp"} or (len(identity["wg"]), len(identity["rp"])) != (44, 698880):
        raise RuntimeError("Unexpected public identity format")
    return files, identity


def main():
    if (os.getenv("GITHUB_ACTIONS") != "true" or os.getenv("RUNNER_ENVIRONMENT") != "github-hosted"
            or os.getenv("HOPTERM_TEST_GATEWAY_INSTALL") != "1" or sys.platform != "linux"
            or platform.machine() != "x86_64" or os.geteuid() == 0):
        raise RuntimeError("Requires a disposable GitHub-hosted x86_64 Linux runner")
    if any(os.path.lexists(path) for path in (*EXPECTED, "/etc/hopterm-vpn", "/run/hopterm-vpn")):
        raise RuntimeError("Expected a fresh machine")
    # Hosted images give the runner write access to /usr/local/bin. Require
    # rejection there first. Run the install test inside a private mount
    # namespace with an empty, root-owned directory like a clean server.
    if os.getenv("HOPTERM_GATEWAY_NAMESPACE") != "1":
        info = Path("/usr/local/bin").lstat()
        if info.st_uid != 0 or info.st_mode & 0o022:
            install("error CONFLICT")
            print("::notice::Refused unsafe installation directory")
        return subprocess.run([
            "sudo", "-n", "unshare", "--mount", "--propagation", "private", "/bin/bash", "-ec",
            'mount -t tmpfs -o mode=0755 tmpfs /usr/local/bin; '
            'exec sudo -u "$SUDO_USER" env GITHUB_ACTIONS=true RUNNER_ENVIRONMENT=github-hosted '
            'HOPTERM_TEST_GATEWAY_INSTALL=1 HOPTERM_GATEWAY_NAMESPACE=1 '
            '/usr/bin/python3 scripts/check-gateway-install.py',
        ], check=True)
    # A platform-level permission change must not make the symlink test pass spuriously.
    for directory in ("/usr", "/usr/bin", "/usr/sbin", "/usr/local", "/usr/local/bin",
                      "/usr/local/sbin"):
        if os.path.lexists(directory):
            info = Path(directory).lstat()
            if not stat.S_ISDIR(info.st_mode) or info.st_uid != 0 or info.st_mode & 0o022:
                raise RuntimeError(f"Untrusted directory on runner: {directory}")
    forwarding = FORWARDING.read_text().strip()
    preflight(False, forwarding)

    marker = "/run/hopterm-installer-dangling-test"
    run("Stage symlink", "sudo", "-n", "ln", "-sT", marker, HELPER)
    install("error CONFLICT")
    if not HELPER.is_symlink() or os.readlink(HELPER) != marker:
        raise RuntimeError("Setup replaced a conflicting gateway file")
    run("Remove test symlink", "sudo", "-n", "unlink", HELPER)
    print("::notice::Gateway setup refused a dangling symlink")

    install()
    preflight(True, forwarding)
    first = verify()
    install()
    if verify() != first:
        raise RuntimeError("Repeated setup replaced a binary or changed a public identity")
    if FORWARDING.read_text().strip() != forwarding or Path("/sys/class/net/ht-vpn0").exists():
        raise RuntimeError("Setup changed forwarding or created a VPN interface")
    print("::notice::Verified setup, executable hashes, status, key preparation and repeat setup")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, RuntimeError) as error:
        message = str(error).replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")
        print(f"::error title=Gateway installation::{message}", file=sys.stderr)
        sys.exit(1)
