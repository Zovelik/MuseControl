//! Listening modes (LMD codes) and their names.
//!
//! Codes and names come from the 2014 Onkyo documents; the TX-RZ50 reports its current
//! mode with these codes. A code missing here is shown as "Mode xx".

use amp::{ListeningMode, ModeFamily};

const MODES: &[(&str, &str, ModeFamily)] = &[
    ("00", "Stereo", ModeFamily::Stereo),
    ("01", "Direct", ModeFamily::Direct),
    ("11", "Pure Direct", ModeFamily::Direct),
    ("0C", "All Ch Stereo", ModeFamily::Music),
    ("13", "Full Mono", ModeFamily::Music),
    ("0D", "Theater-Dimensional", ModeFamily::Movie),
    ("0F", "Mono", ModeFamily::Movie),
    ("40", "Straight Decode", ModeFamily::Movie),
    ("80", "Dolby Surround", ModeFamily::Movie),
    ("82", "DTS Neural:X", ModeFamily::Movie),
    ("03", "Game-RPG", ModeFamily::Game),
    ("05", "Game-Action", ModeFamily::Game),
    ("06", "Game-Rock", ModeFamily::Game),
    ("0E", "Game-Sports", ModeFamily::Game),
    ("04", "THX", ModeFamily::Thx),
    ("42", "THX Cinema", ModeFamily::Thx),
    ("44", "THX Music", ModeFamily::Thx),
    ("45", "THX Games", ModeFamily::Thx),
    ("84", "Dolby Surround THX Cinema", ModeFamily::Thx),
    ("85", "DTS Neural:X THX Cinema", ModeFamily::Thx),
    ("8B", "Dolby Surround THX Music", ModeFamily::Thx),
    ("8C", "DTS Neural:X THX Music", ModeFamily::Thx),
    ("89", "Dolby Surround THX Games", ModeFamily::Thx),
    ("8A", "DTS Neural:X THX Games", ModeFamily::Thx),
    ("FF", "Auto Surround", ModeFamily::Other),
];

pub fn all() -> Vec<ListeningMode> {
    MODES
        .iter()
        .map(|(id, name, family)| ListeningMode {
            id: (*id).into(),
            name: (*name).into(),
            family: *family,
        })
        .collect()
}
