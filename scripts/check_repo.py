"""Offline repository checks for the working tree. Requires Python 3.10+ and Git."""

import posixpath
import re
import subprocess
import sys
from pathlib import Path
from urllib.parse import unquote, urlsplit

ROOT = Path(__file__).resolve().parents[1]
PRIVATE_KEY = re.compile(
    rb"-----BEGIN (?:[A-Z0-9 ]+ )?PRIVATE KEY(?: BLOCK)?-----|PuTTY-User-Key-File-[123]:"
)
# The project uses inline Markdown links, reference definitions and quoted HTML attributes.
LINK = re.compile(
    r"""\]\(\s*(<[^>\n]+>|[^\s)]+)|^\s{0,3}\[[^\]]+\]:\s*(<[^>\n]+>|\S+)"""
    r"""|<(?:a|img|source|script|link)\b[^>]*?\b(?:href|src)=["']([^"']+)["']""",
    re.I,
)


def links(text):
    fence = None
    for number, line in enumerate(text.splitlines(), 1):
        marker = re.match(r"^\s*(`{3,}|~{3,})", line)
        if fence:
            if marker and marker[1].startswith(fence):
                fence = None
            continue
        if marker:
            fence = marker[1]
            continue
        for match in LINK.finditer(re.sub(r"`+[^`]+`+", "", line)):
            yield number, next(item for item in match.groups() if item).strip("<>")


def check_links(name, text, destinations):
    for number, href in links(text):
        url = urlsplit(href)
        if url.scheme in {"https", "http", "mailto", "data"} or href.startswith("//"):
            continue
        if not url.path and not url.scheme:
            continue
        path = unquote(url.path)
        base = "" if path.startswith("/") else posixpath.dirname(name)
        target = posixpath.normpath(posixpath.join(base, path.lstrip("/")))
        if url.scheme or target not in destinations:
            yield f"{name}:{number} missing or invalid local link {href!r}"


def check():
    output = subprocess.check_output(
        ["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"], cwd=ROOT
    )
    files = {name for name in output.decode().split("\0") if name and (ROOT / name).exists()}
    destinations = files | {p.as_posix() for name in files for p in Path(name).parents}
    required = {"README.md", "design/hopterm.png", "Cargo.toml", "Cargo.lock"}
    for name in sorted(required - files):
        yield f"Missing required file {name}"

    for name in sorted(files):
        path = ROOT / name
        if path.is_symlink() or not path.is_file():
            continue
        data = path.read_bytes()
        if PRIVATE_KEY.search(data):
            yield f"{name} contains a private key header"
        if name in required and not data.strip():
            yield f"{name} is empty"
        if path.suffix.lower() == ".png" and not data.startswith(b"\x89PNG\r\n\x1a\n"):
            yield f"{name} has an invalid PNG signature"
        if path.suffix.lower() in {".md", ".html"}:
            yield from check_links(name, data.decode("utf-8"), destinations)


if __name__ == "__main__":
    errors = list(check())
    if errors:
        for error in errors:
            print(f"Error: {error}", file=sys.stderr)
        sys.exit(1)
    print("Checked repository files, local links, PNG signatures and private key headers.")
