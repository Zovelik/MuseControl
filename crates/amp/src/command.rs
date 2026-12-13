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
    /// Stores the station being received in a preset slot (1 ..= `preset_slots`),
    /// replacing what the slot held, then reloads the preset list.
    StorePreset {
        number: u8,
    },
    /// Bass and/or treble of the front speakers, within `Capabilities::tone`;
    /// `None` leaves that control as it is.
    SetTone {
        bass: Option<i8>,
        treble: Option<i8>,
    },
    /// Changes one of `AmpState::settings`: `value` as the receiver writes it
    /// ("01", "OFF", "UP"…).
    SetSetting {
        code: String,
        value: String,
    },
    /// Asks the receiver for its whole state again.
    Refresh,
    /// Reconnects, also after another application took the connection.
    Reconnect,
    /// A protocol message passed through as is, for debugging.
    Raw(String),
}
