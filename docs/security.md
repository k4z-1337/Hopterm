# Security and stability

**Security and stability take priority over new features.** Keep real passwords out of development builds. The desktop uses the [Rust vault](../crates/hopterm-vault) and an optional system keyring. Desktop 1.0.0 has no publisher signature or macOS notarization. Independent security review and cross-platform testing of native lock events remain open. Verify recovery with disposable accounts first.

Focus loss cancels pending unlocks. The desktop also checks for a gap of 15 seconds or a backwards clock jump between frames before applying an unlock. This fallback can trigger during a long native dialog. After idle expiry or a long pause it closes backup previews. An already approved server write may still finish. Check history before retrying. [Upload recovery](transfers.md#resume-an-upload) stores local and remote file paths outside the vault.

## Choose how to sign in

| Choice | Desktop behavior |
| --- | --- |
| **Master password · recommended for saving passwords** | Encrypt SSH login passwords locally. Unlock only with the master password. Never keep a duplicate unlock key or password in the OS store. |
| **Skip** | Prompt each time or use an SSH agent. Save no password. |
| **Use the OS credential store** | Explicitly choose Windows Credential Manager, macOS Keychain or Linux Secret Service. If unavailable, pause saving and offer a one-time prompt. |

The master password is optional. Switching modes must never unlock existing records. Moving them requires the current master password and explicit approval. Use a long, unique passphrase. The vault requires [at least 15 characters](https://pages.nist.gov/800-63-4/sp800-63b.html#passwordver), counted as Unicode scalar values, with at least one non-whitespace character and a maximum of 1,024 UTF-8 bytes. Enter it exactly as created.

## What the vault protects

The desktop keeps hostnames, usernames, selected key paths, preferences and local host-key decisions in a readable `workspace.json`. Protect access to the OS account and this file. The vault protects saved passwords. It does not encrypt the entire profile list, shell scrollback or files staged for [desktop transfers](transfers.md).

- **Key storage.** [OS randomness](https://docs.rs/getrandom/latest/getrandom/) supplies a 256-bit vault key, a 128-bit vault ID and a separate 128-bit salt. [Argon2id v19](https://www.rfc-editor.org/rfc/rfc9106.html#section-4) derives a wrapping key with 64 MiB of memory, three passes and four lanes. The 108-byte v1 header fixes those costs and contains the wrapped vault key.
- **Password records.** [XChaCha20-Poly1305](https://docs.rs/chacha20poly1305/latest/chacha20poly1305/) uses a fresh 24-byte nonce and a 16-byte authentication tag for every encryption. Each password is bound to the format, credential type, vault, record, host, port, username and verified host-key fingerprint. The SSH handshake [checks the host key](https://www.rfc-editor.org/rfc/rfc4251.html#section-4.1) before authentication. Compare first-use fingerprints over an independent channel. A changed identity blocks reuse.
- **Locking.** The app locks the vault on loss of window focus or after five minutes without input. The vault library discards its unwrapped key on an explicit lock and enforces the idle limit on access. It also accepts screen-lock and suspend events. Until native OS event delivery is verified, lock manually before leaving your machine. [Zeroizing buffers](https://docs.rs/zeroize/latest/zeroize/) reduce exposure in memory. An attacker controlling an unlocked device can still access secrets.
- **Rotation and loss.** Changing the passphrase rewraps the same key. Someone with an old header and its old passphrase can still recover that key. Rotate affected SSH passwords after suspected exposure. A forgotten master password has no reset. Only passwords previously selected for an independent [encrypted backup](backup.md) can be restored into a fresh store. A recovery code cannot unlock the original vault.

## Automation boundary

Keep [MCP](mcp.md) opt-in and separate from the vault. Use a dedicated, least-privileged SSH identity. Allow only named hosts, approved health checks and specific service lookups by default. The optional per-host `restart_user_services` list enables `hopterm_restart_user_service` only for the named per-user systemd units. Each attempt requires a fresh desktop confirmation. Leave this list empty on unattended systems. The client receives no passwords, private keys or arbitrary shell access.

## Before production use

Run `cargo test --locked -p hopterm-vault` with synthetic data. Require independent review of the implementation and [desktop integration](architecture.md#local-secrets-and-recovery). On each supported platform, test lock during unlock, host-key changes, damaged records, rejected credentials, disk-full errors, interrupted rotation and recovery on a clean device. Verify that failures preserve the last valid state, the shell stays responsive and secrets never enter logs, crash reports or temporary files. Block release on any bypass, credential disclosure or silent data loss.
