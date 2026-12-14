//! Persist a recovery record before touching WFP or routes. Neither failure
//! nor losing the window is consent to remove network protection.
use super::*;
use hopterm_wireguard::Adapter;
use ipnet::Ipv4Net;
use std::{
    net::{Ipv4Addr, SocketAddrV4},
    time::SystemTime,
};
const ACTIVE: &str = "session";
const STATE: &str = "record";
const WAIT: &str = "Waiting for handshake";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    id: Uuid,
    plan: Plan,
    uplink: network::Uplink,
    luid: u64,
}
fn file(name: &str) -> PathBuf {
    private(ACTIVE).join(name)
}
pub(super) fn exists() -> Result<bool> {
    private(ACTIVE).try_exists().map_err(|_| INSTALL.into())
}
impl Record {
    fn save(&self) -> Result<()> {
        let tmp = tempfile::tempdir_in(PRIVATE).map_err(|_| INSTALL)?;
        let bytes = serde_json::to_vec(self).map_err(|_| INSTALL)?;
        write_once(&tmp.path().join(STATE), &bytes)?;
        fs::rename(tmp.path(), private(ACTIVE)).map_err(|_| INSTALL.into())
    }
    fn load() -> Result<Self> {
        regular(&private(ACTIVE), true)?;
        let bytes = fs::read(file(STATE)).map_err(|_| INSTALL)?;
        let record: Self = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
        record.plan.validate()?;
        if record.plan.role != Role::Client || record.id.is_nil() || record.luid == 0 {
            return Err(INVALID.into());
        }
        Ok(record)
    }
    fn ports(&self) -> (u16, u16) {
        let ports = self.plan.ports();
        (ports.wg, ports.rp)
    }
    fn protected(&self) -> Result<bool> {
        let (endpoint, routes) = (self.plan.endpoint, &self.plan.routes);
        hopterm_wfp::armed(self.id, self.luid, endpoint, self.ports(), routes)
    }
    fn arm(&self) -> Result<()> {
        let (endpoint, routes) = (self.plan.endpoint, &self.plan.routes);
        hopterm_wfp::arm(self.id, self.luid, endpoint, self.ports(), routes)?;
        if !self.protected()? {
            return Err(RETRY.into());
        }
        Ok(())
    }
}

fn allowed(plan: &Plan) -> Vec<Ipv4Net> {
    if plan.routes.is_empty() {
        vec![Ipv4Net::new_assert(Ipv4Addr::UNSPECIFIED, 0)]
    } else {
        let mut networks = plan.routes.clone();
        networks.push(Ipv4Net::new_assert(Ipv4Addr::new(10, 203, 74, 0), 30));
        networks
    }
}

fn handshake(t: Option<SystemTime>, confirmed: bool) -> &'static str {
    match (confirmed, t) {
        (false, _) | (_, None) => WAIT,
        (true, Some(time)) if time.elapsed().is_ok_and(|d| d.as_secs() <= 180) => "Connected",
        _ => "WireGuard handshake is stale",
    }
}

pub(super) fn start(pair: Setup, action: &Action<'_>, control: File) -> Result<()> {
    let _worker = exclusive("worker.lock")?;
    if exists()? {
        return Err("Disconnect the existing Windows VPN first".into());
    }
    let local = keys::load(&private("keys"))?;
    if local.identity != pair.own {
        return Err(INVALID.into());
    }
    let peer = keys::decode(pair.peer.wg.as_bytes())?;
    let uplink = network::preflight(&pair.plan).map_err(|e| format!("{CONFLICT} {e}"))?;
    let id = Uuid::new_v4();
    let dev = Adapter::create(&format!("HopTerm-{}", &id.simple().to_string()[..12]))?;
    let r = Record {
        id,
        plan: pair.plan,
        uplink,
        luid: dev.luid(),
    };
    let mut psk = keys::random()?;
    // The driver never has a usable unprotected peer, even while waiting
    // for the very first Rosenpass handshake.
    dev.configure(
        &local.private,
        &peer,
        &psk,
        SocketAddrV4::new(r.plan.endpoint, r.plan.ports().wg),
        &allowed(&r.plan),
    )?;
    r.save()?;
    r.arm()?;
    dev.up()?;
    network::activate(&r.plan, &r.uplink, r.luid)?;
    let ep = format!("{}:{}", r.plan.endpoint, r.plan.ports().rp);
    let mut rp =
        keys::Exchange::start(&private(ACTIVE), &local, &pair.peer, "0.0.0.0:0", Some(&ep))?;
    drop(local);
    let mut pending = Some(control);
    let mut received = false;
    let mut last = None;
    loop {
        if file("stop").try_exists().map_err(|_| INSTALL)? {
            break;
        }
        if let Some(fresh) = rp.poll()? {
            dev.rekey(&peer, &fresh)?;
            psk = fresh;
            received = true;
        }
        if last.is_none_or(|t: Instant| t.elapsed() >= Duration::from_secs(2)) {
            if !r.protected()? {
                return Err(RETRY.into());
            }
            let data = dev.status(&peer, &psk)?;
            replace(
                &file("status"),
                handshake(data.last_handshake, received).as_bytes(),
            )?;
            last = Some(Instant::now());
        }
        if let Some(lock) = pending.take() {
            action.answer(b"started".to_vec())?;
            drop(lock);
        }
        thread::sleep(Duration::from_millis(200));
    }
    drop(rp);
    dev.down()?;
    Ok(())
}

pub(super) fn status() -> Result<String> {
    if !exists()? {
        return Ok(STOPPED.into());
    }
    let record = Record::load()?;
    let healthy = || -> Result<bool> {
        if exclusive("worker.lock").is_ok() || !record.protected()? {
            return Ok(false);
        }
        network::healthy(&record.plan, &record.uplink, record.luid)
    };
    if !healthy().unwrap_or(false) {
        return Ok(RETRY.into());
    }
    let pulse = file("status");
    if !fs::metadata(&pulse)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|t| t.as_secs() <= 10)
    {
        return Ok(RETRY.into());
    }
    let state = fs::read_to_string(pulse).map_err(|_| RETRY)?;
    match state.as_str() {
        "Connected" | WAIT | "WireGuard handshake is stale" => Ok(state),
        _ => Ok(RETRY.into()),
    }
}

pub(super) fn stop() -> Result<()> {
    if !exists()? {
        return Ok(());
    }
    let r = Record::load()?;
    if !file("stop").try_exists().map_err(|_| INSTALL)? {
        write_once(&file("stop"), b"stop")?;
    }
    let start = Instant::now();
    let _worker = loop {
        match exclusive("worker.lock") {
            Ok(lock) => break lock,
            Err(_) if start.elapsed() < Duration::from_secs(15) => {
                thread::sleep(Duration::from_millis(100))
            }
            Err(_) => return Err("VPN worker is still running. Protection is retained.".into()),
        }
    };
    // Cleanup can be retried after partial setup or after a reboot.
    network::stop(&r.plan, &r.uplink, r.luid)?;
    hopterm_wfp::disarm(r.id)?;
    let retired = tempfile::tempdir_in(PRIVATE).map_err(|_| INSTALL)?;
    fs::rename(private(ACTIVE), retired.path().join("closed")).map_err(|_| INSTALL)?;
    retired.close().map_err(|_| INSTALL.into())
}

#[test]
fn route_selection_and_authentication() {
    let p = Plan::client("192.0.2.5", Some("10.123.0.0/16"), "").unwrap();
    assert_eq!(allowed(&p).len(), 2);
    let p = Plan::client("192.0.2.5", None, "192.0.2.6").unwrap();
    assert_eq!(allowed(&p)[0].prefix_len(), 0);
    assert_eq!(handshake(Some(SystemTime::now()), false), WAIT);
    assert_eq!(handshake(None, true), WAIT);
    assert_eq!(handshake(Some(SystemTime::now()), true), "Connected");
    assert_ne!(handshake(Some(SystemTime::UNIX_EPOCH), true), "Connected");
}

#[test]
#[ignore = "two disposable WireGuardNT adapters and one documentation-only route on hosted Windows"]
fn hosted_protected_pair() -> Result<()> {
    if std::env::var("GITHUB_ACTIONS").as_deref() != Ok("true")
        || std::env::var("RUNNER_ENVIRONMENT").as_deref() != Ok("github-hosted")
        || std::env::var("HOPTERM_TEST_WINDOWS_VPN").as_deref() != Ok("1")
    {
        return Err("Requires disposable Windows runner".into());
    }
    let a = tempfile::tempdir_in(PRIVATE).map_err(|_| INSTALL)?;
    let b = tempfile::tempdir_in(PRIVATE).map_err(|_| INSTALL)?;
    let own = keys::disposable(a.path())?;
    let peer = keys::disposable(b.path())?;
    let pa = keys::decode(own.identity.wg.as_bytes())?;
    let pb = keys::decode(peer.identity.wg.as_bytes())?;
    let plan = Plan::client("192.0.2.221", Some("198.51.100.16/28"), "")?;
    let uplink = network::preflight(&plan)?;
    let client = Adapter::create("HopTerm-00000000003a")?;
    let server = Adapter::create("HopTerm-00000000003b")?;
    let r = Record {
        id: Uuid::new_v4(),
        plan,
        uplink,
        luid: client.luid(),
    };
    if exists()? {
        return Err("Unexpected active session".into());
    }
    r.save()?;
    let worker = exclusive("worker.lock")?;
    r.arm()?;
    let result = (|| -> Result<()> {
        let key_a = keys::random()?;
        let key_b = keys::random()?;
        let local = |port| SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
        server.configure(&peer.private, &pa, &key_b, local(59995), &allowed(&r.plan))?;
        server.up()?;
        let port = server.status(&pa, &key_b)?.port;
        if port == 0 {
            return Err("No port for loopback WireGuard peer".into());
        }
        client.configure(&own.private, &pb, &key_a, local(port), &allowed(&r.plan))?;
        client.up()?;
        let other = client.status(&pb, &key_a)?.port;
        server.configure(&peer.private, &pa, &key_b, local(other), &allowed(&r.plan))?;
        network::activate(&r.plan, &r.uplink, r.luid)?;
        if client.status(&pb, &key_a)?.last_handshake.is_some() {
            return Err("Handshake before key exchange".into());
        }
        let udp = std::net::UdpSocket::bind(local(0)).unwrap();
        let listen = udp.local_addr().unwrap().to_string();
        drop(udp);
        let mut x = keys::Exchange::start(b.path(), &peer, &own.identity, &listen, None)?;
        let mut y =
            keys::Exchange::start(a.path(), &own, &peer.identity, "127.0.0.1:0", Some(&listen))?;
        let (mut sk, mut ck) = (None, None);
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(55) {
            if let Some(k) = x.poll()? {
                server.rekey(&pa, &k)?;
                sk = Some(k);
            }
            if let Some(k) = y.poll()? {
                client.rekey(&pb, &k)?;
                ck = Some(k);
            }
            if let (Some(left), Some(right)) = (&sk, &ck) {
                if left.as_slice() != right.as_slice() {
                    return Err("Mismatched secrets".into());
                }
                let one = client.status(&pb, right)?;
                let two = server.status(&pa, left)?;
                if one.last_handshake.is_some() && two.last_handshake.is_some() {
                    replace(
                        &file("status"),
                        handshake(one.last_handshake, true).as_bytes(),
                    )?;
                    if status()? != "Connected" {
                        return Err("Missing protected status".into());
                    }
                    return Ok(());
                }
            }
            thread::sleep(Duration::from_millis(200));
        }
        Err("Timed out waiting for protected handshake".into())
    })();
    drop((server, client, worker));
    let held = r.protected()?;
    stop()?;
    stop()?;
    result?;
    if !held || r.protected()? || status()? != STOPPED {
        return Err("Unexpected guard state after disconnect".into());
    }
    Ok(())
}
