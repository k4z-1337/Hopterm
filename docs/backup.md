# Encrypted backups

HopTerm works offline. A manual backup can go to a local file or to a private server you operate. Both use the same encrypted format. The server stores a history of complete snapshots in SQLite. There is no account, scheduled upload or live synchronization.

**Release candidate.** Try a restore with test accounts first. The vault and backup format still need independent review. Keep a separate copy of important data.

## Make a local backup first

1. Open **Tools → Backups** and choose **Encrypted file**. All saved profiles and appearance settings are included. Passwords are excluded by default.
2. Choose **Generate** for a new recovery code or enter an existing one. Store it separately from your backup, for example in an independent password manager. Keep track of which code belongs to which snapshots. Generating another code leaves older snapshots encrypted under their original code. Check **Saved separately** once you have a safe copy.
3. If needed, select individual saved passwords. An encrypted vault must be unlocked to export its entries. Prompt-only passwords and agent credentials are never included.
4. Choose **Create backup** and a **new** local filename ending in `.hopbackup`. HopTerm encrypts on the desktop, writes the file, then reads it back and compares the decrypted bytes with the original. Keep the code until you have successfully restored the backup.

The snapshot carries display settings and saved SSH profile details such as groups, hosts, usernames, ports and authentication methods. It excludes local key paths, private keys, master passwords, vault keys, host trust decisions, scripts, shell history, MCP policy and server tokens. A password's associated fingerprint can constrain future use without granting trust on the new computer. Deselecting a password only affects future backups.

## Choose how to save credentials

A **local master password** is strongly recommended if you save passwords. It is optional. The Rust vault wraps a random encryption key with a key derived using [Argon2id](https://docs.rs/argon2/latest/argon2/). A locked vault requires its own unlock. There is no automatic fallback to the OS store.

Skip saving to use prompts, a key file or an SSH agent. Alternatively, explicitly choose the [system credential store](https://docs.rs/keyring/3.6.3/keyring/) on Windows, macOS or Linux with Secret Service. The recovery code decrypts only the data you exported. It cannot unlock or reset the local vault.

## Set up a private backup server

Use a trusted SSH host with Docker Engine 28 or newer and Docker Compose. Older Docker versions have a [localhost exposure caveat](https://docs.docker.com/engine/network/port-publishing/#publishing-ports). Start in a checkout of the same version of HopTerm **on the server**.

```sh
cd deploy/backup
docker compose up -d --build
docker compose exec backup hopterm-backup pair
```

[Compose](../deploy/backup/compose.yaml) builds the Rust service locally, publishes only `127.0.0.1:8741` on the host and keeps SQLite in a [named volume](https://docs.docker.com/engine/storage/volumes/). Keep its container network private. The container-only flag `serve --container` listens on all interfaces inside that network. Never use it directly on an exposed host.

The last command prints the sole active **server token**. Protect it from logs and screen sharing. This is a long-lived bearer credential for reading and appending encrypted snapshots. Running `pair` again invalidates the old token for everyone. The server saves only its hash.

## Use your active SSH tab

1. Connect to the backup server in HopTerm and verify its host key through a trusted channel. Keep that SSH tab active.
2. Open **Tools → Backups → SSH session**. Check the username, server and tab shown. Confirm permission to send the server token for this operation.
3. Enter the server token and your recovery code. Select passwords individually if needed and choose **Create backup**. HopTerm reads back and decrypts the new revision before reporting success. Record the revision separately. If the connection drops, inspect history before retrying.

HopTerm opens a [direct SSH channel](https://www.rfc-editor.org/rfc/rfc4254.html#section-7.2) only to `127.0.0.1:8741` on that server. The account must allow forwarding to this destination, which an administrator can restrict with [PermitOpen](https://man.openbsd.org/sshd_config#PermitOpen). No second login, shell command or local listener is required. Changing tabs or losing trust invalidates approval. HopTerm never redirects the operation to a different tab or port. The backup service receives the bearer token and encrypted snapshot. The recovery code stays on your device.

### Alternative for an existing local forward

If you prefer OpenSSH, first verify the SSH host key and enroll it in OpenSSH's known hosts. Start [local forwarding](https://man.openbsd.org/ssh#L) and keep the terminal open.

```sh
ssh -NT -o ExitOnForwardFailure=yes -o StrictHostKeyChecking=yes -L 127.0.0.1:8741:127.0.0.1:8741 user@backup.example.org
```

Replace the login and hostname. If the local port is busy, change the first `8741` and use that port in HopTerm. Check that SSH [started the listener](https://man.openbsd.org/ssh_config#ExitOnForwardFailure) successfully before entering the token. Choose **Local port** in HopTerm, confirm the local port, then enter the token and recovery code. The binary protocol carries the bearer token in cleartext inside the SSH tunnel. Both endpoints and the listener must be trustworthy. Never publish the backup port publicly.

## Restore and maintain history

On a second computer, establish fresh verified SSH access, use `pair` to rotate the token, and select **SSH session** or your existing **Local port** forward. Restore with the new token and the **original recovery code**. A local file or server export needs only its recovery code. For a remote restore, use **Restore revision** to select an exact snapshot or 0 for the latest. Choose **Preview restore** and check the list. **Import profiles** appends new entries and applies the saved theme and text size. Existing profiles and trusted fingerprints stay in place. Repeated imports can create duplicates. Password import is a separate checkbox. Set up and unlock the vault first to import into it. Without a vault the checkbox explicitly selects the OS keyring. Reconnect key files and verify SSH fingerprints independently before logging in. A restored password must still match its intended host key. Losing all copies of a recovery code makes those backups unrecoverable.

Run these administrative commands from `deploy/backup` on the server. Substitute a real revision for `3` and choose unused filenames.

```sh
docker compose exec backup hopterm-backup history
docker compose exec backup hopterm-backup export 3 /data/backup-3.hopbackup
docker compose cp backup:/data/backup-3.hopbackup ./backup-3.hopbackup
```

Move the encrypted export off the server and test a restore. A Docker volume cannot survive loss of the underlying disk. For an online copy of the entire database, use a tool implementing [SQLite's backup API](https://www.sqlite.org/backup.html).

| Server command | Effect |
| --- | --- |
| `revoke` | Disable token access until the next `pair`. Existing copies remain readable with their recovery codes. |
| `prune-before N` | Permanently remove database revisions earlier than N. Export and verify a separate copy first. The latest revision must remain. |
| `serve` | Run the native binary on loopback without Docker. Set `HOPTERM_BACKUP_DB` to the same private database path for every command and optionally set `HOPTERM_BACKUP_PORT`. |

The server limits each backup to 4 MiB of plaintext and retains up to 512 revisions or 256 MiB of encrypted payloads. It rejects further uploads at capacity until the operator prunes history. Concurrent writes to the same revision conflict. There is no automatic deletion or merging.

## Security model and tests

The [client](../crates/hopterm-backup/src/crypto.rs) generates an independent 256-bit key with the [OS random source](https://cheatsheetseries.owasp.org/cheatsheets/Cryptographic_Storage_Cheat_Sheet.html#key-generation). Its checksummed recovery code starts with `htr1_`. The unrelated random server token starts with `hts1_`. The recovery code stays on the desktop.

[RustCrypto XChaCha20-Poly1305](https://docs.rs/chacha20poly1305/latest/chacha20poly1305/) authenticates the format version, revision and [fresh 24-byte nonce](https://doc.libsodium.org/secret-key_cryptography/aead/chacha20-poly1305/xchacha20-poly1305_construction) with each snapshot. The server sees timing, sizes and revision numbers. A malicious server can replay or withhold valid snapshots, and a stolen token can append unusable ones. An independent record of the expected revision helps detect rollback. Keep credentials and payloads out of [diagnostics](https://cheatsheetseries.owasp.org/cheatsheets/Logging_Cheat_Sheet.html#data-to-exclude).

Run `cargo test --locked -p hopterm-backup` to exercise file and loopback SQLite round trips, tamper rejection, restart, token rotation and revocation. The [SSH loopback test](../crates/hopterm-ssh/tests/loopback.rs) uses an isolated fixture to test upload, readback, restore, disconnect and refused forwarding. Before relying on a deployment, test recovery after container recreation, a failed upload and loss of the original desktop.
