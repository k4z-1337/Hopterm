//! One non-interactive SSH channel per visible monitor. Each request yields
//! exactly one delimited snapshot. Input is limited to three fixed tokens.
use crate::{
    Event, Events, Metrics, Outcome,
    connection::{self, Stream, Transport},
};
use hopterm_resources::{Cpu, FileHandles, Memory, Mount, Network, mounts, root_used_percent};
use russh::ChannelMsg;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    sync::oneshot,
    time::{self, timeout},
};

const PROBE: &str = r#"sh -c '
export LC_ALL=C
while read -r request; do
    echo HT1
    head -n 1 /proc/stat
    echo MEM
    grep -E "^(MemTotal|MemAvailable):" /proc/meminfo
    echo UP
    cat /proc/uptime
    echo NET
    cat /proc/net/dev
    echo FILES
    cat /proc/sys/fs/file-nr 2>/dev/null
    echo DISK
    if [ "$request" != tick ]; then
        df -Pk /
        echo MOUNTS
        if command -v timeout >/dev/null 2>&1; then
            if [ "$request" = all-net ]; then
                timeout -k 1 2 df -PkT 2>/dev/null | head -c 24576
            else
                timeout -k 1 2 df -PkT -l 2>/dev/null | head -c 24576
            fi
        fi
        echo
        echo NFS
        grep -E " nfs4? " /proc/mounts 2>/dev/null | cut -d" " -f2,3 | head -c 4096
        echo
    fi
    echo END
done'"#;
const DEADLINE: Duration = Duration::from_secs(6);
const PERIOD: Duration = Duration::from_secs(2);
const OFFLINE: &str = "Live resources unavailable on this host";

pub(crate) struct Sampler {
    transport: Transport,
    events: Events,
    stop: Option<oneshot::Sender<()>>,
    network: bool,
}

impl Sampler {
    pub(crate) fn new(transport: Transport, events: Events) -> Self {
        Self {
            transport,
            events,
            stop: None,
            network: false,
        }
    }

    pub(crate) fn set_network(&mut self, enabled: bool) {
        if self.network != enabled {
            self.network = enabled;
            if self.stop.as_ref().is_some_and(|s| !s.is_closed()) {
                self.set_enabled(false);
                self.set_enabled(true);
            }
        }
    }

    pub(crate) fn set_enabled(&mut self, enabled: bool) {
        if !enabled {
            self.stop.take();
            return;
        }
        if self.stop.as_ref().is_some_and(|s| !s.is_closed()) {
            return;
        }
        let (stop, mut stopped) = oneshot::channel();
        self.stop = Some(stop);
        let transport = self.transport.clone();
        let events = self.events.clone();
        let network = self.network;
        let started = Instant::now();
        tokio::spawn(async move {
            // A quick tab change can cancel this task before its first poll.
            // Once an open is on the wire, receive its reply so a cancelled
            // channel can be closed without ever starting the remote probe.
            if !matches!(stopped.try_recv(), Err(oneshot::error::TryRecvError::Empty)) {
                return;
            }
            let opened = timeout(DEADLINE, transport.channel_open_session()).await;
            let result = if let Ok(Ok(mut channel)) = opened {
                let status = tokio::select! {
                    biased;
                    _=&mut stopped=>Ok(()),
                    result=collect(&mut channel, &events, network, started)=>result,
                };
                let _ = channel.eof().await;
                let _ = channel.close().await;
                status
            } else {
                Err(OFFLINE)
            };
            if result.is_err()
                && stopped
                    .try_recv()
                    .is_err_and(|e| e == oneshot::error::TryRecvError::Empty)
            {
                let _ = events.send(Event::Error(OFFLINE.into()));
            }
        });
    }
}

async fn collect(
    channel: &mut Stream,
    events: &Events,
    network: bool,
    collector_started: Instant,
) -> Outcome<()> {
    channel.exec(true, PROBE).await.map_err(|_| OFFLINE)?;
    timeout(DEADLINE, connection::accepted(channel))
        .await
        .map_err(|_| OFFLINE)??;
    // Fetch a fresh baseline immediately on every resume, before waiting for
    // the next interval. Never compute rates across a hidden or paused period.
    let mut every = time::interval_at(time::Instant::now() + PERIOD, PERIOD);
    every.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
    let mut history = History::default();
    let mut index = 0u8;
    loop {
        let disk = index == 0;
        let started = Instant::now();
        let raw = timeout(DEADLINE, sample(channel, disk, network))
            .await
            .map_err(|_| OFFLINE)??;
        let received = Instant::now();
        let mut reading = history.parse(&raw, disk).ok_or(OFFLINE)?;
        reading.collector_started = Some(collector_started);
        reading.sampled_at = Some(received);
        reading.response_ms = Some(received.duration_since(started).as_millis() as u64);
        events.send(Event::Metrics(reading)).map_err(|_| OFFLINE)?;
        index = (index + 1) % 15;
        every.tick().await;
    }
}

async fn sample(channel: &mut Stream, disk: bool, network: bool) -> Outcome<String> {
    channel
        .data_bytes(if !disk {
            "tick\n"
        } else if network {
            "all-net\n"
        } else {
            "all\n"
        })
        .await
        .map_err(|_| OFFLINE)?;
    let mut output = Vec::new();
    let mut total = 0;
    loop {
        match channel.wait().await {
            Some(ChannelMsg::Data { data }) => {
                total += data.len();
                if total > 65536 {
                    return Err(OFFLINE);
                }
                output.extend_from_slice(&data);
                if output.ends_with(b"\nEND\n") {
                    // Linux mount names are byte strings. A single invalid UTF-8
                    // path should not take CPU and memory monitoring offline.
                    return Ok(String::from_utf8_lossy(&output).into_owned());
                }
            }
            Some(ChannelMsg::ExtendedData { data, .. }) => {
                total += data.len();
                if total > 65536 {
                    return Err(OFFLINE);
                }
            }
            _ => return Err(OFFLINE),
        }
    }
}

#[derive(Default)]
struct History {
    cpu: Option<Cpu>,
    interface: Option<String>,
    up: String,
    net: String,
    disk: Option<u64>,
    disk_total_kib: Option<u64>,
    disk_used_kib: Option<u64>,
    mounts: Arc<[Mount]>,
}
impl History {
    fn parse(&mut self, raw: &str, disk: bool) -> Option<Metrics> {
        let frame = raw.strip_prefix("HT1\n")?.strip_suffix("\nEND\n")?;
        let (stat, rest) = frame.split_once("\nMEM\n")?;
        let (mem, rest) = rest.split_once("\nUP\n")?;
        let (up, rest) = rest.split_once("\nNET\n")?;
        let (net, df) = rest.split_once("\nDISK")?;
        let (net, handles) = net.split_once("\nFILES").unwrap_or((net, ""));
        let (df, extra) = df.split_once("\nMOUNTS\n").unwrap_or((df, ""));
        let (table, nfs) = extra.split_once("\nNFS\n").unwrap_or((extra, ""));
        let now = Cpu::parse(stat);
        let cpu = now
            .zip(self.cpu)
            .and_then(|(n, p)| n.busy_percent_since(&p));
        self.cpu = now;
        let memory = Memory::parse(mem);
        if memory.is_none() && now.is_none() {
            return None;
        }
        if disk {
            self.mounts = mounts(table, nfs).into();
            self.disk = root_used_percent(df);
            // df -Pk reports used and total 1024-byte blocks four and five
            // fields from the end. Read from the right only after validating
            // the entire root record.
            let block = |n: usize| {
                self.disk.and_then(|_| {
                    df.lines()
                        .last()?
                        .split_ascii_whitespace()
                        .rev()
                        .nth(n)?
                        .parse()
                        .ok()
                })
            };
            self.disk_total_kib = block(4);
            self.disk_used_kib = block(3);
        }
        let current = Network::parse(up, net);
        let previous = Network::parse(&self.up, &self.net);
        let devices = current
            .as_ref()
            .map(|network| {
                network
                    .interfaces()
                    .take(128)
                    .map(|name| {
                        (
                            name.to_owned(),
                            previous.as_ref().and_then(|p| network.rates_since(p, name)),
                        )
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let rates = if let (Some(current), Some(previous)) = (current, previous) {
            self.interface = current
                .select_since(&previous, self.interface.as_deref())
                .map(str::to_owned);
            self.interface
                .as_ref()
                .and_then(|name| current.rates_since(&previous, name))
        } else {
            None
        };
        self.up = up.into();
        self.net = net.into();
        Some(Metrics {
            cpu,
            used_kib: memory.map(|v| v.used_kib),
            total_kib: memory.map(|v| v.total_kib),
            disk: self.disk,
            disk_total_kib: self.disk_total_kib,
            disk_used_kib: self.disk_used_kib,
            interface: self.interface.clone(),
            devices: devices.into(),
            handles: FileHandles::parse(handles),
            mounts: self.mounts.clone(),
            rx: rates.map(|r| r.rx_bytes_per_second),
            tx: rates.map(|r| r.tx_bytes_per_second),
            ..Metrics::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn missing_file_stats_and_unreadable_paths_leave_other_counters_intact() {
        let frame = "HT1\ncpu 1 2 3 4 5 6 7 8\nMEM\nMemTotal: 16 kB\nMemAvailable: 4 kB\nUP\n10.00 0.00\nNET\neth0: 100 0 0 0 0 0 0 0 200 0 0 0 0 0 0 0\nFILES\nDISK\nroot 10 5 5 50% /\nMOUNTS\nroot ext4 10 5 5 50% /\nbad xfs 20 5 15 25% /bad\u{fffd}\n\nNFS\n/mnt/logs nfs4\n\nEND\n";
        let mut history = History::default();
        let first = history.parse(frame, true).unwrap();
        assert_eq!(first.handles, None);
        assert_eq!(first.devices.len(), 1);
        assert_eq!(first.mounts.len(), 2);
        let tick = frame
            .split_once("\nDISK")
            .unwrap()
            .0
            .replace("10.00", "12.00");
        let second = history
            .parse(&format!("{tick}\nDISK\nEND\n"), false)
            .unwrap();
        assert!(Arc::ptr_eq(&first.mounts, &second.mounts));
        assert_eq!(second.devices[0].1.unwrap().rx_bytes_per_second, 0.);
    }

    #[test]
    fn rates_use_remote_elapsed_time_and_disk_is_cached() {
        let frame = "HT1\ncpu 1 2 3 4 5 6 7 8\nMEM\nMemTotal: 16 kB\nMemAvailable: 4 kB\nUP\n10.00 0.00\nNET\neth0: 100 0 0 0 0 0 0 0 200 0 0 0 0 0 0 0\nDISK\nroot 10 5 5 50% /\nEND\n";
        let mut history = History::default();
        let first = history.parse(frame, true).unwrap();
        assert_eq!(first.cpu, None);
        assert_eq!(first.used_kib, Some(12));
        let next = frame
            .replace("10.00", "12.00")
            .replace("cpu 1 2 3 4", "cpu 2 2 3 7")
            .replace("100 ", "110 ")
            .replace("root 10 5 5 50% /\n", "");
        let second = history.parse(&next, false).unwrap();
        assert_eq!(second.cpu, Some(25.));
        assert_eq!(second.rx, Some(5.));
        assert_eq!(second.disk, Some(50));
        assert_eq!(second.disk_total_kib, Some(10));
        assert_eq!(second.disk_used_kib, Some(5));
        let named = frame.replace("root 10 5 5", "disk with spaces 83886080 41943040 41943040");
        let named = history.parse(&named, true).unwrap();
        assert_eq!(named.disk_total_kib, Some(83886080));
        assert_eq!(named.disk_used_kib, Some(41943040));
        let invalid = frame.replace("50% /", "50% /home");
        let invalid = history.parse(&invalid, true).unwrap();
        assert_eq!(invalid.disk_total_kib, None);
        assert_eq!(invalid.disk_used_kib, None);
        assert!(history.parse("banner\n", true).is_none());
    }
}
