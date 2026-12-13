"""Build native Rosenpass for Windows x64 without modifying its Rust sources.

Use Python 3.11+, stable Rust (MSVC), Visual Studio 2022 C++ tools and CMake.
The builder needs no elevated privileges, WSL, Python packages or global installs.
"""

import argparse
import hashlib
import io
import json
import os
from pathlib import Path, PurePosixPath
import platform
import re
import shutil
import socket
import subprocess as sp
import sys
import tarfile
import tempfile
import urllib.request
import zipfile

from notices import license_files
from rosenpass_loopback import peer, verify

TARGET = "x86_64-pc-windows-msvc"
COMMIT = "512fe426be9281366d92a910d391fe8ddd72bd10"
SOURCE = f"https://codeload.github.com/rosenpass/rosenpass/tar.gz/{COMMIT}"
SHA256 = "d634faab090db013ad6447d3dc2eec798c117408d57421e179fa8ca77daf04ec"
SODIUM = "https://download.libsodium.org/libsodium/releases/libsodium-1.0.22-msvc.zip"
SODIUM_SHA = "3e03a726fac4bc09cb61d8f29d658ef7a5eca0811de59082130414f7ca2e4279"
CLANG = ("https://files.pythonhosted.org/packages/0b/2d/"
         "3f480b1e1d31eb3d6de5e3ef641954e5c67430d5ac93b7fa7e07589576c7/"
         "libclang-18.1.1-py2.py3-none-win_amd64.whl")
CLANG_SHA = "4dd2d3b82fab35e2bf9ca717d7b63ac990a3519c7e312f19fa8e86dcc712f7fb"


def fetch(url, digest):
    with urllib.request.urlopen(url, timeout=90) as response:
        data = response.read(64 * 1024 * 1024 + 1)
    if hashlib.sha256(data).hexdigest() != digest:
        raise ValueError(f"Unexpected download digest for {url}")
    return io.BytesIO(data)


def prepare(root):
    with tarfile.open(fileobj=fetch(SOURCE, SHA256), mode="r:gz") as source:
        for member in source:
            if not member.isfile():
                continue
            path = PurePosixPath(member.name).relative_to(f"rosenpass-{COMMIT}")
            if ".." in path.parts or "\\" in str(path) or ":" in str(path):
                raise ValueError("Unsafe source archive member")
            if path.parts[0] != "rosenpass" and str(path) not in (
                    "Cargo.toml", "Cargo.lock", "readme.md", "doc/rosenpass.1",
                    "LICENSE-APACHE", "LICENSE-MIT"):
                continue
            out = root / path
            out.parent.mkdir(parents=True, exist_ok=True)
            with source.extractfile(member) as src, out.open("xb") as dst:
                shutil.copyfileobj(src, dst)
    shutil.copyfile(root / "readme.md", root / "rosenpass/readme.md")

    # Disable pkg-config so the locked crate can link the pinned static library.
    manifest = root / "rosenpass/Cargo.toml"
    text = manifest.read_text(encoding="utf-8")
    feature = ', features = ["use-pkg-config"]'
    if text.count(feature) != 1:
        raise ValueError("Unexpected Rosenpass dependency configuration")
    manifest.write_text(text.replace(feature, ""), encoding="utf-8", newline="\n")

    with zipfile.ZipFile(fetch(SODIUM, SODIUM_SHA)) as archive:
        (root / "libsodium.lib").write_bytes(
            archive.read("libsodium/x64/Release/v143/static/libsodium.lib"))
    # Bindgen uses only libclang.dll during compilation. Never install the wheel.
    with zipfile.ZipFile(fetch(CLANG, CLANG_SHA)) as archive:
        (root / "libclang.dll").write_bytes(
            archive.read("libclang-18.1.1.data/platlib/clang/native/libclang.dll"))


def toolchain():
    finder = (Path(os.environ["ProgramFiles(x86)"]) / "Microsoft Visual Studio"
              / "Installer/vswhere.exe")
    if not finder.is_file():
        raise RuntimeError("Install Visual Studio Build Tools with C++ and CMake.")
    vs = sp.check_output([finder, "-latest", "-products", "*", "-requires",
                          "Microsoft.VisualStudio.Component.VC.Tools.x86.x64",
                          "-property", "installationPath"], text=True).strip()
    if not vs:
        raise RuntimeError("Missing Visual Studio C++ tools.")
    root = Path(vs)
    cmake = shutil.which("cmake") or root / "Common7/IDE/CommonExtensions/Microsoft/CMake/CMake/bin/cmake.exe"
    if not Path(cmake).is_file():
        raise RuntimeError("Install CMake or the Visual Studio CMake component.")
    dump = sorted(root.glob("VC/Tools/MSVC/*/bin/Hostx64/x64/dumpbin.exe"))
    if not dump:
        raise RuntimeError("Missing MSVC dumpbin.exe.")
    return Path(cmake), dump[-1]


def check_binary(binary, dumpbin):
    data = binary.read_bytes()
    if data[:2] != b"MZ":
        raise RuntimeError("Missing PE executable")
    offset = int.from_bytes(data[60:64], "little")
    if data[offset:offset + 6] != b"PE\0\0\x64\x86":
        raise RuntimeError("Expected a Windows x64 executable")
    imports = sp.check_output([dumpbin, "/dependents", binary]).decode(errors="replace")
    dlls = set(re.findall(r"^\s*([\w.-]+\.dll)\s*$", imports.lower(), re.M))
    if not dlls or any(not (dll.startswith("api-ms-win-") or
                            (Path(os.environ["SystemRoot"]) / "System32" / dll).is_file())
                       for dll in dlls):
        raise RuntimeError(f"Review Rosenpass dynamic dependencies: {sorted(dlls)}")
    if sp.check_output([binary, "--version"], text=True).strip() != "rosenpass 0.2.3":
        raise RuntimeError("Unexpected Rosenpass version")


def build(root):
    cmake, dumpbin = toolchain()
    env = {key: value for key, value in os.environ.items() if key.upper() in (
        "USERPROFILE", "LOCALAPPDATA", "APPDATA", "TEMP", "TMP", "PATH", "PATHEXT",
        "SYSTEMROOT", "SYSTEMDRIVE", "WINDIR", "COMSPEC", "PROCESSOR_ARCHITECTURE",
        "NUMBER_OF_PROCESSORS", "PROGRAMDATA", "PROGRAMFILES", "PROGRAMFILES(X86)",
        "PROGRAMW6432", "RUSTUP_HOME", "RUSTUP_TOOLCHAIN",
    )}
    env.update(CARGO_HOME=str(root / "cargo"), CARGO_TARGET_DIR=str(root / "b"),
               CMAKE=str(cmake), CMAKE_POLICY_VERSION_MINIMUM="3.5",
               LIBCLANG_PATH=str(root), SODIUM_LIB_DIR=str(root),
               # Larger stack for Classic McEliece key generation. Static CRT
               # keeps the executable independent of the build machine.
               RUSTFLAGS="-C target-feature=+crt-static -C link-arg=/STACK:16777216")
    sp.run(["cargo", "fetch", "--locked", "--target", TARGET], env=env, cwd=root, check=True)
    sp.run(["cargo", "build", "--frozen", "--release", "--target", TARGET,
            "--bin", "rosenpass"], env=env, cwd=root, check=True)
    binary = root / "b" / TARGET / "release/rosenpass.exe"
    check_binary(binary, dumpbin)
    return binary, env


def exercise(binary):
    # Exercise absolute paths with spaces, a minimal Windows environment and
    # two actual peers. Only loopback UDP is used. No WireGuard driver required.
    with tempfile.TemporaryDirectory(prefix="HopTerm rekey ") as tmp:
        folder = Path(tmp).resolve()
        options = dict(cwd=folder, env={"SystemRoot": os.environ["SystemRoot"]},
                       stdin=sp.DEVNULL, stdout=sp.DEVNULL, stderr=sp.DEVNULL)
        server, client = (str(folder / name) for name in ("server", "client"))
        for p in (server, client):
            sp.run([binary, "gen-keys", "--secret-key", p + ".sec", "--public-key", p + ".pub"],
                   **options, check=True, timeout=60)
            if (Path(p + ".pub").stat().st_size, Path(p + ".sec").stat().st_size) != (524160, 13568):
                raise RuntimeError("Invalid Rosenpass key sizes")
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as udp:
            udp.bind(("127.0.0.1", 0))
            endpoint = f"127.0.0.1:{udp.getsockname()[1]}"
        with (peer(binary, options, server, client, endpoint) as responder,
              peer(binary, options, client, server, "127.0.0.1:0", endpoint) as initiator):
            verify(folder, responder, initiator)


def native_notices(package):
    """Include embedded C attributions as well as Cargo's license files."""
    base = Path(package["manifest_path"]).parent
    if package["name"] == "libsodium-sys-stable":
        # This text in the locked crate matches the 1.0.22-RELEASE ISC license.
        with tarfile.open(base / "LATEST.tar.gz") as archive:
            data = archive.extractfile("libsodium-stable/LICENSE").read()
        if hashlib.sha256(data).hexdigest() != "508a76d186356c0dd807a670ef510964f8724557024796a2c426c6c0e19ab683":
            raise ValueError("Review the libsodium license")
        yield "libsodium 1.0.22 ISC license", data.decode().strip()

    if package["name"] == "oqs-sys":
        # The published crate omits the wrapper's MIT license at repository root.
        source = "https://github.com/open-quantum-safe/liboqs-rust/blob/8e0bde842324546b8b6516ab767fd58d2d8caba1/LICENSE-MIT"
        license_path = Path(__file__).with_name("rosenpass-windows") / "LICENSE-oqs-sys-MIT"
        yield source, license_path.read_text(encoding="utf-8").strip()
        for name in ("aes/aes_c.c", "sha3/xkcp_low/KeccakP-1600/plain-64bits/brg_endian.h",
                     "rand/rand_nist.c", "pqclean_shims/nistseedexpander.c"):
            path = "liboqs/src/common/" + name
            header = (base / path).read_text(encoding="utf-8").split("#include", 1)[0]
            if "Copyright" not in header or len(header) > 8192:
                raise ValueError(f"Review the attribution for {path}")
            yield path, header.strip()


def notices(root, env):
    def cargo(cmd, *args):
        return sp.check_output(["cargo", cmd, "--frozen", *args], cwd=root, env=env)

    tree = cargo("tree", "--target", TARGET, "--edges", "normal,no-proc-macro",
                 "--prefix", "none", "--format", "{p}")
    selected = {tuple(line.split()[:2]) for line in tree.decode().splitlines() if line.strip()}
    meta = json.loads(cargo("metadata", "--format-version", "1", "--filter-platform", TARGET))
    lines = [
        "Rosenpass 0.2.3 for Windows x64", "=============================", "",
        f"Source commit https://github.com/rosenpass/rosenpass/tree/{COMMIT}",
        "The Windows build disables use-pkg-config in rosenpass/Cargo.toml.",
        "The upstream Rust sources and Cargo.lock remain unchanged.",
        "The following attribution covers normal Rust dependencies and native libraries.",
        "Identical license and notice texts appear once below.", "",
        "The build uses the static libsodium 1.0.22 MSVC library under the ISC license.",
        "https://github.com/jedisct1/libsodium/tree/1.0.22-RELEASE", SODIUM, "",
        "oqs-sys includes liboqs with Classic McEliece and Kyber enabled.",
        "The National Institute of Standards and Technology (NIST) supplied the",
        "random number generator and seed expander code credited below.", "",
    ]
    texts = {}
    for package in sorted(meta["packages"], key=lambda p: (p["name"], p["version"])):
        name, version = package["name"], package["version"]
        key = (name, "v" + version)
        if key not in selected:
            continue
        selected.remove(key)
        license_id = package["license"]
        if license_id not in ("MIT", "MIT OR Apache-2.0", "Apache-2.0 OR MIT", "Unlicense OR MIT"):
            raise ValueError(f"Review the license for {name}")
        if name == "rosenpass":
            url = SOURCE
            files = [(p, (root / p).read_text(encoding="utf-8").strip())
                     for p in ("LICENSE-MIT", "LICENSE-APACHE")]
        else:
            if package["source"] != "registry+https://github.com/rust-lang/crates.io-index":
                raise ValueError(f"Review the source of {name}")
            url = f"https://crates.io/api/v1/crates/{name}/{version}/download"
            files = list(license_files(package)) + list(native_notices(package))
        if not files:
            raise ValueError(f"Missing license text for {name}")
        lines += [f"{name} {version} ({license_id})", url]
        for path, text in files:
            if path.startswith("liboqs/src/") and not path.startswith(
                    ("liboqs/src/common/", "liboqs/src/kem/classic_mceliece/", "liboqs/src/kem/kyber/")):
                continue
            lines.append(f"  [{texts.setdefault(text, len(texts) + 1)}] {path}")
        lines.append("")
    if selected or not texts:
        raise ValueError(f"Incomplete Rosenpass license inventory: {selected}")
    lines.extend(["License and notice texts", "========================", ""])
    for text, number in texts.items():
        lines.extend([f"[{number}]", "", text, ""])
    return "\n".join(lines).encode("utf-8")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", required=True, type=Path, help="new rosenpass.exe path")
    parser.add_argument("--notices", type=Path, help="new ROSENPASS-NOTICES.txt path")
    parser.add_argument("--test", action="store_true", help="verify a real loopback exchange and rekey")
    args = parser.parse_args()
    if sys.platform != "win32" or platform.machine().lower() != "amd64":
        parser.error("Run on Windows x64.")
    notice_path = args.notices or args.output.with_name("ROSENPASS-NOTICES.txt")
    if args.output == notice_path or args.output.exists() or notice_path.exists():
        parser.error("Use separate, new output paths.")
    # MSBuild's native file tracker still enforces MAX_PATH.
    with tempfile.TemporaryDirectory(prefix="rp-") as temp:
        root = Path(temp).resolve()
        if len(str(root)) > 65:
            raise RuntimeError("Choose a shorter per-user TEMP folder for the MSVC build.")
        prepare(root)
        binary, env = build(root)
        data = notices(root, env)
        if args.test:
            exercise(binary)
        args.output.parent.mkdir(parents=True, exist_ok=True)
        notice_path.parent.mkdir(parents=True, exist_ok=True)
        with notice_path.open("xb") as out:
            out.write(data)
        with binary.open("rb") as src, args.output.open("xb") as dst:
            shutil.copyfileobj(src, dst)
    print(f"Wrote {args.output} and {notice_path}")


if __name__ == "__main__":
    main()
