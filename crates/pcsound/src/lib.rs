//! The computer's sound, for the receiver: what Windows plays on an output (the default
//! one, or one chosen from [`outputs`]) is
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
    /// The stream's rate; it stays the same when the captured output changes.
    pub fn rate(&self) -> u32 {
        self.rate
    }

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

/// An output device of the computer (speakers, headphones, HDMI…).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    /// Windows' id for it, kept in the settings.
    pub id: String,
    /// The name Windows shows.
    pub name: String,
    /// Windows' default output.
    pub default: bool,
}

/// The active output devices, Windows' default one first (empty where the capture is
/// not available).
pub fn outputs() -> Vec<Output> {
    #[cfg(windows)]
    {
        wasapi::outputs().unwrap_or_default()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// A running capture; it stops when dropped.
pub struct Capture {
    feed: Arc<Feed>,
    #[cfg(windows)]
    inner: wasapi::Loopback,
}

impl Capture {
    /// Starts capturing what an output plays (`None`: Windows' default output).
    pub fn start(device_id: Option<&str>) -> anyhow::Result<Self> {
        #[cfg(windows)]
        {
            let (inner, feed) = wasapi::Loopback::start(device_id.map(str::to_owned), None)?;
            Ok(Self { feed, inner })
        }
        #[cfg(not(windows))]
        {
            let _ = device_id;
            anyhow::bail!("la capture du son n'est pas encore disponible sur ce système")
        }
    }

    /// Captures another output into the same feed: the stream goes on (with a moment
    /// of silence at most).
    pub fn switch(&mut self, device_id: Option<&str>) -> anyhow::Result<()> {
        #[cfg(windows)]
        {
            let (inner, _) =
                wasapi::Loopback::start(device_id.map(str::to_owned), Some(self.feed.clone()))?;
            // The old capture stops once the new one runs.
            self.inner = inner;
            Ok(())
        }
        #[cfg(not(windows))]
        {
            let _ = device_id;
            anyhow::bail!("la capture du son n'est pas encore disponible sur ce système")
        }
    }

    /// True when the chosen output was not there and Windows' default one is captured
    /// instead.
    pub fn fell_back(&self) -> bool {
        #[cfg(windows)]
        {
            self.inner.fell_back()
        }
        #[cfg(not(windows))]
        {
            false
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
        let outputs = super::outputs();
        for o in &outputs {
            eprintln!("{}{}", o.name, if o.default { " (défaut)" } else { "" });
        }
        assert!(outputs.first().is_some_and(|o| o.default));
        // Each one opens (the last one chosen by its id), and the capture moves from
        // one to another on the same feed.
        let last = outputs.last().unwrap();
        let mut c = super::Capture::start(Some(&last.id)).expect("chosen output");
        assert!(!c.fell_back());
        let feed = c.feed();
        c.switch(None).expect("switch to the default output");
        assert!(std::sync::Arc::ptr_eq(&feed, &c.feed()));
        let gone = super::Capture::start(Some("{not-a-device}")).expect("falls back");
        assert!(gone.fell_back());
        drop(gone);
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
