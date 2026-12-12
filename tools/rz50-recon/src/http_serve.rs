//! Minimal HTTP server for the DLNA tests: one file (with or without length) and a live
//! PCM stream paced in real time. Every request is reported, headers included: what the
//! receiver asks for is part of the reconnaissance.

use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use anyhow::Result;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::UnboundedSender;

pub const RATE: u32 = 44_100;
pub const CHANNELS: u16 = 2;
const PREBUFFER: Duration = Duration::from_millis(200);
const FIRST_BEEP: Duration = Duration::from_secs(2);
const BEEP_LEN: Duration = Duration::from_millis(150);

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
pub enum LiveFormat {
    /// RIFF/WAV header then little-endian PCM, no length.
    Wav,
    /// Raw big-endian PCM (audio/L16), the DLNA reference format.
    L16,
}

impl LiveFormat {
    pub fn mime(self) -> String {
        match self {
            Self::Wav => "audio/wav".into(),
            Self::L16 => format!("audio/L16;rate={RATE};channels={CHANNELS}"),
        }
    }
    pub fn path(self) -> &'static str {
        match self {
            Self::Wav => "/live.wav",
            Self::L16 => "/live.pcm",
        }
    }
}

#[derive(Clone)]
pub enum Content {
    File {
        path: PathBuf,
        mime: String,
        no_length: bool,
    },
    Live {
        format: LiveFormat,
        every: Duration,
    },
}

pub enum Event {
    Log(String),
    /// A beep was handed to the network at `at`.
    Beep {
        conn: u32,
        n: u32,
        at: Instant,
    },
}

pub struct Server {
    pub addr: SocketAddr,
    pub url_path: String,
}

/// Binds on `local_ip:port` and serves `content` at the returned path.
pub async fn start(
    local_ip: IpAddr,
    port: u16,
    content: Content,
    events: UnboundedSender<Event>,
) -> Result<Server> {
    let listener = TcpListener::bind(SocketAddr::new(local_ip, port)).await?;
    let addr = listener.local_addr()?;
    let url_path = match &content {
        Content::File { path, .. } => {
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("bin")
                .to_lowercase();
            format!("/media/track.{ext}")
        }
        Content::Live { format, .. } => format.path().to_owned(),
    };
    let served = url_path.clone();
    let counter = Arc::new(AtomicU32::new(0));
    tokio::spawn(async move {
        loop {
            let Ok((stream, peer)) = listener.accept().await else {
                return;
            };
            let id = counter.fetch_add(1, Ordering::Relaxed) + 1;
            let (content, events, served) = (content.clone(), events.clone(), served.clone());
            tokio::spawn(async move {
                if let Err(e) = handle(stream, peer, id, &served, &content, &events).await {
                    let _ = events.send(Event::Log(format!("[http #{id}] ended: {e}")));
                }
            });
        }
    });
    Ok(Server { addr, url_path })
}

async fn handle(
    mut stream: TcpStream,
    peer: SocketAddr,
    id: u32,
    served: &str,
    content: &Content,
    events: &UnboundedSender<Event>,
) -> Result<()> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 2048];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = stream.read(&mut chunk).await?;
        if n == 0 || buf.len() > 32 * 1024 {
            return Ok(());
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let head = String::from_utf8_lossy(&buf).to_string();
    let head = head.split("\r\n\r\n").next().unwrap_or_default().to_owned();
    let mut lines = head.lines();
    let request = lines.next().unwrap_or_default().to_owned();
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| {
            l.split_once(':')
                .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_owned()))
        })
        .collect();
    let header = |name: &str| {
        headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
    };
    let _ = events.send(Event::Log(format!(
        "[http #{id}] {peer} {request} | {}",
        headers
            .iter()
            .map(|(k, v)| format!("{k}: {v}"))
            .collect::<Vec<_>>()
            .join(" | ")
    )));

    let mut parts = request.split_whitespace();
    let method = parts.next().unwrap_or_default();
    let path = parts.next().unwrap_or_default();
    if path != served || !(method == "GET" || method == "HEAD") {
        stream
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await?;
        return Ok(());
    }
    let head_only = method == "HEAD";
    match content {
        Content::File {
            path,
            mime,
            no_length,
        } => {
            serve_file(
                &mut stream,
                id,
                path,
                mime,
                *no_length,
                header("range"),
                head_only,
                events,
            )
            .await
        }
        Content::Live { format, every } => {
            serve_live(&mut stream, id, *format, *every, head_only, events).await
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn serve_file(
    stream: &mut TcpStream,
    id: u32,
    path: &PathBuf,
    mime: &str,
    no_length: bool,
    range: Option<String>,
    head_only: bool,
    events: &UnboundedSender<Event>,
) -> Result<()> {
    let mut file = tokio::fs::File::open(path).await?;
    let size = file.metadata().await?.len();
    let (start, end) = match (&range, no_length) {
        (Some(r), false) => parse_range(r, size).unwrap_or((0, size.saturating_sub(1))),
        _ => (0, size.saturating_sub(1)),
    };
    let partial = range.is_some() && !no_length && (start, end) != (0, size.saturating_sub(1));
    let mut resp = format!(
        "HTTP/1.1 {}\r\nContent-Type: {mime}\r\nConnection: close\r\n\
         transferMode.dlna.org: Streaming\r\n\
         contentFeatures.dlna.org: DLNA.ORG_OP={};DLNA.ORG_CI=0;DLNA.ORG_FLAGS=01700000000000000000000000000000\r\n",
        if partial {
            "206 Partial Content"
        } else {
            "200 OK"
        },
        if no_length { "00" } else { "01" },
    );
    if no_length {
        resp += "Transfer-Encoding: chunked\r\n";
    } else {
        resp += &format!(
            "Accept-Ranges: bytes\r\nContent-Length: {}\r\n",
            end + 1 - start
        );
        if partial {
            resp += &format!("Content-Range: bytes {start}-{end}/{size}\r\n");
        }
    }
    resp += "\r\n";
    stream.write_all(resp.as_bytes()).await?;
    if head_only {
        return Ok(());
    }
    use tokio::io::AsyncSeekExt;
    file.seek(std::io::SeekFrom::Start(start)).await?;
    let mut left = end + 1 - start;
    let mut buf = vec![0u8; 64 * 1024];
    let t0 = Instant::now();
    while left > 0 {
        let n = file.read(&mut buf[..left.min(64 * 1024) as usize]).await?;
        if n == 0 {
            break;
        }
        if no_length {
            stream.write_all(format!("{n:x}\r\n").as_bytes()).await?;
            stream.write_all(&buf[..n]).await?;
            stream.write_all(b"\r\n").await?;
        } else {
            stream.write_all(&buf[..n]).await?;
        }
        left -= n as u64;
    }
    if no_length {
        stream.write_all(b"0\r\n\r\n").await?;
    }
    let _ = events.send(Event::Log(format!(
        "[http #{id}] sent bytes {start}-{end} of {size} in {:.1} s",
        t0.elapsed().as_secs_f32()
    )));
    Ok(())
}

fn parse_range(r: &str, size: u64) -> Option<(u64, u64)> {
    let spec = r.strip_prefix("bytes=")?.split(',').next()?;
    let (a, b) = spec.split_once('-')?;
    let last = size.checked_sub(1)?;
    if a.is_empty() {
        let n: u64 = b.parse().ok()?;
        return Some((size.saturating_sub(n), last));
    }
    let start: u64 = a.parse().ok()?;
    let end = if b.is_empty() {
        last
    } else {
        b.parse::<u64>().ok()?.min(last)
    };
    (start <= end).then_some((start, end))
}

async fn serve_live(
    stream: &mut TcpStream,
    id: u32,
    format: LiveFormat,
    every: Duration,
    head_only: bool,
    events: &UnboundedSender<Event>,
) -> Result<()> {
    let resp = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nConnection: close\r\n\
         transferMode.dlna.org: Streaming\r\n\
         contentFeatures.dlna.org: DLNA.ORG_OP=00;DLNA.ORG_CI=0;DLNA.ORG_FLAGS=01700000000000000000000000000000\r\n\r\n",
        format.mime()
    );
    stream.write_all(resp.as_bytes()).await?;
    if head_only {
        return Ok(());
    }
    if let LiveFormat::Wav = format {
        stream.write_all(&wav_header()).await?;
    }
    let t0 = Instant::now();
    let mut written: u64 = 0; // frames
    let rate = RATE as u64;
    let every_frames = (every.as_secs_f64() * rate as f64) as u64;
    let first = (FIRST_BEEP.as_secs_f64() * rate as f64) as u64;
    let beep_frames = (BEEP_LEN.as_secs_f64() * rate as f64) as u64;
    let mut beep_n = 0u32;
    let mut tick = tokio::time::interval(Duration::from_millis(10));
    loop {
        tick.tick().await;
        let due = ((t0.elapsed() + PREBUFFER).as_secs_f64() * rate as f64) as u64;
        if due <= written {
            continue;
        }
        let mut pcm = Vec::with_capacity(((due - written) * 4) as usize);
        let mut beep_started = false;
        for f in written..due {
            let in_beep = f >= first && (f - first) % every_frames < beep_frames;
            if f >= first && (f - first).is_multiple_of(every_frames) {
                beep_started = true;
            }
            let s: i16 = if in_beep {
                let t = (f - first) % every_frames;
                let v = (2.0 * std::f64::consts::PI * 1000.0 * t as f64 / rate as f64).sin();
                (v * 0.25 * i16::MAX as f64) as i16
            } else {
                0
            };
            let bytes = match format {
                LiveFormat::Wav => s.to_le_bytes(),
                LiveFormat::L16 => s.to_be_bytes(),
            };
            for _ in 0..CHANNELS {
                pcm.extend_from_slice(&bytes);
            }
        }
        stream.write_all(&pcm).await?;
        if beep_started {
            beep_n += 1;
            // The beep sits PREBUFFER ahead of real time in the data just written.
            let _ = events.send(Event::Beep {
                conn: id,
                n: beep_n,
                at: Instant::now() + PREBUFFER,
            });
        }
        written = due;
    }
}

fn wav_header() -> Vec<u8> {
    let byte_rate = RATE * CHANNELS as u32 * 2;
    let mut h = Vec::with_capacity(44);
    h.extend_from_slice(b"RIFF");
    h.extend_from_slice(&u32::MAX.to_le_bytes()); // unknown length
    h.extend_from_slice(b"WAVEfmt ");
    h.extend_from_slice(&16u32.to_le_bytes());
    h.extend_from_slice(&1u16.to_le_bytes()); // PCM
    h.extend_from_slice(&CHANNELS.to_le_bytes());
    h.extend_from_slice(&RATE.to_le_bytes());
    h.extend_from_slice(&byte_rate.to_le_bytes());
    h.extend_from_slice(&(CHANNELS * 2).to_le_bytes());
    h.extend_from_slice(&16u16.to_le_bytes());
    h.extend_from_slice(b"data");
    h.extend_from_slice(&(u32::MAX - 36).to_le_bytes());
    h
}

/// The local address the receiver can reach us on (the interface routing to it).
pub fn local_ip_towards(remote: IpAddr) -> Result<IpAddr> {
    let sock = std::net::UdpSocket::bind("0.0.0.0:0")?;
    sock.connect(SocketAddr::new(remote, 9))?;
    Ok(sock.local_addr()?.ip())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges() {
        assert_eq!(parse_range("bytes=0-", 100), Some((0, 99)));
        assert_eq!(parse_range("bytes=10-19", 100), Some((10, 19)));
        assert_eq!(parse_range("bytes=-10", 100), Some((90, 99)));
        assert_eq!(parse_range("bytes=50-500", 100), Some((50, 99)));
        assert_eq!(parse_range("bytes=60-10", 100), None);
    }

    #[test]
    fn wav_header_is_44_bytes() {
        assert_eq!(wav_header().len(), 44);
    }
}
