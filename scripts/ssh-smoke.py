"""Disposable loopback SSH fixture for the ignored hopterm-ssh tests.

Install AsyncSSH in a test environment, pass a random HOPTERM_TEST_PASSWORD
and launch with a piped stdin. The first stdout line contains session details.
Close stdin to shut down. No received string is ever executed as a command.
"""

import asyncio
import base64
import hashlib
import hmac
import json
import os
from pathlib import Path
import posixpath
import stat
import sys
import tempfile
from urllib.parse import quote

import asyncssh


# Synthetic content lives only in this disposable loopback server.
ACCESS = (
    ("08:48:51", "/assets/map.svg", 200, 4),
    ("08:49:07", "/api/v2/stations", 200, 17),
    ("08:49:09", "/favicon.ico", 304, 1),
)


def access_log(color=False):
    for time, path, status, elapsed in ACCESS:
        code = str(status)
        if color:
            time = f"\x1b[90m{time}\x1b[0m"
            code = f"\x1b[{32 if status == 200 else 33}m{status}\x1b[0m"
        yield f"{time}  GET  {path:<18} {code}    {elapsed}ms"


class LocalFiles(asyncssh.SFTPServer):
    def __init__(self, channel, root, faults, stopping, active):
        super().__init__(channel, chroot=str(root))
        self.faults = faults
        self.stopping = stopping
        self.active = active
        self.disconnected = False
        active.add(self)

    def exit(self):
        self.active.discard(self)

    async def interrupt(self, direction, offset):
        # One fault per test server, after several acknowledged chunks. This
        # affects only the selected connection, never the listening socket.
        if self.disconnected:
            # Discard outstanding pipelined requests after the cutoff.
            raise asyncssh.SFTPFailure("Connection closed")
        if offset < 96 * 1024:
            return
        fault = f"disconnect-{direction}"
        if fault in self.faults:
            self.faults.remove(fault)
            self.disconnected = True
            self.connection.abort()
            raise asyncssh.SFTPFailure("Interrupted test connection")
        if direction == "write" and "slow-write" in self.faults:
            self.faults.remove("slow-write")
            await asyncio.sleep(0.4)
        if direction == "read" and "drop-sftp" in self.faults:
            self.faults.remove("drop-sftp")
            self.channel.abort()
            raise asyncssh.SFTPFailure("Interrupted test subsystem")
        if direction == "read" and "stall-read" in self.faults:
            self.faults.remove("stall-read")
            try:
                await asyncio.wait_for(self.stopping.wait(), timeout=13)
            except asyncio.TimeoutError:
                pass

    async def read(self, file_obj, offset, size):
        await self.interrupt("read", offset)
        if offset == 32768 and "short-read" in self.faults:
            self.faults.remove("short-read")
            size = min(73, size)
        data = super().read(file_obj, offset, size)
        if data and offset >= 32768 and "corrupt-prefix" in self.faults:
            self.faults.remove("corrupt-prefix")
            return data[:-1] + bytes([data[-1] ^ 1])
        return data

    def lstat(self, path):
        if path.endswith(b".part") and "link-prefix" in self.faults:
            self.faults.remove("link-prefix")
            # Return symlink attributes without creating a real filesystem link.
            return asyncssh.SFTPAttrs(size=1, permissions=stat.S_IFLNK | 0o600)
        return super().lstat(path)

    def rename(self, oldpath, newpath):
        if oldpath.endswith(b".part") and "deny-publish" in self.faults:
            self.faults.remove("deny-publish")
            raise asyncssh.SFTPPermissionDenied("Publish denied for this test")
        return super().rename(oldpath, newpath)

    def symlink(self, oldpath, newpath):
        raise asyncssh.SFTPPermissionDenied("Links disabled")

    def link(self, oldpath, newpath):
        raise asyncssh.SFTPPermissionDenied("Links disabled")

    async def write(self, file_obj, offset, data):
        # Enough latency to exercise cancellation after acknowledged writes.
        await asyncio.sleep(0.002)
        await self.interrupt("write", offset)
        if (os.environ.get("HOPTERM_TEST_APPEND_ONLY") == "1"
                and offset < file_obj.seek(0, os.SEEK_END)):
            raise asyncssh.SFTPFailure("Partial data cannot be overwritten")
        return super().write(file_obj, offset, data)


async def monitor(process):
    count = busy = idle = received = sent = 0
    # Keep the first two samples exact for the rate assertions.
    activity = (18, 21, 33, 15, 11, 16, 25, 22, 19, 37, 24, 18)
    async for request in process.stdin:
        if request not in (b"all\n", b"tick\n"):
            break
        count += 1
        disk = "/dev/vda1 83886080 33554432 50331648 40% /\n" if request == b"all\n" else ""
        load = 25 if count <= 2 else activity[(count - 3) % len(activity)]
        busy += load
        idle += 100 - load
        available = 5242880 + (25 - load) * 8192
        received += 2048 if count <= 2 else (load - 9) * 262144
        sent += 512 if count <= 2 else (load + 3) * 8192
        process.stdout.write((
            f"HT1\ncpu {busy} 0 0 {idle} 0 0 0 0\n"
            f"MEM\nMemTotal: 8388608 kB\nMemAvailable: {available} kB\n"
            f"UP\n{2*count}.00 0.00\nNET\n"
            f"eth0: {received} 0 0 0 0 0 0 0 {sent} 0 0 0 0 0 0 0\n"
            f"DISK\n{disk}END\n"
        ).encode())
        await process.stdout.drain()
    process.exit(0)


async def terminal(process, root):
    cwd = "/srv/app"

    def send(text):
        process.stdout.write(text.encode())

    def prompt():
        send(f"\x1b]7;file://{quote(cwd)}\x07\x1b[32mmira@atlas-01\x1b[0m:\x1b[34m{cwd}\x1b[0m$ ")

    def banner():
        send("\x1b[90mLast login: Sat Dec 12 08:45:01 2026 from 127.0.0.1   ·   Loopback test\x1b[0m\r\n")

    def listing(details):
        entries = sorted((root / cwd.lstrip("/")).iterdir(), key=lambda p: (not p.is_dir(), p.name))
        names = []
        for p in entries:
            folder = p.is_dir()
            name = f"\x1b[34m{p.name}\x1b[0m" if folder else p.name
            if details:
                mode = "drwxr-xr-x  2" if folder else "-rw-r--r--  1"
                size = "4.0K" if folder else str(p.stat().st_size)
                send(f"{mode} mira ops {size:>4} Dec 12 08:49 {name}\r\n")
            else:
                names.append(name)
        if names:
            send("  ".join(names) + "\r\n")

    banner()
    prompt()
    pending = bytearray()
    while True:
        try:
            data = await process.stdin.read(8192)
        except asyncssh.TerminalSizeChanged as change:
            # The protocol test requests this exact size as an acknowledgement.
            if (change.width, change.height) == (109, 34):
                send("\r\nSIZE 109x34\r\n")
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
                if target in ("/", "/srv", "/srv/app", "/srv/app/logs", "/srv/app/public", "/srv/app/backups"):
                    cwd = target
                else:
                    send("Folder unavailable\r\n")
            elif line in ("ls", "ls -lh"):
                listing(line == "ls -lh")
            elif line == "clear":
                send("\x1b[2J\x1b[H")
                banner()
            elif line == "tail -n 3 logs/access.log" and cwd == "/srv/app":
                for row in access_log(color=True):
                    send(row + "\r\n")
            elif line == "uptime":
                send(" 08:49:12 up 12 days,  3:22,  2 users,  load average: 0.31, 0.24, 0.19\r\n")
            elif line:
                send("Fixture commands: pwd, ls, cd, echo, clear, uptime, exit\r\n")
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
    backup_enabled = os.environ.pop("HOPTERM_TEST_BACKUP", "") == "1"
    forward_port = int(os.environ.pop("HOPTERM_TEST_FORWARD_PORT", "0"))
    if forward_port and not 1024 <= forward_port <= 65535:
        raise SystemExit("The forwarding fixture requires an unprivileged test port")
    faults = set(os.environ.pop("HOPTERM_TEST_SFTP_FAULT", "").split(","))
    backup_key = os.urandom(32)
    snapshot = None

    async def backup(reader, writer):
        # Terminate the one permitted direct-tcpip channel here. Never open a
        # real outbound connection, even if a backup daemon is running locally.
        nonlocal snapshot
        try:
            if await reader.readexactly(8) != b"HOPNET01":
                return
            op = await reader.readexactly(1)
            if not hmac.compare_digest(backup_key, await reader.readexactly(32)):
                writer.write(b"\x01")
                return
            writer.write(b"\0")
            if op == b"\x01":
                writer.write((1).to_bytes(8, "big"))
                size = int.from_bytes(await reader.readexactly(4), "big")
                if not 57 <= size <= 4 * 1024 * 1024 + 56:
                    return
                body = await reader.readexactly(size)
                if not body.startswith(b"HOPBAK01") or b"ssh-private-marker" in body or b"htr1_" in body:
                    return
                snapshot = body
                writer.write(b"\0")
            elif op == b"\x02":
                revision = int.from_bytes(await reader.readexactly(8), "big")
                if revision in (0, 1) and snapshot:
                    writer.write(b"\0" + len(snapshot).to_bytes(4, "big") + snapshot)
                else:
                    writer.write(b"\x02")
        finally:
            writer.close()

    async def echo(reader, writer):
        # End the direct-tcpip channel here. Never resolve a host or connect
        # to an actual service, even when the request names an IPv4 address.
        try:
            writer.write(b"fixture ready\n")
            while data := await reader.read(16384):
                writer.write(data)
                await writer.drain()
        finally:
            writer.close()

    class Server(asyncssh.SSHServer):
        def connection_requested(self, dest_host, dest_port, orig_host, orig_port):
            if backup_enabled and (dest_host, dest_port) == ("127.0.0.1", 8741):
                return backup
            if forward_port and dest_port == 9437 and dest_host in ("echo.invalid", "127.0.0.1"):
                return echo
            return False

        def server_requested(self, listen_host, listen_port):
            # Opt-in only. AsyncSSH may bind exactly one designated loopback
            # port and relay incoming streams back over this SSH connection.
            return bool(forward_port and (listen_host, listen_port) == ("127.0.0.1", forward_port))

        def password_auth_supported(self):
            return True

        def validate_password(self, username, password):
            return username == user and hmac.compare_digest(secret.encode(), password.encode())

    with tempfile.TemporaryDirectory(prefix="hopterm-test-") as tmp:
        root = Path(tmp).resolve()
        app = root / "srv/app"
        (app / "logs").mkdir(parents=True)
        (app / "public").mkdir()
        (app / "backups").mkdir()
        (app / "compose.yaml").write_bytes(b"services: {}\n")
        (app / "config.toml").write_bytes(b"port = 8080\n")
        (app / "version.txt").write_bytes(b"1.2.0\n")
        (app / "server.log").write_bytes(b"ready\n")
        (app / "logs/test.txt").write_bytes(b"hello\n")
        (app / "logs/access.log").write_bytes(("\n".join(access_log()) + "\n").encode())
        (app / "logs/error.log").touch()

        async def respond(process):
            command = process.command
            if command and "/proc/uptime" in command and "echo HT1" in command:
                await monitor(process)
            elif not command or "HOPTERM_RC" in command:
                await terminal(process, root)
            else:
                process.exit(127)

        stopping = asyncio.Event()
        active = set()
        listener = await asyncssh.create_server(
            Server, "127.0.0.1", 0, server_host_keys=[host_key],
            process_factory=respond, encoding=None, line_editor=False,
            sftp_factory=lambda channel: LocalFiles(channel, root, faults, stopping, active),
        )
        async with listener:
            details = {
                "port": listener.get_port(),
                "user": user,
                "fingerprint": host_key.get_fingerprint("sha256"),
            }
            if backup_enabled:
                check = hashlib.sha256(b"hts1_" + backup_key).digest()[:4]
                details["token"] = "hts1_" + base64.urlsafe_b64encode(backup_key + check).decode()
            print(json.dumps(details), flush=True)
            await asyncio.to_thread(sys.stdin.buffer.read, 1)
            # Release any delayed response and let AsyncSSH close handles
            # before TemporaryDirectory removes the fixture on Windows.
            stopping.set()
            for _ in range(100):
                if not active:
                    break
                await asyncio.sleep(0.01)


if __name__ == "__main__":
    asyncio.run(main())
