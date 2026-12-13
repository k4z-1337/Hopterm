# WireGuard VPN with Rosenpass

**Preview for Mac and Linux clients, with one Linux gateway.** Use a trusted Linux server you administer. Start on a disposable pair with console access. The gateway can see your destinations and any unencrypted traffic. An independent security review and testing on physical networks are still open.

Use **Tools → WireGuard VPN** on your Mac or Linux desktop. A pinned SSH session pairs the two computers. WireGuard carries traffic directly over UDP. [Rosenpass](https://rosenpass.eu/docs/rosenpass-tool/) continuously replaces the [WireGuard preshared key](https://www.wireguard.com/protocol/). Both machines begin with unrelated random secrets so a plain WireGuard connection cannot start before the first successful exchange. This adds post-quantum key exchange. It does not make the entire operating system, SSH authentication or applications quantum-proof.

| Computer | Supported roles | What to install |
| --- | --- | --- |
| Mac with Apple silicon or Intel | Client | The VPN kit from the matching HopTerm disk image |
| Linux | Client or gateway | The Linux helper, WireGuard, Rosenpass and system tools below |
| Windows | Neither | [SSH tunnels and SOCKS5](tunnels.md#use-a-socks5-proxy) work per application, without a system kill switch |

## Set up a Mac client

The optional installer builds [WireGuard for macOS](https://github.com/WireGuard/wireguard-go), [wg](https://github.com/WireGuard/wireguard-tools) and [Rosenpass 0.2.3](https://github.com/rosenpass/rosenpass/releases/tag/v0.2.3) on your Mac. Use a native terminal on your Mac’s own architecture. Install the Xcode Command Line Tools, Python 3.11 or newer, stable Rust via rustup, current Go, CMake and pkg-config. Allow time and internet access for the builds.

1. [Verify the disk image](compatibility.md#check-a-download) for your Mac and open it. The app and helper have ad hoc signatures only. If your security policy blocks installation, use a reviewed source build.
2. Disconnect any active HopTerm VPN. Review the setup scripts in the **VPN** folder. From your regular account, run the command below. Adjust the volume name if needed.

```sh
python3 /Volumes/HopTerm/VPN/setup-macos-vpn.py
```

3. Setup checks the upstream source archives against pinned hashes and builds the tools as your user. Review the prompt before approving the install. The installer uses `sudo` to place four root-owned executables under `/Library/PrivilegedHelperTools/`. The helper is `io.github.mclol0.hopterm.vpn` and the three tools live in `io.github.mclol0.hopterm.vpn-tools/`. Desktop updates leave these files alone. Use a fresh kit to update them after disconnecting.
4. Open **Tools → WireGuard VPN**. Use the setup check again if the window was already open. macOS requests administrator authorization for local helper commands. No login password goes to the gateway for this step.

Alternatively, build from the matching source tree at its root.

```sh
cargo build --locked --release -p hopterm-vpn
codesign --force --sign - target/release/hopterm-vpn
python3 scripts/setup-macos-vpn.py --helper target/release/hopterm-vpn
```

Use a direct Wi-Fi or Ethernet connection (`en` interface) with Internet Sharing and IP forwarding off. The helper checks that the standard `com.apple/*` packet filter (PF) anchor can enforce its rules first. It refuses custom root filters, stateful inbound passes, skipped external interfaces and conflicting PF connection states. Full mode requires an empty PF state table. Close conflicting connections or use selected networks. Do not flush firewall state or disable security software. Full mode adds a temporary DNS resolver and checks that macOS selected it. This can conflict with managed DNS.

## Set up a Linux gateway or Linux client

- Use a Linux system with systemd, kernel WireGuard, iproute2, nftables, wireguard-tools, and [Rosenpass 0.2.3](https://github.com/rosenpass/rosenpass/releases/tag/v0.2.3). Install the upstream `rosenpass` executable in an administrator-owned directory in the system path. The `rp` wrapper alone is insufficient. Verify the download against the upstream release before using it. The client needs a working graphical polkit agent and `/usr/bin/pkexec`. Full routing also requires systemd-resolved.
- Install HopTerm’s Debian package on a Linux client. It includes `/usr/bin/hopterm-vpn`. The portable archive cannot install an administrative helper. For a headless gateway or a source build, build the matching helper on the target Linux system and install only that binary from a reviewed checkout.

```sh
cargo build --locked --release -p hopterm-vpn
sudo install -o root -g root -m 0755 target/release/hopterm-vpn /usr/bin/hopterm-vpn
```

- On the gateway, check that IPv4 forwarding is already enabled and that the firewall permits forwarding from the VPN to the intended destinations. Allow incoming UDP **51820** for WireGuard and **51821** for Rosenpass from your client. HopTerm does not open inbound ports, change global forwarding or turn off existing firewall rules. It adds forwarding restrictions and source NAT for this peer. Read the [Ubuntu gateway guide](https://documentation.ubuntu.com/server/how-to/wireguard-vpn/vpn-as-the-default-gateway/) before configuring a router.
- Use an SSH account authorized to administer this gateway. The four fixed commands use `sudo -n /usr/bin/hopterm-vpn` followed by exactly one of `gateway-identity`, `gateway-start`, `gateway-status` or `gateway-stop`. Noninteractive authorization is required. Restrict any sudo policy to those exact commands and a trusted administrator. A user who can start a gateway can route traffic to networks reachable by it. Do not grant blanket sudo access.
- Reserve `10.203.74.0/30`, the interface `ht-vpn0`, nftables table `inet ht_vpn0`, route table 47214 and policy priorities 10841 and 10842. Avoid overlapping VPNs and firewall managers that flush tables.

## Connect this computer

1. Connect directly to the Linux server over SSH. Verify a new fingerprint independently, then disconnect and reconnect. First-use, jump-host and SFTP-only sessions cannot provision a VPN.
2. Choose **Tools → WireGuard VPN**. Check the account, server and public IPv4 address. Supply the address manually for a DNS name.
3. Choose **Selected networks** for up to sixteen comma-separated IPv4 networks such as `10.40.0.0/16, 172.20.0.0/16`. Other traffic, including IPv6 and ordinary DNS, remains local. Or choose **Full tunnel** and enter the IPv4 address of a DNS resolver reachable through the gateway. Full mode routes IPv4 and blocks IPv6. It may interrupt existing connections, including the SSH session used for setup.
4. Select **Prepare keys**. Each helper creates or reuses its own key files in `/etc/hopterm-vpn/keys`. Private keys stay on that machine. Only public identities and routing choices cross SSH. Review the SSH fingerprint, both identity fingerprints and routes before approving **Start VPN**. Approve the local operating system prompt.
5. Use **Local status** to check for a recent WireGuard handshake and a running Rosenpass service. Confirm the intended route from a test application. The status cannot prove the exact time of the last Rosenpass rekey. Neither login nor startup automatically activates the VPN.

## Kill switch and recovery

The client applies its kill switch (PF on Mac, nftables on Linux) before bringing up WireGuard. If the interface disappears, protected IPv4 destinations stay blocked. Full mode also blocks external IPv6. Loopback stays available. The gateway's two UDP transports have narrow exceptions for the root-owned transports on Mac, or marked WireGuard packets and system Rosenpass on Linux. Selected mode allows unrelated destinations to use the normal network. This PC does not share the tunnel with other LAN devices.

On Mac, a temporary launchd job supervises WireGuard and Rosenpass. If either exits, the worker stops the other. Its PF guard remains until you disconnect. If the uplink changes or your Mac wakes from sleep, check status and disconnect before reconnecting.

On Linux, if Rosenpass exits, a systemd cleanup action tries to bring the owned WireGuard link down without removing the kill switch. This depends on systemd and an intact helper. Check status after a failure.

Closing HopTerm leaves the VPN and protection running. A failed start can also leave protection active. **Disconnect** removes this computer's rules and restores ordinary routing. If the SSH session ended, reconnect after disconnecting locally, then choose **Stop gateway**. Both sides must stop before pairing again. If setup lost its acknowledgement, check both sides before retrying.

If the GUI is unavailable, use the appropriate command directly on that machine.

| Action | Linux client | Linux gateway |
| --- | --- | --- |
| Check | `sudo /usr/bin/hopterm-vpn client-status` | `sudo /usr/bin/hopterm-vpn gateway-status` |
| Stop | `sudo /usr/bin/hopterm-vpn client-stop` | `sudo /usr/bin/hopterm-vpn gateway-stop` |

On a Mac, check the local status with the first command. The second command **disconnects** and removes protection. If cleanup reports that a route, DNS entry or PF anchor has changed, inspect it before retrying. Keep the helper and its private recovery record in place.

```sh
sudo /Library/PrivilegedHelperTools/io.github.mclol0.hopterm.vpn client-status
sudo /Library/PrivilegedHelperTools/io.github.mclol0.hopterm.vpn client-stop
```

The kill switch protects ordinary host IP traffic in this session. It cannot constrain an administrator, separate network namespaces or a firewall reset. These runtime rules do not persist across reboot. Disconnect both sides before removing or replacing the helper. Retained private keys are outside HopTerm profiles, backups and sync. Never copy a machine's key directory to its peer.

## Test coverage

Disposable Mac runners check key rotation, a loopback WireGuard handshake, launchd lifecycle, PF syntax and a selected test subnet. The tests leave the runner’s default route and DNS alone. Test full mode, DNS, sleep, roaming and link failure on a spare machine before relying on them. The Linux checks exercise routing and blocking in isolated networks. No automated check proves that a specific ISP, managed device or gateway configuration is leak-free.
