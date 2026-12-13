use super::*;
use policy::{Layer, Rule, Test};

const SERVER: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 251);
const LOCAL: Ipv4Addr = Ipv4Addr::new(10, 203, 74, 2);
const LUID: u64 = 0x0035_0000_0100_0000;

fn networks() -> [Ipv4Net; 2] {
    [
        "198.51.100.96/28".parse().unwrap(),
        "203.0.113.41/32".parse().unwrap(),
    ]
}

#[test]
fn recovery_requires_the_same_session_and_a_canonical_policy() {
    let id = Uuid::new_v4();
    for routes in [&[][..], &networks()[..]] {
        let plan = Policy::new(id, LUID, SERVER, routes).unwrap();
        let bytes = plan.record();
        assert_eq!(Policy::parse(id, &bytes).unwrap(), plan);
        assert!(Policy::parse(Uuid::new_v4(), &bytes).is_err());
        for len in 0..36 {
            assert!(Policy::parse(id, &bytes[..len]).is_err());
        }
        let mut broken = bytes;
        broken[0] = 0;
        assert!(Policy::parse(id, &broken).is_err());
    }
    for invalid in [
        "0.0.0.0/0",
        "192.0.2.0/24",
        "10.203.74.2/32",
        "198.51.100.99/28",
    ] {
        assert!(Policy::new(id, LUID, SERVER, &[invalid.parse().unwrap()]).is_err());
    }
    assert!(Policy::new(id, 0, SERVER, &[]).is_err());
    assert!(Policy::new(Uuid::nil(), LUID, SERVER, &[]).is_err());
    assert!(Policy::new(id, LUID, SERVER, &[networks()[0]; 17]).is_err());
}

struct Packet {
    src: Ipv4Addr,
    dest: Ipv4Addr,
    interface: u64,
    next: u64,
    proto: u8,
    port: u16,
}

impl Packet {
    fn blocked(&self, rules: &[Rule], layer: Layer) -> bool {
        rules.iter().filter(|r| r.layer == layer).any(|r| {
            r.conditions.iter().all(|c| match *c {
                Test::External => !self.dest.is_loopback(),
                Test::WrongInterface(id) => self.interface != id,
                Test::WrongNextHop(id) => self.next != id,
                Test::WrongSource(ip) => self.src != ip,
                Test::Destination(net) => net.contains(&self.dest),
                Test::NotPeer(ip) => self.dest != ip,
                Test::Peer(ip) => self.dest == ip,
                Test::NotUdp => self.proto != 17,
                Test::Below(n) => self.port < n,
                Test::Above(n) => self.port > n,
            })
        })
    }
}

#[test]
fn selected_routes_and_existing_flows_stay_protected_when_the_adapter_vanishes() {
    let rules = Policy::new(Uuid::new_v4(), LUID, SERVER, &networks())
        .unwrap()
        .rules();
    for layer in [Layer::Connect4, Layer::Transport4, Layer::Packet4] {
        let mut packet = Packet {
            src: LOCAL,
            dest: SERVER,
            interface: LUID,
            next: LUID,
            proto: 6,
            port: 443,
        };
        for ip in [
            "198.51.100.96",
            "198.51.100.111",
            "203.0.113.41",
            "10.203.74.1",
        ] {
            packet.dest = ip.parse().unwrap();
            assert!(!packet.blocked(&rules, layer));
            let lost = Packet {
                interface: LUID + 1,
                next: LUID + 1,
                ..packet
            };
            assert!(lost.blocked(&rules, layer));
            let recycled = Packet {
                src: "192.0.2.10".parse().unwrap(),
                ..packet
            };
            assert!(recycled.blocked(&rules, Layer::Packet4));
        }
        packet.interface = 1;
        packet.next = 1;
        for ip in [
            "198.51.100.112",
            "198.51.100.95",
            "203.0.113.40",
            "192.0.2.251",
        ] {
            packet.dest = ip.parse().unwrap();
            assert!(!packet.blocked(&rules, layer));
        }
    }
}

#[test]
fn full_mode_leaves_only_loopback_and_two_peer_udp_ports_on_the_uplink() {
    let rules = Policy::new(Uuid::new_v4(), LUID, SERVER, &[])
        .unwrap()
        .rules();
    let mut packet = Packet {
        src: "192.0.2.1".parse().unwrap(),
        dest: SERVER,
        interface: 1,
        next: 1,
        proto: 17,
        port: 51820,
    };
    for layer in [Layer::Connect4, Layer::Transport4, Layer::Packet4] {
        for port in [51820, 51821] {
            packet.port = port;
            assert!(!packet.blocked(&rules, layer));
            let other = Packet {
                dest: "203.0.113.53".parse().unwrap(),
                ..packet
            };
            assert!(other.blocked(&rules, layer));
        }
        let loopback = Packet {
            dest: Ipv4Addr::LOCALHOST,
            ..packet
        };
        assert!(!loopback.blocked(&rules, layer));
    }
    for layer in [Layer::Connect4, Layer::Transport4] {
        for port in [0, 51819, 51822, 65535] {
            packet.port = port;
            assert!(packet.blocked(&rules, layer));
        }
        let tcp = Packet {
            proto: 6,
            port: 51820,
            ..packet
        };
        assert!(tcp.blocked(&rules, layer));
    }
    for layer in [Layer::Transport6, Layer::Packet6] {
        assert!(packet.blocked(&rules, layer));
        let loopback = Packet {
            dest: Ipv4Addr::LOCALHOST,
            ..packet
        };
        assert!(!loopback.blocked(&rules, layer));
    }
}

#[test]
#[ignore = "disposable GitHub-hosted Windows runner only"]
fn hosted_session_lifecycle() -> Result<(), String> {
    for (key, expected) in [
        ("RUNNER_ENVIRONMENT", "github-hosted"),
        ("GITHUB_ACTIONS", "true"),
        ("RUNNER_OS", "Windows"),
        ("HOPTERM_TEST_WINDOWS_VPN", "1"),
    ] {
        if std::env::var(key).as_deref() != Ok(expected) {
            return Err("Disposable Windows runner required".into());
        }
    }
    // Installation includes full rule readback inside the transaction.
    // Explicitly fail it before commit so no full-tunnel rule becomes live.
    let id = Uuid::new_v4();
    let full = Policy::new(id, LUID, SERVER, &[])?;
    let rollback: Result<(), String> = native::update(|tx| {
        tx.install(&full)?;
        Err("intentional rollback".into())
    });
    if rollback.as_ref().err().map(String::as_str) != Some("intentional rollback") {
        return Err(format!(
            "Unexpected firewall transaction result: {rollback:?}"
        ));
    }
    assert!(!armed(id, LUID, SERVER, &[])?);

    // Publish only the documentation-only destinations and reserved VPN /30.
    // Every API call opens a fresh engine handle to prove session survival.
    let routes = networks();
    struct Cleanup(Uuid);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = disarm(self.0);
        }
    }
    let _cleanup = Cleanup(id);
    for _ in 0..2 {
        arm(id, LUID, SERVER, &routes)?;
        assert!(armed(id, LUID, SERVER, &routes)?);
        assert!(!armed(id, LUID + 1, SERVER, &routes)?);
        assert!(arm(id, LUID, SERVER, &routes).is_err());
        disarm(Uuid::new_v4())?;
        assert!(armed(id, LUID, SERVER, &routes)?);
        disarm(id)?;
        disarm(id)?;
        assert!(!armed(id, LUID, SERVER, &routes)?);
    }
    Ok(())
}
