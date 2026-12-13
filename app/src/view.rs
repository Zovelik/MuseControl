//! What the window shows, computed from the receiver's state. Free of Slint so it can be tested.

use amp::{AmpState, BandKind, Capabilities, Link, ModeFamily, Zone};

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

fn family_name(family: ModeFamily) -> &'static str {
    FAMILIES
        .iter()
        .find(|(fs, _, _)| fs.contains(&family))
        .map_or("", |(_, name, _)| name)
}

fn mhz(khz: u32) -> String {
    format!("{}.{:02}", khz / 1000, (khz % 1000) / 10)
}

pub fn lists(caps: &Capabilities) -> Lists {
    let zones = caps
        .zones
        .iter()
        .map(|z| {
            let name = if z.zone == Zone::MAIN {
                "Principale".to_owned()
            } else {
                format!("Zone {}", z.zone.0)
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
    for (fs, title, column) in FAMILIES {
        let modes: Vec<(String, String)> = caps
            .listening_modes
            .iter()
            .filter(|m| fs.contains(&m.family))
            .map(|m| (m.id.clone(), m.name.clone()))
            .collect();
        if !modes.is_empty() {
            mode_groups[column].push((title.to_string(), modes));
        }
    }

    let quick_modes = caps
        .mode_groups
        .iter()
        .map(|g| (g.id.clone(), family_name(g.family).to_owned()))
        .collect();

    Lists {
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
        Link::Connecting => (0, format!("Connexion à {host}…")),
        Link::Connected => (1, format!("Connecté · {host}")),
        Link::Lost(why) => (2, format!("Connexion perdue ({why})")),
        Link::Evicted => (3, "Une autre application a la main".to_owned()),
        Link::NoAnswer => (5, format!("{host} ne répond pas")),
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
        let l = lists(&caps());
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
