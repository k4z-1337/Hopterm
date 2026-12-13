//! Linux resource calculations for the focused SSH session.
//!
//! Pass complete, bounded text records from a single connection. A missing
//! reading is a gap, never a zero. Discard previous samples on reconnect,
//! after a pause, or when the monitored interface changes.

mod network;
mod storage;
pub use storage::{FileHandles, Mount, mounts};

pub use network::{Network, Rates};

fn number(value: &str) -> Option<u64> {
    if !value.as_bytes().first()?.is_ascii_digit() {
        return None;
    }
    value.parse().ok()
}

/// The first eight aggregate CPU counters from Linux.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cpu([u64; 8]);

impl Cpu {
    /// Read the first line of `/proc/stat`. Guest time is already in user/nice.
    pub fn parse(stat: &str) -> Option<Self> {
        let mut fields = stat.lines().next()?.split_ascii_whitespace();
        if fields.next()? != "cpu" {
            return None;
        }
        let mut counters = [0; 8];
        for counter in &mut counters {
            *counter = number(fields.next()?)?;
        }
        Some(Self(counters))
    }

    /// Return the busy percentage, or no reading for a reset or empty interval.
    pub fn busy_percent_since(&self, previous: &Self) -> Option<f64> {
        // Widen before summing so even eight maximal counters fit.
        let mut delta = [0_u128; 8];
        for (i, ticks) in delta.iter_mut().enumerate() {
            *ticks = self.0[i].checked_sub(previous.0[i])?.into();
        }
        let total: u128 = delta.iter().sum();
        let [user, nice, system, _, _, irq, softirq, _] = delta;
        let busy = user + nice + system + irq + softirq;
        (total != 0).then(|| busy as f64 / total as f64 * 100.0)
    }
}

/// Estimated memory usage in the KiB units reported by Linux.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Memory {
    pub total_kib: u64,
    pub used_kib: u64,
}

impl Memory {
    /// Read `/proc/meminfo`. Use only `MemAvailable` to estimate available RAM.
    pub fn parse(meminfo: &str) -> Option<Self> {
        let mut total = None;
        let mut available = None;
        for line in meminfo.lines() {
            let mut fields = line.split_ascii_whitespace();
            let destination = match fields.next() {
                Some("MemTotal:") => &mut total,
                Some("MemAvailable:") => &mut available,
                _ => continue,
            };
            if destination.is_some() {
                return None;
            }
            *destination = Some(number(fields.next()?)?);
            if fields.next()? != "kB" || fields.next().is_some() {
                return None;
            }
        }
        let total_kib = total.filter(|&n| n > 0)?;
        Some(Self {
            total_kib,
            used_kib: total_kib.checked_sub(available?)?,
        })
    }
}

/// Read the capacity reported by `LC_ALL=C df -Pk /`, including values over
/// 100% when reserved blocks are in use. The device name may contain spaces.
pub fn root_used_percent(df: &str) -> Option<u64> {
    let mut fields = df.lines().last()?.split_ascii_whitespace().rev();
    if fields.next()? != "/" {
        return None;
    }
    let percent = number(fields.next()?.strip_suffix('%')?)?;
    // Available blocks may be negative. Used blocks and size cannot be.
    let available = fields.next()?;
    number(available.strip_prefix('-').unwrap_or(available))?;
    number(fields.next()?)?;
    number(fields.next()?)?;
    fields.next()?;
    Some(percent)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_guest_and_includes_irq_even_at_large_counter_values() {
        let start = Cpu::parse("cpu 0 0 0 0 0 0 0 0").unwrap();
        let now = Cpu::parse("cpu 10 10 10 120 20 5 5 20 10 10\ncpu0 0").unwrap();
        assert_eq!(now.busy_percent_since(&start), Some(20.0));
        assert_eq!(Cpu([u64::MAX; 8]).busy_percent_since(&start), Some(62.5));
    }

    #[test]
    fn declining_iowait_invalidates_an_otherwise_busy_interval() {
        let start = Cpu([1; 8]);
        let now = Cpu([10, 10, 10, 10, 0, 10, 10, 10]);
        assert_eq!(now.busy_percent_since(&start), None);
        assert_eq!(now.busy_percent_since(&now), None);
    }

    #[test]
    fn rejects_partial_or_invalid_counters() {
        for input in ["cpu0 0 0 0 0 0 0 0 0", "cpu 2 3", "cpu 0 0 -1 0 0 0 0 0"] {
            assert_eq!(Cpu::parse(input), None);
        }
    }

    #[test]
    fn availability_must_be_valid_and_unambiguous() {
        for available in [
            "",
            "MemFree: 2 kB",
            "MemAvailable: 9 kB",
            "MemAvailable: 3 MB",
            "MemAvailable: 4 kB\nMemAvailable: 2 kB",
        ] {
            assert_eq!(Memory::parse(&format!("MemTotal: 8 kB\n{available}")), None);
        }
        assert_eq!(Memory::parse("MemTotal: 0 kB\nMemAvailable: 0 kB"), None);
    }

    #[test]
    fn root_usage_preserves_reserved_space_accounting() {
        assert_eq!(root_used_percent("my disk 100 99 -1 102% /\n"), Some(102));
        assert_eq!(root_used_percent("disk 100 50 50 50% /data"), None);
        assert_eq!(root_used_percent("disk 100 50 50 50 /"), None);
    }
}
