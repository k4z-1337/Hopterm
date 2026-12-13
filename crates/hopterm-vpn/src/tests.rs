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
