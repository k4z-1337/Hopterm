//! One non-interactive SSH channel per visible monitor. Each request yields
//! exactly one delimited snapshot. Input is limited to two fixed tokens.
use crate::{
    Event, Events, Metrics, Outcome,
    connection::{self, Stream, Transport},
};
use hopterm_resources::{Cpu, Memory, Network, root_used_percent};
use russh::ChannelMsg;
use std::time::{Duration, Instant};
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
    echo DISK
    if [ "$request" = all ]; then df -Pk /; fi
    echo END
done'"#;
const DEADLINE: Duration = Duration::from_secs(6);
const OFFLINE: &str = "Live resources unavailable on this host";

pub(crate) struct Sampler {
    transport: Transport,
    events: Events,
    stop: Option<oneshot::Sender<()>>,
}

impl Sampler {
    pub(crate) fn new(transport: Transport, events: Events) -> Self {
        Self {
            transport,
            events,
            stop: None,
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
        tokio::spawn(async move {
            let opened = timeout(DEADLINE, transport.channel_open_session()).await;
            let result = if let Ok(Ok(mut channel)) = opened {
                let status = tokio::select! {
                    biased;
                    _=&mut stopped=>Ok(()),
                    result=collect(&mut channel,&events)=>result,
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

async fn collect(channel: &mut Stream, events: &Events) -> Outcome<()> {
    channel.exec(true, PROBE).await.map_err(|_| OFFLINE)?;
    timeout(DEADLINE, connection::accepted(channel))
        .await
        .map_err(|_| OFFLINE)??;
    let mut every = time::interval(Duration::from_secs(2));
    every.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
    let mut history = History::default();
    let mut index = 0u8;
    loop {
        every.tick().await;
        let disk = index == 0;
        let started = Instant::now();
        let raw = timeout(DEADLINE, sample(channel, disk))
            .await
            .map_err(|_| OFFLINE)??;
        let received = Instant::now();
        let mut reading = history.parse(&raw, disk).ok_or(OFFLINE)?;
        reading.sampled_at = Some(received);
        reading.response_ms = Some(received.duration_since(started).as_millis() as u64);
        events.send(Event::Metrics(reading)).map_err(|_| OFFLINE)?;
        index = (index + 1) % 15;
    }
}

async fn sample(channel: &mut Stream, disk: bool) -> Outcome<String> {
    channel
        .data_bytes(if disk { "all\n" } else { "tick\n" })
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
                    return String::from_utf8(output).map_err(|_| OFFLINE);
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
}
impl History {
    fn parse(&mut self, raw: &str, disk: bool) -> Option<Metrics> {
        let frame = raw.strip_prefix("HT1\n")?.strip_suffix("\nEND\n")?;
        let (stat, rest) = frame.split_once("\nMEM\n")?;
        let (mem, rest) = rest.split_once("\nUP\n")?;
        let (up, rest) = rest.split_once("\nNET\n")?;
        let (net, df) = rest.split_once("\nDISK")?;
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
            self.disk = root_used_percent(df);
            // df -Pk reports total 1024-byte blocks five fields from the end.
            // Read from the right only after validating the entire root record.
            self.disk_total_kib = self.disk.and_then(|_| {
                df.lines()
                    .last()?
                    .split_ascii_whitespace()
                    .rev()
                    .nth(4)?
                    .parse()
                    .ok()
            });
        }
        let rates = if let (Some(current), Some(previous)) =
            (Network::parse(up, net), Network::parse(&self.up, &self.net))
        {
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
            interface: self.interface.clone(),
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
        let named = frame.replace("root 10 5 5", "disk with spaces 83886080 41943040 41943040");
        assert_eq!(
            history.parse(&named, true).unwrap().disk_total_kib,
            Some(83886080)
        );
        let invalid = frame.replace("50% /", "50% /home");
        assert_eq!(history.parse(&invalid, true).unwrap().disk_total_kib, None);
        assert!(history.parse("banner\n", true).is_none());
    }
}
