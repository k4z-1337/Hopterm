# Builds and releases

**Current scope** · CI builds and tests the [Rust workspace](../Cargo.toml), including the [MCP server](mcp.md), [vault](security.md), [transfer planner](transfers.md) and [resource calculations](resources.md). The [workspace preview](../design/index.html) runs in a browser. Desktop binaries and installers are still planned.

## Run the checks

From a Git checkout with Python 3.10+ and stable Rust, run the same checks as [CI](../.github/workflows/ci.yml). On Windows, use `python` if that is the name of the Python launcher.

```sh
python3 scripts/check_repo.py
rustup component add --toolchain stable rustfmt clippy
cargo +stable fmt --all -- --check
cargo +stable clippy --locked --workspace --all-targets -- -D warnings
cargo +stable test --locked --workspace
cargo +stable build --locked --workspace
```

Pushes and pull requests run [offline checks](../scripts/check_repo.py) for required files, local links, PNG signatures and common private key headers. Linux checks formatting. All four [native runners](https://docs.github.com/en/actions/reference/runners/github-hosted-runners) run Clippy, tests and builds with the committed lockfile.

| Runner | Architecture | Future draft archive |
| --- | --- | --- |
| Ubuntu 24.04 | x86-64 | `.tar.gz` |
| Windows Server 2025 | x86-64 | `.zip` |
| macOS 15 | Apple Silicon | `.tar.gz` |
| macOS 15 Intel | x86-64 | `.tar.gz` |

Review the macOS runners before [GitHub begins deprecating both images in August 2027](https://github.com/actions/runner-images/issues/15456).

## Smoke-test the design study

The preview runs directly from disk. Its automated checks use Node.js 20 or later and Chrome, separate from the Rust build. The Linux preview job runs these commands from the repository root.

```sh
npm ci --prefix design/tests --ignore-scripts --no-audit --no-fund
npm test --prefix design/tests
```

Set `CHROME_PATH` to the Chrome executable if it is outside the default location. The [tests](../design/tests/smoke.cjs) deliver file, drag and paste events to an offline browser and compare downloaded bytes. They cover path following, pinning, stale destinations, retries, duplicate names, password choices, keyboard controls, theme changes and overflow at 11 widths. The [MCP tests](../crates/hopterm-mcp/tests/stdio.rs) use an isolated SSH stand-in. Real SSH and native desktop gestures need separate [integration tests](transfers.md#smoke-tests-and-release-criteria).

## Prepare a desktop prerelease

1. Keep both license files at the project root. The workspace must contain a package and executable both named `hopterm`. Choose an unused version ending in `-alpha.N`, `-beta.N` or `-rc.N`.
2. Open **Actions → Draft prerelease → Run workflow** on the default branch. Enter the exact Cargo version, such as `0.1.0-alpha.1`, and select the confirmation checkbox. [Manual dispatch](https://docs.github.com/en/actions/reference/workflows-and-actions/events-that-trigger-workflows#workflow_dispatch) is the only release trigger.
3. The [release workflow](../.github/workflows/release.yml) checks [Cargo metadata](https://doc.rust-lang.org/cargo/commands/cargo-metadata.html), repeats CI and builds the optimized executable. Only the final job has repository write access. It checks all four archives and rejects existing tags or releases before creating an [unpublished draft](https://cli.github.com/manual/gh_release_create) for the tested commit.

## Review before publishing

- Download the four unsigned archives and `SHA256SUMS`. Verify the checksums and inspect the binary, README and license files. A failed upload can leave a partial draft.
- Test clean machines on each architecture. Open, resize and close a local shell offline. Exercise keyboard input, IME, display scaling and Linux Wayland and X11. Record results against the [desktop acceptance tests](architecture.md).
- For supported features, test changed SSH keys, [transfer cancellation](transfers.md), [resource monitoring during reconnect](resources.md) and [backup recovery on a second device](backup.md). Review dependencies, notices and known issues.
- Before general availability, add signed Windows packages and signed, notarized macOS bundles. Recompute checksums for final artifacts. A maintainer reviews and publishes each release separately.
