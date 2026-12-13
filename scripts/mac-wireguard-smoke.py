"""Disposable macOS CI only. Exercise real Rosenpass delivery to two private utuns.

Run after installing the verified HopTerm VPN tools on an isolated Mac runner:
sudo -n /usr/bin/env HOPTERM_TEST_MAC_VPN=1 /usr/bin/python3 -I -S scripts/mac-wireguard-smoke.py

Only fresh, unnumbered interfaces are brought up. There are no allowed IPs,
route changes, DNS settings, packet-filter commands or external endpoints.
"""

import base64
import binascii
import os
import re
import signal
import socket
import stat
import subprocess
import sys
import tempfile
import time
from contextlib import ExitStack
from pathlib import Path


TOOLS = Path("/Library/PrivilegedHelperTools/io.github.mclol0.hopterm.vpn-tools")
UAPI = Path("/private/var/run/wireguard")
WG = TOOLS / "wg"
GO = TOOLS / "wireguard-go"
RP = TOOLS / "rosenpass"
NULL = subprocess.DEVNULL


def require(condition, reason):
    if not condition:
        raise RuntimeError(reason)


def preflight():
    if (sys.platform != "darwin" or os.environ.get("HOPTERM_TEST_MAC_VPN") != "1"
            or os.getuid() != 0 or os.geteuid() != 0):
        raise SystemExit("Run only on a disposable, explicitly opted-in macOS CI machine.")
    for path in (TOOLS.parent, TOOLS, WG, GO, RP):
        info = path.lstat()
        kind = stat.S_ISDIR if path in (TOOLS.parent, TOOLS) else stat.S_ISREG
        require(kind(info.st_mode) and info.st_uid == 0 and not info.st_mode & 0o6022
                and info.st_mode & 0o100, "Missing or untrusted WireGuard/Rosenpass installation.")
    if os.path.lexists(UAPI):
        info = UAPI.lstat()
        require(stat.S_ISDIR(info.st_mode) and info.st_uid == 0 and not info.st_mode & 0o022
                and not any(UAPI.iterdir()), "A WireGuard control directory is already in use.")


def run(options, *args, data=b""):
    # Never forward child diagnostics, keys, or command arguments into CI logs.
    result = subprocess.run(args, input=data, stdout=subprocess.PIPE, stderr=NULL,
                            timeout=60 if args[0] == RP else 10, **options)
    require(result.returncode == 0, f"{Path(args[0]).name} {args[1]} failed.")
    return result.stdout.strip()


def stop(process):
    if process.poll() is None:
        process.terminate()
        try:
            process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()


def launch(stack, options, *args):
    process = subprocess.Popen(args, stdin=NULL, stdout=NULL, stderr=NULL, **options)
    stack.callback(stop, process)
    return process


def key(encoded):
    try:
        raw = base64.b64decode(encoded, validate=True)
    except binascii.Error:
        raise RuntimeError("WireGuard did not provide a Base64 key.") from None
    require(len(raw) == 32 and any(raw), "Invalid or missing WireGuard key.")
    return raw


class Peer:
    def __init__(self, stack, options, label):
        self.options = options
        self.secret = label + ".sec"
        self.public = label + ".pub"
        run(options, RP, "gen-keys", "--secret-key", self.secret, "--public-key", self.public)

        # Ask Darwin for a new utun. Never guess a name or adopt a preexisting
        # device, even if the host already has unrelated Apple utuns.
        previous = dict(socket.if_nameindex())
        namefile = options["cwd"] / (label + ".name")
        env = dict(options["env"], WG_TUN_NAME_FILE=str(namefile))
        self.go = launch(stack, dict(options, env=env), GO, "-f", "utun")
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            require(self.go.poll() is None, "wireguard-go exited during startup.")
            name = namefile.read_text().strip() if namefile.is_file() else ""
            if re.fullmatch(r"utun[0-9]{1,6}", name):
                require(name not in previous.values(), "Refusing to use an existing interface.")
                control = UAPI / (name + ".sock")
                if control.is_socket() and control.lstat().st_uid == 0:
                    self.name = name
                    self.index = socket.if_nametoindex(name)
                    require(self.index not in previous, "Refusing a reused interface index.")
                    break
            time.sleep(0.05)
        else:
            raise RuntimeError("Timed out waiting for the new WireGuard interface.")

        require(not self.show("peers"), "The new interface already has peers.")
        private = run(options, WG, "genkey")
        key(private)
        self.configure("private-key", "/dev/stdin", data=private)
        self.wg_public = self.show("public-key")
        key(self.wg_public)
        self.check()
        run(options, "/sbin/ifconfig", self.name, "up")
        # wireguard-go picks a free UDP listen port when the device comes up.
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            port = int(self.show("listen-port"))
            if 0 < port <= 65535:
                self.address = f"127.0.0.1:{port}"
                return
            time.sleep(0.1)
        raise RuntimeError("WireGuard did not open a UDP listener.")

    def check(self):
        require(self.go.poll() is None and socket.if_nametoindex(self.name) == self.index,
                "The ephemeral wireguard-go device disappeared.")

    def show(self, field):
        self.check()
        return run(self.options, WG, "show", self.name, field)

    def configure(self, *args, data=b""):
        self.check()
        run(self.options, WG, "set", self.name, *args, data=data)

    def value(self, field):
        fields = self.show(field).split()
        require(len(fields) == 2 and fields[0] == self.other.wg_public,
                "Unexpected WireGuard peer or response.")
        return fields[1]

    def pair(self, other):
        self.other = other
        initial = run(self.options, WG, "genpsk")
        self.configure("peer", other.wg_public, "preshared-key", "/dev/stdin",
                       "endpoint", other.address, data=initial)
        self.initial = key(initial)
        require(self.psk() == self.initial and self.value("latest-handshakes") == b"0",
                "WireGuard did not start with the isolated test key.")

    def psk(self):
        return key(self.value("preshared-keys"))

    def exchange(self, stack, listen, endpoint=None):
        args = [RP, "exchange", "secret-key", self.secret, "public-key", self.public,
                "listen", listen, "peer", "public-key", self.other.public]
        if endpoint:
            args.extend(["endpoint", endpoint])
        args.extend(["wireguard", self.name, self.other.wg_public])
        self.rp = launch(stack, self.options, *args)


def wait_for(peers, condition, failure):
    deadline = time.monotonic() + 45
    while time.monotonic() < deadline:
        for peer in peers:
            peer.check()
            require(peer.rp.poll() is None, "A Rosenpass process exited early.")
        if condition():
            return
        time.sleep(0.25)
    raise RuntimeError(failure)


def exercise(options):
    with ExitStack() as stack:
        server = Peer(stack, options, "server")
        client = Peer(stack, options, "client")
        peers = (server, client)
        server.pair(client)
        client.pair(server)
        require(client.initial != server.initial, "Expected independent initial keys.")
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as port:
            port.bind(("127.0.0.1", 0))
            address = f"127.0.0.1:{port.getsockname()[1]}"
        server.exchange(stack, address)
        client.exchange(stack, "127.0.0.1:0", address)

        def delivered():
            current = server.psk()
            return current not in (server.initial, client.initial) and current == client.psk()

        wait_for(peers, delivered, "Rosenpass did not deliver matching replacement keys.")
        # A keepalive elicits a real encrypted handshake without sending any
        # host IP traffic through either utun or changing the routing table.
        client.configure("peer", server.wg_public, "persistent-keepalive", "5")
        wait_for(peers, lambda: all(int(p.value("latest-handshakes")) > 0 for p in peers),
                 "WireGuard did not complete both sides of the loopback handshake.")
        require(delivered(), "The peer keys diverged during the handshake.")
        for peer in peers:
            require(peer.value("endpoints") == peer.other.address.encode(),
                    "Unexpected WireGuard endpoint.")

    # Closing the foreground wireguard-go processes releases their utuns.
    # Do not issue cleanup commands against a possibly reassigned name.
    deadline = time.monotonic() + 5
    while time.monotonic() < deadline:
        interfaces = dict(socket.if_nameindex())
        if all(interfaces.get(p.index) != p.name for p in peers):
            return
        time.sleep(0.1)
    raise RuntimeError("A temporary WireGuard device did not disappear.")


def interrupted(_signum, _frame):
    raise KeyboardInterrupt


def main():
    preflight()
    signal.signal(signal.SIGTERM, interrupted)
    os.umask(0o077)
    with tempfile.TemporaryDirectory(dir="/private/tmp", prefix="hopterm-wg-") as tmp:
        env = {"HOME": tmp, "PATH": f"{TOOLS}:/usr/bin:/bin:/usr/sbin:/sbin", "LC_ALL": "C"}
        exercise({"cwd": Path(tmp), "env": env})
    print("Verified Rosenpass key delivery and a two-way WireGuard handshake on macOS loopback.")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.SubprocessError):
        raise SystemExit("Mac VPN test command failed or timed out.") from None
