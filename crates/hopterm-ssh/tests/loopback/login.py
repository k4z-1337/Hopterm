"""Ephemeral loopback-only challenge and gateway fixture. No system SSH agent."""

import asyncio
import hmac
import os
import sys

import asyncssh


PASSWORD = os.environ.pop("HOPTERM_TEST_PASSWORD")
TARGET_PORT = int(os.environ.pop("HOPTERM_TEST_JUMP_PORT"))


class Login(asyncssh.SSHServer):
    stage = 0
    password_accepted = False

    def connection_made(self, conn):
        self.connection = conn

    def connection_requested(self, dest_host, dest_port, orig_host, orig_port):
        # Only a second, disposable SSH fixture on this PC can be reached.
        return dest_host == "127.0.0.1" and dest_port == TARGET_PORT != 0

    def password_auth_supported(self):
        return True

    def validate_password(self, username, password):
        ok = hmac.compare_digest(password, PASSWORD)
        if ok and username == "two-step":
            self.password_accepted = True
            # AsyncSSH normally sends a final success or failure for a password.
            # Emulate a server requiring another method and suppress that reply.
            self.connection.send_userauth_failure(partial_success=True)
            raise asyncio.CancelledError
        return username == "mira" and ok

    def kbdint_auth_supported(self):
        return True

    def get_kbdint_challenge(self, username, lang, submethods):
        if username == "two-step":
            return ("Second factor", "", "", [("Code", False)]) if self.password_accepted else False
        if username == "too-many":
            return "Fixture", "", "", [("Prompt", False)] * 9
        if username == "overlong":
            return "Fixture", "x" * 4097, "", []
        return "Test\u202e realm", "Local\nchallenge", "", [("Password", False)]

    def validate_kbdint_response(self, username, responses):
        if username == "two-step":
            return self.password_accepted and list(responses) == ["second-factor"]
        self.stage += 1
        if self.stage == 1:
            if len(responses) != 1 or not hmac.compare_digest(responses[0], PASSWORD):
                return False
            return "Verification", "Check your test device.", "", []
        if self.stage == 2 and not responses:
            return "Next", "", "", [("Device", True), ("Code", False)]
        return self.stage == 3 and list(responses) == ["demo", "test-code"]


async def shell(process):
    process.stdout.write(b"fixture-ready\n")
    while chunk := await process.stdin.read(1024):
        process.stdout.write(chunk)


async def main():
    key = asyncssh.generate_private_key("ssh-ed25519")
    server = await asyncssh.create_server(
        Login, "127.0.0.1", 0, server_host_keys=[key],
        process_factory=shell, encoding=None, line_editor=False,
    )
    async with server:
        print(server.get_port(), key.get_fingerprint("sha256"), flush=True)
        await asyncio.to_thread(sys.stdin.buffer.read, 1)


if __name__ == "__main__":
    asyncio.run(main())
