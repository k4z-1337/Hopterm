"""Exercise two actual Rosenpass peers on loopback without configuring WireGuard."""

import base64
import binascii
import hashlib
import socket
import subprocess
import tempfile
import time
from contextlib import contextmanager
from pathlib import Path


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


def exercise(binary):
    with tempfile.TemporaryDirectory(prefix="hopterm-rekey-") as tmp:
        directory = Path(tmp).resolve()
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
