use super::number;
use std::collections::BTreeMap;

/// An interface's throughput from the remote host's perspective.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rates {
    pub rx_bytes_per_second: f64,
    pub tx_bytes_per_second: f64,
}

#[derive(Debug)]
struct Counters {
    rx: u64,
    tx: u64,
}

/// A snapshot keyed by device. Never add traffic from bridges and their ports.
#[derive(Debug)]
pub struct Network<'a> {
    uptime_centis: u64,
    devices: BTreeMap<&'a str, Counters>,
}

impl<'a> Network<'a> {
    /// Parse Linux `/proc/uptime` and `/proc/net/dev` without copying names.
    pub fn parse(uptime: &str, net_dev: &'a str) -> Option<Self> {
        let (seconds, fraction) = uptime.split_ascii_whitespace().next()?.split_once('.')?;
        if fraction.len() != 2 {
            return None;
        }
        let uptime_centis = number(seconds)?
            .checked_mul(100)?
            .checked_add(number(fraction)?)?;
        let mut devices = BTreeMap::new();
        for line in net_dev.lines() {
            let line = line.trim_start_matches(' ');
            if line.starts_with("Inter-|") || line.starts_with("face |") {
                continue;
            }
            let (name, fields) = line.split_once(':')?;
            if name.is_empty()
                || name.len() > 15
                || !name.bytes().all(|b| b.is_ascii_graphic() && b != b'/')
            {
                return None;
            }
            let mut columns = fields.split_ascii_whitespace();
            // Linux reports eight RX counters followed by eight TX counters.
            let mut counters = [0; 16];
            for value in &mut counters {
                *value = number(columns.next()?)?;
            }
            let bytes = Counters {
                rx: counters[0],
                tx: counters[8],
            };
            if columns.next().is_some() || devices.insert(name, bytes).is_some() {
                return None;
            }
        }
        (!devices.is_empty()).then_some(Self {
            uptime_centis,
            devices,
        })
    }

    /// Iterate interface names in stable order, including loopback.
    pub fn interfaces(&self) -> impl Iterator<Item = &'a str> + '_ {
        self.devices.keys().copied()
    }

    /// Compare two samples for the same interface. Reset after missing devices,
    /// decreasing counters, a reboot or zero elapsed time.
    pub fn rates_since(&self, previous: &Network<'_>, name: &str) -> Option<Rates> {
        let elapsed = self.uptime_centis.checked_sub(previous.uptime_centis)?;
        if elapsed == 0 {
            return None;
        }
        let start = previous.devices.get(name)?;
        let end = self.devices.get(name)?;
        let seconds = elapsed as f64 / 100.0;
        Some(Rates {
            rx_bytes_per_second: end.rx.checked_sub(start.rx)? as f64 / seconds,
            tx_bytes_per_second: end.tx.checked_sub(start.tx)? as f64 / seconds,
        })
    }

    /// Pass `None` to select the busiest non-loopback interface, then pass
    /// the result back on each update. A vanished interface leaves a gap
    /// before choosing a new one over the next interval.
    pub fn select_since(&self, previous: &Network<'_>, selected: Option<&str>) -> Option<&'a str> {
        if let Some(name) = selected {
            return self.devices.get_key_value(name).map(|(&name, _)| name);
        }
        self.interfaces()
            .filter(|&name| name != "lo")
            .filter_map(|name| {
                let rates = self.rates_since(previous, name)?;
                Some((name, rates.rx_bytes_per_second + rates.tx_bytes_per_second))
            })
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(name, _)| name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str, rx: u64, tx: u64) -> String {
        format!("{name}: {rx} 0 0 0 0 0 0 0 {tx} 0 0 0 0 0 0 0\n")
    }

    #[test]
    fn handles_many_interfaces_and_keeps_selection() {
        let mut before = row("lo", 0, 0);
        let mut after = row("lo", 1_000_000, 0);
        for n in 0..24 {
            before += &row(&format!("eth{n}"), 0, 0);
            after += &row(&format!("eth{n}"), n, 0);
        }
        let a = Network::parse("1.00", &before).unwrap();
        let b = Network::parse("1.25", &after).unwrap();
        assert_eq!(b.interfaces().count(), 25);
        assert_eq!(b.select_since(&a, None), Some("eth23"));
        assert_eq!(b.select_since(&a, Some("eth2")), Some("eth2"));
        assert_eq!(b.select_since(&a, Some("removed")), None);
        assert_eq!(b.rates_since(&a, "eth2").unwrap().rx_bytes_per_second, 8.0);
    }

    #[test]
    fn resets_do_not_look_like_zero_traffic() {
        let dev = row("eth0", 10, 10);
        let a = Network::parse("1.00", &dev).unwrap();
        let idle = Network::parse("2.00", &dev).unwrap();
        assert_eq!(
            idle.rates_since(&a, "eth0").unwrap().rx_bytes_per_second,
            0.0
        );
        for (time, line) in [
            ("0.90", row("eth0", 11, 11)),
            ("1.00", row("eth0", 11, 11)),
            ("2.00", row("eth0", 9, 11)),
            ("2.00", row("eth0", 11, 9)),
            ("2.00", row("eth1", 11, 11)),
        ] {
            let b = Network::parse(time, &line).unwrap();
            assert_eq!(b.rates_since(&a, "eth0"), None);
            assert_eq!(b.select_since(&a, None), None);
        }
    }

    #[test]
    fn rejects_invalid_times_labels_and_rows() {
        let dev = row("eth0", 0, 0);
        for time in ["0", "NaN", "-1.00", "9.1e5", "18446744073709551615.00"] {
            assert!(Network::parse(time, &dev).is_none());
        }
        for name in ["", "eth\x1b[31m", "bad name", "a/b"] {
            assert!(Network::parse("0.00", &row(name, 0, 0)).is_none());
        }
        assert!(Network::parse("0.00", "eth0: 1 2").is_none());
        assert!(Network::parse("0.00", &dev.repeat(2)).is_none());
    }
}
