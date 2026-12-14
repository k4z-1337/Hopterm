use super::{Ipv4Addr, LOCAL, Path, Plan, Result, State, command, program, run};
use std::{fs, os::unix::fs::OpenOptionsExt, process::Stdio};

const PF: &str = "/sbin/pfctl";
const ANCHOR: &str = "com.apple/000.hopterm";
const RECEIPT: &str = "pf-reference";
const UNSAFE: &str = "HopTerm needs the standard macOS PF policy without stateful inbound filters or skipped external interfaces";
const FOREIGN: &str = "The HopTerm PF anchor is already in use or has changed";

pub(super) fn rules(state: &State) -> String {
    let dev = &state.device;
    let mut lines = Vec::new();
    if state.plan.routes.is_empty() {
        let peer = state.plan.endpoint;
        let uplink = &state.uplink;
        let hopterm_vpn::Ports { wg, rp } = state.plan.ports();
        // Direct traffic to the peer is limited to the two root-owned UDP
        // transports. A stale endpoint route must not loop back into utun.
        lines.push(format!("pass out quick on {uplink} inet proto udp from any to {peer} port {wg}:{rp} user 0 no state"));
        lines.push(format!("block drop out quick inet from any to {peer}"));
    }
    // Never create floating states that could follow a flow onto a different
    // interface. A recycled utun name alone is insufficient to pass traffic.
    lines.push(format!(
        "pass out quick on {dev} inet from {LOCAL} to any no state"
    ));
    if state.plan.routes.is_empty() {
        lines.push("block drop out quick on ! lo0 all".into());
    } else {
        lines.push("block drop out quick inet from any to 10.203.74.0/30".into());
        for net in &state.plan.routes {
            lines.push(format!("block drop out quick inet from any to {net}"));
        }
    }
    lines
        .iter()
        .map(|line| format!("{line} label \"ht-{}\"\n", state.tag))
        .collect()
}

pub(super) fn conflicts(plan: &Plan, states: &str) -> bool {
    // PF state lookups precede anchor evaluation. Never kill other apps'
    // connections. Refuse to arm if they might bypass the requested policy.
    states.lines().any(|line| {
        if plan.routes.is_empty() {
            return !line.trim().is_empty();
        }
        line.split(|c: char| !c.is_ascii_digit() && c != '.')
            .filter_map(|word| word.parse::<Ipv4Addr>().ok())
            .any(|ip| {
                matches!(ip.octets(), [10, 203, 74, 0..=3])
                    || plan.routes.iter().any(|net| net.contains(&ip))
            })
    })
}

fn check_states(plan: &Plan) -> Result<()> {
    if conflicts(plan, &run(PF, &["-s", "states"])?) {
        return Err("Existing PF connections overlap the VPN. Close them and try again".into());
    }
    Ok(())
}

pub(super) fn standard_root(root: &str, children: &str, interfaces: &str) -> bool {
    let mut filters = root
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("scrub-anchor "));
    let wildcard = matches!(
        filters.next(),
        Some("anchor \"com.apple/*\" all" | "anchor \"com.apple/*\"")
    );
    wildcard
        && filters.next().is_none()
        && !children
            .lines()
            .map(str::trim)
            .any(|name| name.starts_with("com.apple/") && name < ANCHOR)
        && !interfaces
            .lines()
            .any(|line| line.contains("skip") && line.split_whitespace().next() != Some("lo0"))
}

// Even a later inbound pass can create a floating state whose replies
// bypass the outbound filter. Reject those policies instead of flushing
// other applications' states or overriding their inbound restrictions.
pub(super) fn inbound_states(rules: &str) -> bool {
    rules.lines().any(|line| {
        let mut words = line.split_ascii_whitespace();
        words.next() == Some("pass") && words.next() != Some("out") && !line.contains(" no state")
    })
}

fn anchor_present() -> Result<bool> {
    let root = run(PF, &["-s", "rules"])?;
    let children = run(PF, &["-v", "-s", "Anchors"])?;
    let interfaces = run(PF, &["-v", "-s", "Interfaces"])?;
    if !standard_root(&root, &children, &interfaces)
        || inbound_states(&run(PF, &["-a", "*", "-s", "rules"])?)
    {
        return Err(UNSAFE.into());
    }
    filter_present(&children)
}

// Darwin can retain the anchor name after a rules-only flush. An empty
// filter slot is reusable. Do not touch nested anchors, NAT or foreign rules.
fn filter_present(children: &str) -> Result<bool> {
    if children.lines().any(|l| {
        l.trim()
            .strip_prefix(ANCHOR)
            .is_some_and(|s| s.starts_with('/'))
    }) {
        return Err(FOREIGN.into());
    }
    if !children.lines().any(|l| l.trim() == ANCHOR) {
        return Ok(false);
    }
    Ok(!run(PF, &["-a", ANCHOR, "-s", "rules"])?.trim().is_empty())
}

pub(super) fn preflight(plan: &Plan) -> Result<()> {
    if anchor_present()? {
        return Err(FOREIGN.into());
    }
    check_states(plan)
}

pub(super) fn parse_token(output: &str) -> Option<u64> {
    output.lines().find_map(|line| {
        line.trim()
            .strip_prefix("Token :")
            .or_else(|| line.trim().strip_prefix("Token:"))?
            .trim()
            .parse::<u64>()
            .ok()
            .filter(|n| *n != 0)
    })
}

pub(super) fn dry_run(state: &State) -> Result<()> {
    command(
        PF,
        &["-n", "-a", ANCHOR, "-o", "none", "-R", "-f", "-"],
        Some(&rules(state)),
    )?;
    Ok(())
}

fn reference(dir: &Path) -> Result<Option<u64>> {
    match fs::read_to_string(dir.join(RECEIPT)) {
        Ok(text) => Ok(parse_token(&text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

fn enable(dir: &Path) -> Result<u64> {
    // Have pfctl itself write the token inside the private session. Disconnect
    // can recover it even if the worker dies before the next journal commit.
    let file = fs::File::options()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(dir.join(RECEIPT))
        .map_err(|e| e.to_string())?;
    let status = program(PF)
        .arg("-E")
        .stdin(Stdio::null())
        .stdout(file.try_clone().map_err(|e| e.to_string())?)
        .stderr(file)
        .status()
        .map_err(|e| e.to_string())?;
    if !status.success() {
        return Err("Cannot enable PF protection".into());
    }
    reference(dir)?.ok_or_else(|| {
        "PF did not return an enable reference. Inspect PF references before retrying".into()
    })
}

pub(super) fn arm(state: &mut State, dir: &Path) -> Result<()> {
    dry_run(state)?;
    if anchor_present()? {
        return Err(FOREIGN.into());
    }
    command(
        PF,
        &["-a", ANCHOR, "-o", "none", "-R", "-f", "-"],
        Some(&rules(state)),
    )?;
    // Take and later release just our reference. Never disable PF globally.
    state.token = Some(enable(dir)?);
    state.save(dir)?;
    if !armed(state)? {
        return Err("PF protection could not be verified".into());
    }
    check_states(&state.plan)
}

fn owned(state: &State) -> Result<bool> {
    let current = run(PF, &["-a", ANCHOR, "-s", "rules"])?;
    let tag = format!("label \"ht-{}\"", state.tag);
    let mut count = 0;
    for line in current.lines().filter(|line| !line.trim().is_empty()) {
        if !line.contains(&tag) {
            return Err(FOREIGN.into());
        }
        count += 1;
    }
    Ok(count == rules(state).lines().count())
}

pub(super) fn armed(state: &State) -> Result<bool> {
    Ok(state.token.is_some()
        && anchor_present()?
        && owned(state)?
        && run(PF, &["-s", "info"])?.contains("Status: Enabled"))
}

pub(super) fn disarm(state: &State, dir: &Path) -> Result<()> {
    // Cleanup must also work if another service has unloaded PF or replaced
    // the parent ruleset since we connected.
    if filter_present(&run(PF, &["-v", "-s", "Anchors"])?)? {
        if !owned(state)? {
            return Err(FOREIGN.into());
        }
        run(PF, &["-a", ANCHOR, "-F", "rules"])?;
        if filter_present(&run(PF, &["-v", "-s", "Anchors"])?)? {
            return Err("Could not remove the HopTerm PF rules".into());
        }
    }
    if let Some(token) = state.token.or(reference(dir)?) {
        let token = token.to_string();
        if let Err(error) = run(PF, &["-X", &token]) {
            let references = run(PF, &["-s", "References"])?;
            if references
                .split(|c: char| !c.is_ascii_digit())
                .any(|s| s == token)
            {
                return Err(error);
            }
        }
    }
    match fs::remove_file(dir.join(RECEIPT)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}
