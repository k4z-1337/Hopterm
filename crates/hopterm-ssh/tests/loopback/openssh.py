"""Opt-in disposable OpenSSH and OpenSSH agent fixture for the Linux CI runner."""

import os
from pathlib import Path
import pwd
import shutil
import socket
import subprocess
import sys
import tempfile
import time


def wait_for(process, ready):
    for _ in range(100):
        if process.poll() is not None:
            raise RuntimeError("OpenSSH fixture exited")
        if ready.exists():
            return
        time.sleep(0.05)
    raise RuntimeError("OpenSSH fixture did not start")


def stop(process):
    if process.poll() is None:
        process.terminate()
        try:
            process.wait(5)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()


def main():
    if sys.platform != "linux" or os.getuid() == 0:
        raise RuntimeError("Use a disposable unprivileged Linux runner")
    daemon = shutil.which("sshd") or "/usr/sbin/sshd"
    user = pwd.getpwuid(os.getuid()).pw_name
    # Keep the authorized key under the runner account. sshd StrictModes
    # rejects a world-writable ancestor such as /tmp even for a mode-0700 child.
    parent = os.environ.get("RUNNER_TEMP") or os.getcwd()
    with tempfile.TemporaryDirectory(dir=parent, prefix="hopterm-ssh-") as tmp:
        root = Path(tmp)
        sock = root / "agent.sock"
        pid = root / "test.pid"
        env = dict(os.environ, SSH_AUTH_SOCK=str(sock))
        env.pop("SSH_AGENT_PID", None)
        for key in ("host", "other", "authorized"):
            subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "",
                            "-C", key, "-f", root / key], check=True)
        with socket.socket() as port_check:
            port_check.bind(("127.0.0.1", 0))
            port = port_check.getsockname()[1]
        config = root / "sshd_config"
        config.write_text(
            f"ListenAddress 127.0.0.1\nPort {port}\nPidFile {pid}\n"
            f"HostKey {root}/host\nAuthorizedKeysFile {root}/authorized.pub\n"
            f"AllowUsers {user}\nAuthenticationMethods publickey\n"
            "PasswordAuthentication no\nKbdInteractiveAuthentication no\n"
            "UsePAM no\nPermitRootLogin no\nPermitUserRC no\nDisableForwarding yes\nStrictModes yes\n"
            "Subsystem sftp internal-sftp\n",
            encoding="ascii",
        )
        # Match the best hybrid available on this runner, independently
        # of the compiled client. Check classical fallback on older servers.
        settings = subprocess.check_output([daemon, "-T", "-f", config], text=True)
        offered = next(line.split()[1].split(",") for line in settings.splitlines()
                       if line.startswith("kexalgorithms "))
        preferences = ("mlkem768x25519-sha256", "sntrup761x25519-sha512",
                       "sntrup761x25519-sha512@openssh.com", "curve25519-sha256",
                       "curve25519-sha256@libssh.org")
        env["HOPTERM_SSHD_EXPECT_KEX"] = next(k for k in preferences if k in offered)
        agent = subprocess.Popen(["ssh-agent", "-D", "-a", sock],
                                 stdout=subprocess.DEVNULL, env=env)
        try:
            wait_for(agent, sock)
            subprocess.run(["ssh-add", "-q", root / "other", root / "authorized"],
                           env=env, check=True)
            fingerprint = subprocess.check_output(
                ["ssh-keygen", "-lf", root / "host.pub", "-E", "sha256"],
                text=True,
            ).split()[1]
            server = subprocess.Popen([daemon, "-D", "-e", "-f", config])
            try:
                wait_for(server, pid)
                env.update(HOPTERM_SSHD_USER=user, HOPTERM_SSHD_PORT=str(port),
                           HOPTERM_SSHD_FINGERPRINT=fingerprint,
                           HOPTERM_SSHD_TEST_KEY=str(root / "authorized"))
                subprocess.run([sys.argv[1], "--exact", sys.argv[2], "--ignored", "--nocapture"],
                               env=env, check=True, timeout=60)
            finally:
                stop(server)
        finally:
            stop(agent)


if __name__ == "__main__":
    main()
