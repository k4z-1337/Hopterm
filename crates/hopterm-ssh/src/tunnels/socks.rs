//! RFC 1928 TCP CONNECT subset. Names go to the SSH server as supplied.
//! Never resolve or connect to a requested destination on the desktop.
use super::{CANCEL, CONNECT, LOST, Outcome, Stream, valid_target};
use russh::ChannelOpenFailure;
use std::{
    io,
    net::{Ipv4Addr, Ipv6Addr},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    time::{error::Elapsed, timeout},
};

const INVALID: &str = "Choose SOCKS5 with no authentication and a valid TCP destination.";

// The direct-tcpip confirmation contains no outbound address or port.
// Report an unspecified binding rather than the desktop's listener.
async fn reply(socket: &mut (impl AsyncWrite + Unpin), status: u8) -> io::Result<()> {
    socket.write_all(&[5, status, 0, 1, 0, 0, 0, 0, 0, 0]).await
}

pub(super) async fn acknowledge(
    socket: &mut (impl AsyncWrite + Unpin),
    opened: &Result<Result<Stream, russh::Error>, Elapsed>,
) -> Outcome<()> {
    // No success reply until the SSH server confirms the requested channel.
    let code = match opened {
        Ok(Ok(_)) => 0,
        Ok(Err(russh::Error::ChannelOpenFailure(
            ChannelOpenFailure::AdministrativelyProhibited,
        ))) => 2,
        _ => 1,
    };
    timeout(CANCEL, reply(socket, code))
        .await
        .map_err(|_| LOST)?
        .map_err(|_| LOST)
}

pub(super) async fn target(
    socket: &mut (impl AsyncRead + AsyncWrite + Unpin),
) -> Outcome<(String, u16)> {
    // One deadline covers the whole exchange, including fragmented requests.
    timeout(CONNECT, request(socket))
        .await
        .map_err(|_| "SOCKS5 handshake timed out.")?
        .map_err(|_| LOST)?
        .ok_or(INVALID)
}

async fn request(
    socket: &mut (impl AsyncRead + AsyncWrite + Unpin),
) -> io::Result<Option<(String, u16)>> {
    // Read only the declared bytes, leaving any pipelined data for the relay.
    if socket.read_u8().await? != 5 {
        return Ok(None);
    }
    let mut buf = [0; 255];
    let count = usize::from(socket.read_u8().await?);
    socket.read_exact(&mut buf[..count]).await?;
    if !buf[..count].contains(&0) {
        socket.write_all(&[5, 255]).await?;
        return Ok(None);
    }
    socket.write_all(&[5, 0]).await?;
    let mut header = [0; 4];
    socket.read_exact(&mut header).await?;
    let [version, command, reserved, kind] = header;
    let host = match kind {
        1 => ipv4_target(Ipv4Addr::from(socket.read_u32().await?)),
        3 => {
            let size = usize::from(socket.read_u8().await?);
            socket.read_exact(&mut buf[..size]).await?;
            std::str::from_utf8(&buf[..size])
                .ok()
                .filter(|s| valid_target(s.strip_suffix('.').unwrap_or(s)))
                .map(str::to_owned)
        }
        4 => {
            let ip = Ipv6Addr::from(socket.read_u128().await?);
            if let Some(mapped) = ip.to_ipv4_mapped() {
                ipv4_target(mapped)
            } else {
                (!ip.is_unspecified() && !ip.is_multicast()).then(|| ip.to_string())
            }
        }
        _ => {
            reply(socket, 8).await?;
            return Ok(None);
        }
    };
    let port = socket.read_u16().await?;
    let error = if version != 5 || reserved != 0 {
        1
    } else if command != 1 {
        7
    } else if port != 0
        && let Some(host) = host
    {
        return Ok(Some((host, port)));
    } else {
        2
    };
    reply(socket, error).await?;
    Ok(None)
}

fn ipv4_target(ip: Ipv4Addr) -> Option<String> {
    super::unicast(ip).then(|| ip.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TunnelSpec;
    use tokio::io::duplex;

    #[test]
    fn socks5_cannot_inherit_a_fixed_target() {
        let mut s = TunnelSpec::socks5(0);
        assert!(s.validate().is_ok());
        s.listen_port = 1080;
        assert!(s.validate().is_ok());
        s.host = "localhost".into();
        assert!(s.validate().is_err());
        s.host.clear();
        s.port = 443;
        assert!(s.validate().is_err());
    }

    #[tokio::test]
    async fn ipv6_request_stops_at_the_first_application_byte() {
        let (mut peer, mut socket) = duplex(64);
        peer.write_all(&[5, 2, 2, 0, 5, 1, 0, 4]).await.unwrap();
        peer.write_u128(1).await.unwrap();
        peer.write_u16(443).await.unwrap();
        peer.write_all(b"Hi").await.unwrap();
        assert_eq!(target(&mut socket).await.unwrap(), ("::1".to_owned(), 443));
        assert_eq!(socket.read_u16().await.unwrap(), u16::from_be_bytes(*b"Hi"));
        drop(socket);
        let mut reply = Vec::new();
        peer.read_to_end(&mut reply).await.unwrap();
        // No premature success response while SSH hasn't accepted the channel.
        assert_eq!(reply, [5, 0]);
    }

    async fn rejected(data: &[u8], expected: &[u8]) {
        let (mut peer, mut socket) = duplex(1024);
        peer.write_all(data).await.unwrap();
        peer.shutdown().await.unwrap();
        assert!(target(&mut socket).await.is_err());
        drop(socket);
        let mut reply = Vec::new();
        peer.read_to_end(&mut reply).await.unwrap();
        assert_eq!(reply, expected);
    }

    #[tokio::test]
    async fn malformed_and_unsupported_requests_never_produce_a_target() {
        rejected(&[4, 1, 0], &[]).await;
        rejected(&[5, 0], &[5, 255]).await;
        rejected(&[5, 2, 1, 2], &[5, 255]).await;
        rejected(&[5, 1, 0, 5, 1, 0, 3, 12, b'x'], &[5, 0]).await;
        for (packet, code) in [
            (&[5, 1, 0, 9][..], 8),
            (&[5, 2, 0, 1, 127, 0, 0, 1, 1, 1], 7),
            (&[5, 3, 0, 1, 127, 0, 0, 1, 1, 1], 7),
            (&[5, 1, 1, 1, 127, 0, 0, 1, 1, 1], 1),
            (&[4, 1, 0, 1, 127, 0, 0, 1, 1, 1], 1),
            (&[5, 1, 0, 1, 127, 0, 0, 1, 0, 0], 2),
            (&[5, 1, 0, 1, 224, 0, 0, 1, 1, 1], 2),
            (&[5, 1, 0, 1, 0, 0, 0, 0, 1, 1], 2),
            (&[5, 1, 0, 3, 0, 1, 1], 2),
            (&[5, 1, 0, 3, 3, b'a', 0, b'b', 1, 1], 2),
            (&[5, 1, 0, 3, 1, 255, 1, 1], 2),
        ] {
            rejected(
                &[&[5, 1, 0], packet].concat(),
                &[5, 0, 5, code, 0, 1, 0, 0, 0, 0, 0, 0],
            )
            .await;
        }
    }
}
