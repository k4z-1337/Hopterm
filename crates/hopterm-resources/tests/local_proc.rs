//! Linux CI checks the fixture assumptions against its own kernel.
#![cfg(target_os = "linux")]

use hopterm_resources::{Cpu, Memory, Network};
use std::fs;

#[test]
fn reads_local_linux_counters() -> std::io::Result<()> {
    let stat = fs::read_to_string("/proc/stat")?;
    let meminfo = fs::read_to_string("/proc/meminfo")?;
    let uptime = fs::read_to_string("/proc/uptime")?;
    let devices = fs::read_to_string("/proc/net/dev")?;

    assert!(Cpu::parse(&stat).is_some());
    assert!(Memory::parse(&meminfo).is_some());
    let network = Network::parse(&uptime, &devices).expect("Linux interface counters");
    assert!(network.interfaces().any(|name| name == "lo"));
    Ok(())
}
