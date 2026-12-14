use super::*;

fn fixture(full: bool) -> State {
    State {
        plan: Plan::client(
            "192.0.2.8",
            (!full).then_some("198.51.100.0/24,203.0.113.9/32"),
            "203.0.113.53",
        )
        .unwrap(),
        device: "utun17".into(),
        uplink: "en0".into(),
        gateway: Some(Ipv4Addr::new(192, 0, 2, 1)),
        tag: "ab".repeat(16),
        token: None,
        routes_started: false,
    }
}

#[test]
fn no_broad_endpoint_or_recycled_device_exception() {
    let full = pf::rules(&fixture(true));
    assert!(
        full.contains(
            "on en0 inet proto udp from any to 192.0.2.8 port 51820:51821 user 0 no state"
        )
    );
    assert!(full.contains("block drop out quick inet from any to 192.0.2.8"));
    assert!(full.contains("on utun17 inet from 10.203.74.2 to any no state"));
    assert!(full.contains("block drop out quick on ! lo0 all"));
    let mut moved = fixture(true);
    moved.plan = moved
        .plan
        .with_ports(hopterm_vpn::Ports::new(51830).unwrap());
    let moved = pf::rules(&moved);
    assert!(moved.contains("to 192.0.2.8 port 51830:51831 user 0 no state"));
    assert!(!moved.contains("51820"));
    let partial = pf::rules(&fixture(false));
    assert!(!partial.contains("on ! lo0 all"));
    assert!(partial.contains("to 198.51.100.0/24"));
    assert!(partial.contains("to 203.0.113.9/32"));
}

#[test]
fn reject_unsafe_pf_order_and_existing_protected_states() {
    let root = "scrub-anchor \"com.apple/*\" all fragment reassemble\nanchor \"com.apple/*\" all\n";
    assert!(pf::standard_root(
        root,
        "  com.apple/100.Other",
        "lo0 (skip)\nen0"
    ));
    assert!(!pf::standard_root(root, "com.apple/000.aaa", ""));
    assert!(!pf::standard_root(root, "", "en1 (skip)"));
    assert!(!pf::standard_root("pass quick all", "", ""));
    assert!(!pf::standard_root(
        &format!("{root}pass in all keep state"),
        "",
        ""
    ));
    assert!(pf::inbound_states(
        "  pass in inet all flags S/SA keep state"
    ));
    assert!(pf::inbound_states("pass all"));
    assert!(!pf::inbound_states("pass out quick all no state"));
    assert!(!pf::inbound_states("pass in all no state"));
    assert_eq!(
        pf::parse_token("pf enabled\nToken : 829129184322\n"),
        Some(829129184322)
    );
    let active = "ALL tcp 192.0.2.2:1432 -> 203.0.113.7:443 ESTABLISHED:ESTABLISHED";
    assert!(pf::conflicts(&fixture(true).plan, active));
    assert!(!pf::conflicts(&fixture(false).plan, active));
    assert!(pf::conflicts(
        &fixture(false).plan,
        "ALL udp 198.51.100.42:53 <- 192.0.2.2:12345"
    ));
}

#[test]
fn pinned_endpoint_precedes_half_defaults_and_cleanup_requires_ownership() {
    let state = fixture(true);
    let routes = routes::entries(&state);
    assert_eq!(routes.len(), 3);
    let endpoint = "destination: 192.0.2.8\ngateway: 192.0.2.1\ninterface: en0\nflags: <UP,GATEWAY,HOST,DONE,STATIC,PROTO2,PROTO1>";
    assert!(routes[0].owned(endpoint));
    assert!(!routes[0].owned(&endpoint.replace("PROTO2,", "")));
    assert!(!routes[0].owned(&endpoint.replace("192.0.2.1", "192.0.2.2")));
    assert!(routes::physical(&endpoint.replace("en0", "utun4")).is_err());
    let half = "destination: 0.0.0.0\nmask: 128.0.0.0\ninterface: utun17\nflags: <UP,DONE,STATIC,PROTO2,PROTO1>";
    assert!(routes[1].owned(half));
    assert!(!routes[1].owned(&half.replace("utun17", "utun18")));
    assert!(!routes[1].owned(&half.replace("128.0.0.0", "0.0.0.0")));
    assert!(!routes[1].owned(""));
    assert!(!routes[2].owned(half));
    assert!(routes[2].args("add").contains(&"128.0.0.0/1".into()));
    assert_eq!(routes::entries(&fixture(false)).len(), 2);
}

#[test]
fn only_remove_our_supplemental_dns_entry() {
    let state = fixture(true);
    let script = dns::script(&state).unwrap();
    assert!(script.contains("add State:/Network/Service/HopTerm-"));
    assert!(!script.contains("Setup:") && !script.contains("Global/"));
    assert!(dns::script(&fixture(false)).is_none());
    let value = format!(
        "  HopTermOwner : {}\n  ServerAddresses : <array> {{\n    0 : 203.0.113.53\n  }}",
        state.tag
    );
    assert!(dns::ours(&state, &value).unwrap());
    assert!(dns::ours(&state, &value.replace("203.0.113.53", "203.0.113.45")).is_err());
    assert!(dns::ours(&state, &value.replace(&state.tag, "unrelated")).is_err());
    assert!(!dns::ours(&state, "No such key\n").unwrap());
    assert!(dns::primary(
        "resolver #1\n  nameserver[0] : 203.0.113.53",
        state.plan.dns.unwrap()
    ));
}

#[test]
#[ignore = "macOS pfctl parse-only, no packet filter or routing changes"]
fn pf_dry_run() {
    for full in [true, false] {
        pf::dry_run(&fixture(full)).unwrap();
    }
    dns::check_absent(&fixture(true)).unwrap();
    pf::preflight(&fixture(false).plan).unwrap();
}
