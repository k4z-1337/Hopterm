//! Darwin route(8) can report an unsuccessful write with exit code zero.
//! Verify every mutation against an exact prefix, interface and both marker
//! flags. Never replace, flush, or remove a route just because its prefix fits.
use super::{Ipv4Addr, Plan, Result, State, command, run};
use ipnet::Ipv4Net;

const ROUTE: &str = "/sbin/route";
const CHANGED: &str = "The physical route to the VPN server changed. Disconnect and retry";

fn field<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines().find_map(|line| {
        let (name, value) = line.trim().split_once(':')?;
        (name == key).then(|| value.trim())
    })
}

fn flag(text: &str, flag: &str) -> bool {
    field(text, "flags")
        .is_some_and(|flags| flags.trim_matches(['<', '>']).split(',').any(|s| s == flag))
}

pub(super) fn physical(text: &str) -> Result<(String, Option<Ipv4Addr>)> {
    let iface = field(text, "interface").ok_or(CHANGED)?;
    if !super::valid_interface(iface, "en")
        || !flag(text, "UP")
        || flag(text, "BLACKHOLE")
        || flag(text, "REJECT")
    {
        return Err("Connect directly over Wi-Fi or Ethernet before starting the VPN".into());
    }
    let gateway = if flag(text, "GATEWAY") {
        Some(
            field(text, "gateway")
                .ok_or(CHANGED)?
                .parse()
                .map_err(|_| CHANGED)?,
        )
    } else {
        None
    };
    Ok((iface.into(), gateway))
}

pub(super) fn uplink(plan: &Plan) -> Result<(String, Option<Ipv4Addr>)> {
    physical(&run(
        ROUTE,
        &["-n", "get", "-inet", &plan.endpoint.to_string()],
    )?)
}

#[derive(Debug)]
pub(super) struct Route<'a> {
    net: Ipv4Net,
    device: &'a str,
    gateway: Option<Ipv4Addr>,
}

pub(super) fn entries(state: &State) -> Vec<Route<'_>> {
    let mut entries = Vec::new();
    let plan = &state.plan;
    if plan.routes.is_empty() {
        // An on-link peer already has a more-specific physical subnet. For
        // other peers pin a single host before adding the two half defaults.
        if state.gateway.is_some() {
            entries.push(Route {
                net: Ipv4Net::new_assert(plan.endpoint, 32),
                device: &state.uplink,
                gateway: state.gateway,
            });
        }
        for a in [0, 128] {
            entries.push(Route {
                net: Ipv4Net::new_assert(Ipv4Addr::new(a, 0, 0, 0), 1),
                device: &state.device,
                gateway: None,
            });
        }
    } else {
        for &net in &plan.routes {
            entries.push(Route {
                net,
                device: &state.device,
                gateway: None,
            });
        }
    }
    entries
}

impl Route<'_> {
    pub(super) fn args(&self, op: &str) -> Vec<String> {
        let host = self.net.prefix_len() == 32;
        let mut args = ["-n", op, "-inet", if host { "-host" } else { "-net" }]
            .map(String::from)
            .to_vec();
        args.push(if host {
            self.net.addr().to_string()
        } else {
            self.net.to_string()
        });
        if op != "get" {
            if let Some(gateway) = self.gateway {
                args.extend(["-gateway".into(), gateway.to_string()]);
            } else {
                args.extend(["-interface".into(), self.device.to_owned()]);
            }
            args.extend(["-proto1".into(), "-proto2".into()]);
        }
        args
    }

    fn invoke(&self, op: &str) -> Result<String> {
        let args = self.args(op);
        let argv: Vec<_> = args.iter().map(String::as_str).collect();
        let out = command(ROUTE, &argv, None)?;
        let s = String::from_utf8(out.stdout).map_err(|_| "Unexpected routing reply")?;
        if op == "get" && s.trim().is_empty() && !out.stderr.is_empty() {
            let reason = String::from_utf8_lossy(&out.stderr);
            if !reason.contains("not in table") && !reason.contains("No such process") {
                return Err("Cannot check the current VPN routes".into());
            }
        }
        Ok(s)
    }

    fn exact(&self, text: &str) -> bool {
        let address = match field(text, "destination") {
            Some("default") => Some(Ipv4Addr::UNSPECIFIED),
            Some(s) => s.parse().ok(),
            None => None,
        };
        address == Some(self.net.addr())
            && if self.net.prefix_len() == 32 {
                flag(text, "HOST")
            } else {
                field(text, "mask").and_then(|s| s.parse().ok()) == Some(self.net.netmask())
            }
    }

    pub(super) fn owned(&self, text: &str) -> bool {
        self.exact(text)
            && flag(text, "PROTO1")
            && flag(text, "PROTO2")
            && flag(text, "STATIC")
            && !flag(text, "IFSCOPE")
            && field(text, "interface") == Some(self.device)
            && field(text, "gateway")
                .map(str::parse::<Ipv4Addr>)
                .transpose()
                .ok()
                == Some(self.gateway)
    }
}

pub(super) fn check(state: &State) -> Result<()> {
    if uplink(&state.plan)? != (state.uplink.clone(), state.gateway) {
        return Err(CHANGED.into());
    }
    for entry in entries(state) {
        if entry.exact(&entry.invoke("get")?) {
            return Err(format!(
                "A route for {} already exists. Nothing was replaced",
                entry.net
            ));
        }
    }
    Ok(())
}

pub(super) fn install(state: &State) -> Result<()> {
    for entry in entries(state) {
        let reply = entry.invoke("add")?;
        if reply.contains("File exists") || !entry.owned(&entry.invoke("get")?) {
            return Err(format!("Could not install the route for {}", entry.net));
        }
    }
    Ok(())
}

pub(super) fn installed(state: &State) -> Result<bool> {
    for entry in entries(state) {
        if !entry.owned(&entry.invoke("get")?) {
            return Ok(false);
        }
    }
    Ok(uplink(&state.plan)? == (state.uplink.clone(), state.gateway))
}

pub(super) fn remove(state: &State) -> Result<()> {
    let mut failure = None;
    for entry in entries(state).iter().rev() {
        // An interface route normally disappears along with utun. Always
        // continue to the separate endpoint route, including on failure.
        let cleanup = || -> Result<()> {
            if entry.owned(&entry.invoke("get")?) {
                entry.invoke("delete")?;
                if entry.owned(&entry.invoke("get")?) {
                    return Err(format!("Cannot remove the VPN route for {}", entry.net));
                }
            }
            Ok(())
        };
        if let Err(e) = cleanup() {
            failure = Some(e);
        }
    }
    failure.map_or(Ok(()), Err)
}
