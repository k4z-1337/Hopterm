# Database sync and encrypted backups

Local shells work offline. HopTerm checks [GitHub for updates](compatibility.md#automatic-updates) by default. Remote backups and database sync are opt-in. **Database sync** connects directly to your remote database from the desktop. **Manual backup** saves an independent file or sends one snapshot at a time through an optional SSH service. You can use both. Neither feature backs up arbitrary database tables or server files.

**Before using real credentials.** Try a restore with test accounts first. The vault and sync format still need independent review. Keep a separate encrypted file before reformatting.

## Database sync

### First computer

1. Open **Tools → Sync & backups**. Choose **PostgreSQL**, **MySQL** or **MongoDB**. Enter your database hostname, port, username and password. The port follows the engine. Use a dedicated login and a host with a verified TLS certificate. HopTerm needs direct network access to that endpoint.
2. Select **Connect**. HopTerm checks the default database `hopterm_sync` and creates it if missing and permitted. **Advanced** lets you change its name and set a separate encryption password. Passwords must contain a non-space character and fit within 1,024 UTF-8 bytes. You do not need Docker, an SSH session, a pairing token or a companion service.
3. Review the destination. Choose **Include saved SSH passwords** to include all currently saved passwords and future changes. Leave it off for profiles and appearance only. **Remember database login** is on by default. It stores the database login and any separate snapshot encryption password in your system keychain, even if you use a local vault for SSH passwords. Clear it to connect only for this session.
4. Choose **Start sync**. Look for **Synced** beside **Sync & backups**. Make a change to a saved host, then check that the revision number advances. Check **Sync now** before replacing the computer.

![Desktop database connection form](../design/sync.png)

### Recover after a reinstall

1. Install HopTerm and connect from **Sync & backups** before adding local profiles. Use the same server, port, database and login. A custom database name or MongoDB auth source must match the original. If you used a separate encryption password, enter it under **Advanced**. If you changed the database password, log in with the current one and enter the original encryption password separately.
2. HopTerm decrypts the latest revision and shows its hosts and password count before writing anything to the new workspace. If you expected a restore and see **Start sync**, go back and check the endpoint, database name and permissions.
3. Review the profiles and **Include saved SSH passwords**, which starts checked when the snapshot contains passwords. With no local vault, approved passwords go into the system keychain. For vault protection, set up and unlock a master key in Settings before restoring. A locked vault blocks password import. Choose **Restore & sync**. The restored workspace is ready for automatic sync. Check host fingerprints independently and reselect any local private key files.

![Review of a saved revision before restoring, using sample profiles](../design/sync-restore.png)

Only one computer should edit the database at a time. Sync mirrors saved changes from this computer while HopTerm is running. It does not continually pull or merge changes between active computers. A stale writer pauses for review. A fresh installation cannot replace remote profiles with an empty workspace. A computer with existing profiles needs a separate confirmation to use its local profiles as the next revision. **Disconnect** forgets the link and remembered database login on this device. It preserves local profiles and remote history.

### Database requirements

| Server | What the login needs |
| --- | --- |
| PostgreSQL | For automatic creation, permission to connect to `postgres` and `CREATEDB`. Alternatively, have an administrator create a dedicated database owned by the login. The role needs to create tables and indexes in its public schema. |
| MySQL 8 with InnoDB | Grant CREATE, SELECT, INSERT, UPDATE and DELETE scoped to `hopterm_sync`. Set the maximum packet size to at least 8 MiB. |
| MongoDB replica set | Grant readWrite scoped to `hopterm_sync`. The authentication database defaults to `admin`. A single-node replica set works. Use **DNS SRV** for an SRV endpoint and enter only its hostname. |

Use the least-privileged dedicated login your server allows. After initial setup you can remove PostgreSQL’s database creation privilege. Use one dedicated database per person and keep the manual service in a different database. Tables or collections named `hopterm_credential` and `hopterm_snapshots` are managed by HopTerm. Remote TLS verification is mandatory in the desktop app. If it fails, check the certificate chain, hostname, credentials and network access.

### What sync protects

The portable data covers theme, font size, groups, hostnames, ports, usernames, authentication methods, shell integration, monitoring options and optionally saved passwords. Private keys and their local paths, terminal history, master keys, trust decisions, transfer state, MCP policies and database logins stay out of the snapshot. Each snapshot is limited to 4 MiB. The database retains the newest 25 revisions and the desktop restores the latest. Keep an independent file for longer retention.

By default, the database login password also unlocks the encrypted snapshot. This lets a new computer recover using the same credentials. Anyone who knows that password and has the data can decrypt it. If the database operator should be unable to read saved logins, use a long, independent **encryption password** from the start. Keep that password separately. Losing it makes the data unrecoverable. The app derives a key using Argon2id and a fresh random salt and encrypts each revision with XChaCha20-Poly1305. The database sees sizes, times and revision numbers. It can still withhold or replay data. A local master key protects credentials on this computer independently.

After a saved change, HopTerm waits about a second to combine edits, then uploads the encrypted revision and checks the stored bytes. It retries temporary failures after 30 seconds. Unlock the vault if the status says **Locked**. Closing before confirmation leaves a pending change for the next launch when the login is remembered. Wait for **Synced** before wiping this device. A lost acknowledgement or a competing change may require reconnecting for review. Removing the last profile requires confirmation before syncing an empty list.

## Manual backups

Use **Tools → Sync & backups → Manual backup…** for a separate recovery code and one-time snapshot. The following steps cover that optional workflow.

## Make a local backup first

1. Open **Tools → Sync & backups → Manual backup…** and choose **Encrypted file**. All saved profiles and appearance settings are included. Passwords are excluded by default.
2. Choose **Generate** for a new recovery code or enter an existing one. Store it separately from your backup, for example in an independent password manager. Keep track of which code belongs to which snapshots. Generating another code leaves older snapshots encrypted under their original code. Check **Saved separately** once you have a safe copy.
3. If needed, select individual saved passwords. An encrypted vault must be unlocked to export its entries. Prompt-only passwords and agent credentials are never included.
4. Choose **Create backup** and a **new** local filename ending in `.hopbackup`. HopTerm encrypts on the desktop, writes the file, then reads it back and compares the decrypted bytes with the original. Keep the code until you have successfully restored the backup.

The snapshot carries display settings and saved SSH profile details such as groups, hosts, usernames, ports and authentication methods. It excludes local key paths, private keys, master passwords, vault keys, host trust decisions, scripts, shell history, MCP policy and server tokens. A password's associated fingerprint can constrain future use without granting trust on the new computer. Deselecting a password only affects future backups.

## Choose how to save credentials

A **local master password** is strongly recommended if you save passwords. It is optional. The Rust vault wraps a random encryption key with a key derived using [Argon2id](https://docs.rs/argon2/latest/argon2/). A locked vault requires its own unlock. There is no automatic fallback to the OS store.

Skip saving to use prompts, a key file or an SSH agent. Alternatively, explicitly choose the [system credential store](https://docs.rs/keyring/3.6.3/keyring/) on Windows, macOS or Linux with Secret Service. The recovery code decrypts only the data you exported. It cannot unlock or reset the local vault.

## Set up a private backup server

The desktop encrypts the snapshot, then sends it through a verified SSH session to the HopTerm service. Only the service needs the database URL. The desktop uses a pairing token and keeps the recovery code locally.

Start in `deploy/backup` in the server checkout. Use Docker Engine 28 or newer and Docker Compose. Older Docker versions have a [localhost exposure caveat](https://docs.docker.com/engine/network/port-publishing/#publishing-ports). Choose one setup per deployment.

### Use an existing database

Give HopTerm a **dedicated empty database and user**. Use a database host reachable from the container. The address `127.0.0.1` inside the container refers to the container itself. Set one `HOPTERM_BACKUP_DATABASE_URL` in `backup.env` using the [example file](../deploy/backup/backup.env.example). Percent-encode reserved characters in the login. Keep the file private. Anyone with Docker administrative access may read container environment variables.

| Storage | Example URL with placeholders | Requirements |
| --- | --- | --- |
| PostgreSQL | `postgresql://hopterm:REPLACE@db.example:5432/hopterm` | Give the role access to the database and permission to create tables and indexes in the public schema. |
| MySQL | `mysql://hopterm:REPLACE@db.example:3306/hopterm` | Use MySQL 8 with InnoDB. Grant CREATE, SELECT, INSERT, UPDATE and DELETE in the dedicated database. Allow at least 8 MiB per packet. URL options are rejected. |
| MongoDB | `mongodb://hopterm:REPLACE@db.example:27017/hopterm?replicaSet=rs0&authSource=hopterm` | Use a [replica set](https://www.mongodb.com/docs/manual/core/transactions-production-consideration/) with transaction support and a readWrite role scoped to the database. A single-node replica set works. Use your actual set name and authentication database. Standard `mongodb+srv://` URLs are accepted. |

The service creates `hopterm_credential` and `hopterm_snapshots`. External connections require verified TLS by default. Use a hostname matching a trusted certificate. If that fails, fix the certificate or trust chain. The service refuses an invalid or missing URL and never switches databases automatically.

```sh
umask 077
test -e backup.env || cp backup.env.example backup.env
vi backup.env
docker compose up -d --build
docker compose exec backup hopterm-backup pair
```

### Start a private PostgreSQL instance on this server

If you do not have a database yet, the [setup script](../deploy/backup/setup-postgres.sh) uses OpenSSL to generate separate administrator and application passwords. It refuses to overwrite existing settings. Save `postgres.env` and `backup.env` securely. PostgreSQL uses them at first initialization. Generating new files does not rotate a running database's password.

```sh
sh setup-postgres.sh
docker compose -f compose.postgres.yaml up -d --build --wait
docker compose -f compose.postgres.yaml exec backup hopterm-backup pair
```

Use `docker compose -f compose.postgres.yaml` in place of `docker compose` in the administrative commands below. The [PostgreSQL deployment](../deploy/backup/compose.postgres.yaml) has a persistent database volume, a dedicated application role and no published database port. It explicitly allows plaintext database traffic within the private Compose network. Keep that network restricted to these containers. Do not copy `HOPTERM_BACKUP_ALLOW_PLAINTEXT=1` to an external database setup.

Both [deployment modes](../deploy/backup/compose.yaml) publish the backup service only on `127.0.0.1:8741`. The `serve --container` flag binds all interfaces inside a container. Never use it directly on an exposed host.

### Pair the desktop

The pairing command prints the sole active **server token**. Protect it from logs and screen sharing. This is a long-lived bearer credential for reading and appending encrypted snapshots. Running `pair` again invalidates the old token for everyone. The server saves only its hash.

## Use your active SSH tab

1. Connect to the backup server in HopTerm and verify its host key through a trusted channel. Keep that SSH tab active.
2. Open **Tools → Sync & backups → Manual backup… → SSH session**. Check the username, server and tab shown. Confirm permission to send the server token for this operation.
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

Move the encrypted export off the server and test a restore. Keep an independent database backup. Removing volumes with `docker compose down -v` destroys the bundled database.

### Run without Docker

Build `cargo build --release --locked -p hopterm-backup --features remote` for all three drivers. The default server build includes PostgreSQL. For a smaller build choose `--no-default-features --features mysql-store` or `--no-default-features --features mongo-store`. Set `HOPTERM_BACKUP_DATABASE_URL_FILE` to a private file containing **only the URL** or set `HOPTERM_BACKUP_DATABASE_URL` directly. Use the same settings for the service and each administrative command. Keep the password out of command arguments. The CLI reads the database directly. Keep it on the server.

### Keep an older SQLite backup

Existing installations can still open the original volume with `docker compose -f compose.sqlite.yaml up -d --build` using the original Compose project name. A native legacy service needs an explicit `HOPTERM_BACKUP_DB` path. Keep the old volume and recovery codes. Export and test the old revisions before switching. After connecting the new service, create a fresh snapshot and verify it through Preview restore. Switching URLs does not migrate history or pairing tokens.

### Administration

| Server command | Effect |
| --- | --- |
| `revoke` | Disable token access until the next `pair`. Existing copies remain readable with their recovery codes. |
| `prune-before N` | Permanently remove database revisions earlier than N. Export and verify a separate copy first. The latest revision must remain. |
| `serve` | Run the native binary on loopback without Docker. Use the same URL configuration for every command. Optionally set `HOPTERM_BACKUP_PORT`. |

The server limits each backup to 4 MiB of plaintext and retains up to 512 revisions or 256 MiB of encrypted payloads. It rejects further uploads at capacity until the operator prunes history. Concurrent writes to the same revision conflict. There is no automatic deletion or merging.

## Security model and tests

The [client](../crates/hopterm-backup/src/crypto.rs) generates an independent 256-bit key with the [OS random source](https://cheatsheetseries.owasp.org/cheatsheets/Cryptographic_Storage_Cheat_Sheet.html#key-generation). Its checksummed recovery code starts with `htr1_`. The unrelated random server token starts with `hts1_`. The recovery code stays on the desktop.

[RustCrypto XChaCha20-Poly1305](https://docs.rs/chacha20poly1305/latest/chacha20poly1305/) authenticates the format version, revision and [fresh 24-byte nonce](https://doc.libsodium.org/secret-key_cryptography/aead/chacha20-poly1305/xchacha20-poly1305_construction) with each snapshot. The server sees timing, sizes and revision numbers. A malicious server can replay or withhold valid snapshots, and a stolen token can append unusable ones. An independent record of the expected revision helps detect rollback. Keep credentials and payloads out of [diagnostics](https://cheatsheetseries.owasp.org/cheatsheets/Logging_Cheat_Sheet.html#data-to-exclude).

Run `cargo test --locked -p hopterm-backup --features remote` for offline tests. To exercise a new empty authenticated loopback fixture without a trusted certificate, set `HOPTERM_TEST_DATABASE_URL_FILE` to its private URL file and run `cargo test --locked -p hopterm-backup --features remote --test roundtrip remote_store_roundtrip -- --ignored`. This writes, rotates tokens and prunes test revisions. Use only a disposable database. The [SSH loopback test](../crates/hopterm-ssh/tests/loopback.rs) uses an isolated fixture to test upload, readback, restore, disconnect and refused forwarding. Before relying on a deployment, test recovery after container recreation, a failed upload and loss of the original desktop.
