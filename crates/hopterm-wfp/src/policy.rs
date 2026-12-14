//! Only block rules. Do not add a permit rule that might overrule another
//! firewall. The transport and IP layers cover packets on existing sockets.
//! The connect layer additionally checks the outbound next-hop interface.
//! https://learn.microsoft.com/windows/win32/fwp/filtering-conditions-available-at-each-filtering-layer

use super::{Ipv4Addr, Ipv4Net, Uuid};

const TUNNEL: Ipv4Net = Ipv4Net::new_assert(Ipv4Addr::new(10, 203, 74, 0), 30);
const LOCAL: Ipv4Addr = Ipv4Addr::new(10, 203, 74, 2);
const MAX_ROUTES: usize = 16;
const MARKER: &[u8; 8] = b"HT-WFP01";
/// Version 2 adds the two ports after the endpoint. Sessions on the default
/// ports keep writing version 1, so older helpers can still disconnect them.
const MARKER2: &[u8; 8] = b"HT-WFP02";
/// Version 3 records the sublayer weight that Windows assigned when another
/// product already held the top weights. It always carries the ports. Sessions
/// at the top weight keep writing version 1 or 2, so older helpers can still
/// disconnect them.
const MARKER3: &[u8; 8] = b"HT-WFP03";
pub(super) const DEFAULT_PORTS: (u16, u16) = (51820, 51821);
/// The sublayer weight every session requests: the highest priority.
pub(super) const TOP: u16 = u16::MAX;
pub(super) const MAX_RECORD: usize = 42 + MAX_ROUTES * 5;
pub(super) const CHANGED: &str =
    "The HopTerm VPN filter policy has changed. No rules were removed.";

#[derive(PartialEq, Eq, Debug)]
pub(super) struct Policy {
    pub session: Uuid,
    luid: u64,
    endpoint: Ipv4Addr,
    ports: (u16, u16),
    routes: Vec<Ipv4Net>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Layer {
    Connect4,
    Transport4,
    Packet4,
    Transport6,
    Packet6,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Test {
    External,
    WrongInterface(u64),
    WrongNextHop(u64),
    WrongSource(Ipv4Addr),
    Destination(Ipv4Net),
    NotPeer(Ipv4Addr),
    Peer(Ipv4Addr),
    NotUdp,
    Below(u16),
    Above(u16),
}

#[derive(Debug)]
pub(super) struct Rule {
    pub layer: Layer,
    pub conditions: Vec<Test>,
}

impl Policy {
    pub fn new(
        session: Uuid,
        luid: u64,
        endpoint: Ipv4Addr,
        ports: (u16, u16),
        routes: &[Ipv4Net],
    ) -> Result<Self, String> {
        if session.is_nil()
            || luid == 0
            || ports.0 < 1024
            || ports.1 != ports.0.wrapping_add(1)
            || ports.1 == 0
            || routes.len() > MAX_ROUTES
            || endpoint.is_unspecified()
            || endpoint.is_loopback()
            || endpoint.is_multicast()
            || endpoint.is_broadcast()
            || TUNNEL.contains(&endpoint)
            || routes.iter().any(|net| {
                net.prefix_len() < 8
                    || net.addr() != net.network()
                    || net.contains(&endpoint)
                    || net.network().is_loopback()
                    || net.contains(&TUNNEL)
                    || TUNNEL.contains(net)
            })
        {
            return Err("Invalid Windows VPN firewall policy".into());
        }
        Ok(Self {
            session,
            luid,
            endpoint,
            ports,
            routes: routes.to_vec(),
        })
    }

    // A compact versioned record in the session's private WFP sublayer
    // lets disconnect reconstruct exact expected rules after a crash. It
    // also names the sublayer weight, so a later change counts as tampering.
    pub fn record(&self, weight: u16) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(MAX_RECORD);
        let lowered = weight != TOP;
        let moved = self.ports != DEFAULT_PORTS;
        bytes.extend(match (lowered, moved) {
            (true, _) => MARKER3,
            (false, true) => MARKER2,
            (false, false) => MARKER,
        });
        bytes.extend(self.session.as_bytes());
        bytes.extend(self.luid.to_le_bytes());
        bytes.extend(self.endpoint.octets());
        if lowered || moved {
            bytes.extend(self.ports.0.to_le_bytes());
            bytes.extend(self.ports.1.to_le_bytes());
        }
        if lowered {
            bytes.extend(weight.to_le_bytes());
        }
        for net in &self.routes {
            bytes.extend(net.addr().octets());
            bytes.push(net.prefix_len());
        }
        bytes
    }

    /// Returns the policy and the sublayer weight its record names.
    pub fn parse(session: Uuid, bytes: &[u8]) -> Result<(Self, u16), String> {
        let (head, moved, lowered) = if bytes.starts_with(MARKER3) {
            (42, true, true)
        } else if bytes.starts_with(MARKER2) {
            (40, true, false)
        } else if bytes.starts_with(MARKER) {
            (36, false, false)
        } else {
            return Err(CHANGED.into());
        };
        if !(head..=head + MAX_ROUTES * 5).contains(&bytes.len())
            || bytes[8..24] != *session.as_bytes()
            || !(bytes.len() - head).is_multiple_of(5)
        {
            return Err(CHANGED.into());
        }
        let luid = u64::from_le_bytes(bytes[24..32].try_into().map_err(|_| CHANGED)?);
        let ip = |b: &[u8]| Ipv4Addr::new(b[0], b[1], b[2], b[3]);
        let ports = if moved {
            let port = |b: &[u8]| u16::from_le_bytes([b[0], b[1]]);
            let ports = (port(&bytes[36..38]), port(&bytes[38..40]));
            // Version 2 exists only for moved ports.
            if ports == DEFAULT_PORTS && !lowered {
                return Err(CHANGED.into());
            }
            ports
        } else {
            DEFAULT_PORTS
        };
        let weight = if lowered {
            let weight = u16::from_le_bytes([bytes[40], bytes[41]]);
            // Version 3 exists only for a weight below the top.
            if weight == TOP {
                return Err(CHANGED.into());
            }
            weight
        } else {
            TOP
        };
        let routes = bytes[head..]
            .as_chunks::<5>()
            .0
            .iter()
            .map(|b| Ipv4Net::new(ip(b), b[4]).map_err(|_| CHANGED))
            .collect::<Result<Vec<_>, _>>()?;
        let policy =
            Self::new(session, luid, ip(&bytes[32..36]), ports, &routes).map_err(|_| CHANGED)?;
        Ok((policy, weight))
    }

    /// Every layer that holds one of this policy's rules.
    pub fn layers(&self) -> Vec<Layer> {
        let mut layers = Vec::new();
        for rule in self.rules() {
            if !layers.contains(&rule.layer) {
                layers.push(rule.layer);
            }
        }
        layers
    }

    pub fn rules(&self) -> Vec<Rule> {
        use Layer::*;
        use Test::*;
        let mut rules = Vec::new();
        let mut block = |layer, conditions| rules.push(Rule { layer, conditions });
        let full = self.routes.is_empty();
        if full {
            // Dual-IP sockets can classify IPv4 as mapped IPv6 at ALE.
            // Block IPv6 at the packet layers where the wire family is known.
            // https://learn.microsoft.com/windows/win32/fwp/application-layer-enforcement--ale-
            for layer in [Transport6, Packet6] {
                block(layer, vec![External]);
            }
            // Only WireGuard and Rosenpass UDP ports may reach the peer
            // directly. Packet filters alone cannot see transport ports.
            for layer in [Connect4, Transport4] {
                for check in [NotUdp, Below(self.ports.0), Above(self.ports.1)] {
                    block(layer, vec![Peer(self.endpoint), check]);
                }
            }
        }
        let targets = if full {
            vec![NotPeer(self.endpoint)]
        } else {
            self.routes
                .iter()
                .copied()
                .chain([TUNNEL])
                .map(Destination)
                .collect()
        };
        for target in targets {
            for (layer, test) in [
                (Connect4, WrongNextHop(self.luid)),
                (Transport4, WrongInterface(self.luid)),
                (Packet4, WrongInterface(self.luid)),
                // A recycled interface LUID alone must not release the guard.
                (Packet4, WrongSource(LOCAL)),
            ] {
                block(layer, vec![External, target, test]);
            }
        }
        rules
    }
}
