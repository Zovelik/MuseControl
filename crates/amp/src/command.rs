//! What the application can ask a receiver to do.

use crate::caps::Zone;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Power {
        zone: Zone,
        on: bool,
    },
    /// Absolute volume on the receiver's own scale (0 ..= `ZoneCaps::volume_max`).
    SetVolume {
        zone: Zone,
        level: u16,
    },
    StepVolume {
        zone: Zone,
        direction: Direction,
    },
    /// `None` toggles.
    Mute {
        zone: Zone,
        on: Option<bool>,
    },
    SelectInput {
        zone: Zone,
        input_id: String,
    },
    SetListeningMode {
        mode_id: String,
    },
    /// Next mode of a group, like pressing MOVIE on the remote.
    CycleListeningMode {
        group_id: String,
    },
    /// Selects the band's input if needed, then tunes.
    Tune {
        freq_khz: u32,
    },
    StepTuning {
        direction: Direction,
    },
    SelectPreset {
        number: u8,
    },
    StepPreset {
        direction: Direction,
    },
    /// Asks the receiver for its whole state again.
    Refresh,
    /// Reconnects, also after another application took the connection.
    Reconnect,
    /// A protocol message passed through as is, for debugging.
    Raw(String),
}
