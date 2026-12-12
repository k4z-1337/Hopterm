//! Single-request stream intended for loopback or an authenticated SSH forward.
//! Fixed-size fields, network byte order. Neither endpoint logs request bytes.
use super::{Result, crypto};
use std::{
    io::{self, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpStream},
    time::{Duration, Instant},
};

pub const MAGIC: &[u8; 8] = b"HOPNET01";
pub const PUT: u8 = 1;
pub const GET: u8 = 2;
#[cfg(feature = "server")]
pub const OK: u8 = 0;
pub const DENIED: u8 = 1;
pub const MISSING: u8 = 2;
pub const CONFLICT: u8 = 3;
pub const FULL: u8 = 4;
pub const STORAGE: u8 = 5;
const DISCONNECTED: &str = "Backup connection interrupted. Check the SSH tunnel and server.";
const PROTOCOL: &str = "Invalid backup server message.";

pub struct Stream {
    conn: TcpStream,
    deadline: Instant,
}

impl Stream {
    pub fn new(conn: TcpStream) -> Self {
        let _ = conn.set_nodelay(true);
        Self {
            conn,
            deadline: Instant::now() + Duration::from_secs(30),
        }
    }

    fn remaining(&self) -> io::Result<Duration> {
        self.deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or(io::ErrorKind::TimedOut.into())
    }
}

// Refresh the remaining deadline on each partial read or write. A client
// trickling a byte every few seconds cannot hold a worker indefinitely.
impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.conn.set_read_timeout(Some(self.remaining()?))?;
        self.conn.read(buf)
    }
}
impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.conn.set_write_timeout(Some(self.remaining()?))?;
        self.conn.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.conn.flush()
    }
}

pub fn write(io: &mut impl Write, bytes: &[u8]) -> Result<()> {
    io.write_all(bytes).map_err(|_| DISCONNECTED)
}

pub fn read<const N: usize>(io: &mut impl Read) -> Result<[u8; N]> {
    let mut buf = [0; N];
    io.read_exact(&mut buf).map_err(|_| DISCONNECTED)?;
    Ok(buf)
}

pub fn loopback(port: u16) -> Result<Stream> {
    if port == 0 {
        return Err("Enter a local port from 1 through 65535.");
    }
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let sock = TcpStream::connect_timeout(&addr, Duration::from_secs(5))
        .map_err(|_| "Cannot reach the backup service. Check the local SSH forward.")?;
    Ok(Stream::new(sock))
}

pub fn connect<S: Read + Write>(
    open: impl FnOnce() -> Result<S>,
    token: &str,
    operation: u8,
) -> Result<S> {
    let key = crypto::decode(token, crypto::TOKEN)?;
    let mut io = open()?;
    write(&mut io, MAGIC)?;
    write(&mut io, &[operation])?;
    write(&mut io, &key[..])?;
    status(&mut io)?;
    Ok(io)
}

pub fn status(io: &mut impl Read) -> Result<()> {
    match read::<1>(io)?[0] {
        0 => Ok(()),
        DENIED => Err("Access denied. Check the server token."),
        MISSING => Err("No matching snapshot on this server."),
        CONFLICT => Err("Another backup completed first. Refresh history before retrying."),
        FULL => Err("Backup storage limit reached. Ask the operator to archive old revisions."),
        STORAGE => Err("The backup server could not access storage."),
        _ => Err(PROTOCOL),
    }
}

pub fn check_revision(n: u64) -> Result<()> {
    if (1..=i64::MAX as u64).contains(&n) {
        Ok(())
    } else {
        Err("Invalid backup revision.")
    }
}

pub fn read_revision(io: &mut impl Read) -> Result<u64> {
    let n = u64::from_be_bytes(read(io)?);
    check_revision(n)?;
    Ok(n)
}

pub fn send_blob(io: &mut impl Write, bytes: &[u8]) -> Result<()> {
    crypto::revision(bytes)?;
    write(io, &(bytes.len() as u32).to_be_bytes())?;
    write(io, bytes)
}

pub fn read_blob(io: &mut impl Read) -> Result<Vec<u8>> {
    let n = u32::from_be_bytes(read(io)?) as usize;
    if !(crypto::MIN_BYTES..=crypto::MAX_BYTES).contains(&n) {
        return Err(PROTOCOL);
    }
    let mut bytes = vec![0; n];
    io.read_exact(&mut bytes).map_err(|_| DISCONNECTED)?;
    Ok(bytes)
}
