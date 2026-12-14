use super::*;
use policy::{Layer, Rule, TOP, Test};

const SERVER: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 251);
const LOCAL: Ipv4Addr = Ipv4Addr::new(10, 203, 74, 2);
const LUID: u64 = 0x0035_0000_0100_0000;
const PORTS: (u16, u16) = policy::DEFAULT_PORTS;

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
        let plan = Policy::new(id, LUID, SERVER, PORTS, routes).unwrap();
        let bytes = plan.record(TOP);
        assert_eq!(Policy::parse(id, &bytes).unwrap(), (plan, TOP));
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
        assert!(Policy::new(id, LUID, SERVER, PORTS, &[invalid.parse().unwrap()]).is_err());
    }
    assert!(Policy::new(id, 0, SERVER, PORTS, &[]).is_err());
    assert!(Policy::new(Uuid::nil(), LUID, SERVER, PORTS, &[]).is_err());
    assert!(Policy::new(id, LUID, SERVER, PORTS, &[networks()[0]; 17]).is_err());
}

#[test]
fn moved_ports_use_a_new_record_and_default_ports_keep_the_old_one() {
    let id = Uuid::new_v4();
    let old = Policy::new(id, LUID, SERVER, PORTS, &networks()).unwrap();
    assert!(old.record(TOP).starts_with(b"HT-WFP01"));
    assert_eq!(old.record(TOP).len(), 36 + 2 * 5);
    let most = (0..16)
        .map(|n| format!("198.51.100.{n}/32").parse().unwrap())
        .collect::<Vec<Ipv4Net>>();
    for routes in [&[][..], &networks()[..], &most[..]] {
        let moved = Policy::new(id, LUID, SERVER, (51830, 51831), routes).unwrap();
        let bytes = moved.record(TOP);
        assert!(bytes.starts_with(b"HT-WFP02"));
        assert_eq!(Policy::parse(id, &bytes).unwrap().0, moved);
        assert_ne!(Policy::parse(id, &bytes).unwrap().0, old);
        for len in 0..40 {
            assert!(Policy::parse(id, &bytes[..len]).is_err());
        }
        // A version 2 record never names the default ports.
        let mut fake = bytes.clone();
        fake[36..40].copy_from_slice(&[0x6c, 0xca, 0x6d, 0xca]);
        assert!(Policy::parse(id, &fake).is_err());
        let mut v1 = bytes;
        v1[..8].copy_from_slice(b"HT-WFP01");
        assert!(Policy::parse(id, &v1).is_err());
    }
    for ports in [
        (51830, 51830),
        (51830, 51832),
        (80, 81),
        (65535, 0),
        (51831, 51830),
    ] {
        assert!(
            Policy::new(id, LUID, SERVER, ports, &[]).is_err(),
            "{ports:?}"
        );
    }
}

#[test]
fn an_assigned_lower_weight_uses_a_new_record_that_names_it() {
    let id = Uuid::new_v4();
    let most = (0..16)
        .map(|n| format!("198.51.100.{n}/32").parse().unwrap())
        .collect::<Vec<Ipv4Net>>();
    for ports in [PORTS, (51830, 51831)] {
        for routes in [&[][..], &networks()[..], &most[..]] {
            let plan = Policy::new(id, LUID, SERVER, ports, routes).unwrap();
            let bytes = plan.record(65532);
            assert!(bytes.starts_with(b"HT-WFP03"));
            assert_eq!(bytes.len(), 42 + routes.len() * 5);
            assert!(bytes.len() <= policy::MAX_RECORD);
            let (parsed, weight) = Policy::parse(id, &bytes).unwrap();
            assert_eq!((parsed, weight), (plan, 65532));
            assert!(Policy::parse(Uuid::new_v4(), &bytes).is_err());
            for len in 0..42 {
                assert!(Policy::parse(id, &bytes[..len]).is_err());
            }
            // Version 3 never names the top weight.
            let mut top = bytes.clone();
            top[40..42].copy_from_slice(&TOP.to_le_bytes());
            assert!(Policy::parse(id, &top).is_err());
            // Another weight is another record, never the same session.
            let mut other = bytes.clone();
            other[40..42].copy_from_slice(&65000u16.to_le_bytes());
            assert_eq!(Policy::parse(id, &other).unwrap().1, 65000);
            // Older markers cannot reinterpret the longer layout.
            for marker in [b"HT-WFP01", b"HT-WFP02"] {
                let mut old = bytes.clone();
                old[..8].copy_from_slice(marker);
                assert_ne!(
                    Policy::parse(id, &old).ok(),
                    Some((Policy::new(id, LUID, SERVER, ports, routes).unwrap(), 65532))
                );
            }
        }
    }
    // The top weight keeps the old records, so older helpers can disconnect.
    let plan = Policy::new(id, LUID, SERVER, PORTS, &[]).unwrap();
    assert!(plan.record(TOP).starts_with(b"HT-WFP01"));
    let full = Policy::new(id, LUID, SERVER, PORTS, &[]).unwrap();
    assert_eq!(full.layers().len(), 5);
    let split = Policy::new(id, LUID, SERVER, PORTS, &networks()).unwrap();
    assert_eq!(
        split.layers(),
        [Layer::Connect4, Layer::Transport4, Layer::Packet4]
    );
}

#[test]
fn full_mode_with_moved_ports_allows_only_those_two_peer_ports() {
    let rules = Policy::new(Uuid::new_v4(), LUID, SERVER, (51830, 51831), &[])
        .unwrap()
        .rules();
    for layer in [Layer::Connect4, Layer::Transport4] {
        for (port, blocked) in [
            (51829, true),
            (51830, false),
            (51831, false),
            (51832, true),
            (51820, true),
            (51821, true),
        ] {
            let packet = Packet {
                src: "192.0.2.1".parse().unwrap(),
                dest: SERVER,
                interface: 1,
                next: 1,
                proto: 17,
                port,
            };
            assert_eq!(packet.blocked(&rules, layer), blocked, "{layer:?} {port}");
        }
    }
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
    let rules = Policy::new(Uuid::new_v4(), LUID, SERVER, PORTS, &networks())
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
    let rules = Policy::new(Uuid::new_v4(), LUID, SERVER, PORTS, &[])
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
    let full = Policy::new(id, LUID, SERVER, PORTS, &[])?;
    let rollback: Result<(), String> = native::update(|tx| {
        tx.install(&full)?;
        Err("intentional rollback".into())
    });
    if rollback.as_ref().err().map(String::as_str) != Some("intentional rollback") {
        return Err(format!(
            "Unexpected firewall transaction result: {rollback:?}"
        ));
    }
    assert!(!armed(id, LUID, SERVER, PORTS, &[])?);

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
        arm(id, LUID, SERVER, PORTS, &routes)?;
        assert!(armed(id, LUID, SERVER, PORTS, &routes)?);
        assert!(!armed(id, LUID + 1, SERVER, PORTS, &routes)?);
        assert!(arm(id, LUID, SERVER, PORTS, &routes).is_err());
        disarm(Uuid::new_v4())?;
        assert!(armed(id, LUID, SERVER, PORTS, &routes)?);
        disarm(id)?;
        disarm(id)?;
        assert!(!armed(id, LUID, SERVER, PORTS, &routes)?);
    }

    // Another product already holds the top weight. Setup verifies at
    // whatever weight Windows assigns, while that product has no rule that
    // could overrule a block. A hard permit above the kill switch is refused,
    // and disconnect still works.
    let rival = native::Rival::open()?;
    let other = Uuid::new_v4();
    let _second = Cleanup(other);
    arm(other, LUID, SERVER, PORTS, &routes)?;
    assert!(armed(other, LUID, SERVER, PORTS, &routes)?);
    rival.hard_permit(Ipv4Addr::new(192, 0, 2, 77))?;
    let refused = armed(other, LUID, SERVER, PORTS, &routes).unwrap_err();
    assert!(refused.contains("higher priority"), "{refused}");
    let third = Uuid::new_v4();
    assert!(arm(third, LUID, SERVER, PORTS, &routes).is_err());
    assert!(!armed(third, LUID, SERVER, PORTS, &routes)?);
    disarm(other)?;
    assert!(!armed(other, LUID, SERVER, PORTS, &routes)?);
    drop(rival);
    Ok(())
}
