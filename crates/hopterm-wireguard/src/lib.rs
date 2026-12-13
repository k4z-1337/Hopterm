//! Windows x64 WireGuardNT 1.1, one peer per temporary adapter.
//! The driver is never installed or loaded by the desktop process.
#![cfg(windows)]
#[allow(unsafe_code)]
mod native;

use ipnet::Ipv4Net;
pub use native::{ChildJob, seal, unseal};
use std::{
    net::SocketAddrV4,
    time::{Duration, SystemTime},
};
use zeroize::Zeroize;

pub struct Adapter(native::Device);
type Result<T> = std::result::Result<T, String>;

// WireGuardNT 1.1 wireguard.h. Keep the wire representation byte-addressed
// (Windows x64 little endian, except network addresses and socket port).
// WIREGUARD_INTERFACE + one WIREGUARD_PEER + up to 17 WIREGUARD_ALLOWED_IPs.
const INTERFACE: usize = 80;
const PEER: usize = 136;
const HEADER: usize = INTERFACE + PEER;
const PREFIX: usize = 24;
const MAX_NETWORKS: usize = 17;
const SIZE: usize = HEADER + MAX_NETWORKS * PREFIX;
const HAS_PRIVATE: u32 = 2;
const REPLACE_PEERS: u32 = 8;
const HAS_PEER: u32 = 1;
const HAS_PSK: u32 = 2;
const HAS_KEEPALIVE: u32 = 4;
const HAS_ENDPOINT: u32 = 8;
const UPDATE_ONLY: u32 = 128;
const AF_INET: u16 = 2;

#[repr(align(8))]
struct Config([u8; SIZE]);
impl Drop for Config {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl Config {
    fn empty() -> Self {
        Self([0; SIZE])
    }

    fn peer(public: &[u8; 32], psk: &[u8; 32]) -> Result<Self> {
        if public == &[0; 32] || psk == &[0; 32] {
            return Err("Missing WireGuard peer or shared key".into());
        }
        let mut data = Self::empty();
        data.0[72..76].copy_from_slice(&1u32.to_le_bytes());
        data.0[88..120].copy_from_slice(public);
        data.0[120..152].copy_from_slice(psk);
        Ok(data)
    }

    fn initial(
        private: &[u8; 32],
        public: &[u8; 32],
        psk: &[u8; 32],
        address: SocketAddrV4,
        networks: &[Ipv4Net],
    ) -> Result<Self> {
        if private == &[0; 32] || networks.is_empty() || networks.len() > MAX_NETWORKS {
            return Err("Invalid WireGuard configuration".into());
        }
        let mut data = Self::peer(public, psk)?;
        let b = &mut data.0;
        b[..4].copy_from_slice(&(HAS_PRIVATE | REPLACE_PEERS).to_le_bytes());
        b[6..38].copy_from_slice(private);
        b[80..84]
            .copy_from_slice(&(HAS_PEER | HAS_PSK | HAS_KEEPALIVE | HAS_ENDPOINT).to_le_bytes());
        b[152..154].copy_from_slice(&25u16.to_le_bytes());
        b[156..158].copy_from_slice(&AF_INET.to_le_bytes());
        b[158..160].copy_from_slice(&address.port().to_be_bytes());
        b[160..164].copy_from_slice(&address.ip().octets());
        b[208..212].copy_from_slice(&(networks.len() as u32).to_le_bytes());
        for (record, net) in b[HEADER..]
            .as_chunks_mut::<PREFIX>()
            .0
            .iter_mut()
            .zip(networks)
        {
            record[..4].copy_from_slice(&net.network().octets());
            record[16..18].copy_from_slice(&AF_INET.to_le_bytes());
            record[18] = net.prefix_len();
        }
        Ok(data)
    }

    fn replacement(public: &[u8; 32], psk: &[u8; 32]) -> Result<Self> {
        // This changes just the PSK on an existing peer. Never replace the
        // peer, reset transfer counters, or reinstall routes during a rekey.
        let mut data = Self::peer(public, psk)?;
        data.0[80..84].copy_from_slice(&(HAS_PEER | HAS_PSK | UPDATE_ONLY).to_le_bytes());
        Ok(data)
    }
}

pub struct Status {
    pub last_handshake: Option<SystemTime>,
    pub port: u16,
    pub sent: u64,
    pub received: u64,
}

impl Adapter {
    pub fn create(name: &str) -> Result<Self> {
        native::Device::create(name).map(Self)
    }
    pub fn luid(&self) -> u64 {
        self.0.luid()
    }
    pub fn up(&self) -> Result<()> {
        self.0.state(1)
    }
    pub fn down(&self) -> Result<()> {
        self.0.state(0)
    }

    pub fn configure(
        &self,
        private: &[u8; 32],
        public: &[u8; 32],
        psk: &[u8; 32],
        address: SocketAddrV4,
        networks: &[Ipv4Net],
    ) -> Result<()> {
        let data = Config::initial(private, public, psk, address, networks)?;
        self.0.set(&data, HEADER + networks.len() * PREFIX)
    }
    /// Loopback test fixture uses explicit ports so it needs no DNS or default route.
    #[cfg(test)]
    fn loopback(
        &self,
        private: &[u8; 32],
        public: &[u8; 32],
        psk: &[u8; 32],
        listen: u16,
        remote: u16,
    ) -> Result<()> {
        let mut c = Config::initial(
            private,
            public,
            psk,
            SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, remote),
            &["198.51.100.222/32".parse().unwrap()],
        )?;
        c.0[0] |= 4;
        c.0[4..6].copy_from_slice(&listen.to_le_bytes());
        c.0[152..154].copy_from_slice(&1u16.to_le_bytes());
        self.0.set(&c, HEADER + PREFIX)
    }
    pub fn rekey(&self, public: &[u8; 32], psk: &[u8; 32]) -> Result<()> {
        self.0.set(&Config::replacement(public, psk)?, HEADER)?;
        self.status(public, psk).map(|_| ())
    }

    pub fn status(&self, public: &[u8; 32], psk: &[u8; 32]) -> Result<Status> {
        let mut data = Config::empty();
        self.0.read(&mut data)?;
        let b = &data.0;
        if b[72..76] != 1u32.to_le_bytes() || b[88..120] != *public || b[120..152] != *psk {
            return Err("WireGuard peer or key changed".into());
        }
        let field = |at| u64::from_le_bytes(b[at..at + 8].try_into().unwrap());
        let time = field(200);
        let last_handshake = if time == 0 {
            None
        } else {
            let since_epoch = time
                .checked_sub(116444736000000000)
                .and_then(|t| t.checked_mul(100))
                .ok_or("Invalid handshake time")?;
            Some(SystemTime::UNIX_EPOCH + Duration::from_nanos(since_epoch))
        };
        Ok(Status {
            last_handshake,
            port: u16::from_le_bytes([b[4], b[5]]),
            sent: field(184),
            received: field(192),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires a disposable hosted Windows machine with verified WireGuardNT"]
    fn native_driver_pair() -> Result<()> {
        use curve25519_dalek::montgomery::MontgomeryPoint;
        use std::{net::UdpSocket, thread, time::Instant};
        if std::env::var("RUNNER_ENVIRONMENT").as_deref() != Ok("github-hosted")
            || std::env::var("GITHUB_ACTIONS").as_deref() != Ok("true")
            || std::env::var("HOPTERM_TEST_WINDOWS_VPN").as_deref() != Ok("1")
        {
            return Err("Requires hosted runner".into());
        }
        let fresh = || -> [u8; 32] {
            {
                let mut out = [0; 32];
                getrandom::fill(&mut out).unwrap();
                out
            }
        };
        let public = |k| MontgomeryPoint::mul_base_clamped(k).to_bytes();
        let ka = fresh();
        let kb = fresh();
        let (pa, pb) = (public(ka), public(kb));
        let a = Adapter::create("HopTerm-00000000001a")?;
        let b = Adapter::create("HopTerm-00000000001b")?;
        assert_ne!(a.luid(), b.luid());
        let port = || UdpSocket::bind("127.0.0.1:0").unwrap();
        let (la, lb) = (port(), port());
        let (xa, xb) = (
            la.local_addr().unwrap().port(),
            lb.local_addr().unwrap().port(),
        );
        drop((la, lb));
        a.loopback(&ka, &pb, &fresh(), xa, xb)?;
        b.loopback(&kb, &pa, &fresh(), xb, xa)?;
        // Install matched PSKs before allowing either peer to send traffic.
        let psk = fresh();
        a.rekey(&pb, &psk)?;
        b.rekey(&pa, &psk)?;
        a.up()?;
        b.up()?;
        let deadline = Instant::now() + Duration::from_secs(40);
        loop {
            let first = a.status(&pb, &psk)?;
            let second = b.status(&pa, &psk)?;
            if first.last_handshake.is_some() && second.last_handshake.is_some() {
                break;
            }
            if Instant::now() > deadline {
                return Err("No loopback handshake".into());
            }
            thread::sleep(Duration::from_millis(200));
        }
        let replacement = fresh();
        a.rekey(&pb, &replacement)?;
        b.rekey(&pa, &replacement)?;
        assert_eq!(a.status(&pb, &replacement)?.port, xa);
        a.down()?;
        b.down()
    }

    #[test]
    fn windows_nt_layout_and_key_update() {
        let c = Config::initial(
            &[1; 32],
            &[2; 32],
            &[3; 32],
            "192.0.2.8:51820".parse().unwrap(),
            &["198.51.100.0/24".parse().unwrap()],
        )
        .unwrap();
        assert_eq!(&c.0[156..164], &[2, 0, 202, 108, 192, 0, 2, 8]);
        assert_eq!(&c.0[216..220], &[198, 51, 100, 0]);
        assert_eq!(&c.0[232..240], &[2, 0, 24, 0, 0, 0, 0, 0]);
        let r = Config::replacement(&[2; 32], &[4; 32]).unwrap();
        assert_eq!(r.0[80], 131);
        assert!(r.0[..72].iter().all(|&n| n == 0));
        assert!(r.0[152..].iter().all(|&n| n == 0));
        assert!(Config::replacement(&[2; 32], &[0; 32]).is_err());
    }
}
