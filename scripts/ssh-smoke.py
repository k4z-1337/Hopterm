"""Disposable loopback SSH fixture for the ignored hopterm-ssh tests.

Install AsyncSSH in a test environment, pass a random HOPTERM_TEST_PASSWORD
and launch with a piped stdin. The first stdout line contains session details.
Close stdin to shut down. No received string is ever executed as a command.
"""

import asyncio
import hmac
import json
import os
from pathlib import Path
import posixpath
import sys
import tempfile
from urllib.parse import quote

import asyncssh


class LocalFiles(asyncssh.SFTPServer):
    def symlink(self, oldpath, newpath):
        raise asyncssh.SFTPPermissionDenied("Links disabled")

    def link(self, oldpath, newpath):
        raise asyncssh.SFTPPermissionDenied("Links disabled")

    async def write(self, file_obj, offset, data):
        # Enough latency to exercise cancellation after acknowledged writes.
        await asyncio.sleep(0.002)
        return super().write(file_obj, offset, data)


async def monitor(process):
    count = 0
    async for request in process.stdin:
        if request not in (b"all\n", b"tick\n"):
            break
        count += 1
        disk = "root 1000 400 600 40% /\n" if request == b"all\n" else ""
        process.stdout.write((
            f"HT1\ncpu {10*count} 0 0 {30*count} 0 0 0 0\n"
            f"MEM\nMemTotal: 8388608 kB\nMemAvailable: 5242880 kB\n"
            f"UP\n{2*count}.00 0.00\nNET\n"
            f"eth0: {count*2048} 0 0 0 0 0 0 0 {count*512} 0 0 0 0 0 0 0\n"
            f"DISK\n{disk}END\n"
        ).encode())
        await process.stdout.drain()
    process.exit(0)


async def terminal(process, root):
    cwd = "/srv/app"

    def send(text):
        process.stdout.write(text.encode())

    def prompt():
        send(f"\x1b]7;file://{quote(cwd)}\x07\x1b[32mmira@loopback\x1b[0m:\x1b[34m{cwd}\x1b[0m$ ")

    send("HopTerm isolated SSH fixture\r\n")
    prompt()
    pending = bytearray()
    while True:
        try:
            data = await process.stdin.read(8192)
        except asyncssh.TerminalSizeChanged as change:
            send(f"\r\nSIZE {change.width}x{change.height}\r\n")
            prompt()
            continue
        if not data:
            break
        for byte in data:
            if byte in (8, 127):
                if pending:
                    pending.pop()
                    send("\b \b")
                continue
            if byte not in (10, 13):
                if byte >= 32 and len(pending) < 4096:
                    pending.append(byte)
                    process.stdout.write(bytes([byte]))
                continue
            send("\r\n")
            line = pending.decode(errors="replace").strip()
            pending.clear()
            if line == "exit":
                process.exit(0)
                return
            if line == "pwd":
                send(cwd + "\r\n")
            elif line.startswith("echo "):
                send(line[5:] + "\r\n")
            elif line.startswith("cd "):
                target = posixpath.normpath(posixpath.join(cwd, line[3:]))
                if target in ("/", "/srv", "/srv/app", "/srv/app/logs", "/srv/app/public"):
                    cwd = target
                else:
                    send("Folder unavailable\r\n")
            elif line == "ls":
                send("  ".join(sorted(p.name for p in (root / cwd.lstrip("/")).iterdir())) + "\r\n")
            elif line:
                send("Fixture commands: pwd, ls, cd, echo, exit\r\n")
            prompt()


async def main():
    # The client intentionally disconnects mid-handshake on rejected host keys.
    def expected_disconnect(loop, context):
        if not isinstance(context.get("exception"), ConnectionResetError):
            loop.default_exception_handler(context)

    asyncio.get_running_loop().set_exception_handler(expected_disconnect)
    secret = os.environ.pop("HOPTERM_TEST_PASSWORD", "")
    if len(secret) < 24:
        raise SystemExit("Provide a random test password of at least 24 characters")
    host_key = asyncssh.generate_private_key("ssh-ed25519")
    user = "mira"

    class Server(asyncssh.SSHServer):
        def password_auth_supported(self):
            return True

        def validate_password(self, username, password):
            return username == user and hmac.compare_digest(secret.encode(), password.encode())

    with tempfile.TemporaryDirectory(prefix="hopterm-test-") as tmp:
        root = Path(tmp).resolve()
        app = root / "srv/app"
        (app / "logs").mkdir(parents=True)
        (app / "public").mkdir()
        (app / "server.log").write_bytes(b"ready\n")
        (app / "logs/test.txt").write_bytes(b"hello\n")

        async def respond(process):
            command = process.command
            if command and "/proc/uptime" in command and "echo HT1" in command:
                await monitor(process)
            elif not command or "HOPTERM_RC" in command:
                await terminal(process, root)
            else:
                process.exit(127)

        listener = await asyncssh.create_server(
            Server, "127.0.0.1", 0, server_host_keys=[host_key],
            process_factory=respond, encoding=None, line_editor=False,
            sftp_factory=lambda channel: LocalFiles(channel, chroot=str(root)),
        )
        async with listener:
            print(json.dumps({
                "port": listener.get_port(),
                "user": user,
                "fingerprint": host_key.get_fingerprint("sha256"),
            }), flush=True)
            await asyncio.to_thread(sys.stdin.buffer.read, 1)


if __name__ == "__main__":
    asyncio.run(main())
