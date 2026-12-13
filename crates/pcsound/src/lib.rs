//! The computer's sound, for the receiver: what Windows plays on its default output is
//! captured (WASAPI loopback), turned into stereo 16-bit PCM and kept in a short
//! buffer that a live stream ([`dlna::live`]) takes from.
//!
//! - [`Feed`]: the buffer between the capture and the stream. It keeps at most
//!   [`MAX_BACKLOG`]: older sound is dropped rather than letting the delay grow.
//! - [`convert`]: samples of any mix format to stereo 16-bit, at 44.1 or 48 kHz.
//! - [`Capture::start`]: the capture itself (Windows; elsewhere it reports that it is
//!   not available yet).

pub mod convert;

#[cfg(windows)]
mod wasapi;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Most sound kept waiting for the stream; beyond it the oldest is dropped.
pub const MAX_BACKLOG: Duration = Duration::from_millis(250);

/// Stereo 16-bit samples between the capture and the stream.
pub struct Feed {
    rate: u32,
    samples: Mutex<VecDeque<i16>>,
}

impl Feed {
    pub fn new(rate: u32) -> Self {
        Self {
            rate,
            samples: Mutex::new(VecDeque::new()),
        }
    }

    /// Adds interleaved stereo samples; drops the oldest past [`MAX_BACKLOG`].
    pub fn push(&self, stereo: &[i16]) {
        let cap = (MAX_BACKLOG.as_secs_f64() * f64::from(self.rate)) as usize * 2;
        let mut q = self.samples.lock().unwrap();
        q.extend(stereo.iter().copied());
        let excess = q.len().saturating_sub(cap);
        // Whole frames only, so left and right never swap.
        q.drain(..excess + excess % 2);
    }

    /// Samples waiting (2 per frame).
    pub fn len(&self) -> usize {
        self.samples.lock().unwrap().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl dlna::PcmSource for Feed {
    fn rate(&self) -> u32 {
        self.rate
    }

    fn take(&self, frames: usize, out: &mut Vec<i16>) {
        let mut q = self.samples.lock().unwrap();
        let n = (frames * 2).min(q.len() - q.len() % 2);
        out.extend(q.drain(..n));
    }

    fn reset(&self) {
        self.samples.lock().unwrap().clear();
    }
}

/// A running capture; it stops when dropped.
pub struct Capture {
    feed: Arc<Feed>,
    #[cfg(windows)]
    _inner: wasapi::Loopback,
}

impl Capture {
    /// Starts capturing what the default output plays.
    pub fn start() -> anyhow::Result<Self> {
        #[cfg(windows)]
        {
            let (inner, feed) = wasapi::Loopback::start()?;
            Ok(Self {
                feed,
                _inner: inner,
            })
        }
        #[cfg(not(windows))]
        {
            anyhow::bail!("la capture du son n'est pas encore disponible sur ce système")
        }
    }

    /// What the stream takes from.
    pub fn feed(&self) -> Arc<Feed> {
        self.feed.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dlna::PcmSource;

    #[test]
    fn feed_keeps_whole_frames_and_bounded_delay() {
        let f = Feed::new(1000); // 250 ms = 250 frames = 500 samples
        f.push(&[1, 2, 3, 4]);
        let mut out = Vec::new();
        f.take(1, &mut out);
        assert_eq!(out, [1, 2]);
        out.clear();
        f.take(10, &mut out);
        assert_eq!(out, [3, 4], "only what is there");

        let many: Vec<i16> = (0..2000).collect();
        f.push(&many);
        assert_eq!(f.len(), 500);
        out.clear();
        f.take(1, &mut out);
        assert_eq!(out, [1500, 1501], "the newest sound is kept, frames intact");

        f.reset();
        assert!(f.is_empty());
    }
}

#[cfg(all(test, windows))]
mod device_tests {
    /// Opens the real default output in loopback (needs a sound device; nothing is
    /// played). Run with `cargo test -p pcsound -- --ignored`.
    #[test]
    #[ignore]
    fn captures_the_default_output() {
        let c = super::Capture::start().expect("capture starts");
        std::thread::sleep(std::time::Duration::from_millis(500));
        let f = c.feed();
        eprintln!(
            "rate {} Hz, {} samples waiting",
            dlna::PcmSource::rate(&*f),
            f.len()
        );
        assert!(matches!(dlna::PcmSource::rate(&*f), 44_100 | 48_000));
    }
}
