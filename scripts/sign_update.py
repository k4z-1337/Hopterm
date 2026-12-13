"""Sign verified, already-published stable packages. Requires cryptography and Python 3.11+."""
import base64
import hashlib
from pathlib import Path
import re
import sys
import tomllib

from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

ROOT = Path(__file__).resolve().parents[1]
PUBLIC = ROOT / "crates/hopterm/src/updates/public-key.b64"


def checked_manifest(folder, version, expected_digest):
    if not re.fullmatch(r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)", version):
        raise ValueError("Expected a stable version")
    expected = {
        f"hopterm-v{version}-{target}{suffix}"
        for target, suffixes in (
            ("x86_64-pc-windows-msvc", (".zip", "-setup.exe")),
            ("x86_64-unknown-linux-gnu", (".tar.gz", ".deb")),
            ("aarch64-apple-darwin", (".tar.gz", ".dmg")),
            ("x86_64-apple-darwin", (".tar.gz", ".dmg")),
        )
        for suffix in suffixes
    }
    manifest = (folder / "SHA256SUMS").read_bytes()
    if hashlib.sha256(manifest).hexdigest() != expected_digest:
        raise ValueError("Manifest does not match the successful release run")
    for line in manifest.decode("ascii").splitlines():
        digest, name = line.split("  ", 1)
        if name not in expected:
            raise ValueError("Unexpected or duplicate release file")
        expected.remove(name)
        with (folder / name).open("rb") as data:
            if hashlib.file_digest(data, "sha256").hexdigest() != digest:
                raise ValueError(f"Wrong digest for {name}")
    if expected:
        raise ValueError("Incomplete release")
    return b"HopTerm stable update v1\n" + version.encode("ascii") + b"\n" + manifest


def main():
    key = Ed25519PrivateKey.from_private_bytes(base64.b64decode(sys.stdin.buffer.readline().strip(), validate=True))
    pub = base64.b64encode(key.public_key().public_bytes_raw()).decode("ascii")
    if sys.argv[1:] == ["--public"]:
        print(pub)
        return
    if len(sys.argv) != 3 or pub != PUBLIC.read_text("ascii").strip():
        raise SystemExit("Supply the verified release directory, workflow digest and matching update key")
    version = tomllib.loads((ROOT / "crates/hopterm/Cargo.toml").read_text("utf8"))["package"]["version"]
    message = checked_manifest(Path(sys.argv[1]), version, sys.argv[2])
    signature = key.sign(message)
    key.public_key().verify(signature, message)
    dest = ROOT / "updates" / f"v{version}.sig"
    dest.parent.mkdir(exist_ok=True)
    with dest.open("x", encoding="ascii", newline="\n") as out:
        out.write(base64.b64encode(signature).decode("ascii") + "\n")
    print(f"Verified eight packages and wrote {dest.name}")


if __name__ == "__main__":
    main()
