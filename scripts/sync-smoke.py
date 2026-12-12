"""Exercise desktop sync and a reinstall against a disposable PostgreSQL server."""
import json
import os
from pathlib import Path
import secrets
import subprocess
import tempfile
import time

IMAGE = "postgres:17-bookworm@sha256:1eff563f6c868b9b433566e9f3cf6e5c79fbd3b95bf70ec7277d376cdbfc50d7"


def run():
    # No host paths, permanent volumes, desktop credentials or external listeners.
    env = dict(os.environ, POSTGRES_PASSWORD=secrets.token_hex(32))
    server = subprocess.check_output([
        "docker", "run", "--rm", "-d", "-e", "POSTGRES_PASSWORD",
        "-p", "127.0.0.1::5432", IMAGE,
    ], env=env, text=True).strip()
    try:
        port = subprocess.check_output(
            ["docker", "port", server, "5432/tcp"], text=True
        ).strip().removeprefix("127.0.0.1:")
        for _ in range(60):
            if subprocess.run([
                "docker", "exec", server, "pg_isready", "-q", "-h", "127.0.0.1",
                "-U", "postgres",
            ]).returncode == 0:
                break
            time.sleep(1)
        else:
            raise RuntimeError("PostgreSQL did not start")
        # Only the ephemeral test role gets used by the desktop test process.
        password = secrets.token_hex(32)
        subprocess.run(
            ["docker", "exec", "-i", server, "psql", "-X", "-v", "ON_ERROR_STOP=1",
             "-U", "postgres", "-d", "postgres"],
            input=f"CREATE ROLE ht_fixture LOGIN CREATEDB PASSWORD '{password}';\n",
            text=True, check=True,
        )
        with tempfile.TemporaryDirectory() as tmp:
            cfg = Path(tmp) / "fixture.json"
            cfg.write_text(json.dumps(dict(host="127.0.0.1", user="ht_fixture",
                                         port=int(port), password=password,
                                         database="hopterm_sync")), encoding="utf-8")
            subprocess.run([
                "cargo", "+stable", "test", "--locked", "-p", "hopterm",
                "reinstall_uses_only_a_database_login", "--", "--ignored",
            ], env=dict(os.environ, HOPTERM_SYNC_TEST_ENGINE="Postgres",
                        HOPTERM_SYNC_TEST_JSON=str(cfg.absolute())), check=True)
    finally:
        subprocess.run(["docker", "rm", "-f", server], check=True)


if __name__ == "__main__":
    run()
