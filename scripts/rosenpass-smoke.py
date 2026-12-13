"""CI only. Exercise a real Rosenpass exchange and rekey over loopback UDP.

Both disposable peers use outfile. No WireGuard device or privileges required.
"""

import hashlib
import io
import os
import platform
import shutil
import subprocess
import sys
import tarfile
import tempfile
import urllib.request
from pathlib import Path

from rosenpass_loopback import exercise


RELEASE = ("https://github.com/rosenpass/rosenpass/releases/download/v0.2.3/"
           "rosenpass-x86_64-linux-0.2.3.tar")
SHA256 = "53158a8c339e3be1a9520b91c33a9e83eab05ea49af346cdb7e6eec522f2318b"


def install(directory):
    with urllib.request.urlopen(RELEASE, timeout=45) as response:
        archive = response.read(8 * 1024 * 1024 + 1)
    if hashlib.sha256(archive).hexdigest() != SHA256:
        raise RuntimeError("Rosenpass release checksum mismatch")

    # Never use an archive path, link or permission as an extraction target.
    binary = directory / "rosenpass"
    with tarfile.open(fileobj=io.BytesIO(archive), mode="r:") as tar:
        member = tar.getmember("bin/rosenpass")
        if not member.isfile() or not 0 < member.size <= len(archive):
            raise RuntimeError("Unexpected Rosenpass archive member")
        with tar.extractfile(member) as source, binary.open("xb") as target:
            shutil.copyfileobj(source, target)
    binary.chmod(0o700)
    return binary


def main():
    if (os.environ.get("CI") != "true" or sys.platform != "linux"
            or platform.machine() != "x86_64" or os.geteuid() == 0):
        raise SystemExit("Run in an unprivileged Linux x86_64 CI job.")

    os.umask(0o077)
    with tempfile.TemporaryDirectory(prefix="hopterm-rosenpass-") as tmp:
        directory = Path(tmp).resolve()
        exercise(install(directory))


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
        message = str(error).replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")
        print(f"::error title=Rosenpass exchange::{message}", file=sys.stderr)
        sys.exit(1)
