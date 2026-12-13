"""Exercise the Linux VPN network layer in two private namespaces, no Internet."""

import contextlib
import json
import os
from pathlib import Path
import secrets
import shlex
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
TEST = "network::tests::isolated_network_lifecycle"


def run(*args):
    result = subprocess.run(args, cwd=ROOT, text=True, capture_output=True)
    if result.returncode:
        details = result.stderr + "\n" + result.stdout[-1600:]
        raise RuntimeError(f"{shlex.join(args)} exited {result.returncode}\n{details}")
    return result.stdout


def test_binary():
    output = run(
        "cargo", "test", "--no-run", "--locked", "--message-format=json",
        "-p", "hopterm-vpn", "--bin", "hopterm-vpn",
    )
    for line in output.splitlines():
        event = json.loads(line)
        if (
            event["reason"] == "compiler-artifact"
            and event["target"]["name"] == "hopterm-vpn"
            and event["profile"]["test"]
            and event.get("executable")
        ):
            return event["executable"]
    raise RuntimeError("Cargo did not produce the Linux hopterm-vpn test executable")


def ip(*args):
    return run("sudo", "-n", "ip", *args)


@contextlib.contextmanager
def network():
    name = "htvpn-test-" + secrets.token_hex(8)
    ip("netns", "add", name)
    try:
        ip("-n", name, "link", "set", "lo", "up")
        yield name
    finally:
        ip("netns", "delete", name)


def main():
    if sys.platform != "linux" or os.geteuid() == 0:
        raise RuntimeError("Run as a regular Linux user on a disposable CI runner with sudo")
    binary = test_binary()
    with network() as client, network() as peer:
        ip("-n", client, "link", "add", "uplink", "type", "veth",
           "peer", "name", "sink", "netns", peer)
        for ns, dev, last in [(client, "uplink", "11"), (peer, "sink", "8")]:
            ip("-n", ns, "link", "set", dev, "up")
            for prefix in ["192.0.2", "198.51.100"]:
                ip("-n", ns, "addr", "add", f"{prefix}.{last}/24", "dev", dev)
            ip("-n", ns, "-6", "addr", "add", f"2001:db8::{last}/64", "dev", dev, "nodad")
        ip("-n", client, "route", "add", "default", "via", "192.0.2.8")
        output = ip(
            "netns", "exec", client, "env", f"HOPTERM_SMOKE_NETNS={client}",
            binary, "--ignored", "--exact", TEST, "--nocapture", "--test-threads=1",
        )
        if "1 passed" not in output:
            raise RuntimeError(f"Expected exactly one isolated lifecycle test\n{output}")
        print(output)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, RuntimeError) as error:
        message = str(error).replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")
        print(f"::error title=VPN network smoke::{message}", file=sys.stderr)
        sys.exit(1)
