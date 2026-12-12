# Optional self-hosted backups

**Proposed first release** · One person, one backup server, one computer that writes snapshots. Other computers can restore a chosen version. HopTerm works offline without an account or server. Live synchronization and shared team vaults are separate projects.

## Choose how to save credentials

**A local master password is strongly recommended and optional.** This choice is separate from remote backup.

| Choice | Local behavior |
| --- | --- |
| Set a master password | Protect a random local vault key with a key derived using [RustCrypto Argon2id](https://docs.rs/argon2/latest/argon2/) and a fresh salt. Keep saved secrets inside the encrypted Rust vault. Never keep a second unlock key or duplicate passwords in the OS store. |
| Skip | Default to prompting when needed or using an SSH agent. Keep entered credentials in memory only. |
| Explicitly choose the OS store | Use [Windows Credential Manager, macOS Keychain or Linux Secret Service](https://docs.rs/keyring/latest/keyring/v1/index.html). If unavailable, pause saving and offer a one-time prompt. |

Never switch stores automatically. Changing an existing vault’s storage mode requires its current master password and explicit migration. A forgotten master password cannot be reset through the backup server.

## What the user sees

1. Open **Settings → Backups → Set up**. Pick a saved SSH host or enter one. Test the connection and pair the device.
2. **Include saved passwords** starts off. Select profiles individually and review the exact count. Each password export requires explicit approval and, when enabled, a fresh master-password unlock. Prompt-only and agent credentials are never captured.
3. Save a generated recovery code outside HopTerm, then re-enter it to verify the copy. Explain that another computer will also need independent SSH access to the backup host. Keep its address, trusted host fingerprint and login method separately.
4. Choose **Back up now**. Upload, download and decrypt the snapshot before showing **Verified** and the time. Scheduled backups can run for settings and profiles when the required keys are available. If a vault is locked or passwords are selected, show **Waiting for approval**. Never bypass a lock or silently omit selected passwords.

| Contents | Default |
| --- | --- |
| Theme, fonts, shortcuts, resource display preferences, folders, tags, hostnames, ports, usernames and jump-host links | Include in the encrypted snapshot |
| Saved connection passwords | Explicit opt-in per profile. Pause if a selected secret is unavailable |
| Master password, local vault and keys, SSH private keys, key passphrases, trust records, recovery key, pairing credentials, commands, logs, scrollback, telemetry and local paths | Exclude. Reconnect keys and verify host identities on the new machine |

Export only approved fields from a consistent snapshot of the local data. Exclude free-form scripts, connection URLs with embedded credentials and arbitrary environment variables. Turning off password backup only affects future snapshots. Offer explicit history removal and explain the retention of independent copies.

## Deployment target

Ship a release-specific Compose file with a pinned Linux image for amd64 and arm64. One non-root Rust service owns a SQLite database in a [named Docker volume](https://docs.docker.com/engine/storage/volumes/). No external database, public registration, DNS setup or web console is needed.

**The image, Compose file and CLI do not exist yet.** The planned setup takes two commands from the directory containing the release’s `compose.yaml` on the SSH host.

```sh
docker compose up -d
docker compose exec backup hopterm-backup pair
```

The second command displays a short-lived, single-use pairing code. HopTerm exchanges it for a revocable random device token over a verified [SSH forwarding channel](https://www.rfc-editor.org/rfc/rfc4254.html#section-7.2). Keep pairing and administrative operations separate from normal backups. Only the server operator needs Docker access.

- Publish only `127.0.0.1:8741:8741` on the host. Require Docker Engine 28 or newer for this configuration because [earlier versions had a localhost exposure caveat](https://docs.docker.com/engine/network/port-publishing/#publishing-ports). Test that the port is unreachable from a second host. If SSH forwarding is disabled, explain the failure and offer encrypted file export.
- Require a token on every snapshot request, even on loopback. Store only token hashes on the server. Limit pairing attempts, request size and total storage. Allow one writer, with read-only access for newly paired restore devices. Transferring the writer role revokes the old writer’s ability to upload.
- Store complete, immutable snapshots with an opaque ID, revision, receipt time and encrypted bytes. Append in one SQLite transaction with an expected previous revision and idempotent snapshot ID. A stale write pauses for review. A retry of the same upload creates no duplicate.
- Keep 30 days of history by default. Preserve the last snapshot that the writer confirmed by downloading and decrypting it. Warn before pruning. Provide a server-side export using the [SQLite online backup API](https://www.sqlite.org/backup.html) so the owner can keep a separate copy off-host. A Docker volume alone cannot survive losing the host disk.

## Encryption and recovery

**The recovery code decrypts only the selected backup contents.** It cannot unlock a device’s local vault. A new pairing code grants server access. Losing the recovery code and every enrolled copy of its key makes existing snapshots unrecoverable.

Generate an independent 256-bit backup key on the desktop with the [OS cryptographic random source](https://cheatsheetseries.owasp.org/cheatsheets/Cryptographic_Storage_Cheat_Sheet.html#key-generation). Encode it as the recovery code. Persist the key and device token only in the selected credential store. In prompt-only mode keep both in memory for the operation and disable unattended backups. Profile records contain only secret references.

Encrypt the whole snapshot in memory using [RustCrypto XChaCha20-Poly1305](https://docs.rs/chacha20poly1305/latest/chacha20poly1305/) with a [fresh random 24-byte nonce](https://doc.libsodium.org/secret-key_cryptography/aead/chacha20-poly1305/xchacha20-poly1305_construction) per encryption. Bind the format version, vault ID, snapshot ID and revision as authenticated associated data. Reject invalid tags before parsing. Exclude secrets, headers and payloads from [diagnostic logs](https://cheatsheetseries.owasp.org/cheatsheets/Logging_Cheat_Sheet.html#data-to-exclude).

The server can observe timing, sizes and revisions. It could withhold or replay valid backups. Remember the last verified revision locally and warn on rollback. A fresh device needs an independent record to establish freshness. A compromised unlocked desktop can expose secrets. If a device is lost, revoke its token, start a new vault with a fresh key and rotate any exposed credentials.

## Restore and release checks

**Restore from server** requires fresh verified SSH access, new device pairing and the independent recovery code entered locally. Validate the snapshot and preview changes. On a clean install, choose a new master-protected vault, explicitly choose OS storage or restore profiles without passwords. On an existing device, unlock its selected store before importing credentials. Preserve the current storage policy and keep existing profiles unless the user approves replacement. Never auto-connect or run imported commands.

Stage new credentials under fresh secure-store IDs. Commit the updated profile references in one local database transaction. Keep the previous references for undo and clean up abandoned staged entries after failures. Leave automatic uploads off on a restored device until the owner transfers the writer role.

Before shipping, demonstrate these cases with synthetic credentials.

- Restore Windows → macOS → Linux → Windows, both with and without passwords. Verify that excluded secrets never appear in the decrypted export and included secrets never appear in server storage or logs as plaintext.
- Lock the master vault with the OS store available. Scheduled backup, export and restore must leave it locked. Confirm that skipping setup saves no secrets and recovery on a fresh device imports only explicitly backed-up passwords.
- Try a wrong code, a modified header, truncated data, an old revision, an unknown schema and a locked keyring. Preserve the existing workspace in each case.
- Disconnect halfway through an upload, retry after a lost acknowledgment, fill the disk, revoke a device and interrupt a restore. Confirm that the last verified backup remains usable.
- Recreate the container with its volume, then rebuild on a fresh host from the off-host copy. Verify recovery without the original desktop. Review the cryptographic format and recovery flow before enabling password backup.
