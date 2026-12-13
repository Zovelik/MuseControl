//! The receiver's state as last reported. `None` means "not known yet".

use std::collections::BTreeMap;

use crate::caps::{Capabilities, Zone};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Link {
    #[default]
    Connecting,
    Connected,
    /// The connection dropped; the module retries on its own.
    Lost(String),
    /// The receiver accepts the connection but has never answered on it (its network
    /// module is stuck or asleep); the module retries on its own.
    NoAnswer,
    /// Another application took the connection (the receiver serves one at a time).
    /// The module waits for a command or `Reconnect` before taking it back.
    Evicted,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ZoneState {
    pub zone: Zone,
    pub power: Option<bool>,
    pub volume: Option<u16>,
    pub muted: Option<bool>,
    pub input_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TunerState {
    pub freq_khz: Option<u32>,
    pub preset: Option<u8>,
    /// Station name (RDS or DAB) when the receiver reports one.
    pub station: Option<String>,
}

/// Bass and treble of the front speakers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToneState {
    pub bass: Option<i8>,
    pub treble: Option<i8>,
    /// False while the listening mode bypasses tone controls (Direct, Pure Direct).
    pub available: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayStatus {
    Stopped,
    Playing,
    Paused,
    FastForward,
    Rewind,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NowPlaying {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub position_s: Option<u32>,
    pub duration_s: Option<u32>,
    pub status: Option<PlayStatus>,
    /// Format of the network stream, such as `FLAC/96kHz/24bit`.
    pub format: Option<String>,
}

/// The sound arriving at the selected input, as the receiver describes it. Empty
/// strings where it says nothing (no signal, or a network input).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AudioSignal {
    /// The connector, such as `HDMI 1`, `NETWORK`, `ANALOG`.
    pub port: String,
    /// `PCM`, `Dolby TrueHD`, `DTS-HD Master Audio`…
    pub format: String,
    /// `48 kHz`…
    pub rate: String,
    /// `2.0 ch`, `7.1 ch`…
    pub channels: String,
    /// What the speakers get, `5.1.2 ch`…
    pub output_channels: String,
}

impl AudioSignal {
    /// Channels of the incoming sound, from `7.1 ch` (7 + 1); None when not said.
    pub fn channel_count(&self) -> Option<u32> {
        let t = self.channels.trim().trim_end_matches("ch").trim();
        let mut total = 0;
        for part in t.split('.') {
            total += part.trim().parse::<u32>().ok()?;
        }
        (total > 0).then_some(total)
    }
}

/// The picture arriving at the selected input.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VideoSignal {
    pub port: String,
    /// `3840 x 2160p 60 Hz`, `No Video`…
    pub resolution: String,
    pub color: String,
    pub depth: String,
    pub output_resolution: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AmpState {
    pub link: Link,
    pub caps: Capabilities,
    pub zones: Vec<ZoneState>,
    pub listening_mode: Option<String>,
    pub tuner: TunerState,
    pub tone: ToneState,
    pub now_playing: NowPlaying,
    /// Front panel text.
    pub display: Option<String>,
    /// Sound and picture at the main zone's input, when the receiver says.
    pub audio: Option<AudioSignal>,
    pub video: Option<VideoSignal>,
    /// Settings of the receiver (dimmer, sleep timer, HDMI…), by protocol code, as the
    /// receiver last gave them; a setting it does not have is absent.
    pub settings: BTreeMap<String, String>,
}

impl AmpState {
    pub fn zone(&self, zone: Zone) -> Option<&ZoneState> {
        self.zones.iter().find(|z| z.zone == zone)
    }

    /// The zone's state, created on first use.
    pub fn zone_mut(&mut self, zone: Zone) -> &mut ZoneState {
        if let Some(i) = self.zones.iter().position(|z| z.zone == zone) {
            return &mut self.zones[i];
        }
        self.zones.push(ZoneState {
            zone,
            ..Default::default()
        });
        self.zones.sort_by_key(|z| z.zone);
        let i = self.zones.iter().position(|z| z.zone == zone).unwrap();
        &mut self.zones[i]
    }

    pub fn main(&self) -> ZoneState {
        self.zone(Zone::MAIN).cloned().unwrap_or_default()
    }

    pub fn input_name(&self, zone: Zone) -> Option<String> {
        let id = self.zone(zone)?.input_id.as_deref()?;
        Some(
            self.caps
                .input(id)
                .map_or_else(|| id.to_owned(), |i| i.name.clone()),
        )
    }

    pub fn listening_mode_name(&self) -> Option<String> {
        let id = self.listening_mode.as_deref()?;
        Some(
            self.caps
                .listening_mode(id)
                .map_or_else(|| format!("Mode {id}"), |m| m.name.clone()),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channels_counted() {
        let a = |c: &str| AudioSignal {
            channels: c.into(),
            ..Default::default()
        };
        assert_eq!(a("7.1 ch").channel_count(), Some(8));
        assert_eq!(a("2.0 ch").channel_count(), Some(2));
        assert_eq!(a("").channel_count(), None);
    }

    #[test]
    fn zone_mut_keeps_zones_sorted() {
        let mut s = AmpState::default();
        s.zone_mut(Zone(3)).volume = Some(10);
        s.zone_mut(Zone::MAIN).volume = Some(40);
        s.zone_mut(Zone(3)).muted = Some(true);
        let zones: Vec<u8> = s.zones.iter().map(|z| z.zone.0).collect();
        assert_eq!(zones, [1, 3]);
        assert_eq!(s.zone(Zone(3)).unwrap().volume, Some(10));
        assert_eq!(s.main().volume, Some(40));
    }
}
