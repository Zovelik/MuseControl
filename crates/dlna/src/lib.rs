//! Plays files from this computer on a DLNA/UPnP media renderer (the TX-RZ50's
//! "Music Server" input, or any other renderer).
//!
//! - [`ssdp`]: finds renderers on the local network.
//! - [`device`]: reads a device description and its services.
//! - [`soap`] and [`Renderer`]: AVTransport actions (set the track, play, pause, seek…).
//! - [`didl`]: the track description the renderer shows (title, artist, cover).
//! - [`server`]: a small HTTP server that hands the files to the renderer.
//! - [`live`]: the computer's sound as an endless PCM stream from that server.
//!
//! What the TX-RZ50 needs (found in phase 0): it asks with HEAD then GET without a
//! Range; the server must answer from the address on the receiver's network (not a
//! virtual adapter), and SSDP must be sent from that address too.

pub mod device;
pub mod didl;
pub mod live;
pub mod server;
pub mod soap;
pub mod ssdp;

mod renderer;

pub use device::{Device, Service};
pub use didl::TrackMeta;
pub use live::PcmSource;
pub use renderer::{PositionInfo, Renderer, TransportState};
pub use server::{FileServer, mime_for};

use std::net::{IpAddr, SocketAddr};

/// The local address the given host can reach us on (the interface routing to it).
pub fn local_ip_towards(remote: IpAddr) -> std::io::Result<IpAddr> {
    let sock = std::net::UdpSocket::bind("0.0.0.0:0")?;
    sock.connect(SocketAddr::new(remote, 9))?;
    Ok(sock.local_addr()?.ip())
}

/// `H:MM:SS` (also `H:MM:SS.fff`) as seconds; `None` for `NOT_IMPLEMENTED` or empty.
pub fn parse_time(t: &str) -> Option<f64> {
    let mut parts = t.trim().split(':');
    let h: f64 = parts.next()?.parse().ok()?;
    let m: f64 = parts.next()?.parse().ok()?;
    let s: f64 = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some(h * 3600.0 + m * 60.0 + s)
}

/// Seconds as `H:MM:SS`, the form Seek REL_TIME takes.
pub fn format_time(secs: f64) -> String {
    let s = secs.max(0.0).round() as u64;
    format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times() {
        assert_eq!(parse_time("0:03:25"), Some(205.0));
        assert_eq!(parse_time("01:00:00.500"), Some(3600.5));
        assert_eq!(parse_time("NOT_IMPLEMENTED"), None);
        assert_eq!(parse_time(""), None);
        assert_eq!(format_time(205.4), "0:03:25");
        assert_eq!(format_time(3725.0), "1:02:05");
    }
}
