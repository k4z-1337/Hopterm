# Live resources

**First release proposal** · Show the load on the machine behind the focused SSH pane while the user works. Ship the same view on Windows, macOS and Linux, starting with Linux SSH targets.

```text
prod-02    CPU 18%    RAM 3.2 / 8 GiB    / 64%    eth0  ↓ 1.2 MiB/s  ↑ 84 KiB/s
```

[MobaXterm introduced this strip below SSH sessions](https://blog.mobatek.net/post/mobaxterm-new-release-10.6/). Its [release history](https://mobaxterm.mobatek.net/download-home-edition.html) also documents selectable metrics, multiple interfaces, information export and a global default enabled in 26.0. HopTerm should make monitoring visible at first connection and let users decide which hosts run it. See the [feature inventory](mobaxterm.md) for the wider comparison.

## What runs today

The dependency-free [Rust library](../crates/hopterm-resources/src/lib.rs) parses complete text samples. It computes CPU, RAM, root disk usage and per-interface throughput. Run `cargo test --workspace --locked` for deterministic counter fixtures and, on Linux, a live read of local kernel files. The SSH collector and native strip are planned.

To time parsing and arithmetic, run `cargo run --release --locked -p hopterm-resources --example measure`. The [benchmark](../crates/hopterm-resources/examples/measure.rs) validates a known result, warms up once and reports the median of 15 batch means over 200,000 updates each. It uses a small, fixed sample with two network interfaces. Measure remote collection, network traffic and rendering separately.

## Interaction

- **Start.** Offer **Enable live resources** in the SSH footer and profile. Explain that HopTerm runs a read-only command on the server. Allow once or remember for this profile and verified host. A profile [restored from backup](backup.md) needs local approval before automatic collection.
- **Read.** Keep one quiet row with fixed-width digits. At narrow widths retain host, CPU and RAM. Move the remaining values to a keyboard-accessible popover with 60 seconds of trends, exact readings, sample age, interface selection and a stop action. Pair warnings with text and respect reduced motion.
- **Switch.** Follow pane focus immediately. Key samples to the authenticated connection and its generation. A nested `ssh` command inside the terminal leaves the original SSH host in the footer. Always show its name. Switching hosts must never relabel an old reading.
- **Handle gaps.** Use a dash for unavailable values and **Sampling…** while establishing rates. Show **Stale** with the last sample age after three missed intervals. Preserve gaps in plots. Offer **Retry** after errors without interrupting the shell.

## Collection over SSH

1. Open the interactive shell first. On approval, use a second session channel on the same authenticated connection, without a pseudo-terminal. [RFC 4254 §6.5](https://www.rfc-editor.org/rfc/rfc4254#section-6.5) permits one successful shell, exec or subsystem request per channel. In Rust, prototype [`channel_open_session`](https://docs.rs/russh/latest/russh/client/struct.Handle.html#method.channel_open_session) and [`exec`](https://docs.rs/russh/latest/russh/struct.Channel.html#method.exec) once per collector lifetime.
2. Launch a fixed, reviewable `sh` program. It reads a small set of request tokens on standard input and exits on EOF. Each request produces one versioned, delimited response. Send no user-supplied commands, paths or interface names. No agent installation, elevated privileges, extra login, new listening port or input to the interactive shell.
3. A cancellable Rust task requests a sample immediately, then every **2 seconds** while focused. Keep one request in flight and skip missed ticks. Request root capacity at startup and every **30 seconds**. Set a 6-second response deadline. If a disk request stalls, close the collector and retry once with disk omitted. Disable automatic retries for persistent failures. Let shell and SFTP take precedence when [OpenSSH limits session channels](https://man.openbsd.org/sshd_config#MaxSessions).
4. Pause requests as soon as the pane is hidden or loses focus. Release the channel after 15 seconds idle, immediately on stop or disconnect. Restart with fresh counter baselines on resume. Bound each response to 64 KiB, drain diagnostics with a cap and reject malformed numbers and control characters. On oversized or unsolicited output close only the collector.
5. Publish typed samples through [Tokio watch](https://docs.rs/tokio/latest/tokio/sync/watch/). Keep a bounded in-memory history for the popover. Never route collector output to the terminal renderer, logs or backups.

## What the numbers mean

| Readout | Linux source and rule |
| --- | --- |
| CPU | From the aggregate [`/proc/stat` CPU line](https://docs.kernel.org/filesystems/proc.html), divide the change in user + nice + system + IRQ + softIRQ by the change in the sum of the first eight counters. Multiply by 100. Idle, I/O wait and steal stay outside the numerator. Skip guest columns. Reset on any counter decrease, including I/O wait, or a zero denominator. |
| RAM | Use [`MemTotal − MemAvailable`](https://docs.kernel.org/filesystems/proc.html) over `MemTotal`. Label this as an estimate. Missing or invalid availability makes used memory unknown. |
| Root volume | Read the capacity percentage from [`LC_ALL=C df -Pk /`](https://man7.org/linux/man-pages/man1/df.1p.html). Label it **Root filesystem used**. Space reserved for privileged users can affect this percentage. Track freshness separately from the 2-second values. |
| Network | Divide changes in receive and transmit bytes from [`/proc/net/dev`](https://docs.kernel.org/networking/statistics.html) by elapsed server [uptime](https://man7.org/linux/man-pages/man5/proc_uptime.5.html) in seconds. Arrows follow the server’s perspective. Initially select the busiest non-loopback interface over the first valid interval, then keep that selection stable. Avoid summing bridges and their members. Reset on interface changes, reboot, negative deltas or invalid elapsed time. |

These readings reflect the system visible to the SSH account. A container’s [cgroup limits](https://www.kernel.org/doc/html/latest/admin-guide/cgroup-v2.html) require separate accounting. Show **Unavailable** for restricted accounts or unsupported targets. Later providers can add macOS, BSD and Windows SSH targets and explicitly labeled local metrics via [`sysinfo`](https://docs.rs/sysinfo/latest/sysinfo/). Never substitute desktop readings for a remote host.

## Release checks

- Replay fixtures on all three desktop platforms. A 40-tick busy delta across 200 total ticks must yield 20%. Receiving 2 MiB over 2 seconds must show 1 MiB/s. Test reboots, counter resets, absent fields, fragmented responses, malformed labels and more than 16 interfaces.
- Exercise Debian and Alpine SSH targets, restricted shells, a slow filesystem, a single-session server and concurrent SFTP. Confirm that command history and terminal output stay clean and no collector remains after a normal disconnect.
- Measure a 10-minute run with monitoring on and off. Target under 1 KiB/s of average collector payload on a two-interface host, zero new requests while hidden and under 5 ms added p95 input-to-paint latency on a fixed test setup. Publish the measurements before claiming performance.
