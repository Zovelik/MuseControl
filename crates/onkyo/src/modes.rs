//! Listening modes (LMD codes) and their names.
//!
//! Codes and names come from the 2014 Onkyo documents; the TX-RZ50 reports its current
//! mode with these codes. A code missing here is shown as "Mode xx".

use amp::{AudioSignal, ListeningMode, ModeFamily};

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

/// How the incoming sound is coded, as far as the listening modes care.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Coding {
    /// PCM, analog, or a decoded stream (network, Bluetooth, tuner), with its channels.
    Pcm {
        channels: u32,
    },
    Dolby,
    Dts,
}

/// What the receiver says of the incoming sound, as a coding; None when it says nothing
/// to go by (standby, no signal, an unknown format).
pub fn coding(a: &AudioSignal) -> Option<Coding> {
    let f = a.format.to_ascii_lowercase();
    let port = a.port.to_ascii_lowercase();
    if f.contains("dts") {
        return Some(Coding::Dts);
    }
    if f.contains("dolby") || f.contains("truehd") || f.contains("atmos") || f.starts_with("dd") {
        return Some(Coding::Dolby);
    }
    if f.contains("pcm") || f.contains("analog") || f.contains("dsd") {
        return Some(Coding::Pcm {
            channels: a.channel_count().unwrap_or(2),
        });
    }
    // Inputs that hand the receiver decoded stereo, described without a format.
    let stereo_ports = [
        "network",
        "net",
        "bluetooth",
        "usb",
        "tuner",
        "fm",
        "dab",
        "analog",
        "phono",
    ];
    if f.is_empty() && stereo_ports.iter().any(|p| port.starts_with(p)) {
        return Some(Coding::Pcm { channels: 2 });
    }
    None
}

/// Whether a listening mode can be chosen for sound coded so (after the TX-RZ50's
/// manual: Dolby and DTS upmixers each take only their own formats and PCM; Straight
/// Decode needs more than two channels). Modes not listed here are always offered.
pub fn available(mode_id: &str, coding: Coding) -> bool {
    let id = mode_id.to_ascii_uppercase();
    let dolby_upmix = matches!(id.as_str(), "80" | "84" | "8B" | "89");
    let dts_upmix = matches!(id.as_str(), "82" | "85" | "8C" | "8A");
    match coding {
        Coding::Dolby => !dts_upmix,
        Coding::Dts => !dolby_upmix,
        Coding::Pcm { channels } => id != "40" || channels > 2,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sig(port: &str, format: &str, channels: &str) -> AudioSignal {
        AudioSignal {
            port: port.into(),
            format: format.into(),
            channels: channels.into(),
            ..Default::default()
        }
    }

    #[test]
    fn modes_follow_the_incoming_sound() {
        let truehd = coding(&sig("HDMI 1", "Dolby TrueHD", "7.1 ch")).unwrap();
        assert_eq!(truehd, Coding::Dolby);
        assert!(available("80", truehd));
        assert!(!available("82", truehd), "no DTS upmix on Dolby");
        let dts = coding(&sig("HDMI 1", "DTS-HD Master Audio", "5.1 ch")).unwrap();
        assert!(!available("80", dts) && available("82", dts));
        let net = coding(&sig("NETWORK", "", "")).unwrap();
        assert_eq!(net, Coding::Pcm { channels: 2 });
        assert!(!available("40", net), "Straight Decode needs more channels");
        assert!(available("80", net) && available("82", net) && available("00", net));
        let multi = coding(&sig("HDMI 2", "Multich PCM", "5.1 ch")).unwrap();
        assert!(available("40", multi));
        assert_eq!(
            coding(&sig("HDMI 1", "", "")),
            None,
            "no signal: nothing known"
        );
    }
}
