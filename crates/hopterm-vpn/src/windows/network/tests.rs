use super::*;

fn path(prefix: &str) -> Uplink {
    Uplink {
        index: 19,
        luid: 0x0006_0000_0100_0000,
        gateway: Ipv4Addr::new(192, 0, 2, 1),
        prefix: prefix.parse().unwrap(),
        metric: 4097,
    }
}

#[test]
fn full_mode_only_pins_a_peer_that_would_move_to_the_tunnel() {
    let full = Plan::client("192.0.2.7", None, "203.0.113.11").unwrap();
    let route = path("0.0.0.0/0");
    let request = Request::new(Action::Activate, &full, Some(&route), 72).unwrap();
    let record = serde_json::to_value(request).unwrap();
    assert_eq!(
        record["routes"],
        serde_json::json!(["0.0.0.0/1", "128.0.0.0/1"])
    );
    assert_eq!(record["dns"], "203.0.113.11");
    assert_eq!(record["pin"], true);
    for subnet in ["192.0.2.0/24", "192.0.2.7/32"] {
        let existing = path(subnet);
        for action in [Action::Activate, Action::Healthy, Action::Stop] {
            let request = Request::new(action, &full, Some(&existing), 72).unwrap();
            assert!(!request.pin);
        }
    }
}

#[test]
fn selected_routes_never_modify_uplink_or_dns() {
    let routes = "198.51.100.64/28,203.0.113.71/32";
    let selected = Plan::client("192.0.2.7", Some(routes), "").unwrap();
    let uplink = path("0.0.0.0/0");
    for action in [Action::Activate, Action::Healthy, Action::Stop] {
        let r = Request::new(action, &selected, Some(&uplink), 72).unwrap();
        assert_eq!(r.routes, selected.routes);
        assert!(!r.pin && r.dns.is_none());
    }
}

#[test]
fn reject_invalid_or_reused_interfaces_before_invoking_windows() {
    let plan = Plan::client("192.0.2.7", None, "203.0.113.11").unwrap();
    let up = path("0.0.0.0/0");
    assert!(preflight(&plan.gateway()).is_err());
    assert!(activate(&plan, &up, up.luid).is_err());
    assert!(stop(&plan, &up, 0).is_err());
    assert!(healthy(&plan, &path("203.0.113.0/24"), 72).is_err());
    assert!(
        healthy(
            &plan,
            &Uplink {
                index: 0,
                ..up.clone()
            },
            72
        )
        .is_err()
    );
    assert!(
        stop(
            &plan,
            &Uplink {
                metric: 256,
                ..up.clone()
            },
            72
        )
        .is_err()
    );
    assert!(
        stop(
            &plan,
            &Uplink {
                gateway: Ipv4Addr::LOCALHOST,
                ..up
            },
            72
        )
        .is_err()
    );
    assert!(
        serde_json::from_str::<Uplink>(
            r#"{"index":2,"luid":4,"prefix":"0.0.0.0/0","metric":3072,"gateway":"1.2.3.4; exit"}"#
        )
        .is_err()
    );
}

#[test]
#[ignore = "read-only Windows route lookup, requires a default Ethernet or Wi-Fi path"]
fn native_preflight_and_missing_tunnel() {
    let plan = Plan::client("192.0.2.221", Some("198.51.100.16/28"), "").unwrap();
    let uplink = preflight(&plan).unwrap();
    let encoded = serde_json::to_vec(&uplink).unwrap();
    let recovered: Uplink = serde_json::from_slice(&encoded).unwrap();
    assert!(!healthy(&plan, &recovered, 1).unwrap());
}

#[test]
#[ignore = "temporary WireGuardNT adapters and test routes on a disposable hosted runner only"]
fn hosted_adapter_routes() -> Result<(), String> {
    use hopterm_wireguard::Adapter;
    for (key, required) in [
        ("GITHUB_ACTIONS", "true"),
        ("RUNNER_ENVIRONMENT", "github-hosted"),
        ("HOPTERM_TEST_WINDOWS_VPN", "1"),
    ] {
        if std::env::var(key).as_deref() != Ok(required) {
            return Err("Requires a disposable GitHub-hosted Windows runner".into());
        }
    }
    // Find-NetRoute only looks up the synthetic gateway. The driver actually
    // sends its keepalives to loopback. No default route or DNS is changed.
    let plan = Plan::client("192.0.2.221", Some("198.51.100.16/28"), "")?;
    for (name, lose_link) in [
        ("HopTerm-00000000002a", false),
        ("HopTerm-00000000002b", true),
    ] {
        let uplink = preflight(&plan)?;
        let adapter = Adapter::create(name)?;
        let luid = adapter.luid();
        adapter.configure(
            &[1; 32],
            &[2; 32],
            &[3; 32],
            "127.0.0.1:59996".parse().unwrap(),
            &plan.routes,
        )?;
        adapter.up()?;
        let result = (|| -> Result<(), String> {
            activate(&plan, &uplink, luid)?;
            if !healthy(&plan, &uplink, luid)? {
                return Err("New tunnel did not own its selected route".into());
            }
            if !lose_link {
                stop(&plan, &uplink, luid)?;
                if healthy(&plan, &uplink, luid)? {
                    return Err("Disconnected tunnel still configured".into());
                }
            }
            adapter.down()
        })();
        drop(adapter);
        let cleanup = stop(&plan, &uplink, luid);
        result?;
        cleanup?;
        if healthy(&plan, &uplink, luid)? {
            return Err("Adapter loss left the VPN marked healthy".into());
        }
        // Verify the route and tunnel subnet are available again.
        preflight(&plan)?;
    }
    Ok(())
}
