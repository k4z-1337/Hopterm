"""Build a standalone, native Rosenpass v0.2.3 with stable Rust, CMake and Xcode.

Run unprivileged on each Mac architecture with Python 3.11 or newer, e.g.
python3 scripts/rosenpass-macos.py --output build/rosenpass --test
"""

import argparse
import hashlib
import io
import os
import platform
import shlex
import shutil
import subprocess
import sys
import tarfile
import tempfile
import urllib.request
from pathlib import Path, PurePosixPath

from rosenpass_loopback import exercise


# https://github.com/rosenpass/rosenpass/releases/tag/v0.2.3
# The upstream arm64 Darwin binary references /nix/store, and there is no
# published Intel Mac binary. Build both natively from the same release commit.
COMMIT = "512fe426be9281366d92a910d391fe8ddd72bd10"
SOURCE = f"https://codeload.github.com/rosenpass/rosenpass/tar.gz/{COMMIT}"
SHA256 = "d634faab090db013ad6447d3dc2eec798c117408d57421e179fa8ca77daf04ec"
TARGETS = {"arm64": "aarch64-apple-darwin", "x86_64": "x86_64-apple-darwin"}


def prepare(directory):
    with urllib.request.urlopen(SOURCE, timeout=60) as response:
        archive = response.read(8 * 1024 * 1024 + 1)
    if hashlib.sha256(archive).hexdigest() != SHA256:
        raise RuntimeError("Rosenpass v0.2.3 source checksum mismatch")

    # Copy only ordinary files needed for the Rust workspace. Ignore symlinks,
    # executable modes and unrelated assets in the source tarball.
    prefix = f"rosenpass-{COMMIT}"
    with tarfile.open(fileobj=io.BytesIO(archive), mode="r:gz") as tar:
        for member in tar:
            if not member.isfile():
                continue
            path = PurePosixPath(member.name).relative_to(prefix)
            if ".." in path.parts:
                raise RuntimeError("Invalid Rosenpass source archive path")
            if path.parts[0] != "rosenpass" and str(path) not in (
                "Cargo.toml", "Cargo.lock", "readme.md", "doc/rosenpass.1"
            ):
                continue
            output = directory / path
            output.parent.mkdir(parents=True, exist_ok=True)
            with tar.extractfile(member) as source, output.open("xb") as target:
                shutil.copyfileobj(source, target)
    shutil.copyfile(directory / "readme.md", directory / "rosenpass/readme.md")

    # The only manifest change selects the locked crate's static source build
    # in place of a system libsodium. No changes to Rust code or Cargo.lock.
    manifest = directory / "rosenpass/Cargo.toml"
    original = manifest.read_text(encoding="utf-8")
    feature = ', features = ["use-pkg-config"]'
    if original.count(feature) != 1:
        raise RuntimeError("Unexpected Rosenpass native dependency configuration")
    manifest.write_text(original.replace(feature, ""), encoding="utf-8")


def capture(*args):
    return subprocess.check_output(args, text=True).strip()


def build(directory, arch):
    target = TARGETS[arch]
    sdk = capture("xcrun", "--sdk", "macosx", "--show-sdk-path")
    clang = Path(capture("xcrun", "--sdk", "macosx", "--find", "clang"))
    libclang = clang.parent.parent / "lib/libclang.dylib"
    if not libclang.is_file():
        raise RuntimeError("The selected Xcode toolchain has no libclang for bindgen")

    # Isolate Cargo caches, config and output. In particular, do not pick up
    # external SODIUM_* settings or inherit repository-specific linker flags.
    home = directory / "cargo"
    env = {key: os.environ[key] for key in (
        "HOME", "PATH", "TMPDIR", "RUSTUP_HOME", "RUSTUP_TOOLCHAIN",
        "DEVELOPER_DIR", "MACOSX_DEPLOYMENT_TARGET",
    ) if key in os.environ}
    env.update(CARGO_HOME=str(home), SDKROOT=sdk, LIBCLANG_PATH=str(libclang),
               BINDGEN_EXTRA_CLANG_ARGS="-isysroot " + shlex.quote(sdk),
               CMAKE_POLICY_VERSION_MINIMUM="3.5", LIBSODIUM_NO_PKG_CONFIG="1")

    subprocess.run(["cargo", "fetch", "--locked"], cwd=directory, env=env, check=True)
    # libsodium-sys-stable verifies the bundled archive's minisign signature.
    # An explicit source directory prevents its fallback download path.
    sodium, = home.glob("registry/src/*/libsodium-sys-stable-1.24.0")
    env["SODIUM_DIST_DIR"] = str(sodium)
    subprocess.run(["cargo", "build", "--frozen", "--release", "--target", target,
                    "--bin", "rosenpass"], cwd=directory, env=env, check=True)

    binary = directory / "target" / target / "release/rosenpass"
    if capture("xcrun", "lipo", "-archs", binary) != arch:
        raise RuntimeError("Unexpected Rosenpass executable architecture")
    libraries = capture("xcrun", "otool", "-L", binary).splitlines()[1:]
    if not libraries or any(not line.strip().startswith(("/usr/lib/", "/System/Library/"))
                            for line in libraries):
        raise RuntimeError("Rosenpass executable requires a non-system library")
    if capture(binary, "--version") != "rosenpass 0.2.3":
        raise RuntimeError("Unexpected Rosenpass executable version")
    return binary


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True, help="new executable path")
    parser.add_argument("--test", action="store_true", help="verify two matching key generations")
    args = parser.parse_args()
    arch = platform.machine()
    if sys.platform != "darwin" or arch not in TARGETS or os.geteuid() == 0:
        parser.error("Run as an unprivileged user on an arm64 or x86_64 Mac.")
    if args.output.exists():
        parser.error("Output already exists.")

    with tempfile.TemporaryDirectory(prefix="hopterm-rosenpass-") as tmp:
        directory = Path(tmp).resolve()
        prepare(directory)
        binary = build(directory, arch)
        if args.test:
            exercise(binary)
        args.output.parent.mkdir(parents=True, exist_ok=True)
        with binary.open("rb") as source, args.output.open("xb") as target:
            shutil.copyfileobj(source, target)
            os.fchmod(target.fileno(), 0o755)
        print(f"Rosenpass v0.2.3 ({arch}) written to {args.output}")


if __name__ == "__main__":
    main()
