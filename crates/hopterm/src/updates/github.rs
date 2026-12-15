//! Only stable tags from the upstream repository. Never follow API-supplied
//! browser URLs or run an installer supplied by the network.
use super::Target;
use base64ct::{Base64, Encoding};
use ring::signature;
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Seek, Write},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

const API: &str = "https://api.github.com/repos/k4z-1337/Hopterm/releases/latest";
const RELEASES: &str = "https://github.com/k4z-1337/Hopterm/releases";
const SIGNATURES: &str = "https://raw.githubusercontent.com/k4z-1337/Hopterm/main/updates";
const PUBLIC_KEY: &str = include_str!("public-key.b64");
const MAX_PACKAGE: u64 = 150 * 1024 * 1024;
const NETWORK: &str = "Couldn’t reach GitHub. Check your connection and try again.";
const INVALID: &str = "GitHub returned incomplete or unexpected release details.";
const UNVERIFIED: &str = "Couldn’t verify this release. Your installed files are unchanged.";
const WRITE: &str = "Couldn’t save the update. Check available space and permissions.";
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Deserialize)]
pub(super) struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
    #[serde(default)]
    pub(super) body: Option<String>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    state: String,
    size: u64,
    digest: Option<String>,
}

impl Release {
    pub(super) fn newer_than(&self, installed: &str) -> Result<Option<String>> {
        let tag = self.tag_name.strip_prefix('v').ok_or(INVALID)?;
        let version = Version::parse(tag).map_err(|_| INVALID)?;
        if self.draft
            || self.prerelease
            || !version.pre.is_empty()
            || !version.build.is_empty()
            || tag != version.to_string()
        {
            return Err(INVALID);
        }
        Ok((version > Version::parse(installed).map_err(|_| INVALID)?).then(|| tag.to_string()))
    }

    fn asset(&self, name: &str, limit: u64) -> Result<&Asset> {
        let mut assets = self.assets.iter().filter(|a| a.name == name);
        let asset = assets.next().ok_or(INVALID)?;
        if assets.next().is_some()
            || asset.state != "uploaded"
            || !(1..=limit).contains(&asset.size)
        {
            return Err(INVALID);
        }
        Ok(asset)
    }
}

pub(super) fn page(version: &str) -> String {
    format!("{RELEASES}/tag/v{version}")
}

pub(super) fn url(version: &str, name: &str) -> String {
    format!("{RELEASES}/download/v{version}/{name}")
}

pub(super) fn client() -> ureq::Agent {
    ureq::Agent::config_builder()
        .user_agent(concat!("HopTerm/", env!("CARGO_PKG_VERSION")))
        .https_only(true)
        .proxy(None)
        .max_redirects(0)
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_global(Some(Duration::from_secs(180)))
        .build()
        .into()
}

fn allowed_redirect(location: &str) -> bool {
    location.starts_with("https://release-assets.githubusercontent.com/")
        || location.starts_with("https://objects.githubusercontent.com/")
}

fn get(agent: &ureq::Agent, url: &str) -> Result<ureq::Body> {
    let mut response = agent.get(url).call().map_err(|_| NETWORK)?;
    if response.status().is_redirection() && url.starts_with(RELEASES) {
        let location = response
            .headers()
            .get("location")
            .and_then(|h| h.to_str().ok())
            .filter(|s| allowed_redirect(s))
            .ok_or(INVALID)?;
        response = agent.get(location).call().map_err(|_| NETWORK)?;
    }
    if response.status() != 200 {
        return Err(NETWORK);
    }
    Ok(response.into_body())
}

fn bytes(agent: &ureq::Agent, url: &str, limit: u64) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    get(agent, url)?
        .into_reader()
        .take(limit + 1)
        .read_to_end(&mut data)
        .map_err(|_| NETWORK)?;
    if data.len() as u64 > limit {
        return Err(INVALID);
    }
    Ok(data)
}

pub(super) fn latest(agent: &ureq::Agent) -> Result<Release> {
    serde_json::from_slice(&bytes(agent, API, 1024 * 1024)?).map_err(|_| INVALID)
}

fn verify(public: &str, version: &str, sums: &[u8], sig: &[u8]) -> Result<()> {
    let key = Base64::decode_vec(public.trim()).map_err(|_| UNVERIFIED)?;
    let encoded = std::str::from_utf8(sig).map_err(|_| UNVERIFIED)?;
    let signature = Base64::decode_vec(encoded.trim()).map_err(|_| UNVERIFIED)?;
    let mut message = format!("HopTerm stable update v1\n{version}\n").into_bytes();
    message.extend_from_slice(sums);
    signature::UnparsedPublicKey::new(&signature::ED25519, key)
        .verify(&message, &signature)
        .map_err(|_| UNVERIFIED)
}

fn checksum<'a>(sums: &'a [u8], asset: &Asset) -> Result<&'a str> {
    let mut matches = std::str::from_utf8(sums)
        .map_err(|_| INVALID)?
        .lines()
        .filter_map(|s| s.split_once("  "))
        .filter(|(_, name)| *name == asset.name);
    let (digest, _) = matches.next().ok_or(UNVERIFIED)?;
    if matches.next().is_some()
        || digest.len() != 64
        || !digest.bytes().all(|b| b.is_ascii_hexdigit())
        || asset
            .digest
            .as_deref()
            .and_then(|s| s.strip_prefix("sha256:"))
            != Some(digest)
    {
        return Err(UNVERIFIED);
    }
    Ok(digest)
}

fn copy_checked(
    reader: impl Read,
    mut writer: impl Write,
    size: u64,
    digest: &str,
    stop: &AtomicBool,
) -> Result<()> {
    let mut bounded = reader.take(size + 1);
    let mut total = 0;
    let mut hash = Sha256::new();
    let mut buf = [0; 65536];
    loop {
        if stop.load(Ordering::Relaxed) {
            return Err("Update canceled.");
        }
        let n = bounded.read(&mut buf).map_err(|_| NETWORK)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > size {
            return Err(UNVERIFIED);
        }
        hash.update(&buf[..n]);
        writer.write_all(&buf[..n]).map_err(|_| WRITE)?;
    }
    if total != size || hex::encode(hash.finalize()) != digest {
        return Err(UNVERIFIED);
    }
    Ok(())
}

pub(super) struct Package {
    dir: tempfile::TempDir,
    size: u64,
    digest: String,
    pub target: Target,
    pub version: String,
}

impl Package {
    #[cfg(windows)]
    pub(super) fn verified_bytes(&self) -> Result<Vec<u8>> {
        let file = std::fs::File::open(self.dir.path().join(self.target.filename(&self.version)))
            .map_err(|_| UNVERIFIED)?;
        let mut zip = Vec::with_capacity(self.size as usize);
        copy_checked(
            file,
            &mut zip,
            self.size,
            &self.digest,
            &AtomicBool::new(false),
        )?;
        Ok(zip)
    }
    pub fn checked_file(&self) -> Result<std::fs::File> {
        let path = self.dir.path().join(self.target.filename(&self.version));
        if !path
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() == self.size)
        {
            return Err(UNVERIFIED);
        }
        let mut f = std::fs::File::open(&path).map_err(|_| UNVERIFIED)?;
        copy_checked(
            &mut f,
            std::io::sink(),
            self.size,
            &self.digest,
            &AtomicBool::new(false),
        )?;
        f.rewind().map_err(|_| UNVERIFIED)?;
        Ok(f)
    }
}

/// Verify both GitHub digests, the signed manifest and its exact package
/// entry before trusting a hash locally or handing it to a Linux gateway.
pub(super) fn signed_asset(
    agent: &ureq::Agent,
    release: &Release,
    version: &str,
    target: Target,
    stop: &AtomicBool,
) -> Result<(u64, String)> {
    let asset = release.asset(&target.filename(version), MAX_PACKAGE)?;
    let manifest = release.asset("SHA256SUMS", 4096)?;
    let sig = bytes(agent, &format!("{SIGNATURES}/v{version}.sig"), 256)
        .map_err(|_| "Signed update metadata isn’t available yet. Try again later.")?;
    if stop.load(Ordering::Relaxed) {
        return Err("Update canceled.");
    }
    let sums = bytes(agent, &url(version, "SHA256SUMS"), manifest.size)?;
    if sums.len() as u64 != manifest.size
        || manifest.digest != Some(format!("sha256:{}", hex::encode(Sha256::digest(&sums))))
    {
        return Err(UNVERIFIED);
    }
    verify(PUBLIC_KEY, version, &sums, &sig)?;
    Ok((asset.size, checksum(&sums, asset)?.to_owned()))
}

pub(super) fn download(
    agent: &ureq::Agent,
    release: Release,
    version: String,
    target: Target,
    root: &Path,
    stop: &AtomicBool,
) -> Result<Package> {
    let (size, digest) = signed_asset(agent, &release, &version, target, stop)?;
    if stop.load(Ordering::Relaxed) {
        return Err("Update canceled.");
    }
    let name = target.filename(&version);
    let body = get(agent, &url(&version, &name))?;
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let dir = builder
        .prefix(".update-")
        .tempdir_in(root)
        .map_err(|_| WRITE)?;
    let f = std::fs::File::create_new(dir.path().join(name)).map_err(|_| WRITE)?;
    copy_checked(body.into_reader(), &f, size, &digest, stop)?;
    f.sync_all().map_err(|_| WRITE)?;
    Ok(Package {
        dir,
        size,
        digest,
        target,
        version,
    })
}

pub(super) fn pinned_release(agent: &ureq::Agent, version: &str) -> Result<Release> {
    let url = format!("https://api.github.com/repos/k4z-1337/Hopterm/releases/tags/v{version}");
    parse_pinned(&bytes(agent, &url, 1024 * 1024)?, version)
}

fn parse_pinned(data: &[u8], version: &str) -> Result<Release> {
    let release: Release = serde_json::from_slice(data).map_err(|_| INVALID)?;
    if release.tag_name != format!("v{version}") || release.draft || release.prerelease {
        return Err(INVALID);
    }
    Ok(release)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};

    fn release() -> Release {
        serde_json::from_str(
            r#"{"tag_name":"v1.10.0","prerelease":false,"draft":false,"assets":[]}"#,
        )
        .unwrap()
    }

    #[test]
    fn gateway_requires_the_pinned_stable_debian_asset_and_matching_digest() {
        let version = super::super::GATEWAY_VERSION;
        let name = Target::LinuxDeb.filename(version);
        assert_eq!(name, "hopterm-v1.6.9-x86_64-unknown-linux-gnu.deb");
        let sha = "c".repeat(64);
        let mut data = serde_json::json!({
            "tag_name": "v1.6.9", "prerelease": false, "draft": false,
            "assets": [{"name": name, "state": "uploaded", "size": 50,
                        "digest": format!("sha256:{sha}")}]
        });
        let parse = |value: &serde_json::Value| parse_pinned(value.to_string().as_bytes(), version);
        let valid = parse(&data).unwrap();
        let deb = valid.asset(&name, MAX_PACKAGE).unwrap();
        let sums = format!("{sha}  {name}\n");
        assert_eq!(checksum(sums.as_bytes(), deb), Ok(sha.as_str()));
        for (key, value) in [
            ("tag_name", "v1.6.3".into()),
            ("draft", true.into()),
            ("prerelease", true.into()),
        ] {
            let mut other = data.clone();
            other[key] = value;
            assert!(parse(&other).is_err());
        }
        for digest in [
            serde_json::Value::Null,
            format!("sha256:{}", "d".repeat(64)).into(),
        ] {
            data["assets"][0]["digest"] = digest;
            let release = parse(&data).unwrap();
            assert!(checksum(sums.as_bytes(), release.asset(&name, MAX_PACKAGE).unwrap()).is_err());
        }
        data["assets"][0]["name"] = Target::LinuxTar.filename(version).into();
        assert!(parse(&data).unwrap().asset(&name, MAX_PACKAGE).is_err());
    }

    #[test]
    #[ignore = "contacts the pinned gateway release on GitHub"]
    fn live_gateway_package_hash() {
        let digest = super::super::gateway_package_hash().unwrap();
        assert_eq!(digest.len(), 64);
        assert_eq!(hex::decode(digest).unwrap().len(), 32);
    }

    #[test]
    fn only_newer_canonical_stable_tags_qualify() {
        let mut r = release();
        assert_eq!(r.newer_than("1.9.9").unwrap().as_deref(), Some("1.10.0"));
        assert_eq!(r.newer_than("1.10.0"), Ok(None));
        assert_eq!(r.newer_than("2.0.0"), Ok(None));
        r.prerelease = true;
        assert!(r.newer_than("1.0.0").is_err());
        r.prerelease = false;
        r.draft = true;
        assert!(r.newer_than("1.0.0").is_err());
        r.draft = false;
        for tag in [
            "1.2.3",
            "v1.01.0",
            "v2.0.0-rc.1",
            "v9.0.0+build",
            "v2.0.0/other",
            "v2.0.0\n",
        ] {
            r.tag_name = tag.into();
            assert!(r.newer_than("1.0.0").is_err(), "{tag}");
        }
    }

    #[test]
    fn pinned_key_version_and_manifest_are_bound_together() {
        let key = Ed25519KeyPair::from_seed_unchecked(&[17; 32]).unwrap();
        let pubkey = Base64::encode_string(key.public_key().as_ref());
        let signed = key.sign(b"HopTerm stable update v1\n1.2.0\nmanifest");
        let sig = Base64::encode_string(signed.as_ref());
        let sig = sig.as_bytes();
        assert_eq!(verify(&pubkey, "1.2.0", b"manifest", sig), Ok(()));
        assert!(verify(&pubkey, "1.2.1", b"manifest", sig).is_err());
        assert!(verify(&pubkey, "1.2.0", b"manifest\n", sig).is_err());
        assert!(verify(&pubkey, "1.2.0", b"manifest", b"").is_err());
        assert!(verify(PUBLIC_KEY, "1.2.0", b"manifest", sig).is_err());
        assert_eq!(Base64::decode_vec(PUBLIC_KEY.trim()).unwrap().len(), 32);
    }

    #[test]
    fn rejects_ambiguous_or_mismatched_assets_and_redirects() {
        let mut r = release();
        let sha = "b".repeat(64);
        let asset = || Asset {
            name: "exact.zip".into(),
            state: "uploaded".into(),
            size: 50,
            digest: Some(format!("sha256:{sha}")),
        };
        r.assets.push(asset());
        assert!(r.asset("exact.zip", 49).is_err());
        assert!(r.asset("other.zip", 50).is_err());
        let a = r.asset("exact.zip", 50).unwrap();
        let line = format!("{sha}  exact.zip\n");
        assert_eq!(checksum(line.as_bytes(), a), Ok(sha.as_str()));
        for bad in [
            line.repeat(2),
            line.replace("exact", "other"),
            line.replace('b', "a"),
        ] {
            assert!(checksum(bad.as_bytes(), a).is_err());
        }
        r.assets.push(asset());
        assert!(r.asset("exact.zip", 50).is_err());
        assert!(allowed_redirect(
            "https://release-assets.githubusercontent.com/download"
        ));
        for bad in [
            "http://objects.githubusercontent.com/test",
            "https://objects.githubusercontent.com.example.com/",
            "https://objects.githubusercontent.com@example.com/",
            "https://example.com/",
        ] {
            assert!(!allowed_redirect(bad));
        }
    }

    #[test]
    fn cancellation_corruption_truncation_and_staged_changes_do_not_install() {
        let data = b"contents";
        let digest = hex::encode(Sha256::digest(data));
        for (body, stop) in [
            (&data[..], true),
            (&data[..7], false),
            (b"contents!".as_slice(), false),
            (b"content?".as_slice(), false),
        ] {
            assert!(copy_checked(body, io::sink(), 8, &digest, &AtomicBool::new(stop)).is_err());
        }
        let pkg = Package {
            dir: tempfile::tempdir().unwrap(),
            size: 8,
            digest,
            target: Target::WindowsZip,
            version: "1.2.1".into(),
        };
        let path = pkg.dir.path().join(pkg.target.filename(&pkg.version));
        std::fs::write(&path, data).unwrap();
        let mut bytes = vec![];
        pkg.checked_file().unwrap().read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, data);
        std::fs::write(path, b"content?").unwrap();
        assert!(pkg.checked_file().is_err());
    }

    #[test]
    #[ignore = "contacts GitHub Releases"]
    fn live_release_check() {
        let agent = client();
        let release = latest(&agent).unwrap();
        let version = release.newer_than("0.0.0").unwrap().unwrap();
        let sha = release.asset("SHA256SUMS", 4096).unwrap();
        let sums = bytes(&agent, &url(&version, "SHA256SUMS"), sha.size).unwrap();
        assert_eq!(
            sha.digest,
            Some(format!("sha256:{}", hex::encode(Sha256::digest(&sums))))
        );
        for t in [
            Target::WindowsZip,
            Target::LinuxDeb,
            Target::LinuxTar,
            Target::MacArm,
            Target::MacIntel,
        ] {
            let a = release.asset(&t.filename(&version), MAX_PACKAGE).unwrap();
            checksum(&sums, a).unwrap();
        }
    }

    #[test]
    #[ignore = "downloads the latest signed release without installing it"]
    fn live_signed_upgrade() {
        let agent = client();
        let release = latest(&agent).unwrap();
        let version = release.newer_than("1.1.0").unwrap().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let target = Target::manual().unwrap();
        let package = download(
            &agent,
            release,
            version,
            target,
            tmp.path(),
            &AtomicBool::new(false),
        )
        .unwrap();
        let file = package.checked_file().unwrap();
        assert_eq!(file.metadata().unwrap().len(), package.size);
    }

    use std::io;
}
