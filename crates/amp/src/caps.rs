//! What a receiver can do, as announced by its module. The interface is built from this.

/// A zone: 1 is the main room, 2 and 3 the other rooms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Zone(pub u8);

impl Zone {
    pub const MAIN: Zone = Zone(1);
}

impl Default for Zone {
    fn default() -> Self {
        Self::MAIN
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Capabilities {
    pub model: String,
    pub firmware: String,
    pub zones: Vec<ZoneCaps>,
    pub inputs: Vec<Input>,
    pub listening_modes: Vec<ListeningMode>,
    /// Buttons that cycle through a family of modes, like the remote's MOVIE or MUSIC keys.
    pub mode_groups: Vec<ModeGroup>,
    pub tuner: Option<TunerCaps>,
    /// Bass and treble of the front speakers, when the receiver has them.
    pub tone: Option<ToneCaps>,
}

/// Range of the bass and treble controls, in the receiver's steps (0 is flat).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToneCaps {
    pub min: i8,
    pub max: i8,
}

impl Capabilities {
    pub fn zone(&self, zone: Zone) -> Option<&ZoneCaps> {
        self.zones.iter().find(|z| z.zone == zone)
    }

    pub fn input(&self, id: &str) -> Option<&Input> {
        self.inputs.iter().find(|i| i.id.eq_ignore_ascii_case(id))
    }

    pub fn listening_mode(&self, id: &str) -> Option<&ListeningMode> {
        self.listening_modes
            .iter()
            .find(|m| m.id.eq_ignore_ascii_case(id))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZoneCaps {
    pub zone: Zone,
    pub name: String,
    /// Highest volume value the application may send, in the receiver's own steps;
    /// the scale starts at 0.
    pub volume_max: u16,
    /// Receiver steps per unit shown on its front panel: 2 when it counts in half
    /// steps (the panel shows 36.0 for 72), 1 otherwise.
    pub volume_scale: u16,
}

impl ZoneCaps {
    /// A volume as the front panel shows it.
    pub fn show_volume(&self, level: u16) -> String {
        show_volume(level, self.volume_scale)
    }

    /// Reads a volume written as the front panel shows it ("36", "21.5") and returns it
    /// in receiver steps. None when it is not a number or falls between two steps.
    pub fn parse_volume(&self, text: &str) -> Option<u16> {
        let steps = self.parse_volume_change(text)?;
        u16::try_from(steps).ok()
    }

    /// Reads a signed change written in front-panel units ("+3", "-0.5") and returns it
    /// in receiver steps.
    pub fn parse_volume_change(&self, text: &str) -> Option<i32> {
        let scale = f64::from(self.volume_scale.max(1));
        let value: f64 = text.trim().parse().ok()?;
        let steps = value * scale;
        (steps.is_finite() && steps.fract() == 0.0 && steps.abs() <= 10_000.0)
            .then_some(steps as i32)
    }
}

/// A volume in receiver steps as the front panel shows it: "36.0", "21.5" in half steps.
pub fn show_volume(level: u16, scale: u16) -> String {
    match scale {
        2 => format!("{}.{}", level / 2, if level % 2 == 1 { 5 } else { 0 }),
        s if s > 2 => format!("{:.2}", f64::from(level) / f64::from(s)),
        _ => level.to_string(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Input {
    /// Module-specific identifier (for Onkyo, the selector code such as `2B`).
    pub id: String,
    /// Name shown by the receiver, such as `NET` or `BD/DVD` (renamed by the user on
    /// the receiver, when they did).
    pub name: String,
    pub zones: Vec<Zone>,
    /// What kind of device is plugged in, for its symbol.
    pub kind: InputKind,
}

/// The kind of an input, for its symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum InputKind {
    Disc,
    Game,
    Satellite,
    Streaming,
    Pc,
    Aux,
    Cd,
    Tv,
    Phono,
    Tuner,
    Network,
    Bluetooth,
    Usb,
    /// Another zone plays what the main zone plays.
    FollowMain,
    #[default]
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModeFamily {
    Stereo,
    Direct,
    Movie,
    Music,
    Game,
    Thx,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListeningMode {
    pub id: String,
    pub name: String,
    pub family: ModeFamily,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModeGroup {
    pub id: String,
    pub name: String,
    pub family: ModeFamily,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BandKind {
    Fm,
    Am,
    Dab,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Band {
    pub kind: BandKind,
    /// The input that selects this band.
    pub input_id: String,
    /// Frequency range in kHz; `None` for DAB, which has no frequency to tune.
    pub range_khz: Option<(u32, u32)>,
    pub step_khz: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preset {
    pub number: u8,
    pub name: String,
    pub band: BandKind,
    pub freq_khz: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TunerCaps {
    pub bands: Vec<Band>,
    /// Stored presets only (empty slots are left out).
    pub presets: Vec<Preset>,
    /// Number of preset slots.
    pub preset_slots: u8,
}

impl TunerCaps {
    pub fn band(&self, kind: BandKind) -> Option<&Band> {
        self.bands.iter().find(|b| b.kind == kind)
    }

    pub fn band_of_input(&self, input_id: &str) -> Option<&Band> {
        self.bands
            .iter()
            .find(|b| b.input_id.eq_ignore_ascii_case(input_id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn half_steps() -> ZoneCaps {
        ZoneCaps {
            zone: Zone::MAIN,
            name: "Main".into(),
            volume_max: 82,
            volume_scale: 2,
        }
    }

    #[test]
    fn volume_as_the_front_panel_shows_it() {
        let z = half_steps();
        assert_eq!(z.show_volume(72), "36.0");
        assert_eq!(z.show_volume(43), "21.5");
        assert_eq!(show_volume(40, 1), "40");
        assert_eq!(z.parse_volume("36"), Some(72));
        assert_eq!(z.parse_volume("21.5"), Some(43));
        assert_eq!(z.parse_volume("21.3"), None);
        assert_eq!(z.parse_volume("-1"), None);
        assert_eq!(z.parse_volume("abc"), None);
        assert_eq!(z.parse_volume_change("+3"), Some(6));
        assert_eq!(z.parse_volume_change("-0.5"), Some(-1));
    }
}
