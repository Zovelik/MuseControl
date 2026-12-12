//! Discovery of eISCP devices by UDP broadcast (`!xECNQSTN`).
//!
//! Each device answers `!1ECN<model>/<port>/<region>/<identifier>`,
//! for example `!1ECNTX-RZ50/60128/DX/0009B0123456`.

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::time::Duration;

use socket2::{Domain, Protocol, Socket, Type};
use tokio::net::UdpSocket;

use crate::{DEFAULT_PORT, Message, Result, frame::FrameDecoder};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredDevice {
    pub addr: SocketAddr,
    pub model: String,
    pub port: u16,
    pub region: String,
    pub identifier: String,
    /// Raw answer, useful for reconnaissance.
    pub raw: String,
}

impl DiscoveredDevice {
    fn from_response(from: SocketAddr, msg: &Message) -> Option<Self> {
        if msg.command != "ECN" {
            return None;
        }
        let mut parts = msg.param.split('/');
        let model = parts.next()?.to_owned();
        let port = parts
            .next()
            .and_then(|p| p.trim().parse().ok())
            .unwrap_or(DEFAULT_PORT);
        let region = parts.next().unwrap_or_default().to_owned();
        let identifier = parts.next().unwrap_or_default().trim().to_owned();
        Some(Self {
            addr: from,
            model,
            port,
            region,
            identifier,
            raw: msg.to_iscp(),
        })
    }

    /// TCP address to connect to.
    pub fn control_addr(&self) -> SocketAddr {
        SocketAddr::new(self.addr.ip(), self.port)
    }
}

/// Sends the discovery query to each broadcast address given
/// (`255.255.255.255` by default) and collects the answers for `wait`.
pub async fn discover(broadcasts: &[Ipv4Addr], wait: Duration) -> Result<Vec<DiscoveredDevice>> {
    let sock = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    sock.set_broadcast(true)?;
    sock.set_nonblocking(true)?;
    sock.bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0).into())?;
    let sock = UdpSocket::from_std(sock.into())?;

    let query = Message {
        unit: 'x',
        command: "ECN".into(),
        param: "QSTN".into(),
    }
    .encode();
    let targets: Vec<Ipv4Addr> = if broadcasts.is_empty() {
        vec![Ipv4Addr::BROADCAST]
    } else {
        broadcasts.to_vec()
    };
    // Sent twice: UDP datagrams can be lost.
    for _ in 0..2 {
        for b in &targets {
            sock.send_to(&query, SocketAddrV4::new(*b, DEFAULT_PORT))
                .await?;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    let mut found: Vec<DiscoveredDevice> = Vec::new();
    let deadline = tokio::time::Instant::now() + wait;
    let mut buf = vec![0u8; 2048];
    loop {
        let recv = tokio::time::timeout_at(deadline, sock.recv_from(&mut buf)).await;
        let Ok(Ok((n, from))) = recv else { break };
        let mut dec = FrameDecoder::new();
        dec.push(&buf[..n]);
        while let Ok(Some(msg)) = dec.next_frame() {
            if let Some(dev) = DiscoveredDevice::from_response(from, &msg)
                && !found.iter().any(|d| d.addr.ip() == dev.addr.ip())
            {
                found.push(dev);
            }
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ecn_response() {
        let msg = Message::parse_compact("!1ECNTX-RZ50/60128/DX/0009B0ABCDEF").unwrap();
        let from: SocketAddr = "192.168.1.20:60128".parse().unwrap();
        let d = DiscoveredDevice::from_response(from, &msg).unwrap();
        assert_eq!(d.model, "TX-RZ50");
        assert_eq!(d.port, 60128);
        assert_eq!(d.region, "DX");
        assert_eq!(d.identifier, "0009B0ABCDEF");
        assert_eq!(d.control_addr().to_string(), "192.168.1.20:60128");
    }
}
