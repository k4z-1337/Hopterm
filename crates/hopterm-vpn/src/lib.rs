//! Only public keys and routing choices cross the desktop/administrator boundary.
//! Private keys are generated and kept on their respective machines.
use base64ct::{Base64, Encoding};
use ipnet::Ipv4Net;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::net::Ipv4Addr;

pub const RP_BYTES: usize = 524160;
pub const LIMIT: u64 = 2 * 1024 * 1024;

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

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub role: Role,
    pub endpoint: Ipv4Addr,
    pub routes: Vec<Ipv4Net>,
    pub dns: Option<Ipv4Addr>,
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
        };
        plan.validate()?;
        Ok(plan)
    }
    pub fn gateway(&self) -> Self {
        Self {
            role: Role::Gateway,
            dns: None,
            ..self.clone()
        }
    }
    pub fn validate(&self) -> Result<(), String> {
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

#[cfg(test)]
mod tests;
