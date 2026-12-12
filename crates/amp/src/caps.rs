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
    /// Highest volume value; the scale starts at 0.
    pub volume_max: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Input {
    /// Module-specific identifier (for Onkyo, the selector code such as `2B`).
    pub id: String,
    /// Name shown by the receiver, such as `NET` or `BD/DVD`.
    pub name: String,
    pub zones: Vec<Zone>,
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
