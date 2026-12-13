//! SSDP search for media renderers.

use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use tokio::net::UdpSocket;

const SSDP_ADDR: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(239, 255, 255, 250)), 1900);
pub const MEDIA_RENDERER: &str = "urn:schemas-upnp-org:device:MediaRenderer:1";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub from: IpAddr,
    pub location: String,
    pub st: String,
    pub usn: String,
}

pub fn search_request(st: &str, host: &str) -> String {
    format!(
        "M-SEARCH * HTTP/1.1\r\nHOST: {host}\r\nMAN: \"ssdp:discover\"\r\nMX: 2\r\nST: {st}\r\nUSER-AGENT: MuseControl/0.1 UPnP/1.1\r\n\r\n"
    )
}

/// Reads an SSDP answer (the headers of an HTTP response over UDP).
pub fn parse_reply(text: &str, from: IpAddr) -> Option<Reply> {
    let mut lines = text.lines();
    if !lines.next()?.starts_with("HTTP/1.1 200") {
        return None;
    }
    let mut h = BTreeMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            h.insert(k.trim().to_ascii_uppercase(), v.trim().to_owned());
        }
    }
    Some(Reply {
        from,
        location: h.remove("LOCATION")?,
        st: h.remove("ST").unwrap_or_default(),
        usn: h.remove("USN").unwrap_or_default(),
    })
}

/// Searches for `st` from `local` (Windows sends multicast through one interface only,
/// which may be a virtual adapter: give the address on the renderer's network). With
/// `unicast`, the search also goes straight to that host.
pub async fn search(
    local: Option<IpAddr>,
    unicast: Option<IpAddr>,
    st: &str,
    wait: Duration,
) -> std::io::Result<Vec<Reply>> {
    let bind_ip = local.unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
    let sock = UdpSocket::bind(SocketAddr::new(bind_ip, 0)).await?;
    if let Some(IpAddr::V4(v4)) = local {
        socket2::SockRef::from(&sock).set_multicast_if_v4(&v4)?;
    }
    sock.set_multicast_ttl_v4(4)?;
    let req = search_request(st, "239.255.255.250:1900");
    for _ in 0..2 {
        sock.send_to(req.as_bytes(), SSDP_ADDR).await?;
    }
    if let Some(h) = unicast {
        let req = search_request(st, &format!("{h}:1900"));
        let _ = sock.send_to(req.as_bytes(), SocketAddr::new(h, 1900)).await;
    }
    let mut replies: Vec<Reply> = Vec::new();
    let deadline = tokio::time::Instant::now() + wait;
    let mut buf = vec![0u8; 4096];
    while let Ok(Ok((n, from))) = tokio::time::timeout_at(deadline, sock.recv_from(&mut buf)).await
    {
        if let Some(r) = parse_reply(&String::from_utf8_lossy(&buf[..n]), from.ip())
            && !replies.iter().any(|x| x.location == r.location)
        {
            replies.push(r);
        }
    }
    Ok(replies)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_reply() {
        let text = "HTTP/1.1 200 OK\r\nCACHE-CONTROL: max-age=1800\r\nLocation: http://192.168.1.20:8888/upnp_descriptor_0\r\nST: urn:schemas-upnp-org:device:MediaRenderer:1\r\nUSN: uuid:abc::urn:schemas-upnp-org:device:MediaRenderer:1\r\n\r\n";
        let r = parse_reply(text, "192.168.1.20".parse().unwrap()).unwrap();
        assert_eq!(r.location, "http://192.168.1.20:8888/upnp_descriptor_0");
        assert_eq!(r.st, MEDIA_RENDERER);
        assert!(parse_reply("NOTIFY * HTTP/1.1\r\n\r\n", r.from).is_none());
    }
}
