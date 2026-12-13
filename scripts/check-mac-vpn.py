"""Native acceptance checks only for a disposable GitHub-hosted Mac."""
import json
import os
from pathlib import Path
import platform
import subprocess as sp
import sys

HELPER = "/Library/PrivilegedHelperTools/io.github.mclol0.hopterm.vpn"


def run(*args, quiet=False, timeout=600):
    result = sp.run(args, check=False, timeout=timeout, text=True, stdout=sp.PIPE, stderr=sp.PIPE)
    if result.returncode:
        detail = (result.stderr if quiet else result.stdout + result.stderr)[-2400:]
        raise RuntimeError(f"{args[0]} failed ({result.returncode}) " + detail)
    return result.stdout


def check():
    if (platform.system() != "Darwin" or os.geteuid() == 0 or
            os.getenv("GITHUB_ACTIONS") != "true" or os.getenv("RUNNER_ENVIRONMENT") != "github-hosted"):
        raise RuntimeError("Requires a disposable GitHub-hosted Mac")
    tools = Path(os.environ["RUNNER_TEMP"]) / "tools"
    root = Path(os.environ.get("CARGO_TARGET_DIR", "target"))
    binary = root.resolve() / "release/hopterm-vpn"
    run("cargo", "+stable", "build", "--release", "--locked", "-p", "hopterm-vpn")
    run("/usr/bin/codesign", "--force", "--sign", "-", binary)
    run("/usr/bin/codesign", "--force", "--sign", "-", tools / "rosenpass")
    run(sys.executable, "scripts/setup-macos-vpn.py", "--helper", binary, "--ci-built", tools)
    out = run("cargo", "+stable", "test", "--no-run", "--locked", "-p", "hopterm-vpn",
              "--bin", "hopterm-vpn", "--message-format=json")
    test, = [row["executable"] for row in map(json.loads, out.splitlines())
             if row.get("executable") and row["profile"]["test"]]
    admin = ["sudo", "-n", "/usr/bin/env", "HOPTERM_TEST_MAC_VPN=1"]
    info = json.loads(run(*admin, HELPER, "client-identity", quiet=True))
    if set(info) != {"wg", "rp"} or (len(info["wg"]), len(info["rp"])) != (44, 698880):
        raise RuntimeError("Wrong Mac public identity format")
    if run(*admin, HELPER, "client-status").strip() != "Stopped":
        raise RuntimeError("Expected a fresh disposable Mac")
    print("::notice::Root helper accepted the native identity format")
    failed = []
    for label, args in (
        ("PF syntax", [test, "macos::network::tests::pf_dry_run", "--ignored", "--exact"]),
        ("WireGuard handshake", ["/usr/bin/python3", "-I", "-S", "scripts/mac-wireguard-smoke.py"]),
        ("launchd lifecycle", [test, "macos::service::launched_job_checks_identity_before_networking",
                                "--ignored", "--exact"]),
        ("Selected network", [test, "macos::worker::selected_network_lifecycle", "--ignored", "--exact"]),
        ("Reconnect", [test, "macos::worker::selected_network_lifecycle", "--ignored", "--exact"]),
    ):
        try:
            log = run(*admin, *args, timeout=90)
            if args[0] == test and "1 passed" not in log:
                raise RuntimeError("Test absent")
            print(f"::notice::{label} passed")
        except (RuntimeError, OSError, sp.TimeoutExpired) as error:
            annotate(label, error)
            failed.append(label)
    if failed:
        sys.exit(1)


def annotate(label, error):
    message = str(error).replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")
    print(f"::error title={label}::{message}", file=sys.stderr)


if __name__ == "__main__":
    try:
        check()
    except (OSError, ValueError, RuntimeError, sp.TimeoutExpired) as err:
        annotate("Mac VPN setup", err)
        sys.exit(1)
