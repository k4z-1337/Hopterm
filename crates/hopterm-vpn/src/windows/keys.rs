//! Keys are sealed to the approving Windows account. A private session
//! directory holds just the files needed by Rosenpass during exchange.
use super::*;
use base64ct::{Base64, Encoding};
use curve25519_dalek::montgomery::MontgomeryPoint;
use hopterm_wireguard::{ChildJob, seal, unseal};
use std::{
    io::{BufRead, BufReader},
    os::windows::process::CommandExt,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver, TryRecvError},
};
use zeroize::Zeroizing;

const RP: &str = r"C:\Program Files\HopTerm VPN\rosenpass.exe";
const BAD: &str = "Cannot prepare the VPN keys under the current Windows account";
const LOST: &str = "Rosenpass is not running. Disconnect and retry";
const SECRET: usize = 13568;
type Key = Zeroizing<[u8; 32]>;

pub(super) fn random() -> Result<Key> {
    let mut key = Zeroizing::new([0u8; 32]);
    getrandom::fill(&mut *key).map_err(|_| BAD)?;
    Ok(key)
}
pub(super) fn decode(data: &[u8]) -> Result<Key> {
    let mut key = Zeroizing::new([0; 32]);
    if data.len() != 44
        || Base64::decode(data, &mut *key).map_err(|_| BAD)?.len() != 32
        || key.iter().all(|&v| v == 0)
    {
        return Err(BAD.into());
    }
    Ok(key)
}
fn command(dir: &Path) -> Result<Command> {
    #[cfg(test)]
    let binary = std::env::var_os("HOPTERM_ROSENPASS_TEST_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(RP));
    #[cfg(not(test))]
    let binary = PathBuf::from(RP);
    regular(&binary, false)?;
    let mut cmd = Command::new(binary);
    cmd.current_dir(dir)
        .env_clear()
        .env("SystemRoot", r"C:\Windows")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(0x08000000);
    Ok(cmd)
}

fn spawn(dir: &Path, args: &[&str], job: &ChildJob, events: bool) -> Result<Child> {
    let mut cmd = command(dir)?;
    if events {
        cmd.stdout(Stdio::piped());
    }
    let mut child = cmd.args(args).spawn().map_err(|_| BAD)?;
    if let Err(e) = job.supervise(&child) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(e);
    }
    Ok(child)
}

fn generate(dir: &Path) -> Result<()> {
    let job = ChildJob::new()?;
    let mut rp = spawn(
        dir,
        &[
            "gen-keys",
            "--secret-key",
            "secret",
            "--public-key",
            "public",
        ],
        &job,
        false,
    )?;
    let start = Instant::now();
    loop {
        if let Some(exit) = rp.try_wait().map_err(|_| BAD)? {
            if !exit.success() {
                return Err(BAD.into());
            }
            break;
        }
        if start.elapsed() > Duration::from_secs(90) {
            return Err(BAD.into());
        }
        thread::sleep(Duration::from_millis(75));
    }
    let path = dir.join("secret");
    let mut secret = Zeroizing::new(fs::read(&path).map_err(|_| BAD)?);
    fs::remove_file(path).map_err(|_| BAD)?;
    if secret.len() != SECRET
        || fs::metadata(dir.join("public")).map_err(|_| BAD)?.len() != hopterm_vpn::RP_BYTES as u64
    {
        return Err(BAD.into());
    }
    let mut wg = random()?;
    wg[0] &= 248;
    wg[31] &= 127;
    wg[31] |= 64;
    secret.extend_from_slice(wg.as_slice());
    write_once(&dir.join("sealed"), &seal(&secret)?)
}

pub(super) struct Keys {
    pub identity: Identity,
    pub private: Key,
    pub secret: Zeroizing<Vec<u8>>,
}
pub(super) fn load(dir: &Path) -> Result<Keys> {
    regular(dir, true)?;
    let mut secret = unseal(&fs::read(dir.join("sealed")).map_err(|_| BAD)?)?;
    if secret.len() != SECRET + 32 {
        return Err(BAD.into());
    }
    let private = Zeroizing::new(<[u8; 32]>::try_from(&secret[SECRET..]).map_err(|_| BAD)?);
    secret.truncate(SECRET);
    let public = fs::read(dir.join("public")).map_err(|_| BAD)?;
    let identity = Identity {
        wg: Base64::encode_string(&MontgomeryPoint::mul_base_clamped(*private).to_bytes()),
        rp: Base64::encode_string(&public),
    };
    identity.validate()?;
    Ok(Keys {
        identity,
        private,
        secret,
    })
}
// Only under the interprocess control lock. A power loss during gen-keys
// can leave a plaintext file before the DPAPI transaction commits.
pub(super) fn cleanup_staging() -> Result<()> {
    for entry in fs::read_dir(PRIVATE).map_err(|_| BAD)? {
        let entry = entry.map_err(|_| BAD)?;
        let name = entry.file_name();
        let Some(s) = name.to_str().and_then(|n| n.strip_prefix("keygen-")) else {
            continue;
        };
        if s.len() != 24 || !s.bytes().all(|b| b.is_ascii_alphanumeric()) {
            continue;
        }
        let path = entry.path();
        regular(&path, true)?;
        for f in ["secret", "sealed", "public"] {
            let file = path.join(f);
            if file.try_exists().map_err(|_| BAD)? {
                regular(&file, false)?;
                fs::remove_file(file).map_err(|_| BAD)?;
            }
        }
        fs::remove_dir(path).map_err(|_| BAD)?;
    }
    Ok(())
}
pub(super) fn identity() -> Result<Identity> {
    let path = private("keys");
    if !path.try_exists().map_err(|_| BAD)? {
        let temp = tempfile::Builder::new()
            .prefix("keygen-")
            .rand_bytes(24)
            .tempdir_in(PRIVATE)
            .map_err(|_| BAD)?;
        generate(temp.path())?;
        load(temp.path())?;
        fs::rename(temp.path(), &path).map_err(|_| BAD)?;
    }
    Ok(load(&path)?.identity)
}

pub(super) struct Exchange {
    child: Child,
    _job: ChildJob,
    events: Receiver<bool>,
    folder: tempfile::TempDir,
    last: Instant,
}
impl Drop for Exchange {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Exchange {
    pub(super) fn start(
        dir: &Path,
        own: &Keys,
        peer: &Identity,
        listen: &str,
        endpoint: Option<&str>,
    ) -> Result<Self> {
        let folder = tempfile::tempdir_in(dir).map_err(|_| BAD)?;
        let path = folder.path();
        write_once(&path.join("secret"), &own.secret)?;
        for (file, id) in [("public", &own.identity), ("peer", peer)] {
            write_once(
                &path.join(file),
                &Base64::decode_vec(&id.rp).map_err(|_| BAD)?,
            )?;
        }
        let mut args = vec![
            "exchange",
            "secret-key",
            "secret",
            "public-key",
            "public",
            "listen",
            listen,
            "peer",
            "public-key",
            "peer",
        ];
        if let Some(address) = endpoint {
            args.extend(["endpoint", address]);
        }
        args.extend(["outfile", "psk"]);
        let job = ChildJob::new()?;
        let mut child = spawn(path, &args, &job, true)?;
        let pipe = child.stdout.take().ok_or(LOST)?;
        let (tx, events) = mpsc::sync_channel(2);
        thread::spawn(move || {
            // A completed write is announced only after the PSK file is closed.
            // Never log either the line or the contents of the output file.
            for line in BufReader::new(pipe)
                .lines()
                .map_while(std::result::Result::ok)
            {
                if line.starts_with("output-key peer ")
                    && tx.send(line.ends_with(" exchanged")).is_err()
                {
                    break;
                }
            }
        });
        Ok(Self {
            child,
            _job: job,
            events,
            folder,
            last: Instant::now(),
        })
    }
    pub(super) fn poll(&mut self) -> Result<Option<Key>> {
        if self.child.try_wait().map_err(|_| LOST)?.is_some()
            || self.last.elapsed() > Duration::from_secs(300)
        {
            return Err(LOST.into());
        }
        match self.events.try_recv() {
            Ok(true) => {}
            Err(TryRecvError::Empty) => return Ok(None),
            Ok(false) | Err(TryRecvError::Disconnected) => return Err(LOST.into()),
        }
        let path = self.folder.path().join("psk");
        let raw = Zeroizing::new(fs::read(&path).map_err(|_| LOST)?);
        fs::remove_file(path).map_err(|_| LOST)?;
        let secret = self.folder.path().join("secret");
        if secret.try_exists().map_err(|_| BAD)? {
            fs::remove_file(secret).map_err(|_| BAD)?;
        }
        self.last = Instant::now();
        decode(&raw).map(Some)
    }
}

#[cfg(test)]
pub(super) fn disposable(dir: &Path) -> Result<Keys> {
    generate(dir)?;
    load(dir)
}
