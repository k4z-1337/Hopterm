use hopterm_resources::{Cpu, Memory, Network, Rates, root_used_percent};

#[test]
fn two_linux_samples_produce_one_footer() {
    let a = Cpu::parse("cpu  101 0 20 500 12 1 0 0 5 0").unwrap();
    let b = Cpu::parse("cpu  131 0 30 660 12 1 0 0 6 0").unwrap();
    assert_eq!(b.busy_percent_since(&a), Some(20.0));

    let meminfo = "MemTotal:       8388608 kB\nMemFree: 512 kB\nMemAvailable: 5242880 kB\n";
    let memory = Memory::parse(meminfo).unwrap();
    assert_eq!((memory.used_kib, memory.total_kib), (3 << 20, 8 << 20));

    let df =
        "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/sda1 100 64 36 64% /\n";
    assert_eq!(root_used_percent(df), Some(64));

    let first = "Inter-|  Receive  |  Transmit
 face |bytes packets errs drop fifo frame compressed multicast|bytes packets errs drop fifo colls carrier compressed
    lo: 20 1 0 0 0 0 0 0 20 1 0 0 0 0 0 0
  eth0: 16 1 0 0 0 0 0 0 32 1 0 0 0 0 0 0";
    let second = "eth0: 2097168 2049 0 0 0 0 0 0 172064 169 0 0 0 0 0 0";
    let start = Network::parse("128.28 32.15", first).unwrap();
    let end = Network::parse("130.28 33.01", second).unwrap();
    let interface = end.select_since(&start, None).unwrap();
    assert_eq!(interface, "eth0");
    assert_eq!(
        end.rates_since(&start, interface),
        Some(Rates {
            rx_bytes_per_second: 1_048_576.0,
            tx_bytes_per_second: 86_016.0,
        })
    );
}
