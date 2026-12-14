//! Linux, one paired peer. The nft transaction is the first mutation; only
//! explicit disconnect removes it, even if setup or the key service failed.
use crate::{Plan, Ports, Role, daemon::tool_command};
use ipnet::Ipv4Net;
use serde_json::Value;
use std::{fs, net::Ipv4Addr};

const DEVICE: &str = "ht-vpn0";
const TABLE: &str = "47214";
const TRANSPORT: &str = "10841";
const TUNNEL: &str = "10842";
const NFT: &str = "inet ht_vpn0";
const CLIENT: &str = "10.203.74.2";
const SUBNET: Ipv4Net = Ipv4Net::new_assert(Ipv4Addr::new(10, 203, 74, 0), 30);
pub(crate) const MARK: u32 = 0x4854;

fn run(tool: &str, args: &[&str]) -> Result<String, String> {
    let out = tool_command(tool)?
        .args(args)
        .output()
        .map_err(|e| format!("Could not run {tool}: {e}"))?;
    if !out.status.success() {
        let reason = String::from_utf8_lossy(&out.stderr);
        #[cfg(test)]
        eprintln!("Failed command: {tool} {args:?}\n{reason}");
        let detail = reason.lines().next().unwrap_or("command failed");
        return Err(format!("{tool}: {detail}"));
    }
    String::from_utf8(out.stdout).map_err(|_| format!("Invalid output from {tool}"))
}

fn owner(plan: &Plan) -> String {
    let role = match plan.role {
        Role::Client => "client",
        Role::Gateway => "gateway",
    };
    format!("hopterm_{role}_{:08x}", u32::from(plan.endpoint))
}

fn firewall(plan: &Plan) -> String {
    // 'create' refuses a pre-existing table. No owner flag: the kernel keeps
    // the rules when nft exits. Every interpolated address is a parsed IPv4.
    let mut script = format!("create table {NFT}\nadd chain {NFT} {}\n", owner(plan));
    let mut chain = |name: &str, hook: &str, rules: Vec<String>| {
        script.push_str(&format!(
            "add chain {NFT} {name} {{ type {hook}; policy accept; }}\n"
        ));
        for r in rules {
            script.push_str(&format!("add rule {NFT} {name} {r}\n"));
        }
    };
    let from = format!("iifname \"{DEVICE}\"");
    let to = format!("oifname \"{DEVICE}\"");
    if plan.role == Role::Client {
        let endpoint = plan.endpoint;
        // Validated integers: Rosenpass always uses the port after WireGuard.
        let Ports { wg, rp } = plan.ports();
        let mut output = vec![
            "oifname \"lo\" accept".into(),
            format!("{to} ip daddr {endpoint} udp dport {wg}-{rp} drop"),
            format!("ip daddr {endpoint} udp dport {wg} meta mark {MARK} accept"),
            format!("ip daddr {endpoint} udp dport {rp} meta skuid 0 accept"),
            format!("{to} ip saddr {CLIENT} accept"),
            format!("{to} drop"),
        ];
        if plan.routes.is_empty() {
            // An inet hook with a final unconditional drop also covers IPv6.
            output.push("drop".into());
        } else {
            output.push(format!("ip daddr {SUBNET} drop"));
            for net in &plan.routes {
                output.push(format!("ip daddr {net} drop"));
            }
        }
        chain("guard", "filter hook output priority 300", output);
        chain(
            "isolate",
            "filter hook forward priority 0",
            vec![format!("{from} drop"), format!("{to} drop")],
        );
    } else {
        chain(
            "protect",
            "filter hook input priority 0",
            vec![format!("{from} drop")],
        );
        let outgoing = format!("{from} oifname != \"{DEVICE}\" ip saddr {CLIENT}");
        let mut forward = Vec::new();
        if plan.routes.is_empty() {
            forward.push(format!("{outgoing} accept"));
        } else {
            for net in &plan.routes {
                forward.push(format!("{outgoing} ip daddr {net} accept"));
            }
        }
        forward.extend([
            format!("{from} drop"),
            format!("{to} ip daddr {CLIENT} ct state established,related accept"),
            format!("{to} drop"),
        ]);
        chain("relay", "filter hook forward priority 0", forward);
        chain(
            "translate",
            "nat hook postrouting priority 100",
            vec![format!("{outgoing} masquerade")],
        );
    }
    script
}

// The outer packets need a real physical route *before* source-address
// selection. Do not exempt all traffic to the server. The output filter
// additionally checks the WireGuard mark and Rosenpass socket UID.
fn rules(plan: &Plan) -> [String; 2] {
    let Ports { wg, rp } = plan.ports();
    [
        format!(
            "priority {TRANSPORT} iif lo to {}/32 ipproto udp dport {wg}-{rp} lookup main protocol 211",
            plan.endpoint
        ),
        format!("priority {TUNNEL} iif lo lookup {TABLE} protocol 211"),
    ]
}

fn rule(operation: &str, selector: &str) -> Result<String, String> {
    let mut args = vec!["-4", "rule", operation];
    args.extend(selector.split_ascii_whitespace());
    run("ip", &args)
}

fn collides(routes: &str, policy: &str) -> bool {
    let reserved = |line: &str, key: &str| {
        let mut fields = line.split_ascii_whitespace();
        fields.any(|w| w == key) && fields.next() == Some(TABLE)
    };
    routes.lines().any(|line| reserved(line, "table"))
        || policy.lines().any(|line| {
            matches!(line.split_once(':'), Some((TRANSPORT | TUNNEL, _)))
                || reserved(line, "lookup")
        })
}

fn subnet_in_use(routes: &str) -> bool {
    routes.split_ascii_whitespace().any(|word| {
        word.parse::<Ipv4Addr>()
            .is_ok_and(|ip| SUBNET.contains(&ip))
            || word.parse::<Ipv4Net>().is_ok_and(|net| {
                net.prefix_len() != 0 && (net.contains(&SUBNET) || SUBNET.contains(&net))
            })
    })
}

fn owned_link(plan: &Plan) -> Result<bool, String> {
    let info = run("ip", &["-j", "-d", "link", "show"])?;
    let links: Vec<Value> =
        serde_json::from_str(&info).map_err(|_| "Could not inspect network devices")?;
    let Some(link) = links.iter().find(|l| l["ifname"] == DEVICE) else {
        return Ok(false);
    };
    if link["ifalias"] != owner(plan) || link["linkinfo"]["info_kind"] != "wireguard" {
        return Err("ht-vpn0 belongs to another configuration".into());
    }
    Ok(true)
}

fn owned_filter(plan: &Plan) -> Result<bool, String> {
    let tables = run("nft", &["list", "tables"])?;
    if !tables
        .lines()
        .any(|line| line.trim() == "table inet ht_vpn0")
    {
        return Ok(false);
    }
    let table = run("nft", &["list", "table", "inet", "ht_vpn0"])?;
    let marker = format!("chain {} {{", owner(plan));
    if !table.lines().any(|line| line.trim().starts_with(&marker)) {
        return Err("The ht_vpn0 nftables table belongs to another configuration".into());
    }
    Ok(true)
}

pub(crate) fn protected(plan: &Plan) -> Result<bool, String> {
    Ok(owned_filter(plan)? && owned_link(plan)?)
}

pub(crate) fn preflight(plan: &Plan) -> Result<(), String> {
    if owned_link(plan)? || owned_filter(plan)? {
        return Err("Disconnect the existing HopTerm VPN first".into());
    }
    let routes = run("ip", &["-4", "-N", "-o", "route", "show", "table", "all"])?;
    if subnet_in_use(&routes) {
        return Err("The VPN address range is already in use".into());
    }
    if plan.role == Role::Gateway {
        if fs::read_to_string("/proc/sys/net/ipv4/ip_forward")
            .map_err(|e| e.to_string())?
            .trim()
            != "1"
        {
            return Err("The gateway requires IPv4 forwarding to be enabled beforehand".into());
        }
    } else if collides(&routes, &run("ip", &["-4", "-N", "rule", "show"])?) {
        return Err("The HopTerm VPN routing table or policy priorities are in use".into());
    }

    run("nft", &["--check", &firewall(plan)])?;
    Ok(())
}

pub(crate) fn prepare(plan: &Plan) -> Result<(), String> {
    preflight(plan)?;
    run("nft", &[&firewall(plan)])?;
    run(
        "ip",
        &[
            "link",
            "add",
            "name",
            DEVICE,
            "mtu",
            "1380",
            "type",
            "wireguard",
        ],
    )?;
    // Some Linux kernels ignore IFLA_IFALIAS during RTM_NEWLINK.
    run("ip", &["link", "set", "dev", DEVICE, "alias", &owner(plan)])?;
    let address = if plan.role == Role::Client {
        run("wg", &["set", DEVICE, "fwmark", &MARK.to_string()])?;
        "10.203.74.2/30"
    } else {
        "10.203.74.1/30"
    };
    run("ip", &["-4", "address", "add", address, "dev", DEVICE])?;
    Ok(())
}

pub(crate) fn activate(plan: &Plan) -> Result<(), String> {
    if !protected(plan)? {
        return Err("VPN interface or protection is missing".into());
    }
    run("ip", &["link", "set", "dev", DEVICE, "up"])?;
    if plan.role == Role::Client {
        let route = |net: &str| {
            run(
                "ip",
                &["-4", "route", "add", net, "dev", DEVICE, "table", TABLE],
            )
        };
        if plan.routes.is_empty() {
            route("default")?;
        } else {
            for net in &plan.routes {
                route(&net.to_string())?;
            }
        }
        for selector in rules(plan) {
            rule("add", &selector)?;
        }
        if let Some(dns) = plan.dns {
            run("resolvectl", &["dns", DEVICE, &dns.to_string()])?;
            run("resolvectl", &["domain", DEVICE, "~."])?;
        }
    }
    Ok(())
}

/// A key service exit must not release the kill switch.
pub(crate) fn suspend(plan: &Plan) -> Result<(), String> {
    if owned_link(plan)? {
        run("ip", &["link", "set", "dev", DEVICE, "down"])?;
    }
    Ok(())
}

pub(crate) fn stop(plan: &Plan) -> Result<(), String> {
    let filter = owned_filter(plan)?;
    let link = owned_link(plan)?;
    if !filter && !link {
        return Ok(());
    }
    if plan.role == Role::Client {
        for selector in rules(plan).iter().rev() {
            if !rule("show", selector)?.trim().is_empty() {
                rule("del", selector)?;
            }
        }
    }
    if link {
        // Link deletion removes just its kernel routes and per-link resolved
        // settings. This also works if resolved stopped during the connection.
        run(
            "ip",
            &["link", "delete", "dev", DEVICE, "type", "wireguard"],
        )?;
    }
    if filter {
        run("nft", &["delete", "table", "inet", "ht_vpn0"])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(role: Role) -> Plan {
        Plan {
            role,
            endpoint: "192.0.2.8".parse().unwrap(),
            routes: Vec::new(),
            dns: None,
            ports: None,
        }
    }

    /// Every generated rule stays inside HopTerm's own table, device and
    /// ports, so an existing WireGuard on the same host is never touched.
    fn only_hopterm(script: &str, rules: &[String], ports: Ports) {
        for line in script.lines() {
            assert!(
                line == "create table inet ht_vpn0"
                    || line.starts_with("add chain inet ht_vpn0 ")
                    || line.starts_with("add rule inet ht_vpn0 "),
                "{line}"
            );
            for word in line.split(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_') {
                assert!(!word.starts_with("wg") || word == "wg", "{line}");
            }
            for (n, part) in line.split("dport ").enumerate().skip(1) {
                let value = part.split_ascii_whitespace().next().unwrap();
                let expected = [
                    ports.wg.to_string(),
                    ports.rp.to_string(),
                    format!("{}-{}", ports.wg, ports.rp),
                ];
                assert!(expected.contains(&value.to_owned()), "{n} {line}");
            }
            for device in line.match_indices("ifname").map(|(i, _)| &line[i..]) {
                let quoted = device.split('"').nth(1).unwrap();
                assert!(matches!(quoted, "ht-vpn0" | "lo"), "{line}");
            }
        }
        for selector in rules {
            assert!(
                selector.ends_with("lookup main protocol 211")
                    || selector.ends_with(&format!("lookup {TABLE} protocol 211")),
                "{selector}"
            );
            if selector.contains("dport") {
                assert!(selector.contains(&format!("dport {}-{} ", ports.wg, ports.rp)));
            }
        }
    }

    #[test]
    fn custom_ports_reach_every_client_rule_and_nothing_else() {
        for ports in [
            Ports::DEFAULT,
            Ports::new(51830).unwrap(),
            Ports::new(4000).unwrap(),
        ] {
            for full in [true, false] {
                let mut p = plan(Role::Client).with_ports(ports);
                if !full {
                    p.routes.push("198.51.100.0/24".parse().unwrap());
                }
                let script = firewall(&p);
                let selectors = rules(&p);
                only_hopterm(&script, &selectors, ports);
                let (wg, rp) = (ports.wg, ports.rp);
                assert!(script.contains(&format!("udp dport {wg}-{rp} drop")));
                assert!(script.contains(&format!("udp dport {wg} meta mark 18516 accept")));
                assert!(script.contains(&format!("udp dport {rp} meta skuid 0 accept")));
                if ports != Ports::DEFAULT {
                    assert!(!script.contains("51820") && !selectors[0].contains("51820"));
                }
                p.role = Role::Gateway;
                only_hopterm(&firewall(&p), &[], ports);
            }
        }
    }

    #[test]
    fn full_client_denies_both_families_and_does_not_exempt_the_entire_endpoint() {
        let p = plan(Role::Client);
        let script = firewall(&p);
        assert!(script.starts_with("create table inet ht_vpn0\n"));
        assert!(script.contains("udp dport 51820 meta mark 18516 accept"));
        assert!(script.contains("udp dport 51821 meta skuid 0 accept"));
        assert!(script.contains("add rule inet ht_vpn0 guard drop\n"));
        assert!(!script.contains("192.0.2.8 accept"));
        assert!(rules(&p)[0].contains("to 192.0.2.8/32 ipproto udp dport 51820-51821 lookup main"));
        assert!(rules(&p)[1].contains("iif lo lookup 47214"));
    }

    #[test]
    fn selected_networks_scope_both_ends_and_gateway_denies_local_access() {
        let mut p = plan(Role::Client);
        p.routes.push("198.51.100.0/24".parse().unwrap());
        let client = firewall(&p);
        assert!(client.contains("guard ip daddr 198.51.100.0/24 drop"));
        assert!(!client.contains("guard drop\n"));
        assert!(client.contains("isolate oifname \"ht-vpn0\" drop"));
        p.role = Role::Gateway;
        let gw = firewall(&p);
        assert!(gw.contains("protect iifname \"ht-vpn0\" drop"));
        assert!(gw.contains("ip saddr 10.203.74.2 ip daddr 198.51.100.0/24 accept"));
        assert!(gw.contains("ip daddr 10.203.74.2 ct state established,related accept"));
        assert!(gw.contains("ip saddr 10.203.74.2 masquerade"));
        assert!(!gw.contains("ip saddr 10.203.74.2 accept"));
    }

    #[test]
    fn do_not_take_over_another_policy_or_table() {
        assert!(subnet_in_use("10.203.74.0/24 dev eth1"));
        assert!(subnet_in_use("10.203.74.2/31 dev eth1"));
        assert!(!subnet_in_use("default dev eth0\n10.203.74.4/30 dev eth1"));
        assert!(collides("default dev test0 table 47214", ""));
        assert!(collides("", "10842:\tfrom all lookup main"));
        assert!(collides("", "100:\tfrom all lookup 47214"));
        assert!(!collides(
            "default dev test0 table 472140",
            "110842:\tfrom all lookup main"
        ));
    }

    fn check_ping(address: &str, expected: bool) {
        let out = tool_command("ping")
            .unwrap()
            .args(["-n", "-c", "1", "-W", "1", address])
            .output()
            .unwrap();
        assert_eq!(
            out.status.success(),
            expected,
            "ping {address} failed the connectivity expectation: {} {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    #[ignore = "Run only through scripts/vpn-smoke.py in a disposable network namespace"]
    fn isolated_network_lifecycle() -> Result<(), String> {
        use std::os::unix::fs::MetadataExt;
        let ns = std::env::var("HOPTERM_SMOKE_NETNS").expect("Use scripts/vpn-smoke.py");
        assert!(
            ns.strip_prefix("htvpn-test-")
                .is_some_and(|s| { s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit()) })
        );
        let current = fs::metadata("/proc/self/ns/net").unwrap().ino();
        assert_ne!(current, fs::metadata("/proc/1/ns/net").unwrap().ino());
        assert_eq!(
            current,
            fs::metadata(format!("/run/netns/{ns}")).unwrap().ino()
        );

        const ORDINARY: &str = "192.0.2.8";
        const SELECTED: &str = "198.51.100.8";
        const V6: &str = "2001:db8::8";
        let policy = || run("ip", &["-4", "rule", "show"]);
        let baseline = policy()?;
        for address in [ORDINARY, SELECTED, V6] {
            check_ping(address, true);
        }
        for full in [false, true] {
            let mut p = plan(Role::Client);
            if !full {
                p.routes.push("198.51.100.0/24".parse().unwrap());
            }
            // Deliberately omit DNS in this isolated test fixture. The host's
            // systemd-resolved is never contacted from the test namespace.
            prepare(&p)?;
            assert!(protected(&p)?);
            assert!(preflight(&p).is_err());
            check_ping(SELECTED, false);
            check_ping(ORDINARY, !full);
            check_ping(V6, !full);
            activate(&p)?;
            let route = run("ip", &["-4", "route", "get", SELECTED])?;
            assert!(route.contains("dev ht-vpn0"), "{route}");
            for port in ["51820", "51821"] {
                let r = run(
                    "ip",
                    &[
                        "-4", "route", "get", ORDINARY, "ipproto", "udp", "dport", port,
                    ],
                )?;
                assert!(r.contains("dev uplink"), "{r}");
            }
            let ordinary = run("ip", &["-4", "route", "get", ORDINARY])?;
            assert_eq!(ordinary.contains("dev ht-vpn0"), full, "{ordinary}");
            suspend(&p)?;
            assert!(owned_filter(&p)?);
            check_ping(SELECTED, false);
            // Simulate abrupt link destruction. Even with a functioning
            // fallback route, protected destinations must stay blocked.
            run("ip", &["link", "delete", "dev", DEVICE])?;
            let fallback = run("ip", &["-4", "route", "get", SELECTED])?;
            assert!(fallback.contains("dev uplink"), "{fallback}");
            assert!(owned_filter(&p)?);
            check_ping(SELECTED, false);
            check_ping(ORDINARY, !full);
            check_ping(V6, !full);
            stop(&p)?;
            stop(&p)?;
            assert!(!owned_link(&p)? && !owned_filter(&p)?);
            assert_eq!(policy()?, baseline);
            for address in [ORDINARY, SELECTED, V6] {
                check_ping(address, true);
            }
        }

        let gateway = plan(Role::Gateway);
        // IPv4 forwarding is per-network-namespace. This fixture is discarded
        // with the namespace and the helper itself never toggles forwarding.
        fs::write("/proc/sys/net/ipv4/ip_forward", "0").unwrap();
        assert!(prepare(&gateway).is_err());
        assert!(!owned_filter(&gateway)?);
        fs::write("/proc/sys/net/ipv4/ip_forward", "1").unwrap();
        prepare(&gateway)?;
        activate(&gateway)?;
        assert!(protected(&gateway)?);
        stop(&gateway)?;
        assert_eq!(policy()?, baseline);

        run("nft", &["create", "table", "inet", "ht_vpn0"])?;
        assert!(prepare(&gateway).is_err() && stop(&gateway).is_err());
        run("nft", &["list", "table", "inet", "ht_vpn0"])?;
        Ok(())
    }
}
