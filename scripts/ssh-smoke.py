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
import re
import shlex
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
        self.root = root
        self.faults = faults
        self.stopping = stopping
        self.active = active
        self.disconnected = False
        self.private_stages = set()
        self.editor_modes = {}
        self.widened_stage = None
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
        if offset == 0 and "deny-first-read" in self.faults:
            raise asyncssh.SFTPPermissionDenied("Saved prefix requested")
        if offset >= 128 * 1024 and "slow-download" in self.faults:
            self.faults.remove("slow-download")
            await asyncio.sleep(0.6)
        if offset == 32768 and "short-read" in self.faults:
            self.faults.remove("short-read")
            size = min(73, size)
        data = super().read(file_obj, offset, size)
        if data and offset >= 32768 and "corrupt-prefix" in self.faults:
            self.faults.remove("corrupt-prefix")
            return data[:-1] + bytes([data[-1] ^ 1])
        return data

    def open(self, path, pflags, attrs):
        if (path == b"/srv/app/sample.bin" and pflags & asyncssh.FXF_READ
                and "rewrite-prefix" in self.faults):
            # Only this disposable fixture's seeded file. Simulate a writer
            # replacing content while preserving SFTP v3 size and timestamp.
            self.faults.remove("rewrite-prefix")
            source = self.root / "srv/app/sample.bin"
            info = os.stat(source)
            with open(source, "r+b") as edited:
                edited.seek(270_000)
                byte = edited.read(1)
                edited.seek(270_000)
                edited.write(bytes([byte[0] ^ 1]))
            os.utime(source, ns=(info.st_atime_ns, info.st_mtime_ns))
        file_obj = super().open(path, pflags, attrs)
        # NTFS doesn't expose POSIX group/other bits. Emulate the requested
        # mode only for an exclusively created, private test stage. Keep
        # sizes, timestamps and file types from the actual filesystem.
        if (os.name == "nt" and "relay" in self.faults and path.endswith(b".part")
                and pflags & asyncssh.FXF_EXCL and attrs.permissions == 0o600):
            self.private_stages.add(os.fstat(file_obj.fileno()).st_ino)
        if (os.name == "nt" and "editor" in self.faults and path.endswith(b".part/draft")
                and pflags & asyncssh.FXF_EXCL):
            self.editor_modes[os.fstat(file_obj.fileno()).st_ino] = attrs.permissions
        return file_obj

    def mkdir(self, path, attrs):
        result = super().mkdir(path, attrs)
        if os.name == "nt" and "editor" in self.faults and path.endswith(b".part"):
            self.editor_modes[super().lstat(path).st_ino] = attrs.permissions
        return result

    def fsetstat(self, file_obj, attrs):
        if os.name == "nt" and "editor" in self.faults and attrs.permissions is not None:
            # Windows lacks POSIX permission bits. Preserve real file content,
            # identifiers and timestamps while modeling the mode on the handle.
            self.editor_modes[os.fstat(file_obj.fileno()).st_ino] = attrs.permissions
            return None
        return super().fsetstat(file_obj, attrs)

    def posix_rename(self, oldpath, newpath):
        if "deny-replace" in self.faults:
            self.faults.remove("deny-replace")
            raise asyncssh.SFTPOpUnsupported("No atomic replace")
        return super().posix_rename(oldpath, newpath)

    def stage_attrs(self, info):
        if info.st_ino in self.editor_modes:
            attrs = asyncssh.SFTPAttrs.from_local(info)
            attrs.permissions = stat.S_IFMT(info.st_mode) | self.editor_modes[info.st_ino]
            return attrs
        if info.st_ino == self.widened_stage:
            attrs = asyncssh.SFTPAttrs.from_local(info)
            attrs.permissions = stat.S_IFREG | 0o644
            return attrs
        if info.st_ino in self.private_stages and stat.S_ISREG(info.st_mode):
            attrs = asyncssh.SFTPAttrs.from_local(info)
            attrs.permissions = stat.S_IFREG | 0o600
            return attrs
        return info

    def fstat(self, file_obj):
        info = super().fstat(file_obj)
        if "changed-handle" in self.faults:
            # Only the opened object changes. The path still looks correct.
            self.faults.remove("changed-handle")
            attrs = asyncssh.SFTPAttrs.from_local(info)
            attrs.size += 1
            return attrs
        if info.st_size and file_obj.writable() and "widen-stage" in self.faults:
            # Simulate chmod after staging starts. FSTAT and LSTAT agree.
            self.faults.remove("widen-stage")
            self.widened_stage = info.st_ino
        return self.stage_attrs(info)

    def lstat(self, path):
        if path.endswith(b".part") and "replaced-stage" in self.faults:
            # Same-size regular file at the path, different from the handle.
            info = super().lstat(path)
            attrs = asyncssh.SFTPAttrs.from_local(info)
            attrs.permissions ^= stat.S_IXUSR
            return attrs
        if path.endswith(b".part") and "link-prefix" in self.faults:
            self.faults.remove("link-prefix")
            # Return symlink attributes without creating a real filesystem link.
            return asyncssh.SFTPAttrs(size=1, permissions=stat.S_IFLNK | 0o600)
        return self.stage_attrs(super().lstat(path))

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
        # Concurrent relay requests can legitimately fill holes out of order.
        # Resumable uploads must still respect the verified prefix.
        if ("relay" not in self.faults and os.environ.get("HOPTERM_TEST_APPEND_ONLY") == "1"
                and offset < file_obj.seek(0, os.SEEK_END)):
            raise asyncssh.SFTPFailure("Partial data cannot be overwritten")
        return super().write(file_obj, offset, data)


async def monitor(process):
    count = busy = idle = received = sent = 0
    trace = os.environ.get("HOPTERM_TEST_MONITOR_TRACE") == "1"
    if trace:
        print("open", flush=True)
    # Keep the first two samples exact for the rate assertions.
    activity = (18, 21, 33, 15, 11, 16, 25, 22, 19, 37, 24, 18)
    async for request in process.stdin:
        if request not in (b"all\n", b"tick\n", b"all-net\n"):
            break
        if trace:
            print(request.decode("ascii").strip(), flush=True)
        count += 1
        disk = ""
        if request != b"tick\n":
            disk = "/dev/vda1 83886080 33554432 50331648 40% /\nMOUNTS\n"
            disk += "/dev/vda1 ext4 83886080 33554432 50331648 40% /\n/dev/vdb xfs 2000 500 1500 25% /data\n"
            if request == b"all-net\n":
                disk += "store:/reports nfs4 5000 1000 4000 20% /mnt/reports\n"
            disk += "\nNFS\n/mnt/reports nfs4\n\n"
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
            f"lo: {count} 0 0 0 0 0 0 0 {count} 0 0 0 0 0 0 0\n"
            f"FILES\n800 0 12000\nDISK\n{disk}END\n"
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


class Workspace:
    """Accept only the exact protocol for one test-generated workspace ID."""

    def __init__(self, root, mode):
        ident = os.environ.pop("HOPTERM_TEST_WORKSPACE", "")
        if mode not in ("mock", "missing", "replaced", "live") or not re.fullmatch("[0-9a-f]{32}", ident):
            raise ValueError("Invalid workspace fixture")
        if mode == "live" and (sys.platform != "linux" or not Path("/usr/bin/tmux").is_file()):
            raise RuntimeError("The live workspace test requires Linux and /usr/bin/tmux")
        self.root = root
        self.name = name = "hopterm-" + ident
        self.session_target = "=" + name
        # Commands taking a target-pane need the colon to disambiguate
        # a session from a window or pane in the current session.
        self.pane_target = self.session_target + ":"
        self.mode = mode
        self.pid = None
        self.pane = None
        self.count = 0
        self.exists = mode == "replaced"
        tmux = f"tmux -L {name}"
        prefix = "exec sh -c 'command -v tmux >/dev/null 2>&1 || exit 127; "
        attach_only = (
            f"{tmux} has-session -t ={name} >/dev/null 2>&1 || exit 44; "
            f'clients=$({tmux} list-clients -t ={name} -F "#{{client_pid}}" 2>/dev/null) || exit 44; '
            '[ -z "$clients" ] || exit 45; '
        )
        ready = 'printf "HOPTERM-TMUX %s\\n" "$$"; exec ' + tmux + " -f /dev/null "
        self.create = prefix + ready + f"new-session -s {name}'"
        self.attach = prefix + attach_only + ready + f"attach-session -t ={name}'"
        self.verify = tmux + " list-clients -F '#{client_pid} #{session_name}'"
        self.cwd = tmux + " display-message -p -t '=" + name + ":' '#{pane_current_path}'"

    async def spawn(self, *args):
        # Linux only. A private socket, HOME and environment keep this server
        # separate from real tmux sessions. No SSH text is passed to it.
        env = {"HOME": str(self.root), "PATH": "/usr/bin:/bin", "TERM": "xterm", "LC_ALL": "C.UTF-8"}
        return await asyncio.create_subprocess_exec(
            "/usr/bin/tmux", "-S", str(self.root / "test.sock"), "-f", "/dev/null", *args,
            cwd=self.root, env=env, stdin=asyncio.subprocess.PIPE,
            stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.DEVNULL,
        )

    async def finish(self, child, data=None):
        try:
            out, _ = await asyncio.wait_for(child.communicate(data), 3)
            return out.strip() if child.returncode == 0 else None
        except BaseException:
            if child.returncode is None:
                try:
                    child.kill()
                except ProcessLookupError:
                    pass
                await child.wait()
            raise

    async def query(self, *args):
        return await self.finish(await self.spawn(*args))

    async def attach_status(self):
        # A successful has-session prints nothing. Preserve the distinction
        # between success with empty output and an unsuccessful exit.
        if await self.query("has-session", "-t", self.session_target) is None:
            return 44
        pids = await self.query("list-clients", "-t", self.session_target, "-F", "#{client_pid}")
        if pids is None:
            return 44
        return 45 if pids else 0

    async def start_client(self, attach):
        # Control mode performs a real attach without piping untrusted SSH
        # input to tmux. The pane runs only cat, never an interactive shell.
        args = (("attach-session", "-t", self.session_target) if attach else
                ("new-session", "-s", self.name, "/bin/cat", "-u"))
        child = await self.spawn("-C", *args)
        try:
            expected = f"{child.pid} {self.name}".encode()
            for _ in range(80):
                if child.returncode is not None:
                    raise RuntimeError("tmux control client exited before attaching")
                if await self.clients() == expected:
                    break
                await asyncio.sleep(0.025)
            else:
                raise RuntimeError("tmux client did not attach")
            pane = await self.query("display-message", "-p", "-t", self.pane_target, "#{pane_pid}")
            if not pane or not pane.isdigit() or (attach and pane != self.pane):
                raise RuntimeError("Lost tmux pane")
            self.pane = pane
            return child
        except BaseException:
            await self.detach(child)
            raise

    async def clients(self):
        return await self.query("list-clients", "-F", "#{client_pid} #{session_name}")

    async def detach(self, child):
        if child and child.returncode is None:
            # In control mode an empty line detaches just this client. Drain
            # notifications until it exits, without executing any SSH input.
            await self.finish(child, b"\n")

    async def handle(self, process):
        command = process.command
        live = self.mode == "live"
        if command in (self.cwd, self.verify) and self.pid:
            if command == self.cwd:
                value = b"/srv/app"
            elif live:
                value = await self.clients()
            else:
                name = "replaced" if self.mode == "replaced" else self.name
                value = f"{self.pid} {name}".encode()
            if value:
                process.stdout.write(value + b"\n")
            process.exit(0 if value else 1)
            return
        if command not in (self.create, self.attach) or not process.term_type:
            return process.exit(126)
        if self.mode == "missing":
            return process.exit(127)
        attach = command == self.attach
        if live and attach:
            status = await self.attach_status()
            if status:
                return process.exit(status)
        elif attach and not self.exists:
            return process.exit(44)
        if not attach and self.exists:
            return process.exit(1)
        if self.pid:
            return process.exit(45)
        child = await self.start_client(attach) if live else None
        self.exists = True
        self.pid = child.pid if child else 2345
        try:
            process.stdout.write(f"HOPTERM-TMUX {self.pid}\r\n".encode())
            process.stdout.write(b"workspace attached\r\n" if attach else b"workspace created\r\n")
            pending = b""
            while data := await process.stdin.read(64):
                pending += data
                if len(pending) > 128:
                    return process.exit(126)
                while b"\r" in pending:
                    action, pending = pending.split(b"\r", 1)
                    if action == b"disconnect":
                        await self.detach(child)
                        child = None
                        if live:
                            # Allow the server to reap its old client. Never
                            # report a disconnect as successful if the pane
                            # died with it or the prior client stayed attached.
                            for _ in range(40):
                                if await self.attach_status() == 0:
                                    break
                                await asyncio.sleep(0.025)
                            else:
                                raise RuntimeError("tmux did not preserve a detached session")
                        process.channel.get_connection().abort()
                        return
                    if action == b"record":
                        self.count += 1
                        if live:
                            if await self.query("set-option", "-t", self.pane_target, "@test", str(self.count)) is None:
                                raise RuntimeError("Failed to store the tmux test option")
                        process.stdout.write(f"recorded {self.count}\r\n".encode())
                    elif action == b"inspect":
                        value = (await self.query("show-options", "-qv", "-t", self.pane_target, "@test")
                                 if live else str(self.count).encode())
                        if not value:
                            raise RuntimeError("Missing tmux test option")
                        process.stdout.write(b"inspected " + value + b"\r\n")
                    else:
                        return process.exit(126)
        finally:
            self.pid = None
            await self.detach(child)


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
    tmux_mode = os.environ.pop("HOPTERM_TEST_TMUX", "")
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

    class SetupSession(asyncssh.SSHServerSession):
        """Exercise a server which adjusts its window before acknowledging setup."""
        def connection_made(self, chan):
            self.chan = chan

        def adjust_window(self):
            from asyncssh.constants import MSG_CHANNEL_WINDOW_ADJUST
            from asyncssh.packet import UInt32
            self.chan.send_packet(MSG_CHANNEL_WINDOW_ADJUST, UInt32(32768))

        def pty_requested(self, term_type, term_size, term_modes):
            self.adjust_window()
            if "deny-first-pty" in faults:
                faults.remove("deny-first-pty")
                return False
            return "deny-pty" not in faults

        def exec_requested(self, command):
            self.adjust_window()
            return False

        def shell_requested(self):
            self.adjust_window()
            return "deny-shell" not in faults

        def session_started(self):
            self.chan.write(b"login shell ready\r\n")

        def data_received(self, data, datatype):
            self.chan.write(data)

    class Server(asyncssh.SSHServer):
        def session_requested(self):
            return SetupSession() if "window-first" in faults else False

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

    # Keep the private Unix socket below the Linux path limit even in CI
    # jobs with a long TMPDIR. The SFTP root never contains the socket.
    with tempfile.TemporaryDirectory(prefix="hopterm-test-", dir="/tmp" if tmux_mode == "live" else None) as tmp:
        workspace = Workspace(Path(tmp).resolve(), tmux_mode) if tmux_mode else None
        root = Path(tmp).resolve() / "sftp"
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

        gateway_mode = None
        gateway_scripts = Path(__file__).resolve().parents[1] / "crates/hopterm-ssh/src/gateway"

        async def gateway(process):
            # Parse the wire format only. Never run a helper, sudo or any shell.
            nonlocal gateway_mode
            marker = os.environ.get("HOPTERM_TEST_WORKSPACE", "")
            if process.term_type or (marker and marker in process.command) or secret in process.command:
                return process.exit(126)
            args = shlex.split(process.command)
            if args[:8] == ["/usr/bin/sudo", "-k", "-S", "-p", "HT_ADMIN_PROMPT", "--", "/bin/bash", "-c"]:
                gate = 'printf HT_ADMIN_READY >&2; IFS= read -r ack && [ "$ack" = HT_RUN ] || exit 1; exec '
                if len(args) != 9 or not args[8].startswith(gate):
                    return process.exit(126)
                args = shlex.split(args[8].removeprefix(gate))
                if "vpn-no-prompt" not in faults:
                    process.stderr.write(b"fixture-diagnostic\x1b[2J\nHT_ADMIN_")
                    await asyncio.sleep(0.01)
                    process.stderr.write(b"PROMPT")
                    expected = (marker + ": $()'! \n").encode()
                    if not marker or not hmac.compare_digest(await process.stdin.readline(), expected):
                        faults.add("vpn-unexpected-input")
                        return process.exit(1)
                    if "vpn-repeat" in faults:
                        process.stderr.write(b"fixture-diagnostic\nHT_ADMIN_PROMPT")
                        if await process.stdin.read():
                            faults.add("vpn-unexpected-input")
                        return process.exit(1)
                process.stderr.write(b"HT_ADMIN_READY")
                if await process.stdin.readline() != b"HT_RUN\n":
                    return process.exit(126)
            elif args[:4] == ["/usr/bin/sudo", "-k", "-n", "--"]:
                args = args[4:]
            elif args[:2] == ["sudo", "-n"]:
                args = args[2:]
            elif args == ["/bin/sh", "-c", (gateway_scripts / "check.sh").read_text("utf8"), "hopterm-route"]:
                if await process.stdin.read():
                    return process.exit(126)
                process.stdout.write(b"private\n" if gateway_mode is not None else b"legacy\n")
                return process.exit(0)
            elif args == ["/bin/sh", "-c", (gateway_scripts / "check.sh").read_text("utf8"), "hopterm-check"]:
                if await process.stdin.read() or "vpn-unexpected-input" in faults:
                    return process.exit(126)
                tools = int(gateway_mode is not None)
                forward = int(gateway_mode == "forward")
                report = f"ready ubuntu-24.04 {tools} {tools} {tools} 1 1 {forward} 1 {tools} - {tools} 0\n"
                process.stdout.write(report.encode())
                return process.exit(0)
            else:
                return process.exit(126)
            payload = await process.stdin.read()
            if len(args) == 6 and args[-2] in ("keep", "forward") and args[-1] == "a" * 64:
                program = (gateway_scripts / "install.sh").read_text("utf8")
                if args[:4] != ["/bin/bash", "-c", program, "hopterm-install"] or payload:
                    return process.exit(126)
                if "vpn-install-refused" in faults:
                    process.stderr.write(b"fixture-diagnostic\x1b[2J")
                    return process.exit(126)
                gateway_mode = args[-2]
                process.stdout.write(b"installed\n")
                return process.exit(0)
            helper = "/usr/lib/hopterm/gateway/hopterm-vpn" if gateway_mode is not None else "/usr/bin/hopterm-vpn"
            if len(args) != 2 or args[0] != helper or not args[1].startswith("gateway-"):
                return process.exit(126)
            operation = args[1].removeprefix("gateway-")
            if operation not in ("identity", "start", "stop", "status"):
                return process.exit(126)
            if (operation == "start") != bool(payload):
                return process.exit(2)
            process.stderr.write(b"fixture-diagnostic\x1b[2J")
            if payload == b"hold":
                await stopping.wait()
                return
            if payload == b"explain":
                process.stderr.write(b"\nhopterm-vpn: fixture-diagnostic\nhopterm-vpn: Disconnect the existing VPN first\x1b[2J.\n")
                process.stdout.write(b"fixture-diagnostic")
                return process.exit(1)
            if payload == b"oversize":
                process.stdout.write(b"!" * (1024 * 1024 + 1))
            else:
                process.stdout.write(operation.encode() + payload[:24])
            if payload == b"no-status":
                return process.close()
            process.exit(1 if payload == b"refuse" else 0)

        async def respond(process):
            command = process.command
            if "windows-id" in faults:
                if command:
                    process.exit(1)
                else:
                    process.stdout.write(b"default login ready\r\n")
                    await process.stdin.read()
                return
            if workspace:
                await workspace.handle(process)
            elif command and (command.startswith(("sudo -n /usr/bin/hopterm-vpn gateway-", "/usr/bin/sudo -k "))
                              or command.startswith("sudo -n /usr/lib/hopterm/gateway/hopterm-vpn gateway-")
                              or command.endswith((" hopterm-check", " hopterm-route"))):
                await gateway(process)
            elif command and "/proc/uptime" in command and "echo HT1" in command:
                await monitor(process)
            elif not command or "HOPTERM_RC" in command:
                await terminal(process, root)
            else:
                process.exit(127)

        stopping = asyncio.Event()
        active = set()
        listener = await asyncssh.create_server(
            Server, "127.0.0.1", 0, server_host_keys=[host_key],
            **({"server_version": "OpenSSH_for_Windows_10.4"} if "windows-id" in faults else {}),
            process_factory=None if "window-first" in faults else respond, encoding=None, line_editor=False,
            sftp_factory=None if "window-first" in faults else
                lambda channel: LocalFiles(channel, root, faults, stopping, active),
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
            try:
                await asyncio.to_thread(sys.stdin.buffer.read, 1)
            finally:
                if tmux_mode == "live":
                    await workspace.query("kill-server")
            # Release any delayed response and let AsyncSSH close handles
            # before TemporaryDirectory removes the fixture on Windows.
            stopping.set()
            for _ in range(100):
                if not active:
                    break
                await asyncio.sleep(0.01)


if __name__ == "__main__":
    asyncio.run(main())
