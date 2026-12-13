//! Installation is explicit, even when automatic desktop updates are on.
//! Verify the release as a regular user. Only copy a fixed list of files
//! after Windows confirms elevation. The elevated process downloads nothing.
use super::{TEMP, shell};
use base64ct::{Base64, Encoding};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Cursor, Read},
    path::Path,
};
use zip::ZipArchive;

const SDK: &str = "https://download.wireguard.com/wireguard-nt/wireguard-nt-1.1.zip";
const SDK_HASH: &str = "dceb30a9bc4be48cce0f74160fc88a585a2c2627366e8f846fc6658f9038dace";
const DLL_HASH: &str = "b1b85e072c45d81358be29d94c599dc76652f912be8c0f0a41e2d5d89a6461d3";
const INSTALL: &str = concat!(
    include_str!("../../../../hopterm-vpn/src/windows/permissions.ps1"),
    "\n",
    include_str!("../setup-windows.ps1")
);
const INVALID: &str = "Could not verify the VPN tools. No files installed.";
const FAILED: &str = "Installation cancelled or incomplete. Check administrator permissions, driver signing and Setup & recovery.";
const LIMIT: u64 = 32 * 1024 * 1024;
const FILES: [&str; 5] = [
    "hopterm-vpn.exe",
    "rosenpass.exe",
    "ROSENPASS-NOTICES.txt",
    "wireguard.dll",
    "WIREGUARD-LICENSE.txt",
];

fn sdk() -> Result<Vec<u8>, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .https_only(true)
        .max_redirects(0)
        .proxy(None)
        .timeout_global(Some(std::time::Duration::from_secs(90)))
        .build()
        .into();
    let mut sdk = Vec::new();
    agent
        .get(SDK)
        .call()
        .map_err(|_| "Cannot download WireGuardNT from wireguard.com")?
        .into_body()
        .into_reader()
        .take(LIMIT + 1)
        .read_to_end(&mut sdk)
        .map_err(|_| INVALID)?;
    if sdk.len() as u64 > LIMIT || hex::encode(Sha256::digest(&sdk)) != SDK_HASH {
        return Err(INVALID.into());
    }
    Ok(sdk)
}

fn stage(dir: &Path, signed: Vec<u8>, driver: Vec<u8>) -> Result<Vec<String>, String> {
    let mut zip = ZipArchive::new(Cursor::new(signed)).map_err(|_| INVALID)?;
    let mut sdk = ZipArchive::new(Cursor::new(driver)).map_err(|_| INVALID)?;
    let mut digests = Vec::new();
    for name in FILES {
        let input = match name {
            "wireguard.dll" => sdk.by_name("wireguard-nt/bin/amd64/wireguard.dll"),
            "WIREGUARD-LICENSE.txt" => sdk.by_name("wireguard-nt/LICENSE.txt"),
            _ => zip.by_name(&format!(
                "hopterm-v{}-x86_64-pc-windows-msvc/VPN/{name}",
                env!("CARGO_PKG_VERSION")
            )),
        }
        .map_err(|_| INVALID)?;
        let size = input.size();
        if !input.is_file() || !(1..=LIMIT).contains(&size) {
            return Err(INVALID.into());
        }
        let mut bytes = Vec::new();
        input
            .take(size + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| INVALID)?;
        let digest = hex::encode(Sha256::digest(&bytes));
        if bytes.len() as u64 != size || (name == "wireguard.dll" && digest != DLL_HASH) {
            return Err(INVALID.into());
        }
        fs::write(dir.join(name), &bytes).map_err(|_| FAILED)?;
        digests.push(digest);
    }
    Ok(digests)
}

fn script(path: &Path, digests: &[String]) -> Result<String, String> {
    // The only variable inputs crossing UAC are five SHA-256 strings and an
    // OS-generated alphanumeric temporary directory under the fixed root.
    let name = path.file_name().and_then(|n| n.to_str()).ok_or(INVALID)?;
    if path.parent() != Some(Path::new(TEMP))
        || !name.starts_with("HopTerm-")
        || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        || digests.len() != FILES.len()
        || digests
            .iter()
            .any(|v| v.len() != 64 || !v.bytes().all(|c| c.is_ascii_hexdigit()))
    {
        return Err(INVALID.into());
    }
    let body = format!(
        "$source='{TEMP}\\{name}'\n$digests=@('{}')\n{INSTALL}",
        digests.join("','")
    );
    // Encode the fixed PowerShell program as UTF-16LE so elevated argv
    // parsing cannot reinterpret any quotation marks or line endings.
    let utf16: Vec<_> = body.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let command = Base64::encode_string(&utf16);
    Ok(format!(
        r#"$ErrorActionPreference='Stop'
$p=Start-Process -FilePath '{}' -ArgumentList '-NoProfile -NonInteractive -EncodedCommand {command}' -Verb RunAs -PassThru -WindowStyle Hidden
$p.WaitForExit()
exit $p.ExitCode"#,
        super::SHELL
    ))
}
pub(super) fn run() -> Result<(), String> {
    let kit = crate::updates::windows_vpn_kit()?;
    let driver = sdk()?;
    let dir = tempfile::Builder::new()
        .prefix("HopTerm-")
        .rand_bytes(20)
        .tempdir_in(TEMP)
        .map_err(|_| FAILED)?;
    let digests = stage(dir.path(), kit, driver)?;
    let output = shell()
        .arg(script(dir.path(), &digests)?)
        .status()
        .map_err(|_| FAILED)?;
    if !output.success() {
        return Err(FAILED.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_install_from_generated_directories() {
        let hashes = vec!["a".repeat(64); 5];
        let text = script(Path::new(TEMP).join("HopTerm-123abc").as_path(), &hashes).unwrap();
        assert!(text.len() < 30000);
        assert!(text.contains("RunAs"));
        for name in ["HopTerm-x'", "..", "x", "HopTerm-123;Write"] {
            assert!(script(&Path::new(TEMP).join(name), &hashes).is_err());
        }
    }
    #[test]
    #[ignore = "uses signed public Windows release and verified upstream SDK, no elevation"]
    fn windows_vpn_download_and_verify() -> Result<(), String> {
        let dir = tempfile::tempdir().unwrap();
        let hashes = stage(dir.path(), crate::updates::windows_vpn_kit()?, sdk()?)?;
        assert_eq!(hashes[3], DLL_HASH);
        Ok(())
    }
}
