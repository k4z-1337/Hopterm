//! Only public keys and routing choices cross the desktop/administrator boundary.
//! Private keys are generated and kept on their respective machines.
use base64ct::{Base64, Encoding};
use ipnet::Ipv4Net;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::net::Ipv4Addr;

pub const RP_BYTES: usize = 524160;
pub const LIMIT: u64 = 2 * 1024 * 1024;
/// Printed by `hopterm-vpn capabilities`. `ports` means the helper accepts
/// [`Plan::ports`]. Older helpers fail the probe without any side effects.
pub const CAPABILITIES: &str = "hopterm-vpn ports";
/// Printed by `hopterm-vpn tools`, also without privileges. The desktop
/// refreshes this computer's helper when the answer differs. Helpers up to
/// 1.6.8 refuse the probe. Raise the number whenever the desktop needs a
/// newer local helper.
pub const TOOLS: &str = "hopterm-vpn tools 2";

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Role {
    Client,
    Gateway,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    pub wg: String,
    pub rp: String,
}
impl Identity {
    pub fn validate(&self) -> Result<(), String> {
        for (key, len) in [(&self.wg, 32), (&self.rp, RP_BYTES)] {
            if key.len() != len.div_ceil(3) * 4
                || !Base64::decode_vec(key)
                    .is_ok_and(|b| b.len() == len && b.iter().any(|&n| n != 0))
            {
                return Err("Invalid WireGuard or Rosenpass public key".into());
            }
        }
        Ok(())
    }
    pub fn decode(bytes: &[u8]) -> Result<Self, String> {
        let keys: Self =
            serde_json::from_slice(bytes).map_err(|_| "Invalid public identity from VPN helper")?;
        keys.validate()?;
        Ok(keys)
    }
    pub fn fingerprint(&self) -> String {
        let mut h = Sha256::new();
        h.update(self.wg.as_bytes());
        h.update(self.rp.as_bytes());
        format!("SHA256:{}", Base64::encode_string(&h.finalize()))
    }
}

/// UDP ports on the gateway. Rosenpass always uses the port after WireGuard,
/// so each side's firewall and routing rules cover one contiguous range.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Ports {
    pub wg: u16,
    pub rp: u16,
}
impl Ports {
    /// Used by every helper before 1.6.6, which cannot listen anywhere else.
    pub const DEFAULT: Self = Self {
        wg: 51820,
        rp: 51821,
    };
    /// Automatic selection only searches this bounded range on the gateway.
    pub const SEARCH: std::ops::RangeInclusive<u16> = 51820..=51899;
    pub fn new(wg: u16) -> Result<Self, String> {
        let ports = Self {
            wg,
            rp: wg.wrapping_add(1),
        };
        ports.validate()?;
        Ok(ports)
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.wg < 1024 || self.wg == u16::MAX || self.rp != self.wg + 1 {
            return Err(
                "Choose a WireGuard UDP port from 1024 to 65534. Rosenpass uses the next port"
                    .into(),
            );
        }
        Ok(())
    }
    /// The first pair in the search range with neither port in use.
    pub fn first_free(busy: &[u16]) -> Option<Self> {
        Self::SEARCH
            .filter(|&wg| wg < *Self::SEARCH.end())
            .map(|wg| Self { wg, rp: wg + 1 })
            .find(|p| !busy.contains(&p.wg) && !busy.contains(&p.rp))
    }
}
impl std::fmt::Display for Ports {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "WireGuard {}   ·   Rosenpass {}", self.wg, self.rp)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub role: Role,
    pub endpoint: Ipv4Addr,
    pub routes: Vec<Ipv4Net>,
    pub dns: Option<Ipv4Addr>,
    /// Absent means [`Ports::DEFAULT`]. A plan with the default ports must
    /// serialize exactly as before so helpers up to 1.6.5, which refuse
    /// unknown fields, keep accepting it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ports: Option<Ports>,
}

fn usable(ip: Ipv4Addr) -> bool {
    !matches!(
        ip.octets(),
        [0 | 127 | 224..=255, ..] | [169, 254, ..] | [10, 203, 74, 0..=3]
    )
}

impl Plan {
    pub fn client(address: &str, networks: Option<&str>, dns: &str) -> Result<Self, String> {
        let endpoint = address
            .trim()
            .parse()
            .map_err(|_| "Enter the gateway’s IPv4 address")?;
        let (routes, dns) = if let Some(value) = networks {
            let routes = value
                .split(',')
                .take(17)
                .map(|item| {
                    item.trim()
                        .parse::<Ipv4Net>()
                        .map_err(|_| "Use comma-separated IPv4 networks, such as 10.40.0.0/16")
                })
                .collect::<Result<_, _>>()?;
            (routes, None)
        } else {
            (
                vec![],
                Some(
                    dns.trim()
                        .parse()
                        .map_err(|_| "Enter an IPv4 DNS server reachable through the gateway")?,
                ),
            )
        };
        let plan = Self {
            role: Role::Client,
            endpoint,
            routes,
            dns,
            ports: None,
        };
        plan.validate()?;
        Ok(plan)
    }
    pub fn ports(&self) -> Ports {
        self.ports.unwrap_or(Ports::DEFAULT)
    }
    /// Keep the default as an absent field so older helpers accept the plan.
    pub fn with_ports(mut self, ports: Ports) -> Self {
        self.ports = (ports != Ports::DEFAULT).then_some(ports);
        self
    }
    pub fn gateway(&self) -> Self {
        Self {
            role: Role::Gateway,
            dns: None,
            ..self.clone()
        }
    }
    pub fn validate(&self) -> Result<(), String> {
        if let Some(ports) = self.ports {
            ports.validate()?;
            if ports == Ports::DEFAULT {
                return Err("Omit the default VPN ports".into());
            }
        }
        if !usable(self.endpoint)
            || self
                .dns
                .is_some_and(|ip| !usable(ip) || ip == self.endpoint)
        {
            return Err(
                "Use separate unicast addresses outside loopback, link-local and the VPN subnet"
                    .into(),
            );
        }
        if self.dns.is_some() != (self.role == Role::Client && self.routes.is_empty()) {
            return Err("Only a full-tunnel client needs a DNS server".into());
        }
        if self.routes.len() > 16 {
            return Err("Choose at most 16 networks".into());
        }
        for (n, net) in self.routes.iter().enumerate() {
            if net.addr() != net.network()
                || net.prefix_len() < 8
                || !usable(net.network())
                || net.contains(&Ipv4Addr::new(10, 203, 74, 0))
                || net.contains(&self.endpoint)
                || self.routes[..n]
                    .iter()
                    .any(|prior| prior.contains(net) || net.contains(prior))
            {
                return Err("Choose non-overlapping /8 to /32 networks outside the VPN subnet and gateway address".into());
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Setup {
    pub plan: Plan,
    pub own: Identity,
    pub peer: Identity,
}
impl Setup {
    pub fn validate(&self) -> Result<(), String> {
        self.plan.validate()?;
        self.own.validate()?;
        self.peer.validate()?;
        if self.own.wg == self.peer.wg || self.own.rp == self.peer.rp {
            return Err("The two peers must use different keys".into());
        }
        Ok(())
    }
}

/// Longest helper error a desktop shows, in bytes of printable ASCII.
pub const MAX_REASON: usize = 200;

/// Reduce a helper error to one bounded line of printable ASCII for the
/// desktop: the final "hopterm-vpn: " line when there is one, otherwise the
/// last non-blank line. Control characters and anything outside ASCII are
/// dropped, so no terminal escape or second line reaches the window.
pub fn reason(text: &str) -> Option<String> {
    let lines = text.split(['\n', '\r']).collect::<Vec<_>>();
    let line = lines
        .iter()
        .rev()
        .find_map(|line| line.strip_prefix("hopterm-vpn: "))
        .or_else(|| lines.iter().rev().find(|l| !l.trim().is_empty()).copied())?;
    let clean = line
        .chars()
        .filter(|c| matches!(c, ' '..='~'))
        .collect::<String>();
    let mut clean = clean.trim().trim_end_matches('.').trim_end().to_owned();
    if clean.len() > MAX_REASON {
        clean.truncate(MAX_REASON - 3);
        clean.push_str("...");
    }
    (!clean.is_empty()).then_some(clean)
}

#[cfg(test)]
mod tests;
