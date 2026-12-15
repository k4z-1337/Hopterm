# Builds and releases

## Install the stable version

Use the [1.6.13 release](https://github.com/k4z-1337/Hopterm/releases/tag/v1.6.13) for permanent downloads. Check the exact filename against `SHA256SUMS` as described in [Installation and upgrades](compatibility.md). Desktop 1.6.13 has no publisher signature. The Mac app has an ad hoc signature only, without notarization.

## Try a CI build

Sign into GitHub and open a successful [CI run](https://github.com/k4z-1337/Hopterm/actions/workflows/ci.yml) for a trusted commit on the main branch. Under [Artifacts](https://docs.github.com/en/actions/how-tos/manage-workflow-runs/download-workflow-artifacts), download the entry for your system. Extract the GitHub download. Choose the installer or unpack the inner portable archive. See [Installation and upgrades](compatibility.md). CI artifacts expire after seven days.

| CI runner | Artifact | Open after extraction |
| --- | --- | --- |
| Ubuntu 24.04 x64 | `native-x86_64-unknown-linux-gnu` | `./hopterm` from the extracted tarball |
| Windows Server 2025 x64 | `native-x86_64-pc-windows-msvc` | `hopterm.exe` from the ZIP |
| macOS 15 Apple Silicon | `native-aarch64-apple-darwin` | `HopTerm.app` from the extracted tarball |
| macOS 15 Intel | `native-x86_64-apple-darwin` | `HopTerm.app` from the extracted tarball |

The [packager](../scripts/package.py) names default-branch builds `hopterm-v<version>-<target>` and other builds `hopterm-snapshot-<12-character-commit>-<target>` and includes the desktop, [MCP server](mcp.md), both licenses, README, icon, MCP and [security](security.md) guides. Full documentation lives in the source tree. The generated `THIRD-PARTY-NOTICES.txt` lists dependency versions and license information for that platform. Each artifact also contains a native installer and a SHA-256 manifest for both files. These are development builds without a publisher signature. The Mac bundle has an ad hoc signature only and lacks notarization. If system policy blocks a build, use a trusted source checkout. The [backup server](backup.md) is built separately.

## Build the desktop

Install [stable Rust](https://rustup.rs/). On Windows install the [MSVC tools and Windows SDK](https://rust-lang.github.io/rustup/installation/windows-msvc.html). On macOS install the Xcode Command Line Tools. Ubuntu 24.04 builders can use the windowing libraries from [CI](../.github/workflows/ci.yml).

```sh
sudo apt-get update
sudo apt-get install build-essential cmake libssl-dev pkg-config libwayland-dev libxkbcommon-dev libxkbcommon-x11-0 libx11-xcb-dev libxcb-xfixes0-dev libegl1-mesa-dev libgl1-mesa-dri
```

From the project root on any desktop, use `cargo run --locked -p hopterm` for development or `cargo build --release --locked -p hopterm -p hopterm-mcp -p hopterm-vpn` for optimized binaries. The [Rust workspace](../Cargo.toml) uses the committed lockfile. The [browser preview](../design/index.html) is independent.

The Windows ZIP also carries a VPN helper and a separate Rosenpass executable and notices under `VPN/`. Windows setup and the desktop updater leave administrative installation to the user. From a matching signed release, use **Tools → WireGuard VPN → Set up VPN**. For a local Windows package build, create the companion files before running `scripts/package.py`.

```powershell
cargo build --locked --release -p hopterm-vpn
python scripts/rosenpass-windows.py --output target/release/rosenpass.exe --notices target/release/ROSENPASS-NOTICES.txt --test
```

The builder expects new output paths. CI uses Python 3.11 or newer, MSVC x64, stable Rust and CMake. It builds a checksum-pinned Rosenpass source release, tests two key generations and verifies native Windows adapters and filter cleanup on a disposable runner.

The Linux Debian package also installs the [VPN helper](vpn.md). CI exercises its route and firewall rules in disposable network namespaces. A separate unprivileged check observes two matching Rosenpass key exchanges over loopback. Each Mac disk image carries an optional native helper and build scripts. The Mac checks build WireGuard and Rosenpass, check a real rekey and handshake over loopback, and exercise launchd and a selected test route. The privileged components are outside the desktop updater. These checks do not use public VPN gateways.

The desktop includes all three database drivers. On Linux, CI also runs `python3 scripts/sync-smoke.py` with Docker. It creates a private PostgreSQL container, tests database creation and encrypted recovery in a fresh workspace, and removes the test container. The separate backup service remains optional.

## Run the checks

From a Git checkout with Python 3.10+ and stable Rust, run the same checks as [CI](../.github/workflows/ci.yml). On Windows, use `python` if that is the name of the Python launcher.

```sh
python3 scripts/check_repo.py
python3 -m unittest discover -s scripts -p 'test_*.py'
rustup component add --toolchain stable rustfmt clippy
cargo +stable fmt --all -- --check
cargo +stable clippy --locked --workspace --all-targets -- -D warnings
cargo +stable test --locked --workspace
cargo +stable build --release --locked -p hopterm -p hopterm-mcp -p hopterm-vpn
```

Pushes and pull requests run [offline checks](../scripts/check_repo.py) for required files, local links, PNG signatures and common private key headers. Linux checks formatting. All four [native runners](https://docs.github.com/en/actions/reference/runners/github-hosted-runners) run Clippy, tests and builds with the committed lockfile.

Windows uses NSIS 3 and tests a private installation, upgrade, blocked update and removal. The macOS jobs create a DMG, mount it read-only and verify the app, architecture, checksums and Applications shortcut. Linux builds a Debian package with dpkg-dev, validates its desktop entry with desktop-file-utils, unpacks the package and compares payload hashes.

The Linux job also installs `python3-venv`, `xauth` and `xvfb`. It runs the SSH integration suite and exercises the native desktop with local and SSH shells under Xvfb. Each desktop run has a 45-second timeout and must produce a screenshot. [Resource calculations](resources.md) have deterministic fixtures. The [backup tests](../crates/hopterm-backup/tests/roundtrip.rs) exercise encrypted local files and isolated database fixtures. The PostgreSQL job recreates the service and database containers and verifies a restore after token rotation.

## Smoke-test the desktop

Run the [SSH and SFTP integration tests](../crates/hopterm-ssh/tests/loopback.rs) separately. In an activated disposable Python environment, install AsyncSSH and run the ignored test suite. Set `HOPTERM_TEST_PYTHON` to that interpreter's full path if it is not named `python`. The [fixture](../scripts/ssh-smoke.py) binds to loopback and uses temporary files and test credentials.

```sh
python -m pip install --only-binary=:all: asyncssh==2.24.2
cargo test --locked -p hopterm-ssh --test loopback -- --ignored --nocapture
cargo test --locked -p hopterm recovery_tests -- --ignored --nocapture
target/release/hopterm --smoke-test local-smoke
python scripts/desktop-smoke.py target/release/hopterm ssh-smoke
```

The crash test deliberately exits a child process after its first acknowledged upload data. A second process resumes the upload, pauses and resumes a download, then exits abruptly. A third process checks the saved download checkpoint, resumes after approval and compares all received bytes. The loopback test server rejects attempts to overwrite previous bytes. A separate [Compose test](../crates/hopterm-backup/tests/deployment.rs) uses a disposable CI project to verify recovery after container replacement and token rotation.

Build the optimized app first and append `.exe` to each executable path on Windows. Choose **new** output directories with existing parents for both desktop commands. Each creates `desktop.png` in its output folder. The local shell image may contain your username or working directory. The [SSH wrapper](../scripts/desktop-smoke.py) uses two disposable sessions to check prompt following and a file round trip. It also captures the light theme, split panes, connection editor, settings, backups, the command palette, a listening local SSH tunnel, an example workspace recovery and a server copy. The test confirms the second tab refreshes after the copy. The scripted window ignores keyboard, pointer, clipboard and file input from other work on your desktop. Leave it visible while it captures frames. If the GUI exits with a panic, check the run folder for `panic-location.txt`. It records the Rust source filename and line number. Inspect screenshots for sensitive information before sharing.

Review the macOS runners before [GitHub begins deprecating both images in August 2027](https://github.com/actions/runner-images/issues/15456).

### Windows rendering checks

On the hosted Windows Server 2025 x64 runner, smoke-test startup three times: with the default renderer, with `HOPTERM_SOFTWARE_RENDERING=1`, which must select GDI, and with `HOPTERM_RENDERER=warp`, which must select WARP. Use a fresh output directory for each run and check both screenshots. Test [Remote Desktop startup](compatibility.md#windows-server-and-remote-desktop) separately in an interactive RDP session.

### Windows Explorer acceptance

In a disposable Windows account, run setup. Right-click the desktop, a folder, empty space inside it and a drive. Check that **Open in HopTerm** opens each expected location with `Get-Location`. Try a folder named `Projects & Notes [1]`. Repeat with a minimized window and two SSH sessions open. Check that a new local tab opens and both SSH sessions remain connected. Test the Settings checkbox in a portable copy, then uninstall the setup copy and verify the portable shortcut still works. Clear the checkbox and verify the shortcut disappears.

## Smoke-test the design study

The preview runs directly from disk. Its automated checks use Node.js 20 or later and Chrome, separate from the Rust build. The Linux preview job runs these commands from the repository root.

```sh
npm ci --prefix design/tests --ignore-scripts --no-audit --no-fund
npm test --prefix design/tests
```

Set `CHROME_PATH` to the Chrome executable if it is outside the default location. The [tests](../design/tests/smoke.cjs) deliver file, drag and paste events to an offline browser and compare downloaded bytes. They cover path following, pinning, stale destinations, retries, duplicate names, password choices, keyboard controls, theme changes and overflow at 11 widths. The [MCP tests](../crates/hopterm-mcp/tests/stdio.rs) use an isolated SSH stand-in. Native file-manager gestures need separate [integration tests](transfers.md#smoke-tests-and-release-criteria).

## Publish a desktop release

1. Update the desktop Cargo version and lockfile. Review the [roadmap](roadmap.md) against the release notes and test results. Update the review date, move completed work out of the pending list and keep manual checks open until someone verifies them. Update the [feature comparison](mobaxterm.md). Check download paths in the README, release notes, both licenses, dependency notices and compatibility notes. Push the reviewed commit to the default branch.
2. Wait for every [CI job](../.github/workflows/ci.yml) to pass on that commit. Native jobs run the [packager](../scripts/package.py) followed by the [verifier](../scripts/verify_package.py). The verifier reopens the archives, compares their payloads to the build, checks native metadata and recalculates the hashes.
3. For a stable version, push a new lightweight tag matching the exact desktop version, for example `v1.6.13`. **This publishes the downloads.** For an unpublished prerelease, use **Actions → Release → Run workflow** on the default branch, enter a version ending in `-alpha.N`, `-beta.N` or `-rc.N` and confirm.
4. The [release workflow](../.github/workflows/release.yml) checks the default branch tip and matches the exact commit against a successful push run of CI. It [downloads the tested artifacts](https://github.com/actions/download-artifact) from that run. Only the upload job can write to the repository. It checks all eight filenames and hashes against the native manifests, writes `SHA256SUMS` and uses [GitHub CLI](https://cli.github.com/manual/gh_release_create) to upload the files. An existing release blocks publication.
5. Download all four installers, four portable archives and `SHA256SUMS` from GitHub. Compare the digests, test a fresh extraction and check the release flags. An upload failure can leave a partial draft. Inspect the draft before retrying and never move a published tag.

## Authorize automatic updates

Before building a version, add `changelog/v<version>.md`. Start with a “What’s new” heading and up to six short plain-text bullets. The desktop bundles this file for offline reading. The release workflow uses the same file from the tested commit for the GitHub release body. HopTerm shows these bullets when the release becomes available.

After publication, verify all eight downloads and `SHA256SUMS`. Copy the **manifest digest** from the successful Release job for the exact tag and commit. Use the digest in the job summary or the “Publish downloads with manifest” step name. Keep signing separate from CI. Only the release maintainer needs the key.

From the reviewed checkout on the signing machine, use PowerShell 7 and Python 3.11+ with [cryptography](https://cryptography.io/en/latest/hazmat/primitives/asymmetric/ed25519/) installed in a trusted environment. Run the following with your own paths and the digest you verified.

```powershell
./scripts/sign_update.ps1 -KeyFile $protectedKey -ReleaseDirectory $downloads -ManifestSha256 $workflowDigest
cargo test --locked -p hopterm updates::
python scripts/check_repo.py
```

Review and commit only the new `updates/v<version>.sig` to the default branch. Signature-only pushes skip CI. Run `cargo test --locked -p hopterm live_signed_upgrade -- --ignored` to check the public download without installing it. A release remains manual until clients can verify the Ed25519 signature over `HopTerm stable update v1`, a newline, the version without `v`, a newline and the exact `SHA256SUMS` bytes.

The signing wrapper uses [Windows account protection](https://learn.microsoft.com/en-us/powershell/module/microsoft.powershell.security/convertfrom-securestring) for a dedicated private key outside the repository. A copy of the encrypted file alone cannot recover the key after losing that Windows account. Keep a tested, separately protected recovery plan. Never commit private key data or pass it as a command argument. A fork must configure its own GitHub endpoints and key. Only for a new trust root, use `-Initialize -KeyFile <new external path>` and pin the printed public key in `crates/hopterm/src/updates/public-key.b64` before building. Changing the key without a transition release requires a manual upgrade.

## Additional desktop validation

- Test clean machines on each architecture. Open, resize and close a local shell offline. Exercise keyboard input, IME, display scaling and Linux Wayland and X11. Record results against the [desktop acceptance tests](architecture.md).
- Test changed SSH keys, [transfer cancellation](transfers.md), [resource monitoring during reconnect](resources.md) and [backup recovery on a second device](backup.md). Review dependencies, notices and known issues.
- The [roadmap](roadmap.md) tracks outstanding manual tests and independent review. Future signed releases will need publisher identities on Windows and macOS, Mac notarization and fresh checksums after signing.
