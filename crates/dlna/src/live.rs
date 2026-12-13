//! An endless live stream (the computer's sound) served as raw PCM: `audio/L16`, 16-bit
//! big-endian stereo, which the TX-RZ50 plays as a radio-like stream.
//!
//! The stream is paced by the clock: every few milliseconds it sends what real time
//! asks for, taken from the source, and silence when the source has nothing (nothing
//! playing, or the source late) — the renderer never starves and never stalls.

use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;

/// Stereo 16-bit samples, produced by a capture.
pub trait PcmSource: Send + Sync {
    /// Frames per second (44 100 or 48 000).
    fn rate(&self) -> u32;
    /// Moves up to `frames` stereo frames (2 samples each) into `out`.
    fn take(&self, frames: usize, out: &mut Vec<i16>);
    /// A new listener: drops what was waiting (it would only add delay).
    fn reset(&self);
}

/// Silence sent ahead of real time when a listener connects, so a late source
/// does not starve the renderer at once.
pub const PREBUFFER: Duration = Duration::from_millis(200);
const TICK: Duration = Duration::from_millis(10);

/// The MIME type of the stream at `rate`.
pub fn mime(rate: u32) -> String {
    format!("audio/L16;rate={rate};channels=2")
}

/// `contentFeatures.dlna.org` for a live stream: no seeking, streaming.
pub const LIVE_FEATURES: &str =
    "DLNA.ORG_OP=00;DLNA.ORG_CI=0;DLNA.ORG_FLAGS=01700000000000000000000000000000";

/// Big-endian bytes of the samples, padded with silence up to `frames` frames.
pub fn encode(samples: &[i16], frames: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(frames * 4);
    for s in samples.iter().take(frames * 2) {
        out.extend_from_slice(&s.to_be_bytes());
    }
    out.resize(frames * 4, 0);
    out
}

/// Answers a request for the live stream; for GET, streams until the listener leaves
/// or `alive` says the stream was stopped.
pub(crate) async fn serve(
    stream: &mut TcpStream,
    source: Arc<dyn PcmSource>,
    head_only: bool,
    alive: impl Fn() -> bool,
) -> std::io::Result<()> {
    let rate = source.rate();
    let resp = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nConnection: close\r\nCache-Control: no-cache\r\n\
         transferMode.dlna.org: Streaming\r\ncontentFeatures.dlna.org: {LIVE_FEATURES}\r\n\r\n",
        mime(rate)
    );
    stream.write_all(resp.as_bytes()).await?;
    if head_only {
        return Ok(());
    }
    source.reset();
    let t0 = Instant::now();
    let mut written: u64 = 0;
    let mut samples = Vec::new();
    let mut tick = tokio::time::interval(TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    while alive() {
        tick.tick().await;
        let due = ((t0.elapsed() + PREBUFFER).as_secs_f64() * f64::from(rate)) as u64;
        if due <= written {
            continue;
        }
        let frames = (due - written) as usize;
        samples.clear();
        // Nothing from the source in the prebuffer: it is silence by definition.
        if written > 0 {
            source.take(frames, &mut samples);
        }
        stream.write_all(&encode(&samples, frames)).await?;
        written = due;
    }
    stream.flush().await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn big_endian_and_padded() {
        assert_eq!(encode(&[1, -2], 2), vec![0, 1, 0xff, 0xfe, 0, 0, 0, 0]);
        // Never more than asked.
        assert_eq!(encode(&[1, 1, 1, 1], 1).len(), 4);
        assert_eq!(mime(48_000), "audio/L16;rate=48000;channels=2");
    }
}
