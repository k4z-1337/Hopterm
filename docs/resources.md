# Live resources

The desktop displays [live charts](../crates/hopterm/src/metrics.rs) from the focused Linux SSH session. New profiles enable monitoring by default. Use **View → Toggle resources** to switch between charts and a compact summary. Collapse keeps collecting samples. Use the pause button to stop collection.

Only the active pane samples resources, even in a split or four-pane view. Background sessions keep their SSH connections and file transfers running. Minimizing the desktop stops collection. Returning to a tab requests a fresh reading immediately. CPU and network rates need a second sample, normally two seconds later. A manual pause stays in effect across tab changes.

```text
prod-02    CPU 18%    RAM 3.2 / 8 GiB    / 64%    eth0  ↓ 1.2 MiB/s  ↑ 84 KiB/s
```

[MobaXterm introduced this strip below SSH sessions](https://blog.mobatek.net/post/mobaxterm-new-release-10.6/). Its [release history](https://mobaxterm.mobatek.net/download-home-edition.html) also documents selectable metrics, multiple interfaces, information export and a global default enabled in 26.0. See the [feature inventory](mobaxterm.md) for the wider comparison.

## Choose readings and save a CSV

Open **View → Resource details** or click a chart or the sliders beside **Pause**. Settings apply immediately to the current SSH tab.

- **Filesystem** starts on the root volume. Choose a listed path to show usage and capacity for that mount. NFS paths can appear with unknown capacity even when network queries are off.
- **Query network volumes, including NFS** asks the server for capacity on all mounted volumes. This is off by default because it can wake or delay a remote filesystem. Changing it starts a fresh monitor channel if collection is active. Paused sessions stay paused.
- **Network interface** lets you pin a specific device, including loopback. The graph redraws from retained counters for that interface. A missing device or volume leaves a gap until it returns or you select another.
- **System file handles** shows the used and maximum file handles visible to the server.
- **Export CSV** writes up to 60 retained samples to a new file. The table includes milliseconds since the first retained reading, CPU %, RAM in KiB, the selected mount and usage, device and byte rates, handle counts and collector response time. Missing values stay blank. Mount and interface names may be sensitive. Existing files are never replaced.

Choices and samples last for this tab only. Closing the details window keeps the choices. Closing the session clears them.

## What runs today

The dependency-free [Rust library](../crates/hopterm-resources/src/lib.rs) parses complete text samples. It computes CPU, RAM, file handles, filesystem usage and per-interface throughput. Run `cargo test --workspace --locked` for deterministic counter fixtures and, on Linux, a live read of local kernel files. The [SSH collector](../crates/hopterm-ssh/src/monitor.rs) passes typed samples directly to the owning desktop tab.

To time parsing and arithmetic, run `cargo run --release --locked -p hopterm-resources --example measure`. The [benchmark](../crates/hopterm-resources/examples/measure.rs) validates a known result, warms up once and reports the median of 15 batch means over 200,000 updates each. It uses a small, fixed sample with two network interfaces. Measure remote collection, network traffic and rendering separately.

## Collection over SSH

1. After opening the interactive shell, the worker requests a separate [session channel](https://docs.rs/russh/latest/russh/client/struct.Handle.html#method.channel_open_session) and sends one [exec request](https://docs.rs/russh/latest/russh/struct.Channel.html#method.exec) without a PTY. This follows [RFC 4254 §6.5](https://www.rfc-editor.org/rfc/rfc4254#section-6.5). Server policy may limit [simultaneous channels](https://man.openbsd.org/sshd_config#MaxSessions).
2. A fixed `sh` program reads three possible tokens on standard input. `tick` collects CPU, memory, uptime, system file handles and network counters. `all` adds root and local filesystem usage plus NFS mount paths. `all-net` includes network volume capacity. Mount names and interface selections never become shell arguments. No installation, elevated privileges, additional login or text injection into the interactive shell is required.
3. Sampling begins immediately and repeats every **two seconds** while enabled. Every fifteenth sample includes disk usage, about every **30 seconds**. The collector keeps one request in flight and skips missed ticks. Each response has a six-second deadline and a 64 KiB limit including diagnostic bytes.
4. The worker reports an unavailable monitor on failed setup, timeout or invalid framing. The shell runs independently. Choose **Pause** on the resource panel to stop the collector. **Resume** starts it again. Disconnecting stops collection. Restarting establishes fresh counter baselines.
5. Each tab retains up to 60 readings in memory. The graphs show at most the last 60 seconds, scaled to the available history during startup. Long gaps break the trace. A nested `ssh` command in the terminal leaves measurements tied to the original server. The first CPU and throughput rates require two usable readings. Backups exclude sample history.

The millisecond value in the status bar measures one monitor request through receipt of the complete response, including collection time on the server. A disk query can add to that time. Fractions below a millisecond display as `<1 ms`.

## What the numbers mean

| Readout | Linux source and rule |
| --- | --- |
| CPU | From the aggregate [`/proc/stat` CPU line](https://docs.kernel.org/filesystems/proc.html), divide the change in user + nice + system + IRQ + softIRQ by the change in the sum of the first eight counters. Multiply by 100. Idle, I/O wait and steal stay outside the numerator. Skip guest columns. Reset on any counter decrease, including I/O wait, or a zero denominator. |
| RAM | Use [`MemTotal − MemAvailable`](https://docs.kernel.org/filesystems/proc.html) over `MemTotal`. Label this as an estimate. Missing or invalid availability makes used memory unknown. |
| Root volume | Read the capacity percentage and total size in 1,024-byte blocks from [`LC_ALL=C df -Pk /`](https://man7.org/linux/man-pages/man1/df.1p.html). Space reserved for privileged users can affect the percentage. The meter fills at 100%, while the numeric readout can exceed it. |
| Other volumes | With compatible `timeout` and `df` utilities, `df -PkT -l` lists local filesystems. Enabling network volume queries removes `-l`. The server attempts to stop this query after two seconds. The table is capped at 24 KiB. A separate 4 KiB list of NFS paths and types comes from `/proc/mounts`. Incomplete, ambiguous or unreadable labels are skipped. Root usage stays available on hosts without the extra utilities. |
| System file handles | Read [`/proc/sys/fs/file-nr`](https://docs.kernel.org/admin-guide/sysctl/fs.html#file-max-file-nr). Subtract the unused count from allocated handles and show the system maximum. Multiple process file descriptors can reference one handle. |
| Network | Divide changes in receive and transmit bytes from [`/proc/net/dev`](https://docs.kernel.org/networking/statistics.html) by elapsed server [uptime](https://man7.org/linux/man-pages/man5/proc_uptime.5.html) in seconds. Arrows follow the server’s perspective. Initially select the busiest non-loopback interface over the first valid interval, then keep that selection stable. Avoid summing bridges and their members. Reset on interface changes, reboot, negative deltas or invalid elapsed time. |

Each picker lists up to 128 entries from a bounded sample. These readings reflect the system visible to the SSH account. A container’s [cgroup limits](https://www.kernel.org/doc/html/latest/admin-guide/cgroup-v2.html) require separate accounting. Restricted accounts and non-Linux targets may provide no data. Later providers can add macOS, BSD and Windows SSH targets and explicitly labeled local metrics via [`sysinfo`](https://docs.rs/sysinfo/latest/sysinfo/). Never substitute desktop readings for a remote host.

## Release checks

These are acceptance targets. If expensive work builds up during UI stalls, compare the current event queue with a [Tokio watch channel](https://docs.rs/tokio/latest/tokio/sync/watch/) for coalescing the latest measurement.

- Replay fixtures on all three desktop platforms. A 40-tick busy delta across 200 total ticks must yield 20%. Receiving 2 MiB over 2 seconds must show 1 MiB/s. Test reboots, counter resets, absent fields, fragmented responses, malformed labels and more than 16 interfaces.
- Exercise Debian and Alpine SSH targets, restricted shells, a slow filesystem, a single-session server and concurrent SFTP. Confirm that command history and terminal output stay clean and no collector remains after a normal disconnect.
- Measure a 10-minute run with monitoring on and off. Target under 1 KiB/s of average collector payload on a two-interface host, zero new requests while hidden and under 5 ms added p95 input-to-paint latency on a fixed test setup. Publish the measurements before claiming performance.
