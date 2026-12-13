# WireGuard VPN with Rosenpass

**Linux preview, one client and one gateway.** Use a trusted Linux server you administer. Start on a disposable pair with console access. The gateway can see your destinations and any unencrypted traffic. An independent security review and testing on physical networks are still open.

Use **Tools → WireGuard VPN** on the Linux desktop. A pinned SSH session pairs the two computers. WireGuard carries traffic directly over UDP. [Rosenpass](https://rosenpass.eu/docs/rosenpass-tool/) continuously replaces the [WireGuard preshared key](https://www.wireguard.com/protocol/). Both machines begin with unrelated random secrets so a plain WireGuard connection cannot start before the first successful exchange. This adds post-quantum key exchange. It does not make the entire operating system, SSH authentication or applications quantum-proof.

Windows and macOS cannot start this VPN. Installing WireGuard alone does not supply the Linux routing, Rosenpass and firewall services. [SOCKS5](tunnels.md#use-a-socks5-proxy) works for individual applications on all three desktops and has no system kill switch.

## Prepare both machines

- Use a Linux system with systemd, kernel WireGuard, iproute2, nftables, wireguard-tools, and [Rosenpass 0.2.3](https://github.com/rosenpass/rosenpass/releases/tag/v0.2.3). Install the upstream `rosenpass` executable in an administrator-owned directory in the system path. The `rp` wrapper alone is insufficient. Verify the download against the upstream release before using it. The client needs a working graphical polkit agent and `/usr/bin/pkexec`. Full routing also requires systemd-resolved.
- Install HopTerm’s Debian package on the client. It includes `/usr/bin/hopterm-vpn`. The portable archive cannot install an administrative helper. For a headless gateway or a source build, build the matching helper on the target Linux system and install only that binary from a reviewed checkout.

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

The client applies the nftables kill switch before bringing up WireGuard. If the interface disappears, protected IPv4 destinations stay blocked. Full mode also blocks external IPv6. Loopback stays available. The gateway's two UDP transports have narrow exceptions for marked WireGuard packets and the system Rosenpass process. Selected mode allows unrelated destinations to use the normal network. This PC does not share the tunnel with other LAN devices.

If Rosenpass exits, a systemd cleanup action tries to bring the owned WireGuard link down without removing the kill switch. This depends on systemd and an intact helper. Check status after a failure.

Closing HopTerm leaves the VPN and protection running. A failed start can also leave protection active. **Disconnect** removes this computer's rules and restores ordinary routing. If the SSH session ended, reconnect after disconnecting locally, then choose **Stop gateway**. Both sides must stop before pairing again. If setup lost its acknowledgement, check both sides before retrying.

If the GUI is unavailable, use the appropriate command directly on that machine.

| Action | Local computer | Gateway |
| --- | --- | --- |
| Check | `sudo /usr/bin/hopterm-vpn client-status` | `sudo /usr/bin/hopterm-vpn gateway-status` |
| Stop | `sudo /usr/bin/hopterm-vpn client-stop` | `sudo /usr/bin/hopterm-vpn gateway-stop` |

The kill switch protects ordinary host IP traffic in this session. It cannot constrain an administrator, separate network namespaces or a firewall reset. These runtime rules do not persist across reboot. Disconnect both sides before removing or replacing the helper. Retained private keys are outside HopTerm profiles, backups and sync. Never copy a machine's key directory to its peer.
