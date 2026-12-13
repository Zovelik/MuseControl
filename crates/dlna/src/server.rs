//! A small HTTP server that hands local files (tracks, covers) to the renderer.
//!
//! Only files given to [`FileServer::serve`] can be read, each under an opaque number,
//! and the live stream given to [`FileServer::serve_live`] while it runs.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::didl::features;
use crate::live::{self, PcmSource};

/// MIME type of a track or picture from its extension.
pub fn mime_for(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "flac" => "audio/flac",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "m4a" => "audio/mp4",
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        _ => return None,
    })
}

#[derive(Default)]
struct Files {
    by_id: HashMap<u64, PathBuf>,
    by_path: HashMap<PathBuf, u64>,
    /// The live stream and its number (a new stream gets a new address).
    live: Option<(u64, Arc<dyn PcmSource>)>,
    live_count: u64,
}

#[derive(Clone)]
pub struct FileServer {
    addr: SocketAddr,
    files: Arc<Mutex<Files>>,
}

impl FileServer {
    /// Listens on `ip` (the address on the renderer's network), any free port.
    pub async fn start(ip: IpAddr) -> std::io::Result<Self> {
        let listener = TcpListener::bind(SocketAddr::new(ip, 0)).await?;
        let addr = listener.local_addr()?;
        let files: Arc<Mutex<Files>> = Arc::default();
        let shared = files.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let files = shared.clone();
                tokio::spawn(async move {
                    let _ = handle(stream, &files).await;
                });
            }
        });
        Ok(Self { addr, files })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// The address the file can be fetched at; `None` for an unknown file type.
    pub fn serve(&self, path: &Path) -> Option<String> {
        mime_for(path)?;
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        let mut f = self.files.lock().unwrap();
        let id = match f.by_path.get(path) {
            Some(id) => *id,
            None => {
                let id = f.by_id.len() as u64 + 1;
                f.by_id.insert(id, path.to_owned());
                f.by_path.insert(path.to_owned(), id);
                id
            }
        };
        Some(format!("http://{}/f/{id}.{ext}", self.addr))
    }

    /// Serves `source` as an endless stream; the address it can be fetched at. A
    /// listener of an earlier stream is cut off.
    pub fn serve_live(&self, source: Arc<dyn PcmSource>) -> String {
        let mut f = self.files.lock().unwrap();
        f.live_count += 1;
        let n = f.live_count;
        f.live = Some((n, source));
        format!("http://{}/live/{n}.pcm", self.addr)
    }

    /// Ends the live stream: its listeners are cut off.
    pub fn stop_live(&self) {
        self.files.lock().unwrap().live = None;
    }
}

fn live_lookup(files: &Mutex<Files>, url_path: &str) -> Option<(u64, Arc<dyn PcmSource>)> {
    let name = url_path.strip_prefix("/live/")?;
    let n: u64 = name.split('.').next()?.parse().ok()?;
    let f = files.lock().unwrap();
    f.live.as_ref().filter(|(k, _)| *k == n).cloned()
}

fn lookup(files: &Mutex<Files>, url_path: &str) -> Option<PathBuf> {
    let name = url_path.strip_prefix("/f/")?;
    let id: u64 = name.split('.').next()?.parse().ok()?;
    files.lock().unwrap().by_id.get(&id).cloned()
}

/// `bytes=a-b`, `bytes=a-`, `bytes=-n` as an inclusive range within `size`.
pub fn parse_range(r: &str, size: u64) -> Option<(u64, u64)> {
    let spec = r.strip_prefix("bytes=")?.split(',').next()?.trim();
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

async fn handle(mut stream: TcpStream, files: &Mutex<Files>) -> std::io::Result<()> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 2048];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = stream.read(&mut chunk).await?;
        if n == 0 || buf.len() > 32 * 1024 {
            return Ok(());
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let head = String::from_utf8_lossy(&buf).into_owned();
    let mut lines = head.lines();
    let request = lines.next().unwrap_or_default().to_owned();
    let range = lines
        .take_while(|l| !l.is_empty())
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("range"))
        .map(|(_, v)| v.trim().to_owned());
    let mut parts = request.split_whitespace();
    let method = parts.next().unwrap_or_default();
    let url_path = parts.next().unwrap_or_default();

    if let Some((n, source)) = live_lookup(files, url_path) {
        if method != "GET" && method != "HEAD" {
            return stream
                .write_all(b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await;
        }
        let alive = || {
            files
                .lock()
                .unwrap()
                .live
                .as_ref()
                .is_some_and(|(k, _)| *k == n)
        };
        return live::serve(&mut stream, source, method == "HEAD", alive).await;
    }
    let found = lookup(files, url_path);
    let (Some(path), true) = (found, method == "GET" || method == "HEAD") else {
        return stream
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await;
    };
    let mime = mime_for(&path).unwrap_or("application/octet-stream");
    let mut file = match tokio::fs::File::open(&path).await {
        Ok(f) => f,
        Err(_) => {
            return stream
                .write_all(
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await;
        }
    };
    let size = file.metadata().await?.len();
    let whole = (0, size.saturating_sub(1));
    let (start, end) = range
        .as_deref()
        .and_then(|r| parse_range(r, size))
        .unwrap_or(whole);
    let partial = range.is_some() && (start, end) != whole;
    let mut resp = format!(
        "HTTP/1.1 {}\r\nContent-Type: {mime}\r\nConnection: close\r\nAccept-Ranges: bytes\r\nContent-Length: {}\r\n",
        if partial {
            "206 Partial Content"
        } else {
            "200 OK"
        },
        if size == 0 { 0 } else { end + 1 - start },
    );
    if mime.starts_with("audio/") {
        resp += &format!(
            "transferMode.dlna.org: Streaming\r\ncontentFeatures.dlna.org: {}\r\n",
            features(mime)
        );
    } else {
        resp += "transferMode.dlna.org: Interactive\r\n";
    }
    if partial {
        resp += &format!("Content-Range: bytes {start}-{end}/{size}\r\n");
    }
    resp += "\r\n";
    stream.write_all(resp.as_bytes()).await?;
    if method == "HEAD" || size == 0 {
        return Ok(());
    }
    file.seek(std::io::SeekFrom::Start(start)).await?;
    let mut left = end + 1 - start;
    let mut buf = vec![0u8; 64 * 1024];
    while left > 0 {
        let n = file.read(&mut buf[..left.min(64 * 1024) as usize]).await?;
        if n == 0 {
            break;
        }
        stream.write_all(&buf[..n]).await?;
        left -= n as u64;
    }
    stream.flush().await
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
        assert_eq!(parse_range("bytes=200-", 100), None);
        assert_eq!(mime_for(Path::new("a/B.FLAC")), Some("audio/flac"));
        assert_eq!(mime_for(Path::new("a.txt")), None);
    }
}
