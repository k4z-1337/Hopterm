//! Parse bounded, locale-independent Linux reports. Mount names are display
//! data only and must never become shell arguments.
use crate::number;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileHandles {
    pub used: u64,
    pub maximum: u64,
}

impl FileHandles {
    /// /proc/sys/fs/file-nr describes system file handles, not per-process limits.
    pub fn parse(record: &str) -> Option<Self> {
        let mut columns = record.split_ascii_whitespace();
        let allocated = number(columns.next()?)?;
        let free = number(columns.next()?)?;
        let maximum = number(columns.next()?)?;
        let used = allocated.checked_sub(free)?;
        (maximum > 0 && columns.next().is_none()).then_some(Self { used, maximum })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mount {
    pub path: String,
    pub kind: String,
    pub capacity_percent: Option<u64>,
    pub total_kib: Option<u64>,
    pub used_kib: Option<u64>,
}

impl Mount {
    pub fn nfs(&self) -> bool {
        matches!(self.kind.as_str(), "nfs" | "nfs4")
    }
}

fn valid_path(path: &str) -> bool {
    path.starts_with('/')
        && path.len() <= 512
        && path.trim_end() == path
        && !path.chars().any(|c| {
            c.is_control()
                || matches!(c,
                    '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
                    | '\u{2066}'..='\u{2069}' | '\u{feff}' | '\u{fffd}'
                )
        })
}

fn row(line: &str) -> Option<Mount> {
    // GNU df -PkT emits source, type, KiB, used, free, percentage, target.
    // Work back from the capacity so a device and mount may contain spaces.
    for (end, _) in line.match_indices('%') {
        let tail = &line[end + 1..];
        let path = tail.trim_start_matches(' ');
        if path.len() == tail.len() || !valid_path(path) {
            continue;
        }
        let mut fields = line[..end].split_ascii_whitespace().rev();
        let percent = number(fields.next()?)?;
        let available = fields.next()?;
        number(available.strip_prefix('-').unwrap_or(available))?;
        let used = number(fields.next()?)?;
        let size = number(fields.next()?).filter(|n| *n > 0)?;
        let kind = fields.next()?;
        fields.next()?;
        if kind.len() > 48
            || !kind
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b))
        {
            return None;
        }
        return Some(Mount {
            path: path.into(),
            kind: kind.into(),
            capacity_percent: Some(percent),
            total_kib: Some(size),
            used_kib: Some(used),
        });
    }
    None
}

/// Parse the disk table plus a metadata-only NFS list from /proc/mounts.
/// Incomplete final rows may have been cut off by the collector's byte cap.
pub fn mounts(df: &str, nfs: &str) -> Vec<Mount> {
    const MAX_MOUNTS: usize = 128;
    let mut rows = BTreeMap::new();
    let mut ambiguous = BTreeSet::new();
    for line in df
        .split_inclusive('\n')
        .filter_map(|line| line.strip_suffix('\n'))
    {
        if let Some(mount) = row(line) {
            if rows.len() == MAX_MOUNTS {
                break;
            }
            if rows.contains_key(&mount.path) {
                ambiguous.insert(mount.path.clone());
            }
            rows.insert(mount.path.clone(), mount);
        }
    }
    for line in nfs
        .split_inclusive('\n')
        .filter_map(|line| line.strip_suffix('\n'))
    {
        if rows.len() == MAX_MOUNTS {
            break;
        }
        let Some((path, kind @ ("nfs" | "nfs4"))) = line.split_once(' ') else {
            continue;
        };
        if path.contains("\\011") || path.contains("\\012") {
            continue;
        }
        let path = path.replace("\\040", " ").replace("\\134", "\\");
        if !valid_path(&path) {
            continue;
        }
        if let Some(mount) = rows.get(&path) {
            if !mount.nfs() {
                ambiguous.insert(path);
            }
        } else {
            rows.insert(
                path.clone(),
                Mount {
                    path,
                    kind: kind.into(),
                    capacity_percent: None,
                    total_kib: None,
                    used_kib: None,
                },
            );
        }
    }
    rows.into_values()
        .filter(|m| !ambiguous.contains(&m.path))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_and_nfs_mounts_preserve_spaces_and_missing_capacity() {
        let df = "Filesystem Type 1024-blocks Used Available Capacity Mounted on\nmy disk ext4 100 99 -1 102% /home/al ex\nhost:/data nfs4 400 100 300 25% /mnt/data\n";
        let nfs = "/mnt/data nfs4\n/mnt/sales\\040team nfs\n";
        let mounts = mounts(df, nfs);
        assert_eq!(mounts.len(), 3);
        assert_eq!(mounts[0].path, "/home/al ex");
        assert_eq!(mounts[0].capacity_percent, Some(102));
        assert!(mounts[1].nfs());
        assert_eq!(mounts[1].total_kib, Some(400));
        assert_eq!(mounts[1].used_kib, Some(100));
        assert_eq!(mounts[2].path, "/mnt/sales team");
        assert_eq!(mounts[2].capacity_percent, None);
    }

    #[test]
    fn rejects_ambiguous_cut_off_or_untrusted_rows() {
        let bad = "x ext4 100 95 5 95% /dup\nx ext4 100 80 20 80% /dup\nx ext4 100 25 75 25% /bad\u{202e}\nx ext4 100 60 40 60% /cut";
        assert!(mounts(bad, "/tmp nfsx\nbad nfs\n/cut nfs").is_empty());
        assert_eq!(
            FileHandles::parse("121 21 400\n"),
            Some(FileHandles {
                used: 100,
                maximum: 400
            })
        );
        for row in ["9 11 400", "0 0 0", "1 1 10 3", "40 bad 100"] {
            assert!(FileHandles::parse(row).is_none());
        }
    }
}
