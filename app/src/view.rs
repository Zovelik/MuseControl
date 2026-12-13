//! What the window shows, computed from the receiver's state. Free of Slint so it can be tested.

use crate::i18n::{fill, tr};
use std::collections::HashSet;

use amp::{AmpState, AudioSignal, BandKind, Capabilities, InputKind, Link, ModeFamily, Zone};
use onkyo::modes::Coding;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct View {
    /// 0 connecting, 1 connected, 2 lost, 3 taken by another application, 4 not found.
    pub link: i32,
    pub link_text: String,
    pub model: String,
    pub firmware: String,
    /// -1 unknown, 0 standby, 1 on.
    pub power: i32,
    /// In receiver steps, -1 unknown.
    pub volume: i32,
    pub volume_max: i32,
    /// Receiver steps per unit shown on the front panel.
    pub volume_scale: u16,
    pub muted: bool,
    pub input_name: String,
    /// Band of the zone's input, or "" when the input is not a tuner.
    pub band: String,
    pub frequency: String,
    pub needle: f32,
    pub station: String,
    /// The receiver reports a station name (RDS on FM).
    pub rds: bool,
    pub preset: i32,
    pub mode_id: String,
    pub mode_name: String,
    pub mode_family: String,
    /// Range of bass and treble, (0, 0) when the receiver has no tone controls.
    pub tone_min: i32,
    pub tone_max: i32,
    /// -1 unknown, 0 bypassed by the listening mode, 1 available.
    pub tone_available: i32,
    pub bass: Option<i8>,
    pub treble: Option<i8>,
    /// The zone's input code, "" when unknown.
    pub input_id: String,
    /// The incoming sound and picture, one line each ("" when the receiver says nothing).
    pub audio_line: String,
    pub video_line: String,
    /// Power of each zone, in the order of [`Lists::zones`]: -1 unknown, 0 standby, 1 on.
    pub zone_powers: Vec<i32>,
}

/// Which listening modes to offer: those the incoming sound allows, less those the
/// receiver refused with it; all of them when asked.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ModeFilter {
    pub coding: Option<Coding>,
    pub refused: HashSet<String>,
    pub all: bool,
}

impl ModeFilter {
    pub fn offers(&self, id: &str) -> bool {
        self.all
            || (self.coding.is_none_or(|c| onkyo::modes::available(id, c))
                && !self.refused.contains(&id.to_ascii_uppercase()))
    }
}

/// What identifies the incoming sound for the memory of refused modes.
pub fn signal_key(st: &AmpState) -> String {
    match &st.audio {
        Some(a) => format!("{}|{}|{}", a.port, a.format, a.channels),
        None => format!("input {}", st.main().input_id.unwrap_or_default()),
    }
}

/// An input as the Sources screen shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct InputItem {
    pub id: String,
    pub name: String,
    /// Its symbol ([`icon_path`]).
    pub icon: &'static str,
    pub zones: Vec<Zone>,
}

/// The symbol of an input kind: strokes in a 24-unit box, drawn by the window (as the
/// `Icons` of widgets.slint; symbols are never font glyphs).
pub fn icon_path(kind: InputKind) -> &'static str {
    const DISC: &str = "M 12 3 A 9 9 0 1 0 12 21 A 9 9 0 1 0 12 3 M 12 9.5 A 2.5 2.5 0 1 0 12 14.5 A 2.5 2.5 0 1 0 12 9.5";
    match kind {
        InputKind::Disc => DISC,
        InputKind::Cd => {
            "M 12 3 A 9 9 0 1 0 12 21 A 9 9 0 1 0 12 3 M 12 9.5 A 2.5 2.5 0 1 0 12 14.5 A 2.5 2.5 0 1 0 12 9.5 M 12 6 A 6 6 0 0 0 6 12"
        }
        InputKind::Game => {
            "M 7 7 L 17 7 A 5 5 0 0 1 18 17 L 15 15 L 9 15 L 6 17 A 5 5 0 0 1 7 7 Z M 8.5 9.5 L 8.5 12.5 M 7 11 L 10 11 M 15 10 L 15 10.5 M 17 12 L 17 12.5"
        }
        InputKind::Satellite => {
            "M 4 8 A 9 9 0 0 0 16 20 Z M 10 14 L 17 7 M 15 5 A 4 4 0 0 1 19 9 M 15 2 A 7 7 0 0 1 22 9"
        }
        InputKind::Streaming => "M 3 6 L 21 6 L 21 18 L 3 18 Z M 10 9 L 15 12 L 10 15 Z",
        InputKind::Pc => "M 3 4 L 21 4 L 21 16 L 3 16 Z M 8 20 L 16 20 M 12 16 L 12 20",
        InputKind::Aux => "M 12 2 L 12 8 M 9 8 L 15 8 L 15 15 L 9 15 Z M 12 15 L 12 22",
        InputKind::Tv => "M 3 7 L 21 7 L 21 18 L 3 18 Z M 9 21 L 15 21 M 8 3 L 12 7 L 16 3",
        InputKind::Phono => {
            "M 3 4 L 21 4 L 21 20 L 3 20 Z M 11 7 A 5 5 0 1 0 11 17 A 5 5 0 1 0 11 7 M 11 11.5 L 11 12.5 M 18 6 L 18 14 L 14 16"
        }
        InputKind::Tuner => {
            "M 3 9 L 3 18 Q 3 20 5 20 L 19 20 Q 21 20 21 18 L 21 9 Q 21 7 19 7 L 5 7 Q 3 7 3 9 Z M 7 3 L 17 7 M 6 11 L 11 11 M 6 14 L 11 14 M 6 17 L 11 17 M 13 13.5 A 3 3 0 1 0 19 13.5 A 3 3 0 1 0 13 13.5"
        }
        InputKind::Network => {
            "M 12 3 A 9 9 0 1 0 12 21 A 9 9 0 1 0 12 3 M 3 12 L 21 12 M 12 3 Q 6 12 12 21 M 12 3 Q 18 12 12 21"
        }
        InputKind::Bluetooth => "M 7 7 L 17 16 L 12 21 L 12 3 L 17 8 L 7 17",
        InputKind::Usb => {
            "M 12 2 L 12 17 M 9 5 L 12 2 L 15 5 M 12 14 L 7 11 L 7 8 M 12 11 L 17 8 L 17 6 M 12 21 A 2 2 0 1 0 12 17 A 2 2 0 1 0 12 21"
        }
        InputKind::FollowMain => "M 3 12 L 17 12 M 12 7 L 17 12 L 12 17 M 21 5 L 21 19",
        InputKind::Other => "M 4 4 L 20 4 L 20 20 L 4 20 Z M 4 12 L 14 12 M 10 8 L 14 12 L 10 16",
    }
}

/// The sound line of the display: "HDMI 1 · Dolby TrueHD · 48 kHz · 7.1 ch → 7.1.2 ch".
pub fn audio_line(a: &AudioSignal) -> String {
    let mut parts: Vec<&str> = [&a.port, &a.format, &a.rate, &a.channels]
        .into_iter()
        .map(|s| s.as_str())
        .filter(|s| !s.is_empty())
        .collect();
    let decoded = crate::i18n::tr("son décodé par la source");
    if parts.len() == 1 && a.format.is_empty() {
        parts.push(decoded.as_str());
    }
    let mut line = parts.join(" · ");
    if !a.output_channels.is_empty() {
        line.push_str(&format!(" → {}", a.output_channels));
    }
    line
}

/// A titled group of listening modes: id and name of each.
pub type ModeGroup = (String, Vec<(String, String)>);

/// The parts of the interface built from the capabilities: they change only when those do.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Lists {
    pub zones: Vec<(i32, String)>,
    pub bands: Vec<String>,
    /// Number, stored, name, detail.
    pub presets: Vec<(i32, bool, String, String)>,
    pub presets_used: i32,
    /// Title, then id and name of each mode: left column, then right column.
    pub mode_groups: [Vec<ModeGroup>; 2],
    pub quick_modes: Vec<(String, String)>,
    /// Modes left out for the incoming sound.
    pub hidden_modes: i32,
    pub inputs: Vec<InputItem>,
}

pub fn band_id(kind: BandKind) -> &'static str {
    match kind {
        BandKind::Fm => "FM",
        BandKind::Am => "AM",
        BandKind::Dab => "DAB",
    }
}

pub fn band_kind(id: &str) -> Option<BandKind> {
    match id {
        "FM" => Some(BandKind::Fm),
        "AM" => Some(BandKind::Am),
        "DAB" => Some(BandKind::Dab),
        _ => None,
    }
}

/// French names of the mode families, in the order they are shown, with their column.
const FAMILIES: [(&[ModeFamily], &str, usize); 6] = [
    (
        &[ModeFamily::Stereo, ModeFamily::Direct],
        "Direct et stéréo",
        0,
    ),
    (&[ModeFamily::Music], "Musique", 0),
    (&[ModeFamily::Movie], "Film / TV", 1),
    (&[ModeFamily::Game], "Jeu", 0),
    (&[ModeFamily::Thx], "THX", 1),
    (&[ModeFamily::Other], "Automatique et autres", 0),
];

fn family_name(family: ModeFamily) -> String {
    FAMILIES
        .iter()
        .find(|(fs, _, _)| fs.contains(&family))
        .map_or(String::new(), |(_, name, _)| crate::i18n::tr(name))
}

fn mhz(khz: u32) -> String {
    format!("{}.{:02}", khz / 1000, (khz % 1000) / 10)
}

pub fn lists(caps: &Capabilities, filter: &ModeFilter) -> Lists {
    let zones = caps
        .zones
        .iter()
        .map(|z| {
            let name = if z.zone == Zone::MAIN {
                crate::i18n::tr("Principale")
            } else {
                crate::i18n::fill("Zone {}", &[&z.zone.0])
            };
            (z.zone.0 as i32, name)
        })
        .collect();

    let tuner = caps.tuner.clone().unwrap_or_default();
    let mut bands: Vec<BandKind> = tuner.bands.iter().map(|b| b.kind).collect();
    bands.sort_by_key(|k| match k {
        BandKind::Fm => 0,
        BandKind::Dab => 1,
        BandKind::Am => 2,
    });
    let presets = (1..=tuner.preset_slots)
        .map(|n| match tuner.presets.iter().find(|p| p.number == n) {
            Some(p) => {
                let detail = match p.freq_khz {
                    Some(f) if p.band == BandKind::Fm => format!("FM {}", mhz(f)),
                    Some(f) => format!("{} {f}", band_id(p.band)),
                    None => band_id(p.band).to_owned(),
                };
                (n as i32, true, p.name.clone(), detail)
            }
            None => (n as i32, false, String::new(), String::new()),
        })
        .collect();

    let mut mode_groups: [Vec<_>; 2] = Default::default();
    let hidden_modes = caps
        .listening_modes
        .iter()
        .filter(|m| !filter.offers(&m.id))
        .count() as i32;
    for (fs, title, column) in FAMILIES {
        let modes: Vec<(String, String)> = caps
            .listening_modes
            .iter()
            .filter(|m| fs.contains(&m.family) && filter.offers(&m.id))
            .map(|m| (m.id.clone(), m.name.clone()))
            .collect();
        if !modes.is_empty() {
            mode_groups[column].push((tr(title), modes));
        }
    }

    let quick_modes = caps
        .mode_groups
        .iter()
        .map(|g| (g.id.clone(), family_name(g.family).to_owned()))
        .collect();

    let inputs = caps
        .inputs
        .iter()
        .map(|i| InputItem {
            id: i.id.clone(),
            name: i.name.clone(),
            icon: icon_path(i.kind),
            zones: i.zones.clone(),
        })
        .collect();

    Lists {
        hidden_modes,
        inputs,
        zones,
        bands: bands.into_iter().map(|b| band_id(b).to_owned()).collect(),
        presets_used: tuner.presets.len() as i32,
        presets,
        mode_groups,
        quick_modes,
    }
}

/// A volume in receiver steps as the front panel shows it, "--" when unknown.
pub fn volume_text(volume: i32, scale: u16) -> String {
    u16::try_from(volume).map_or_else(|_| "--".to_owned(), |v| amp::show_volume(v, scale))
}

pub fn view(st: &AmpState, zone: Zone, host: &str) -> View {
    let caps = &st.caps;
    let (link, link_text) = match &st.link {
        Link::Connecting => (0, fill("Connexion à {}…", &[&host])),
        Link::Connected => (1, fill("Connecté · {}", &[&host])),
        Link::Lost(why) => (2, fill("Connexion perdue ({})", &[why])),
        Link::Evicted => (3, tr("Une autre application a la main")),
        Link::NoAnswer => (5, fill("{} ne répond pas", &[&host])),
    };
    let z = st.zone(zone).cloned().unwrap_or_default();
    let input_id = z.input_id.clone().unwrap_or_default();
    let band = caps
        .tuner
        .as_ref()
        .and_then(|t| t.band_of_input(&input_id))
        .cloned();
    let freq = st.tuner.freq_khz;
    let needle = match (&band, freq) {
        (Some(b), Some(f)) if b.kind == BandKind::Fm => match b.range_khz {
            Some((lo, hi)) if hi > lo => ((f.clamp(lo, hi) - lo) as f32) / ((hi - lo) as f32),
            _ => -1.0,
        },
        _ => -1.0,
    };
    let preset = st.tuner.preset.unwrap_or(0);
    let preset_name = caps
        .tuner
        .as_ref()
        .and_then(|t| t.presets.iter().find(|p| p.number == preset))
        .filter(|p| band.as_ref().is_some_and(|b| b.kind == p.band))
        .map(|p| p.name.clone());
    let reported = st.tuner.station.clone().filter(|s| !s.trim().is_empty());
    let rds = reported.is_some();
    let station = reported.or(preset_name).unwrap_or_default();
    let mode = st
        .listening_mode
        .as_deref()
        .and_then(|id| caps.listening_mode(id));

    View {
        link,
        link_text,
        model: caps.model.clone(),
        firmware: caps.firmware.clone(),
        power: z.power.map_or(-1, i32::from),
        volume: z.volume.map_or(-1, i32::from),
        volume_max: caps.zone(zone).map_or(164, |c| c.volume_max as i32),
        volume_scale: caps.zone(zone).map_or(1, |c| c.volume_scale),
        muted: z.muted.unwrap_or(false),
        input_name: st.input_name(zone).unwrap_or_default(),
        band: band.as_ref().map_or("", |b| band_id(b.kind)).to_owned(),
        frequency: freq.map(mhz).unwrap_or_else(|| "--.--".to_owned()),
        needle,
        station,
        rds,
        preset: preset as i32,
        mode_id: st.listening_mode.clone().unwrap_or_default(),
        mode_name: st.listening_mode_name().unwrap_or_default(),
        mode_family: mode
            .map(|m| family_name(m.family).to_uppercase())
            .unwrap_or_default(),
        tone_min: caps.tone.map_or(0, |t| i32::from(t.min)),
        tone_max: caps.tone.map_or(0, |t| i32::from(t.max)),
        tone_available: st.tone.available.map_or(-1, i32::from),
        bass: st.tone.bass,
        treble: st.tone.treble,
        input_id,
        audio_line: st.audio.as_ref().map(audio_line).unwrap_or_default(),
        video_line: st
            .video
            .as_ref()
            .map(|v| {
                if v.port.eq_ignore_ascii_case("No Video") || v.resolution.is_empty() {
                    tr("Pas d'image")
                } else {
                    [&v.port, &v.resolution, &v.color, &v.depth]
                        .into_iter()
                        .filter(|s| !s.is_empty())
                        .map(|s| s.as_str())
                        .collect::<Vec<_>>()
                        .join(" · ")
                }
            })
            .unwrap_or_default(),
        zone_powers: caps
            .zones
            .iter()
            .map(|c| st.zone(c.zone).and_then(|z| z.power).map_or(-1, i32::from))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_family_names_are_translated() {
        for (_, name, _) in FAMILIES {
            assert!(crate::i18n::has_english(name), "{name}");
        }
    }
    use amp::{TunerState, ZoneState};

    fn caps() -> Capabilities {
        let xml = include_str!("../../crates/onkyo/fixtures/nri-tx-rz50.xml");
        let mut caps = Capabilities::default();
        onkyo::nri::parse(xml, &mut caps).unwrap();
        caps.listening_modes = onkyo::modes::all();
        caps
    }

    #[test]
    fn lists_follow_the_receiver_description() {
        let l = lists(&caps(), &ModeFilter::default());
        assert_eq!(l.zones[0], (1, "Principale".to_owned()));
        assert_eq!(l.bands, ["FM", "DAB"]);
        assert_eq!(l.presets.len(), 40);
        assert_eq!(l.presets_used, 4);
        assert_eq!(l.presets[2].3, "FM 93.30");
        assert!(!l.presets[10].1);
        let titles =
            |c: usize| -> Vec<&str> { l.mode_groups[c].iter().map(|g| g.0.as_str()).collect() };
        assert_eq!(
            titles(0),
            [
                "Direct et stéréo",
                "Musique",
                "Jeu",
                "Automatique et autres"
            ]
        );
        assert_eq!(titles(1), ["Film / TV", "THX"]);
        assert_eq!(l.mode_groups[1][1].1.len(), 10);
        let quick: Vec<&str> = l.quick_modes.iter().map(|q| q.1.as_str()).collect();
        assert_eq!(quick, ["Film / TV", "Musique", "Jeu", "THX"]);
    }

    #[test]
    fn fm_view_shows_frequency_needle_and_preset_name() {
        let st = AmpState {
            link: Link::Connected,
            caps: caps(),
            zones: vec![ZoneState {
                zone: Zone::MAIN,
                power: Some(true),
                volume: Some(40),
                muted: Some(false),
                input_id: Some("24".into()),
            }],
            listening_mode: Some("00".into()),
            tuner: TunerState {
                freq_khz: Some(93_300),
                preset: Some(3),
                station: None,
            },
            ..Default::default()
        };
        let v = view(&st, Zone::MAIN, "192.168.1.20");
        assert_eq!(v.band, "FM");
        assert_eq!(v.frequency, "93.30");
        assert_eq!(v.station, "RADIO C");
        assert!(!v.rds);
        assert!((v.needle - (5_800.0 / 20_500.0)).abs() < 1e-6);
        assert_eq!(v.power, 1);
        assert_eq!(v.volume_max, 164);
        assert_eq!(volume_text(v.volume, v.volume_scale), "20.0");
        assert_eq!(volume_text(v.volume_max, v.volume_scale), "82.0");
        assert_eq!(volume_text(-1, 2), "--");
        assert_eq!(v.mode_name, "Stereo");
        assert_eq!(v.mode_family, "DIRECT ET STÉRÉO");
        assert_eq!(v.link_text, "Connecté · 192.168.1.20");
        assert_eq!((v.tone_min, v.tone_max, v.tone_available), (-10, 10, -1));
    }

    #[test]
    fn modes_offered_for_the_incoming_sound() {
        let caps = caps();
        let all = lists(&caps, &ModeFilter::default());
        assert_eq!(all.hidden_modes, 0);
        let names = |l: &Lists| -> Vec<String> {
            l.mode_groups
                .iter()
                .flatten()
                .flat_map(|g| g.1.iter().map(|m| m.0.clone()))
                .collect()
        };
        // Dolby TrueHD: no DTS upmix.
        let mut f = ModeFilter {
            coding: Some(Coding::Dolby),
            ..Default::default()
        };
        let dolby = lists(&caps, &f);
        assert!(!names(&dolby).contains(&"82".to_owned()));
        assert!(names(&dolby).contains(&"80".to_owned()));
        assert_eq!(dolby.hidden_modes, 4);
        // A mode the receiver refused with this sound is left out too.
        f.refused.insert("0D".into());
        let refused = lists(&caps, &f);
        assert!(!names(&refused).contains(&"0D".to_owned()));
        assert_eq!(refused.hidden_modes, 5);
        // Unless all are asked for.
        f.all = true;
        assert_eq!(lists(&caps, &f).hidden_modes, 0);
    }

    #[test]
    fn inputs_and_signal_lines() {
        let l = lists(&caps(), &ModeFilter::default());
        let net = l.inputs.iter().find(|i| i.id == "2B").unwrap();
        assert_eq!(net.icon, icon_path(InputKind::Network));
        // "Source" (what the main zone plays) is offered to zones 2 and 3 only.
        let follow = l.inputs.iter().find(|i| i.id == "80").unwrap();
        assert_eq!(follow.zones, [Zone(2), Zone(3)]);
        let mut st = AmpState {
            caps: caps(),
            audio: Some(AudioSignal {
                port: "HDMI 1".into(),
                format: "Dolby TrueHD".into(),
                rate: "48 kHz".into(),
                channels: "7.1 ch".into(),
                output_channels: "7.1.2 ch".into(),
            }),
            ..Default::default()
        };
        st.zone_mut(Zone::MAIN).power = Some(true);
        st.zone_mut(Zone(3)).power = Some(false);
        let v = view(&st, Zone::MAIN, "x");
        assert_eq!(
            v.audio_line,
            "HDMI 1 · Dolby TrueHD · 48 kHz · 7.1 ch → 7.1.2 ch"
        );
        assert_eq!(v.zone_powers, [1, -1, 0]);
        st.audio = Some(AudioSignal {
            port: "NETWORK".into(),
            output_channels: "2.0 ch".into(),
            ..Default::default()
        });
        assert_eq!(
            view(&st, Zone::MAIN, "x").audio_line,
            "NETWORK · son décodé par la source → 2.0 ch"
        );
        assert_ne!(signal_key(&st), "input ");
    }

    #[test]
    fn non_tuner_input_has_no_band() {
        let mut st = AmpState {
            caps: caps(),
            ..Default::default()
        };
        st.zone_mut(Zone::MAIN).input_id = Some("2B".into());
        let v = view(&st, Zone::MAIN, "x");
        assert_eq!(v.band, "");
        assert_eq!(v.input_name, "NET");
        assert_eq!(v.needle, -1.0);
        assert_eq!(v.power, -1);
    }
}
