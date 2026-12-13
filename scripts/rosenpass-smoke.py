"""CI only. Exercise a real Rosenpass exchange and rekey over loopback UDP.

Both disposable peers use outfile. No WireGuard device or privileges required.
"""

import base64
import binascii
import hashlib
import io
import os
import platform
import shutil
import socket
import subprocess
import sys
import tarfile
import tempfile
import time
import urllib.request
from contextlib import contextmanager
from pathlib import Path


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


@contextmanager
def peer(binary, options, own, other, listen, endpoint=None):
    args = [binary, "exchange", "secret-key", own + ".sec", "public-key", own + ".pub",
            "listen", listen, "peer", "public-key", other + ".pub"]
    if endpoint:
        args.extend(["endpoint", endpoint])
    args.extend(["outfile", own + ".psk"])
    process = subprocess.Popen(args, **options)
    try:
        yield process
    finally:
        process.terminate()
        try:
            process.wait(timeout=3)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()


def psk_digest(path):
    # Rosenpass truncates and rewrites outfile. Ignore incomplete observations.
    try:
        encoded = path.read_bytes().strip()
        if len(encoded) != 44:
            return None
        key = base64.b64decode(encoded, validate=True)
    except (FileNotFoundError, binascii.Error):
        return None
    if len(key) != 32 or key == bytes(32):
        return None
    return hashlib.sha256(key).digest()


def verify(directory, server, client):
    # The responder normally initiates the next handshake after 120 seconds.
    deadline = time.monotonic() + 210
    first = None
    while time.monotonic() < deadline:
        if server.poll() is not None or client.poll() is not None:
            raise RuntimeError("Rosenpass peer exited before rekey verification")
        current = psk_digest(directory / "server.psk")
        if current is not None and current == psk_digest(directory / "client.psk"):
            if first is None:
                first = current
                print("Rosenpass peers agreed on an initial key. Waiting for rekey.", flush=True)
            elif current != first:
                print("Rosenpass peers agreed on a distinct replacement key.")
                return
        time.sleep(0.25)
    raise RuntimeError("Timed out waiting for two matching Rosenpass key generations")


def main():
    if (os.environ.get("CI") != "true" or sys.platform != "linux"
            or platform.machine() != "x86_64" or os.geteuid() == 0):
        raise SystemExit("Run in an unprivileged Linux x86_64 CI job.")

    os.umask(0o077)
    with tempfile.TemporaryDirectory(prefix="hopterm-rosenpass-") as tmp:
        directory = Path(tmp).resolve()
        binary = install(directory)
        # No inherited runner credentials or child output in job logs.
        options = dict(cwd=directory, env={"HOME": tmp}, stdin=subprocess.DEVNULL,
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        for name in ("server", "client"):
            subprocess.run([binary, "gen-keys", "--secret-key", name + ".sec",
                            "--public-key", name + ".pub"], check=True, timeout=60, **options)
            sizes = tuple((directory / (name + ext)).stat().st_size for ext in (".pub", ".sec"))
            if sizes != (524160, 13568):
                raise RuntimeError(f"Unexpected Rosenpass public and secret file sizes: {sizes}")

        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as probe:
            probe.bind(("127.0.0.1", 0))
            address = f"127.0.0.1:{probe.getsockname()[1]}"
        with (
            peer(binary, options, "server", "client", address) as server,
            peer(binary, options, "client", "server", "127.0.0.1:0", address) as client,
        ):
            verify(directory, server, client)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
        message = str(error).replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")
        print(f"::error title=Rosenpass exchange::{message}", file=sys.stderr)
        sys.exit(1)
