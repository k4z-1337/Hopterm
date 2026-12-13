"""Build native WireGuard tools from fixed upstream archives without root access."""
import argparse
import hashlib
from pathlib import Path
import os
import platform
import shutil
import subprocess
import sys
import tarfile
import tempfile
import urllib.request

ARCHIVES = {
    "wireguard-go": (
        "f333402bd9cbe0f3eeb02507bd14e23d7d639280",
        "4483dde7778ad264f3822b0a436c733ac82404e4d0265df3b603352111490987",
    ),
    "wireguard-tools": (
        "49ce333da02056ae7b22ee2aeb6afe8aaed79b19",
        "2b901ba5c3957b7bb310e1c6b7ced1cc3fc9c8f6d58d59bcbdbeebd053232ef0",
    ),
}


def source(root, name):
    commit, expected = ARCHIVES[name]
    url = f"https://codeload.github.com/WireGuard/{name}/tar.gz/{commit}"
    archive = root / (name + ".tar.gz")
    with urllib.request.urlopen(url, timeout=60) as body:
        data = body.read(4 * 1024 * 1024)
    if hashlib.sha256(data).hexdigest() != expected:
        raise ValueError(f"Unrecognized {name} source")
    archive.write_bytes(data)
    with tarfile.open(archive, "r:gz") as tar:
        for entry in tar:
            if not entry.isfile():
                continue
            dest = (root / entry.name).resolve()
            if not dest.is_relative_to(root) or entry.size > 4 * 1024 * 1024:
                raise ValueError("Unsafe WireGuard archive entry")
            dest.parent.mkdir(exist_ok=True, parents=True)
            with tar.extractfile(entry) as r, dest.open("xb") as w:
                shutil.copyfileobj(r, w)
    return root / f"{name}-{commit}"


def run(*args, **kwargs):
    subprocess.run(args, check=True, **kwargs)


def verify(program):
    info = subprocess.check_output(["/usr/bin/otool", "-L", program], text=True)
    for line in info.splitlines()[1:]:
        if not line.strip().startswith(("/usr/lib/", "/System/Library/")):
            raise ValueError(f"Unexpected link in {program.name}: {line.strip()}")
    run("/usr/bin/lipo", program, "-verify_arch", platform.machine())
    run("/usr/bin/codesign", "--verify", "--strict", program)
    run(program, "--version")


def build(directory):
    if sys.platform != "darwin" or os.geteuid() == 0:
        raise SystemExit("Run as a regular user on macOS")
    directory.mkdir(exist_ok=True, parents=True)
    with tempfile.TemporaryDirectory(prefix="hopterm-wg-") as temp:
        root = Path(temp).resolve()
        go = source(root, "wireguard-go")
        tools = source(root, "wireguard-tools") / "src"
        env = dict(os.environ, CGO_ENABLED="0", GOWORK="off", GOTOOLCHAIN="local",
                   GOFLAGS="", GOSUMDB="sum.golang.org", GOENV="off", GONOSUMDB="",
                   GOOS="darwin", GOARCH={"arm64": "arm64", "x86_64": "amd64"}[platform.machine()])
        run("go", "build", "-mod=readonly", "-trimpath", "-buildvcs=false",
            "-o", root / "wireguard-go", ".", cwd=go, env=env)
        run("/usr/bin/make", "-j2", "wg", cwd=tools)
        for src in (root / "wireguard-go", tools / "wg"):
            path = directory / src.name
            with src.open("rb") as r, path.open("xb") as w:
                shutil.copyfileobj(r, w)
            path.chmod(0o755)
            run("/usr/bin/codesign", "--force", "--sign", "-", path)
            verify(path)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--directory", type=Path, required=True)
    build(cli.parse_args().directory.resolve())
