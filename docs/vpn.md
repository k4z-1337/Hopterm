# WireGuard VPN with Rosenpass

**Preview for Windows x64, Mac and Linux clients, with one Linux gateway.** Use a trusted Linux server you administer. Start on a disposable pair with console access. The gateway can see your destinations and any unencrypted traffic. An independent security review and testing on physical networks are still open.

Use **Tools → WireGuard VPN** on your desktop and choose **Connect**. A pinned SSH session pairs the two computers. WireGuard carries traffic directly over UDP. [Rosenpass](https://rosenpass.eu/docs/rosenpass-tool/) continuously replaces the [WireGuard preshared key](https://www.wireguard.com/protocol/). Both machines begin with unrelated random secrets so a plain WireGuard connection cannot start before the first successful exchange. This adds post-quantum key exchange. It does not make the entire operating system, SSH authentication or applications quantum-proof.

| Computer | Supported roles | What to install |
| --- | --- | --- |
| Mac with Apple silicon or Intel | Client | The VPN kit from the matching HopTerm disk image |
| Linux | Client or gateway | The Linux helper, WireGuard, Rosenpass and system tools below |
| Windows x64 | Client | Nothing: **Connect** installs the tools |

## Set up a Windows client

Use the Windows x64 release on a PC with Windows PowerShell 5.1, a standard `C:\Windows` and `C:\Program Files` installation, and direct Ethernet or Wi-Fi. Leave Internet Connection Sharing and IP forwarding off. Do not combine this preview with another system VPN.

1. Open **Tools → WireGuard VPN** and choose **Connect**. When the tools are missing or older than this HopTerm expects, Connect installs or refreshes them first. Windows asks for administrator approval. Use the same administrator for connections on this PC.
2. HopTerm checks this version’s GitHub ZIP against its signed SHA-256 manifest. It also downloads the [WireGuardNT 1.1 SDK](https://download.wireguard.com/wireguard-nt/) and checks the archive and x64 driver hashes. The installer checks the driver publisher before putting the native helper, Rosenpass, driver and notices in `C:\Program Files\HopTerm VPN`. No WSL, compiler or separate WireGuard UI is needed.
3. [Prepare a Linux gateway over SSH](#install-through-an-open-ssh-tab) and follow [the pairing steps](#connect-this-computer). Start with **Selected networks**. An elevated process owns the tunnel independently of the HopTerm window. Use **Local status** to confirm a recent handshake.
4. After a desktop upgrade, the next **Connect** disconnects this PC if needed and refreshes the tools once. **Advanced → Refresh Windows tools** does the same by hand. The desktop updater and uninstaller do not change the administrator-owned VPN tools or keys. An offline or unsigned development build cannot fetch tools without matching signed release metadata.

The Windows kill switch uses an isolated set of WFP filters. In full mode the direct transport exceptions are UDP to the gateway on the WireGuard and Rosenpass ports, 51820 and 51821 by default. These are address and port exceptions, available to other processes as well. More-specific routes outside the tunnel may be blocked. The desktop does not route other LAN devices. A session can survive closing the app. Do not rely on it across sign-out, reboot, shutdown of the Base Filtering Engine or administrative firewall changes. HopTerm asks for the top filter priority. Since 1.6.8, when another VPN or firewall product, such as Mullvad, already holds it, HopTerm keeps the priority Windows assigns. It refuses to start, or reports incomplete protection, while that product has a rule above the kill switch that could let traffic bypass it: a permit that cannot be overridden or a callout that decides. Disconnect or quit the other product in that case. If the Windows helper stops, HopTerm shows its reason after the advice.

A failed Connect undoes both sides on its own. If a lost connection leaves protection active, open **Tools → WireGuard VPN → Disconnect** (or **Advanced → Disconnect this PC only**). If HopTerm is unavailable, use an administrator PowerShell window. The first command reads local status. The second disconnects and removes the session guard. Stop the gateway separately.

```powershell
& 'C:\Program Files\HopTerm VPN\hopterm-vpn.exe' client-status
& 'C:\Program Files\HopTerm VPN\hopterm-vpn.exe' client-stop
```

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

## Install through an open SSH tab

Use this from Windows, macOS or Linux. Automatic setup supports x86-64 Ubuntu 24.04 or later and Debian 13 or later with systemd, APT, sudo and outbound HTTPS access to GitHub. It uses the connected session. No separate SSH login or desktop software on the server is required.

1. Connect directly to the server as a trusted administrator. Verify its SSH fingerprint. Reconnect once if this is the first connection.
2. Choose **Connect**, which installs what is missing, or **Advanced → Set up gateway** to install, update and prepare the server without connecting. HopTerm checks the OS, installed tools, forwarding and administrator access first.
3. If the server needs a sudo password, enter it when asked. HopTerm uses it only for this gateway while the panel is open. It never reuses the SSH login automatically.
4. Keep the SSH tab open. The server installs missing packages and verifies both binaries. A repeated install keeps matching binaries and existing keys. After an interruption, choose **Connect** or **Set up gateway** again.
5. Setup also prepares the server as described in [What Connect changes on the server](#what-connect-changes-on-the-server). Installing tools never starts a tunnel.

### If file verification stopped setup in 1.6.1

Update the **desktop**, quit and reopen it, reconnect over SSH, then choose **Set up gateway**. You can keep your existing Windows VPN tools. Version 1.6.1 refused to install when `/usr/local/bin` had an unknown owner. Leave that directory and its permissions alone.

The [installer](https://github.com/k4z-1337/Hopterm/blob/v1.6.10/crates/hopterm-ssh/src/gateway/install.sh) puts the gateway helper and Rosenpass in `/usr/lib/hopterm/gateway`. Existing global tools stay in place. The desktop checks the signed 1.6.9 Debian package checksum and sends it with the install request. The server checks the downloaded package before extracting the helper, compares the helper with the hash pinned in the installer and verifies the Rosenpass 0.2.3 download and executable. APT supplies missing WireGuard tools, nftables, iproute2, curl and CA certificates.

A failed check now identifies the affected tool or directory. Ask the server administrator to inspect a conflicting private installation. Avoid deleting keys or changing shared directory ownership. If the connection drops during installation, reconnect, check **Gateway status** and run setup again when idle.

## Set up a Linux gateway or Linux client

- Use a Linux system with systemd, kernel WireGuard, iproute2, nftables, wireguard-tools, and [Rosenpass 0.2.3](https://github.com/rosenpass/rosenpass/releases/tag/v0.2.3). Install the upstream `rosenpass` executable in an administrator-owned directory in the system path. The `rp` wrapper alone is insufficient. Verify the download against the upstream release before using it. The client needs a working graphical polkit agent and `/usr/bin/pkexec`. Full routing also requires systemd-resolved.
- Install HopTerm’s Debian package on a Linux client. It includes `/usr/bin/hopterm-vpn`. The portable archive cannot install an administrative helper. For a headless gateway or a source build, build the matching helper on the target Linux system and install only that binary from a reviewed checkout.

```sh
cargo build --locked --release -p hopterm-vpn
sudo install -o root -g root -m 0755 target/release/hopterm-vpn /usr/bin/hopterm-vpn
```

- On the gateway, check that IPv4 forwarding is already enabled and that the firewall permits forwarding from the VPN to the intended destinations. Allow incoming UDP **51820** for WireGuard and **51821** for Rosenpass from your client. HopTerm does not open inbound ports or turn off existing firewall rules.
- If another program, such as an existing WireGuard interface, already uses one of those ports, the gateway check reports it. With updated tools on both sides, **Prepare keys** picks the first free pair from 51820 to 51899 and shows it in the review. You can also enter a WireGuard port yourself; Rosenpass always uses the next one. Allow those ports instead. HopTerm only creates and removes its own `ht-vpn0` interface, `inet ht_vpn0` table, service and routing rules, and never changes the other program. Gateway helpers from HopTerm 1.6.2 and Windows, macOS or Linux tools older than 1.6.6 can only use 51820 and 51821. HopTerm then refuses to start and asks you to stop the other program or update the tools. Since 1.6.10, **Connect** and **Set up gateway** install the 1.6.9 gateway helper, which passes its WireGuard key to wg through a pipe, and update an older private helper in place. It replaces only `/usr/lib/hopterm/gateway/hopterm-vpn` and its checksum stamp, only when the old helper still matches its stamp and no VPN session is running, and keeps the gateway keys. Automatic setup can enable global forwarding only with separate approval. It adds forwarding restrictions and source NAT for this peer. Read the [Ubuntu gateway guide](https://documentation.ubuntu.com/server/how-to/wireguard-vpn/vpn-as-the-default-gateway/) before configuring a router.
- Use an SSH account authorized to administer this gateway. For manual installations the four fixed commands use `sudo -n /usr/bin/hopterm-vpn` followed by exactly one of `gateway-identity`, `gateway-start`, `gateway-status` or `gateway-stop`. For a manually provisioned gateway, restrict noninteractive sudo access to those exact commands and a trusted administrator. The optional password mode requires an administrator who can use Bash through sudo. A user who can start a gateway can route traffic to networks reachable by it. Do not grant blanket sudo access.
- Reserve `10.203.74.0/30`, the interface `ht-vpn0`, nftables table `inet ht_vpn0`, route table 47214 and policy priorities 10841 and 10842. Avoid overlapping VPNs and firewall managers that flush tables.

## Connect this computer

1. Connect directly to the Linux server over SSH. Verify a new fingerprint independently, then disconnect and reconnect. First-use, jump-host and SFTP-only sessions cannot provision a VPN.
2. Choose **Tools → WireGuard VPN**. HopTerm picks the trusted Linux SSH tab (a list appears only when several are open). Choose **Connect**. Each step skips itself when nothing needs doing, and the status line names the step it is on:
   - Windows: install or refresh this PC's VPN tools, and clear a stale local session.
   - Check the server over SSH. Stop a HopTerm session left from an earlier attempt.
   - Install or update the gateway tools from the signed package, keeping existing keys.
   - Prepare the server for this connection, as described below.
   - Pair keys. Each helper creates or reuses its own keys in `/etc/hopterm-vpn/keys` on Linux and Mac or `C:\Program Files\HopTerm VPN\private` on Windows. Private keys stay on that machine. Only public identities and routing choices cross SSH.
   - Start the server side, then this PC, and wait up to 15 seconds for traffic through the tunnel.
3. If the server needs a sudo password, HopTerm asks for it in the panel. It uses it only for this server while the panel is open. It never reuses the SSH login.
4. The first Connect trusts the gateway's VPN key and saves the pairing. It stores only the SSH host key fingerprint, account, routing choices and the two public identity fingerprints. If the gateway's key changes later, Connect stops and asks before it uses **Trust new gateway key**. **Advanced** shows the fingerprints and **Forget pairing**.
5. If nothing gets through, HopTerm names the one problem, for example that UDP 51820-51821 got no reply and a provider firewall such as OVH Network Firewall may need to allow it, and undoes the start on both sides so the next Connect starts fresh.
6. **Disconnect** stops this PC, then the server side. **Advanced** keeps **Disconnect this PC only**, **Stop gateway only**, **Gateway status** and **Local status**.

The default is a full tunnel with DNS 1.1.1.1. Choose **Change** beside the DNS server to use another IPv4 resolver reachable through the gateway; leave it empty for the default. Full mode routes IPv4 and blocks IPv6. It interrupts existing connections to the server, including the SSH session used for setup. **Advanced → Selected networks** protects up to sixteen comma-separated IPv4 networks such as `10.40.0.0/16, 172.20.0.0/16`; other traffic, including IPv6 and ordinary DNS, remains local. **Advanced** also sets the public IPv4 (by default the SSH address, or the IPv4 its name resolves to) and the WireGuard port (by default 51820, or the first free pair). These choices are kept in `vpn-prefs-v1.json` beside the workspace. Neither login nor startup activates the VPN.

### What Connect changes on the server

Before each start, HopTerm runs a fixed script with sudo. It is idempotent and changes only HopTerm's own settings:

- IPv4 forwarding is switched on until reboot when it is off.
- When ufw is active: `ufw allow <WireGuard>:<Rosenpass>/udp comment 'HopTerm VPN'` and `ufw route allow in on ht-vpn0 from 10.203.74.2 comment 'HopTerm VPN'`. Default policies and other rules are never changed.
- When AppArmor confines `wg` (Ubuntu 26.04), two marked lines in `/etc/apparmor.d/local/wg` let it read `/etc/hopterm-vpn/keys/wg.key`, and the profile is reloaded. Gateway helpers from 1.6.9 pass the key through a pipe and do not need this.
- firewalld, or another firewall that drops forwarded traffic, is only reported.

**Advanced → Remove HopTerm firewall rules from gateway** deletes the ufw rules commented `HopTerm VPN` and the marked AppArmor lines. Provider firewalls, such as OVH Network Firewall, are outside the server: allow UDP to the VPN ports there yourself.

## Kill switch and recovery

The client applies its kill switch (Windows Filtering Platform on Windows, PF on Mac, nftables on Linux) before bringing up WireGuard. If the interface disappears, protected IPv4 destinations stay blocked. Full mode also blocks external IPv6. Loopback stays available. The gateway's two UDP transports have narrow exceptions for the Windows endpoint ports, the root-owned transports on Mac, or marked WireGuard packets and system Rosenpass on Linux. Selected mode allows unrelated destinations to use the normal network. This PC does not share the tunnel with other LAN devices.

On Mac, a temporary launchd job supervises WireGuard and Rosenpass. If either exits, the worker stops the other. Its PF guard remains until you disconnect. If the uplink changes or your Mac wakes from sleep, check status and disconnect before reconnecting.

On Linux, if Rosenpass exits, a systemd cleanup action tries to bring the owned WireGuard link down without removing the kill switch. This depends on systemd and an intact helper. Check status after a failure.

Closing HopTerm leaves the VPN and protection running. A failed start can also leave protection active. **Disconnect** removes this computer's rules and restores ordinary routing. If the SSH session ended, reconnect after disconnecting locally, then choose **Stop gateway**. Both sides must stop before pairing again. If the gateway start fails, HopTerm shows the gateway helper's reason and offers **Stop this gateway**, since the gateway keeps its session record until an explicit stop. If setup lost its acknowledgement, check both sides before retrying.

If the GUI is unavailable, use the appropriate command directly on that machine.

The gateway commands below use the managed helper. For older or manual installations, use `/usr/bin/hopterm-vpn` on the gateway instead.

| Action | Linux client | Managed Linux gateway |
| --- | --- | --- |
| Check | `sudo /usr/bin/hopterm-vpn client-status` | `sudo /usr/lib/hopterm/gateway/hopterm-vpn gateway-status` |
| Stop | `sudo /usr/bin/hopterm-vpn client-stop` | `sudo /usr/lib/hopterm/gateway/hopterm-vpn gateway-stop` |

On a Mac, check the local status with the first command. The second command **disconnects** and removes protection. If cleanup reports that a route, DNS entry or PF anchor has changed, inspect it before retrying. Keep the helper and its private recovery record in place.

```sh
sudo /Library/PrivilegedHelperTools/io.github.mclol0.hopterm.vpn client-status
sudo /Library/PrivilegedHelperTools/io.github.mclol0.hopterm.vpn client-stop
```

The kill switch protects ordinary host IP traffic in this session. It cannot constrain an administrator, separate network namespaces or a firewall reset. These runtime rules do not persist across reboot. Disconnect both sides before removing or replacing the helper. Retained private keys are outside HopTerm profiles, backups and sync. Never copy a machine's key directory to its peer.

## Test coverage

Disposable Windows runners exercise installation, identity recovery, native WireGuardNT peers, Rosenpass key delivery, selected routes and filter cleanup. Full-mode Windows filters are validated inside a transaction that is rolled back before activation. Disposable Mac runners check key rotation, a loopback WireGuard handshake, launchd lifecycle, PF syntax and a selected test subnet. The tests leave the runner’s default route and DNS alone. Test full mode, DNS, sleep, roaming and link failure on a spare machine before relying on them. The Linux checks exercise routing and blocking in isolated networks. No automated check proves that a specific ISP, managed device or gateway configuration is leak-free.
