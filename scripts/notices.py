"""Generate a deterministic third-party notice from the locked local Cargo cache."""

import json
import os
from pathlib import Path
import re
import subprocess
from urllib.parse import urlsplit


FILENAME = "THIRD-PARTY-NOTICES.txt"
ROOT = Path(__file__).resolve().parents[1]
LICENSE_NAME = re.compile(
    r"(?:unlicense|licen[cs]es?|notices?|copying|copyright|ofl|ufl)(?:[._-].*)?", re.I
)


def dependencies(target):
    def cargo(command, *args):
        return subprocess.check_output(
            ["cargo", "+stable", command, "--locked", "--offline", *args], cwd=ROOT,
        )

    # Metadata alone includes features from workspace tests. Use the exact release
    # roots and normal edges to select crates before looking up their manifests.
    tree = cargo("tree", "--target", target, "-p", "hopterm", "-p", "hopterm-mcp", "-p", "hopterm-vpn",
                 "--edges", "normal,no-proc-macro", "--prefix", "none", "--format", "{p}")
    selected = {tuple(line.split()[:2]) for line in tree.decode().splitlines() if line.strip()}
    metadata = json.loads(cargo("metadata", "--format-version", "1", "--filter-platform", target))
    packages = []
    for package in metadata["packages"]:
        key = (package["name"], "v" + package["version"])
        if key not in selected:
            continue
        selected.remove(key)
        if package["id"] in metadata["workspace_members"]:
            continue
        if package["source"] != "registry+https://github.com/rust-lang/crates.io-index":
            raise ValueError(f"Review non-crates.io dependency {key[0]} before distributing")
        packages.append(package)
    if selected or not packages:
        raise ValueError(f"Incomplete Cargo notice metadata: {sorted(selected)}")
    return packages


def license_files(package):
    base = Path(package["manifest_path"]).parent.resolve()
    paths = set()
    if package["license_file"]:
        paths.add(base / package["license_file"])
    for directory, _, names in os.walk(base):
        for name in names:
            if (LICENSE_NAME.fullmatch(name) or name.lower().endswith("-license.txt")
                    or (Path(directory).name == "fonts" and name.lower().endswith(".txt"))):
                paths.add(Path(directory) / name)
    for path in sorted(paths, key=lambda p: p.as_posix()):
        if path.is_symlink() or not path.resolve().is_relative_to(base):
            raise ValueError(f"Unexpected license path in {package['name']}")
        text = path.read_text(encoding="utf-8-sig").rstrip()
        if text:
            yield path.relative_to(base).as_posix(), text


def render(target, packages):
    lines = [
        "HopTerm third-party notices", "===========================", "",
        f"Target: {target}", "",
        "Rust dependencies of HopTerm, MCP and VPN helpers. Each source link provides",
        "the corresponding crate source archive. Identical license and notice texts",
        "are printed once below. Some crates declare terms without shipping a text.",
        "The full Apache License 2.0 is also included in LICENSE-APACHE.", "",
    ]
    texts = {}
    for package in sorted(packages, key=lambda p: (p["name"], p["version"])):
        name, version = package["name"], package["version"]
        declared = package["license"]
        if not declared and not package["license_file"]:
            raise ValueError(f"Missing license metadata for {name}")
        # Normalize Cargo's deprecated slash notation for alternative licenses.
        license_id = declared.replace("/", " OR ") if declared else "See included license file"
        lines.extend([f"{name} {version}", f"  License: {license_id}",
                      f"  Source: https://crates.io/api/v1/crates/{name}/{version}/download"])
        url = package["repository"] or package["homepage"]
        if url and urlsplit(url).scheme in ("http", "https") and not urlsplit(url).username:
            lines.append(f"  Project: {url}")
        for relative, text in license_files(package):
            index = texts.setdefault(text, len(texts) + 1)
            lines.append(f"  [{index}] {relative}")
        lines.append("")

    lines.extend(["License and notice texts", "========================", ""])
    for text, index in texts.items():
        lines.extend([f"[{index}]", "", text, ""])
    return "\n".join(lines).encode("utf-8")


def generate(target):
    return render(target, dependencies(target))
