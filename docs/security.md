# Security and stability

**Security and stability take priority over new features.** Keep real passwords out of development builds. The desktop uses the [Rust vault](../crates/hopterm-vault) and an optional system keyring. Desktop 1.6.0 has no publisher signature or macOS notarization. Independent security review and cross-platform testing of native lock events remain open. Verify recovery with disposable accounts first.

Focus loss cancels pending unlocks. The desktop also checks for a gap of 15 seconds or a backwards clock jump between frames before applying an unlock. This fallback can trigger during a long native dialog. After idle expiry or a long pause it closes backup previews. An already approved server write may still finish. Check history before retrying. [Transfer recovery](transfers.md#pause-and-resume-files) keeps local paths, remote paths and download checkpoint hashes outside the vault. Partial files contain plaintext. Choose a trusted download folder.

[SOCKS5 tunnels](tunnels.md#use-a-socks5-proxy) listen on `127.0.0.1` without proxy authentication. Other local processes and users can connect while the tunnel runs. Start a tunnel only on a trusted device and stop it as soon as you finish.

## Saved login troubleshooting

Double-click a host. **Unlock vault** means a login is present and HopTerm needs your master passphrase. **SSH password** means there is no usable password for that account and destination. To store one, check **Save connection profile**, select **Vault**, and choose **Connect & save**. Keep the vault unlocked until confirmation appears. A rejected password cannot replace a working one.

Version 1.0.0 could treat an SSH channel window update as a refusal. It could also miss saving a successful login if the terminal failed to open. In 1.6.0, try the saved host again. If the password field is empty and has no saved-login indicator, enter the SSH password once in HopTerm. If the server really denies a terminal or shell, try **SFTP only** for file access. A changed host fingerprint still blocks saved credentials. Verify the new key independently.

## SSH key exchange

HopTerm prefers `mlkem768x25519-sha256`. It also supports `sntrup761x25519-sha512` and the older `@openssh.com` spelling. Both designs combine a post-quantum algorithm with X25519. They help protect recorded sessions against later decryption. Servers without either hybrid can still negotiate a classical key exchange. HopTerm does not enforce a hybrid-only policy. See [OpenSSH’s explanation](https://www.openssh.org/pq.html) and [NIST’s ML-KEM standard](https://csrc.nist.gov/pubs/fips/203/final).

The status bar shows **Hybrid** when the current SSH session actually negotiated one of these methods. Hover over the endpoint for the exact name. Check each jump host separately. A hybrid connection to a gateway says nothing about the next hop. Third-party SSH programs and external tools negotiate their own algorithms.

This protects session key agreement. Server and user signatures, GitHub update signatures, password storage and database TLS have separate security properties. Always verify host fingerprints. For the encrypted vault and database snapshots, use long, independent passphrases. The eight-character minimum permits weak choices. [NIST discusses quantum search and symmetric keys](https://csrc.nist.gov/Projects/post-quantum-cryptography/faqs).

## Update verification

Automatic checks send the HopTerm version in a user agent to the public [GitHub Releases API](https://docs.github.com/en/rest/releases/releases#get-the-latest-release). A newer version can trigger requests to GitHub’s release storage and raw file service. No profiles, server addresses, credentials, terminal output or device identifier are attached. To disable checks, clear **Settings → General → Automatically update from GitHub**. The local preference stays outside database sync and backup.

An [Ed25519 verification key](../crates/hopterm/src/updates/public-key.b64) ships in the desktop. The updater verifies a signature covering the stable version and exact `SHA256SUMS` bytes, checks the target package against that manifest and GitHub’s asset digest, then checks the local file again before installation. Missing signatures, older versions, ambiguous assets and mismatched packages cannot trigger automatic replacement. Release notes are bounded plain text and have no authority to run commands. The signature covers update integrity, not OS publisher identity. For first installation, follow the [download checks](compatibility.md#check-a-download).

## Choose how to sign in

| Choice | Desktop behavior |
| --- | --- |
| **Master password · recommended for saving passwords** | Encrypt SSH login passwords locally. Unlock only with the master password. Never keep a duplicate unlock key or password in the OS store. |
| **Skip** | Prompt each time or use an SSH agent. Save no password. |
| **Use the OS credential store** | Explicitly choose Windows Credential Manager, macOS Keychain or Linux Secret Service. If unavailable, pause saving and offer a one-time prompt. |

The master password is optional. Switching modes must never unlock existing records. Moving them requires the current master password and explicit approval. Use a long, unique passphrase. The vault requires at least 8 characters, counted as Unicode scalar values, with at least one non-whitespace character and a maximum of 1,024 UTF-8 bytes. Enter it exactly as created.

### When to unlock

Under **Settings → Security → Master key**, choose a policy for this device. The selection persists locally. The unlocked key never survives a restart. Active SSH sessions stay connected when the vault locks.

| Option | When HopTerm asks again |
| --- | --- |
| **On app switch** (default) | After switching away, five idle minutes or a long interruption. |
| **5 min idle** | After five idle minutes or a long interruption. Switching apps alone keeps the vault open. |
| **Once per session** | After **Lock vault** or quitting. Switching apps and long periods of inactivity do not lock the vault. Use on a private device and lock manually before stepping away. |

### Use no master password

For a new login, choose **Password → System keychain → Connect & save**. To avoid saving a password entirely, select **Ask each time**. If you already have a vault, choose **Settings → Security → No master password…**. Enter your current master password and confirm. HopTerm moves protected logins to new OS keychain entries, reads each one back, then switches the local workspace in a single save. If the operation fails, the original vault stays in place. The OS may request permission. Anyone able to use your unlocked OS account may be able to use those logins.

This does not remove encryption from database snapshots or backups. Creating a new master key later does not automatically move existing keychain entries into the vault. Choose **Vault** when saving an individual replacement login.

## SSH sign-in and jump hosts

- **SSH agent.** With one OpenSSH identity, HopTerm uses it directly. With several, compare the algorithm, fingerprint and comment and select a key. HopTerm offers only that identity. Verify the fingerprint independently of the comment. The chooser accepts up to 128 identities. The agent stays local.
- **Interactive.** Choose this for keyboard-interactive servers. If a server accepts a password, key file or agent identity and then requires a keyboard-interactive second factor, HopTerm prompts automatically. The dialog identifies the destination above the server's message. Check it before responding. Never put a HopTerm vault password, backup code or private key in a server prompt.
- **Prompt handling.** Replies start masked. A checkbox can reveal only fields the server marks visible. An information-only request requires **Continue**. Answers go to that SSH exchange only. They are never saved in profiles, backups or terminal history. Switching away clears the fields. **Cancel** stops that login. A prompt expires after two minutes and the entire authentication exchange has five minutes. HopTerm accepts up to twelve rounds, eight prompts per round and 4,096 UTF-8 bytes per answer.
- **Jump host.** Connect to the gateway first and verify its host key. In **Session → New SSH connection**, enter the destination, then pick the open gateway tab under **Jump host**. Verify the destination key separately. HopTerm requests a direct TCP channel over the gateway and starts an independent SSH handshake inside that channel. The gateway resolves the destination name and needs permission to forward the connection. It can see the destination address and port.
- **Chaining and reconnecting.** A connected destination can serve as the next jump. Keep every upstream tab open. Closing one disconnects its downstream sessions. Saved profiles and encrypted sync preserve the required gateway account and endpoint. Reopen gateways in order before their destinations. If several matching sessions are open, choose the intended tab. HopTerm never retries a denied jump over a direct connection. To remove the requirement, explicitly change **Jump host** to **Direct connection**.

## Generate an SSH key

1. Open **Session → New SSH connection → Key file → Generate…**. Choose a private folder on this computer and a new filename such as `id_ed25519`.
2. Enter a long, unique passphrase twice. **Create without a passphrase** is optional. Anyone able to read an unencrypted private key can use it. Choose **Generate key**.
3. Verify the fingerprint. **Copy public key** copies only the public line, which you can supply to your server administrator. **Use key file** selects the new private file for this connection. Enter its passphrase again before connecting.

HopTerm generates an OpenSSH Ed25519 private key and a matching public file with `.pub` appended. Generation runs locally. The private key and its passphrase stay out of profile sync and backups. Keep a separate secure copy of the private key. A forgotten key passphrase cannot be reset with the HopTerm master password.

Use a trusted private directory where no other user can change files during creation. HopTerm checks private staging permissions on Unix and uses the current account's SID to restrict the staging file on Windows. Both names must be unused. If another process claims the private filename during creation, the public file can remain without its private counterpart. Choose another name and generate a fresh pair.

## What the vault protects

The desktop keeps hostnames, usernames, selected key paths, preferences and local host-key decisions in a readable `workspace.json`. Protect access to the OS account and this file. The vault protects saved passwords. It does not encrypt the entire profile list, shell scrollback or files staged for [desktop transfers](transfers.md).

- **Key storage.** [OS randomness](https://docs.rs/getrandom/latest/getrandom/) supplies a 256-bit vault key, a 128-bit vault ID and a separate 128-bit salt. [Argon2id v19](https://www.rfc-editor.org/rfc/rfc9106.html#section-4) derives a wrapping key with 64 MiB of memory, three passes and four lanes. The 108-byte v1 header fixes those costs and contains the wrapped vault key.
- **Password records.** [XChaCha20-Poly1305](https://docs.rs/chacha20poly1305/latest/chacha20poly1305/) uses a fresh 24-byte nonce and a 16-byte authentication tag for every encryption. Each password is bound to the format, credential type, vault, record, host, port, username and verified host-key fingerprint. The SSH handshake [checks the host key](https://www.rfc-editor.org/rfc/rfc4251.html#section-4.1) before authentication. Compare first-use fingerprints over an independent channel. A changed identity blocks reuse.
- **Locking.** The vault holds its unwrapped key in memory. Manual locking clears that key. The library also accepts screen-lock and suspend events. Native delivery of those events has not been verified on every platform. Lock manually before leaving your machine. [Zeroizing buffers](https://docs.rs/zeroize/latest/zeroize/) reduce exposure in memory.
- **Rotation and loss.** Changing the passphrase rewraps the same key. Someone with an old header and its old passphrase can still recover that key. Rotate affected SSH passwords after suspected exposure. A forgotten master password has no reset. Only passwords previously selected for an independent [encrypted backup](backup.md) can be restored into a fresh store. A recovery code cannot unlock the original vault.

## Automation boundary

Keep [MCP](mcp.md) opt-in and separate from the vault. Use a dedicated, least-privileged SSH identity. Allow only named hosts, approved health checks and specific service lookups by default. The optional per-host `restart_user_services` list enables `hopterm_restart_user_service` only for the named per-user systemd units. Each attempt requires a fresh desktop confirmation. Leave this list empty on unattended systems. The client receives no passwords, private keys or arbitrary shell access.

## Before production use

Run `cargo test --locked -p hopterm-vault` with synthetic data. Require independent review of the implementation and [desktop integration](architecture.md#local-secrets-and-recovery). On each supported platform, test lock during unlock, host-key changes, damaged records, rejected credentials, disk-full errors, interrupted rotation and recovery on a clean device. Verify that failures preserve the last valid state, the shell stays responsive and secrets never enter logs, crash reports or temporary files. Block release on any bypass, credential disclosure or silent data loss.

## VPN trust and privileges

The [Windows, Mac and Linux VPN preview](vpn.md) manages a single peer. The desktop stays unprivileged. Pairing exchanges public identities and routing choices over an already verified, direct SSH session. [Gateway setup](vpn.md#install-through-an-open-ssh-tab) uses a separate channel to check the Linux system. Installing tools requires a new approval bound to the connection, account and host key.

The optional installer needs a trusted administrator with sudo access to Bash. It uses APT for system dependencies. The desktop verifies the signed 1.6.6 Linux package checksum before sending the approved install command. The server verifies the download before extracting the helper, checks pinned Rosenpass hashes and records the helper hash in the root-owned installation. Later operations check the private helper against that record. An update replaces the helper only when it still matches that record and its new hash matches the one pinned in the installer. Anyone who controls root can change both the file and its record.

Managed gateways resolve tools in `/usr/lib/hopterm/gateway`, `/usr/sbin` and `/usr/bin`. They use the private Rosenpass binary and ignore `/usr/local`. Existing working manual installations can still use trusted system paths. An unsafe link, checksum mismatch or conflicting file inside the managed directory blocks setup. Setup leaves sudo policy alone. Enabling IPv4 forwarding is a separate server-wide choice. Check existing firewall policies before enabling it.

If you explicitly enter a sudo password, the desktop holds it in memory for the selected gateway while the VPN panel remains open. It is separate from the SSH login and never saved to a profile, vault or backup. The worker responds once to a sudo prompt over the encrypted channel. The password stays out of the command line and terminal. A compromised gateway could still capture the password. Close the panel when finished. An operation in progress can finish after the panel closes.

The privileged Linux helper creates persistent local keys, a transient systemd unit, scoped firewall rules and an interface. On Windows the desktop verifies a signed release ZIP and a pinned WireGuardNT archive. Administrator approval allows installation in Program Files. The helper uses Windows [DPAPI](https://learn.microsoft.com/windows/win32/api/dpapi/nf-dpapi-cryptprotectdata) for the saved VPN keys. During exchange, temporary plaintext key files exist under a restricted administrator directory. A crash may leave temporary files until disconnect. A helper process owns the adapter and supervises Rosenpass. A separate set of [Windows Filtering Platform](https://learn.microsoft.com/windows/win32/fwp/object-management) rules can outlive either process until disconnect, a filter engine restart or reboot. Public pairing requests and replies do not contain private keys. On macOS an administrator installs the helper and its tools separately. A launchd job manages a temporary tunnel interface, routes, a dedicated PF anchor and full-mode DNS. A session may outlive the desktop. Disconnect explicitly on each end. No privileged change is required for ordinary SSH or SFTP.
