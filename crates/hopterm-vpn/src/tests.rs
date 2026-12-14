use super::*;
#[test]
fn routing_intent_cannot_be_broadened_by_malformed_input() {
    let gateway = "192.0.2.4";
    for bad in [
        "",
        "0.0.0.0/0",
        "10.0.1.2/24",
        "fd00::/8",
        "127.0.0.1/32",
        "10.0.0.0/8",
        "192.0.2.0/24",
        "10.1.0.0/16,10.1.0.0/24",
        "172.16.0.0/12,",
        "224.0.0.1/32",
        "10.1.0.0/16; echo bad",
    ] {
        assert!(Plan::client(gateway, Some(bad), "").is_err(), "{bad}");
    }
    assert!(Plan::client(gateway, None, "").is_err());
    assert!(Plan::client("127.0.0.1", None, "192.0.2.1").is_err());
    let selected = Plan::client(gateway, Some("10.4.0.0/16, 172.16.0.0/12"), "").unwrap();
    assert!(selected.dns.is_none());
    assert_eq!(selected.gateway().routes, selected.routes);
    let full = Plan::client(gateway, None, "192.0.2.1").unwrap();
    assert!(full.routes.is_empty() && full.dns.is_some());
    assert!(full.gateway().dns.is_none());
}
#[test]
fn public_identity_pairs_fit_bounded_channels_and_reject_swapped_roles() {
    let identity = |n| Identity {
        wg: Base64::encode_string(&[n; 32]),
        rp: Base64::encode_string(&vec![n; RP_BYTES]),
    };
    let mut setup = Setup {
        plan: Plan::client("192.0.2.5", None, "192.0.2.1").unwrap(),
        own: identity(9),
        peer: identity(7),
    };
    setup.validate().unwrap();
    assert_ne!(setup.own.fingerprint(), setup.peer.fingerprint());
    let bytes = serde_json::to_vec(&setup).unwrap();
    assert!((bytes.len() as u64) < LIMIT);
    assert_eq!(serde_json::from_slice::<Setup>(&bytes).unwrap(), setup);
    setup.plan.role = Role::Gateway;
    assert!(setup.validate().is_err());
    setup.plan.role = Role::Client;
    setup.peer = setup.own.clone();
    assert!(setup.validate().is_err());
    setup.peer = identity(0);
    assert!(setup.validate().is_err());
    setup.peer = identity(7);
    setup.peer.rp.pop();
    assert!(setup.validate().is_err());
}

/// The exact pairing structure every helper up to 1.6.5 accepts.
#[derive(serde::Deserialize, Debug)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
struct OldPlan {
    role: Role,
    endpoint: std::net::Ipv4Addr,
    routes: Vec<ipnet::Ipv4Net>,
    dns: Option<std::net::Ipv4Addr>,
}

#[test]
fn default_ports_keep_the_pairing_bytes_older_helpers_accept() {
    let full = Plan::client("192.0.2.5", None, "192.0.2.1").unwrap();
    let json = serde_json::to_string(&full).unwrap();
    assert_eq!(
        json,
        r#"{"role":"Client","endpoint":"192.0.2.5","routes":[],"dns":"192.0.2.1"}"#
    );
    serde_json::from_str::<OldPlan>(&json).unwrap();
    assert_eq!(serde_json::from_str::<Plan>(&json).unwrap(), full);
    assert_eq!(full.ports(), Ports::DEFAULT);
    let same = full.clone().with_ports(Ports::DEFAULT);
    assert_eq!(serde_json::to_string(&same).unwrap(), json);
    // Older helpers refuse any other ports, so the desktop must gate them.
    let moved = full.with_ports(Ports::new(51830).unwrap());
    moved.validate().unwrap();
    let json = serde_json::to_string(&moved.gateway()).unwrap();
    assert!(
        json.ends_with(r#""ports":{"wg":51830,"rp":51831}}"#),
        "{json}"
    );
    assert!(serde_json::from_str::<OldPlan>(&json).is_err());
    assert_eq!(
        serde_json::from_str::<Plan>(&json).unwrap().ports().rp,
        51831
    );
}

#[test]
fn ports_are_unprivileged_adjacent_and_canonical() {
    for wg in [0, 80, 1023, 65535] {
        assert!(Ports::new(wg).is_err(), "{wg}");
    }
    assert_eq!(Ports::new(1024).unwrap().rp, 1025);
    assert_eq!(Ports::new(65534).unwrap().rp, 65535);
    let mut plan = Plan::client("192.0.2.5", Some("10.4.0.0/16"), "").unwrap();
    for ports in [
        Ports {
            wg: 51830,
            rp: 51830,
        },
        Ports {
            wg: 51830,
            rp: 51832,
        },
        Ports {
            wg: 51831,
            rp: 51830,
        },
        Ports::DEFAULT,
    ] {
        plan.ports = Some(ports);
        assert!(plan.validate().is_err(), "{ports:?}");
    }
    let json = r#"{"role":"Client","endpoint":"192.0.2.5","routes":["10.4.0.0/16"],"dns":null,"ports":{"wg":5000,"rp":5001,"x":1}}"#;
    assert!(serde_json::from_str::<Plan>(json).is_err());
}

#[test]
fn automatic_ports_take_the_first_free_adjacent_pair_in_range() {
    assert_eq!(Ports::first_free(&[]), Some(Ports::DEFAULT));
    assert_eq!(Ports::first_free(&[51820]).unwrap().wg, 51821);
    assert_eq!(Ports::first_free(&[51821, 51823]).unwrap().wg, 51824);
    assert_eq!(Ports::first_free(&[1, 2, 51900]), Some(Ports::DEFAULT));
    let all = Ports::SEARCH.collect::<Vec<_>>();
    assert_eq!(Ports::first_free(&all), None);
    let last = Ports::SEARCH.filter(|&p| p < 51898).collect::<Vec<_>>();
    assert_eq!(Ports::first_free(&last).unwrap().wg, 51898);
}

#[test]
fn helper_reasons_are_one_bounded_line_of_printable_ascii() {
    let wfp = "The HopTerm VPN filter policy has changed. No rules were removed. Sublayer weight=65532, recorded weight=65535.";
    assert_eq!(
        crate::reason(wfp).as_deref(),
        Some(wfp.trim_end_matches('.'))
    );
    assert_eq!(
        crate::reason(
            "noise\nhopterm-vpn: first\nhopterm-vpn: Disconnect the existing Windows VPN first\n"
        )
        .as_deref(),
        Some("Disconnect the existing Windows VPN first")
    );
    assert_eq!(
        crate::reason("bad\x1b[2J\x07 key\t\u{fffd} here.\r\n").as_deref(),
        Some("bad[2J key here")
    );
    let cut = crate::reason(&"x".repeat(5000)).unwrap();
    assert!(cut.len() <= crate::MAX_REASON && cut.ends_with("..."));
    for empty in ["", " . ", "\x1b\x07", "hopterm-vpn: \x1b"] {
        assert_eq!(crate::reason(empty), None, "{empty:?}");
    }
}
