//! Time one new in-memory sample against a cached baseline.
//! This excludes the collector, transport, UI and rendering.
use hopterm_resources::{Cpu, Memory, Network, Rates, root_used_percent};
use std::hint::black_box;
use std::time::Instant;

const BATCHES: usize = 15;
const SAMPLES: usize = 200_000;
const CPU: &str = "cpu  142184 35 21790 971325 229 0 1019 0 62 0\n";
const MEMORY: &str = "MemTotal: 8388608 kB\nMemFree: 409600 kB\nMemAvailable: 5242880 kB\n";
const DISK: &str = "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/sda1 1000000 640000 360000 64% /\n";
const UPTIME: &str = "5678.50 4236.14\n";
const DEVICES: &str = "    lo: 910012 1600 0 0 0 0 0 0 910012 1600 0 0 0 0 0 0
  eth0: 12097152 7102 0 0 0 0 0 0 3172032 3151 0 0 0 0 0 0\n";

fn sample(cpu: &Cpu, network: &Network<'_>) -> (f64, Memory, u64, Rates) {
    let now = Cpu::parse(black_box(CPU)).unwrap();
    let busy = now.busy_percent_since(cpu).unwrap();
    let memory = Memory::parse(black_box(MEMORY)).unwrap();
    let disk = root_used_percent(black_box(DISK)).unwrap();
    let devices = Network::parse(black_box(UPTIME), black_box(DEVICES)).unwrap();
    let active = devices
        .select_since(network, black_box(Some("eth0")))
        .unwrap();
    let rates = devices.rates_since(network, active).unwrap();
    (busy, memory, disk, rates)
}

fn main() {
    let cpu = Cpu::parse("cpu 142154 35 21780 971165 229 0 1019 0 62 0").unwrap();
    let network = Network::parse(
        "5676.50 4235.32",
        "lo: 900012 1580 0 0 0 0 0 0 900012 1580 0 0 0 0 0 0
         eth0: 10000000 5054 0 0 0 0 0 0 3000000 2983 0 0 0 0 0 0",
    )
    .unwrap();
    let (busy, memory, disk, rates) = sample(&cpu, &network);
    assert_eq!((busy, memory.used_kib, disk), (20.0, 3 << 20, 64));
    assert_eq!(
        (rates.rx_bytes_per_second, rates.tx_bytes_per_second),
        (1_048_576.0, 86_016.0)
    );

    let run_batch = || {
        let start = Instant::now();
        for _ in 0..SAMPLES {
            black_box(sample(black_box(&cpu), black_box(&network)));
        }
        start.elapsed().as_secs_f64() * 1e9 / SAMPLES as f64
    };
    run_batch(); // Warm up once.
    let mut times = [0.0; BATCHES];
    for time in &mut times {
        *time = run_batch();
    }
    let bytes = CPU.len() + MEMORY.len() + DISK.len() + UPTIME.len() + DEVICES.len();
    println!("{bytes} bytes per sample, {BATCHES} batches of {SAMPLES} samples");
    println!("Batch means in ns/sample {times:.1?}");
    times.sort_unstable_by(f64::total_cmp);
    println!(
        "Median {:.1} ns/sample, range {:.1} to {:.1}",
        times[BATCHES / 2],
        times[0],
        times[BATCHES - 1]
    );
}
