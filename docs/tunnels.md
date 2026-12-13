# SSH tunnels

Open **Tools → SSH tunnels**, click the status bar’s tunnel count or search for tunnels with **Ctrl+K**. Choose an authenticated SSH tab. The number identifies a particular session even if you have connected twice to the same server.

## Reach a service from this computer

For example, a database listens on port 5432 on your SSH server.

1. Choose **Local**. Leave **Local port** blank to let HopTerm find a free port.
2. Keep **Destination host** at `127.0.0.1` for a service on the SSH server. For a different authorized host, enter a DNS name or IPv4 address as seen from that server.
3. Select **Common ports → PostgreSQL** or type `5432` in **Service port**.
4. Select **Start tunnel** and then **Copy address**. Use that local address and port in your database application. Keep using the database's own login and certificate settings.

![An open SSH tunnel on a temporary test server](../design/tunnels.png)

**Listening** means the port is ready. The SSH server opens the destination connection when your application connects. If the connection fails, check the service, its port and the server's forwarding policy.

## Reuse a local tunnel

Open a saved SSH profile and verify its server key. Set up a **Local** tunnel and select **Save preset**. You can save the details before or after starting a tunnel. The preset remembers the destination and either your chosen port or **Auto**. It never starts a listener on its own.

On your next connection choose **Local → Saved local tunnels → Open**. Wait for **Listening**, then use **Copy address**. An automatic port can change each time. **Stop** closes the listener and its connections while keeping the preset. **Forget** removes the shortcut and leaves an active tunnel running.

HopTerm stores up to 16 local presets per profile in the local workspace. Database sync and encrypted backups omit these shortcuts. Changing the account, SSH address, port or jump route clears that profile’s presets. A changed server key blocks reopening. Verify the new key independently, then forget the old preset and save a new one if appropriate. Remote forwarding always requires fresh consent.

## Share a local service with a trusted SSH server

Choose **Remote**. Enter a free **Server port** and the **Service port** of the application running here. For example, if the server port is 9080 and your local service uses 8080, a client on the server can use `127.0.0.1:9080` to reach this computer's `127.0.0.1:8080`. Confirm access and start the tunnel. **Copy address** now copies the server-side address.

Treat this as granting the SSH server and its users access to that service. Use application authentication. HopTerm requests a loopback listener and rejects incoming channels reporting a non-loopback origin or a different listener. The server controls its own bind behavior and reports the origin. Check the server's [GatewayPorts policy](https://man.openbsd.org/sshd_config#GatewayPorts) with its administrator.

## Stop or troubleshoot

- **Done** closes the panel. Forwarding continues. Choose **Stop** beside the address to close its listener and active connections. Disconnecting the SSH tab ends all its tunnels. They never restart automatically or get copied into sync or backup.
- If a port is busy, choose another. Local ports can be automatic. Remote ports must be explicit. If the server does not confirm a remote request or cancellation, disconnect that SSH session to release the port.
- Each SSH tab supports eight tunnels, each with up to 16 active connections. SSH protects the segment between your computer and the SSH server. Use end-to-end encryption when the service requires it.
- This release covers TCP local and remote forwarding. Dynamic SOCKS, UDP, saved groups and automatic reconnection remain outside this version.
