"""Exercise the desktop against a disposable SSH server. Requires AsyncSSH."""

import argparse
import asyncio
import json
import os
from pathlib import Path
import secrets
import sys


async def wait(process, seconds):
    try:
        status = await asyncio.wait_for(process.wait(), seconds)
    finally:
        if process.returncode is None:
            process.kill()
            await process.wait()
    if status:
        raise SystemExit(f"Smoke process exited with status {status}")


async def run(binary, output):
    # Windows stat() cannot describe POSIX owner-only creation. Have the
    # SSH test server model those bits for an exclusive mode-0600 request.
    env = dict(os.environ, HOPTERM_TEST_PASSWORD=secrets.token_urlsafe(32),
               HOPTERM_TEST_SFTP_FAULT="relay")
    server = await asyncio.create_subprocess_exec(
        sys.executable, "-u", Path(__file__).with_name("ssh-smoke.py"),
        env=env, stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE,
    )
    try:
        ready = json.loads(await asyncio.wait_for(server.stdout.readline(), 10))
        env["HOPTERM_TEST_PORT"] = str(ready["port"])
        env["HOPTERM_TEST_FINGERPRINT"] = ready["fingerprint"]
        app = await asyncio.create_subprocess_exec(binary, "--smoke-ssh", output, env=env)
        try:
            await wait(app, 45)
        except SystemExit:
            report = output / "panic-location.txt"
            if report.is_file():
                print(f"Smoke panic at {report.read_text(encoding='utf-8').strip()}", file=sys.stderr)
            raise
        screenshot = output / "desktop.png"
        with screenshot.open("rb") as image:
            if image.read(8) != b"\x89PNG\r\n\x1a\n":
                raise SystemExit("Invalid screenshot")
    finally:
        server.stdin.close()
        await wait(server, 5)
    print(f"SSH desktop checks passed. Local screenshot saved to {screenshot}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path, help="Path to the HopTerm executable")
    parser.add_argument("output", type=Path, help="New directory under an existing parent")
    args = parser.parse_args()
    if not args.binary.is_file() or args.output.exists() or not args.output.parent.is_dir():
        parser.error("Specify a native executable and a new directory under an existing parent")
    asyncio.run(run(args.binary.resolve(), Path(os.path.abspath(args.output))))
