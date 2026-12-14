use super::*;

fn client(routes: Option<&str>) -> Record {
    Record {
        plan: Plan::client("192.0.2.8", routes, "192.0.2.53").unwrap(),
        marker: "pair-Abcdefghij1234567890".into(),
        peer: Base64::encode_string(&[4; 32]),
    }
}

#[test]
fn wireguard_requires_piped_psk_and_limits_peer_addresses() {
    let mut r = client(None);
    let args = r.wg_args().join(" ");
    assert_eq!(
        args,
        format!(
            "set ht-vpn0 peer {} preshared-key /dev/stdin allowed-ips 0.0.0.0/0 endpoint 192.0.2.8:51820 persistent-keepalive 25",
            r.peer
        )
    );
    assert_eq!(r.key_args().join(" "), "set ht-vpn0 private-key /dev/stdin");
    r.plan = r.plan.gateway();
    assert_eq!(
        r.wg_args().join(" "),
        format!(
            "set ht-vpn0 peer {} preshared-key /dev/stdin allowed-ips 10.203.74.2/32",
            r.peer
        )
    );
    assert_eq!(
        r.key_args().join(" "),
        "set ht-vpn0 private-key /dev/stdin listen-port 51820"
    );
    // wg never receives a key file path, so a confining AppArmor profile
    // needs no access to /etc/hopterm-vpn.
    for args in [r.key_args(), r.wg_args()] {
        assert!(args.iter().all(|a| !a.starts_with("/etc/")), "{args:?}");
    }
    let split = client(Some("10.0.0.0/16,192.168.0.0/16"))
        .wg_args()
        .join(" ");
    assert!(split.contains("allowed-ips 10.0.0.0/16,192.168.0.0/16 endpoint"));
    assert!(!split.contains("0.0.0.0/0"));
}

#[test]
fn rosenpass_targets_the_same_wireguard_peer_and_only_client_dials() {
    let mut r = client(None);
    let keys = format!(
        "exchange secret-key {} public-key {}",
        keys::RP,
        keys::PUBLIC
    );
    assert_eq!(
        r.rp_args().join(" "),
        format!(
            "{keys} listen 0.0.0.0:0 peer public-key {PEER_KEY} endpoint 192.0.2.8:51821 wireguard ht-vpn0 {}",
            r.peer
        )
    );
    r.plan = r.plan.gateway();
    assert_eq!(
        r.rp_args().join(" "),
        format!(
            "{keys} listen 0.0.0.0:51821 peer public-key {PEER_KEY} wireguard ht-vpn0 {}",
            r.peer
        )
    );
}

#[test]
fn chosen_ports_reach_wireguard_rosenpass_and_the_saved_record() {
    let mut r = client(None);
    r.plan = r.plan.with_ports(crate::Ports::new(51830).unwrap());
    let wg = r.wg_args().join(" ");
    assert!(wg.contains("endpoint 192.0.2.8:51830 ") && !wg.contains("51820"));
    let rp = r.rp_args().join(" ");
    assert!(rp.contains("listen 0.0.0.0:0 ") && rp.contains("endpoint 192.0.2.8:51831 "));
    // Stop and status read the ports back from the session record.
    let mut copy: Record = serde_json::from_slice(&serde_json::to_vec(&r).unwrap()).unwrap();
    copy.check(Role::Client).unwrap();
    copy.plan = copy.plan.gateway();
    assert!(copy.key_args().join(" ").ends_with("listen-port 51830"));
    let rp = copy.rp_args().join(" ");
    assert!(rp.contains("listen 0.0.0.0:51831 ") && !rp.contains("endpoint"));
    for args in [copy.wg_args(), copy.rp_args()] {
        assert!(
            args.iter()
                .filter(|a| a.starts_with("ht-") || a.starts_with("wg"))
                .all(|a| a == "ht-vpn0")
        );
    }
}

#[test]
fn record_is_role_bound_and_rejects_damage() {
    let r = client(None);
    let mut copy: Record = serde_json::from_slice(&serde_json::to_vec(&r).unwrap()).unwrap();
    copy.check(Role::Client).unwrap();
    assert!(copy.check(Role::Gateway).is_err());
    copy.peer.push('\n');
    assert!(copy.check(Role::Client).is_err());
    copy.peer = r.peer;
    copy.marker.push('/');
    assert!(copy.check(Role::Client).is_err());
}

#[test]
fn do_not_start_over_or_stop_an_unrelated_unit() {
    let record = client(None);
    let unit = format!(
        "LoadState=loaded\nActiveState=active\nTransient=yes\nDescription={}\n",
        record.description()
    );
    assert_eq!(classify(&unit, Some(&record)), Ok(Unit::Running));
    assert_eq!(
        classify(&unit.replace("=active", "=failed"), Some(&record)),
        Ok(Unit::Inactive)
    );
    assert!(classify(&unit, None).is_err());
    assert!(classify(&unit.replace("yes", "no"), Some(&record)).is_err());
    assert!(classify(&unit.replace("pair-", "other-"), Some(&record)).is_err());
    assert!(classify("", None).is_err());
    assert_eq!(classify("LoadState=not-found\n", None), Ok(Unit::Missing));
}

#[test]
fn guard_is_a_fixed_command_scoped_to_one_validated_session() {
    let mut r = client(None);
    let manual = Installation::select(Path::new(MANUAL_HELPER), |_| true).unwrap();
    assert_eq!(
        r.guard_property(&manual).unwrap(),
        "--property=ExecStopPost=/usr/bin/hopterm-vpn internal-guard-pair-Abcdefghij1234567890"
    );
    assert_eq!(r.guarded_plan(&r.marker), Ok(&r.plan));
    assert!(r.guarded_plan("pair-Abcdefghij1234567891").is_err());
    for c in [" ", "%", "$", "/", "\n", ";"] {
        r.marker = format!("pair-Abcdefghij123456789{c}");
        assert!(r.guard_property(&manual).is_err());
        assert!(r.guarded_plan(&r.marker).is_err());
    }
}

#[test]
fn isolated_gateway_uses_its_own_guard_and_rosenpass_only() {
    let layout =
        Installation::select(Path::new(GATEWAY_HELPER), |p| !p.starts_with("/usr/local")).unwrap();
    assert_eq!(layout.path, "/usr/lib/hopterm/gateway:/usr/bin:/usr/sbin");
    for tool in ["wg", "systemctl", "systemd-run", "ip", "nft"] {
        assert_eq!(layout.search_path(tool), layout.path);
    }
    assert_eq!(layout.search_path("rosenpass"), "/usr/lib/hopterm/gateway");
    let mut gateway = client(None);
    gateway.plan = gateway.plan.gateway();
    assert_eq!(
        gateway.guard_property(&layout).unwrap(),
        "--property=ExecStopPost=/usr/lib/hopterm/gateway/hopterm-vpn internal-guard-pair-Abcdefghij1234567890"
    );
    for denied in env::split_paths(GATEWAY_PATH) {
        assert!(Installation::select(Path::new(GATEWAY_HELPER), |p| p != denied).is_err());
    }
}

#[test]
fn manual_installation_omits_untrusted_local_directories() {
    let manual = Installation::select(Path::new(MANUAL_HELPER), |p| {
        matches!(p.to_str(), Some("/usr/bin" | "/usr/sbin"))
    })
    .unwrap();
    assert_eq!(manual.path, "/usr/bin:/usr/sbin");
    assert_eq!(manual.search_path("rosenpass"), manual.path);
    let local = Installation::select(Path::new(MANUAL_HELPER), |_| true).unwrap();
    assert!(local.search_path("rosenpass").contains("/usr/local/bin"));
    assert!(Installation::select(Path::new(MANUAL_HELPER), |_| false).is_err());
}

#[test]
fn tool_chain_rejects_relative_and_world_writable_ancestors() {
    assert!(!trusted_directory(Path::new("usr/bin")));
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    assert!(!trusted_directory(dir.path()));
    assert!(!trusted_executable(&dir.path().join("wg")));
}

#[test]
fn connected_requires_recent_handshake_with_only_the_expected_peer() {
    let status = |s| handshake(s, "peer", 1000);
    assert_eq!(status("peer\t0\n").unwrap(), "Waiting for handshake");
    assert_eq!(status("peer\t820\n").unwrap(), "Connected");
    assert_eq!(
        status("peer\t819\n").unwrap(),
        "WireGuard handshake is stale"
    );
    for invalid in [
        "",
        "peer 1001",
        "other 999",
        "peer 999\nother 999",
        "peer invalid",
    ] {
        assert!(status(invalid).is_err());
    }
}
