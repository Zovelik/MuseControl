//! Translation between [`amp`] commands/state and eISCP messages.

use amp::{AmpState, AudioSignal, BandKind, Command, Direction, PlayStatus, VideoSignal, Zone};
use eiscp::Message;

use crate::nri;

/// eISCP command codes of one zone.
struct ZoneCodes {
    power: &'static str,
    volume: &'static str,
    mute: &'static str,
    input: &'static str,
}

fn zone_codes(zone: Zone) -> Option<ZoneCodes> {
    Some(match zone.0 {
        1 => ZoneCodes {
            power: "PWR",
            volume: "MVL",
            mute: "AMT",
            input: "SLI",
        },
        2 => ZoneCodes {
            power: "ZPW",
            volume: "ZVL",
            mute: "ZMT",
            input: "SLZ",
        },
        3 => ZoneCodes {
            power: "PW3",
            volume: "VL3",
            mute: "MT3",
            input: "SL3",
        },
        _ => return None,
    })
}

fn zone_of(code: &str) -> Option<(Zone, &'static str)> {
    for z in 1..=3 {
        let zc = zone_codes(Zone(z))?;
        for (c, kind) in [
            (zc.power, "power"),
            (zc.volume, "volume"),
            (zc.mute, "mute"),
            (zc.input, "input"),
        ] {
            if c == code {
                return Some((Zone(z), kind));
            }
        }
    }
    None
}

/// The receiver's settings the window shows (see docs/RECEIVER-SETTINGS.md).
pub const SETTINGS: [&str; 16] = [
    "DIM", "SLP", "LTN", "MOT", "RAS", "CTS", "DGF", "AVS", "DLC", "DCE", "SWL", "CTL", "CEC",
    "ARC", "HAO", "HDO",
];

/// Settings kept with the dock commands: answered with the network ones.
const NETWORK_SETTINGS: [&str; 1] = ["NSB"];

pub fn is_setting(code: &str) -> bool {
    SETTINGS.contains(&code) || NETWORK_SETTINGS.contains(&code)
}

/// Queries sent after connecting, and on `Command::Refresh`.
pub fn initial_queries() -> Vec<Message> {
    let mut codes = vec!["NRI"];
    for z in 1..=3 {
        let zc = zone_codes(Zone(z)).unwrap();
        codes.extend([zc.power, zc.volume, zc.mute, zc.input]);
    }
    codes.extend([
        "LMD", "TFR", "TUN", "PRS", "DSN", "NTI", "NAT", "NAL", "NST", "NTM", "IFA", "IFV",
    ]);
    codes.extend(SETTINGS);
    codes.extend(NETWORK_SETTINGS);
    codes.into_iter().map(|c| Message::new(c, "QSTN")).collect()
}

/// Queries to send after a message from the receiver: a new listening mode may lock or
/// free the tone controls, so their state is asked again; a new input (or mode) changes
/// the signal description.
pub fn follow_ups(msg: &Message) -> Vec<Message> {
    let code = msg.command.to_ascii_uppercase();
    if msg.param == "N/A" || msg.param == "QSTN" {
        return Vec::new();
    }
    match code.as_str() {
        "LMD" => vec![Message::new("TFR", "QSTN"), Message::new("IFA", "QSTN")],
        "SLI" => vec![Message::new("IFA", "QSTN"), Message::new("IFV", "QSTN")],
        _ => Vec::new(),
    }
}

/// The comma-separated fields of IFA or IFV, missing ones empty.
fn fields(p: &str) -> Vec<String> {
    let mut v: Vec<String> = p.split(',').map(|f| f.trim().to_owned()).collect();
    v.resize(v.len().max(8), String::new());
    v
}

/// A tone value as eISCP writes it: "00", "+5", "-A" (sign and one hex digit).
fn tone_param(v: i8) -> String {
    match v {
        0 => "00".into(),
        v if v > 0 => format!("+{:X}", v),
        v => format!("-{:X}", v.unsigned_abs()),
    }
}

fn parse_tone(p: &str) -> Option<i8> {
    if p == "00" {
        return Some(0);
    }
    let (sign, digits) = p.split_at(1);
    let n = i8::from_str_radix(digits, 16).ok()?;
    match sign {
        "+" => Some(n),
        "-" => Some(-n),
        _ => None,
    }
}

/// "B+5T+1": front bass +5, treble +1.
fn parse_tfr(p: &str) -> Option<(i8, i8)> {
    let rest = p.strip_prefix('B')?;
    let (b, t) = rest.split_once('T')?;
    Some((parse_tone(b)?, parse_tone(t)?))
}

fn dir(d: Direction) -> &'static str {
    match d {
        Direction::Up => "UP",
        Direction::Down => "DOWN",
    }
}

/// Messages for a command, given the current state.
pub fn encode(cmd: &Command, st: &AmpState) -> Result<Vec<Message>, String> {
    let zc =
        |zone: Zone| zone_codes(zone).ok_or_else(|| format!("zone {} is not supported", zone.0));
    Ok(match cmd {
        Command::Power { zone, on } => vec![Message::new(
            zc(*zone)?.power,
            if *on { "01" } else { "00" },
        )],
        Command::SetVolume { zone, level } => {
            let max = st.caps.zone(*zone).map_or(100, |z| z.volume_max);
            if *level > max {
                return Err(format!("volume {level} is above the maximum {max}"));
            }
            vec![Message::new(zc(*zone)?.volume, &format!("{level:02X}"))]
        }
        Command::StepVolume { zone, direction } => {
            vec![Message::new(zc(*zone)?.volume, dir(*direction))]
        }
        Command::Mute { zone, on } => {
            let p = match on {
                Some(true) => "01",
                Some(false) => "00",
                None => "TG",
            };
            vec![Message::new(zc(*zone)?.mute, p)]
        }
        Command::SelectInput { zone, input_id } => {
            vec![Message::new(zc(*zone)?.input, &input_id.to_uppercase())]
        }
        Command::SetListeningMode { mode_id } => vec![Message::new("LMD", &mode_id.to_uppercase())],
        Command::CycleListeningMode { group_id } => {
            vec![Message::new("LMD", &group_id.to_uppercase())]
        }
        Command::Tune { freq_khz } => {
            let (band, param) = if *freq_khz >= 30_000 {
                (BandKind::Fm, format!("{:05}", freq_khz / 10))
            } else {
                (BandKind::Am, format!("{freq_khz:05}"))
            };
            if let Some(b) = st.caps.tuner.as_ref().and_then(|t| t.band(band))
                && let Some((min, max)) = b.range_khz
                && !(min..=max).contains(freq_khz)
            {
                return Err(format!("{freq_khz} kHz is outside {min}..{max} kHz"));
            }
            let input = if band == BandKind::Fm {
                nri::FM_INPUT
            } else {
                nri::AM_INPUT
            };
            let mut out = Vec::new();
            if !st
                .main()
                .input_id
                .as_deref()
                .is_some_and(|i| i.eq_ignore_ascii_case(input))
            {
                out.push(Message::new("SLI", input));
            }
            out.push(Message::new("TUN", &param));
            out
        }
        Command::StepTuning { direction } => {
            let mut out = vec![Message::new("TUN", dir(*direction))];
            // On DAB, TUNUP/TUNDOWN only move a cursor in the station list on the
            // front panel; the on-screen Enter key tunes to the station under it.
            let on_dab = st.main().input_id.as_deref().is_some_and(|i| {
                st.caps
                    .tuner
                    .as_ref()
                    .and_then(|t| t.band_of_input(i))
                    .is_some_and(|b| b.kind == BandKind::Dab)
            });
            if on_dab {
                out.push(Message::new("OSD", "ENTER"));
            }
            out
        }
        Command::SelectPreset { number } => {
            let slots = st.caps.tuner.as_ref().map_or(40, |t| t.preset_slots.max(1));
            if *number == 0 || *number > slots {
                return Err(format!("preset {number} is outside 1..{slots}"));
            }
            // Recalling a preset needs its band's input selected first.
            let band = st.caps.tuner.as_ref().and_then(|t| {
                let p = t.presets.iter().find(|p| p.number == *number)?;
                t.band(p.band)
            });
            let mut out = Vec::new();
            if let Some(b) = band
                && !st
                    .main()
                    .input_id
                    .as_deref()
                    .is_some_and(|i| i.eq_ignore_ascii_case(&b.input_id))
            {
                out.push(Message::new("SLI", &b.input_id));
            }
            out.push(Message::new("PRS", &format!("{number:02X}")));
            out
        }
        Command::StepPreset { direction } => vec![Message::new("PRS", dir(*direction))],
        Command::StorePreset { number } => {
            let slots = st.caps.tuner.as_ref().map_or(40, |t| t.preset_slots.max(1));
            if *number == 0 || *number > slots {
                return Err(format!("preset {number} is outside 1..{slots}"));
            }
            // The names come from the description: ask for it again once stored.
            vec![
                Message::new("PRM", &format!("{number:02X}")),
                Message::new("NRI", "QSTN"),
            ]
        }
        Command::SetTone { bass, treble } => {
            let caps = st.caps.tone.ok_or("this receiver has no tone controls")?;
            let mut out = Vec::new();
            for (letter, v) in [("B", bass), ("T", treble)] {
                let Some(v) = *v else { continue };
                if !(caps.min..=caps.max).contains(&v) {
                    return Err(format!("tone {v} is outside {}..{}", caps.min, caps.max));
                }
                out.push(Message::new("TFR", &format!("{letter}{}", tone_param(v))));
            }
            out
        }
        Command::SetSetting { code, value } => {
            let code = code.to_uppercase();
            if !is_setting(&code) {
                return Err(format!("{code} is not a setting this window changes"));
            }
            let mut out = vec![Message::new(&code, value)];
            // Steps are answered with the new value only on some models.
            if value.eq_ignore_ascii_case("UP") || value.eq_ignore_ascii_case("DOWN") {
                out.push(Message::new(&code, "QSTN"));
            }
            out
        }
        Command::Refresh => initial_queries(),
        Command::Reconnect => Vec::new(),
        Command::Raw(text) => vec![Message::parse_compact(text).map_err(|e| e.to_string())?],
    })
}

fn hex_u16(p: &str) -> Option<u16> {
    u16::from_str_radix(p, 16).ok()
}

fn on_off(p: &str) -> Option<bool> {
    match p {
        "00" => Some(false),
        "01" => Some(true),
        _ => None,
    }
}

fn text(p: &str) -> Option<String> {
    let t = p.trim();
    (!t.is_empty()).then(|| t.to_owned())
}

/// `hh:mm:ss` or `mm:ss`; `--` parts mean unknown.
fn seconds(t: &str) -> Option<u32> {
    t.split(':').try_fold(0u32, |acc, part| {
        part.parse::<u32>().ok().map(|v| acc * 60 + v)
    })
}

/// Front panel text: hex-encoded bytes. Control characters (play icons...) become spaces.
pub fn decode_display(hex: &str) -> Option<String> {
    let bytes: Vec<u8> = (0..hex.len() / 2)
        .filter_map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok())
        .collect();
    let s: String = bytes
        .iter()
        .map(|&b| {
            if (0x20..0x7F).contains(&b) {
                b as char
            } else {
                ' '
            }
        })
        .collect();
    text(&s)
}

/// Updates the state from a received message. Returns true if anything changed.
pub fn apply(msg: &Message, st: &mut AmpState) -> bool {
    let before = st.clone();
    let p = msg.param.as_str();
    let code = msg.command.to_uppercase();
    if p == "N/A" {
        match code.as_str() {
            // Tone controls answer N/A while the listening mode bypasses them.
            "TFR" => st.tone.available = Some(false),
            // No signal description (standby, or nothing to describe).
            "IFA" => st.audio = None,
            "IFV" => st.video = None,
            _ => return false,
        }
        return *st != before;
    }
    if is_setting(&code) {
        st.settings.insert(code, p.to_uppercase());
        return *st != before;
    }
    if let Some((zone, kind)) = zone_of(&code) {
        let z = st.zone_mut(zone);
        match kind {
            "power" => z.power = on_off(p).or(z.power),
            "volume" => z.volume = hex_u16(p).or(z.volume),
            "mute" => z.muted = on_off(p).or(z.muted),
            _ => z.input_id = Some(p.to_uppercase()),
        }
        return *st != before;
    }
    match code.as_str() {
        "NRI" => {
            // An unreadable description keeps the capabilities known so far.
            let _ = nri::parse(p, &mut st.caps);
        }
        "LMD" => st.listening_mode = Some(p.to_uppercase()),
        "TFR" => {
            if let Some((bass, treble)) = parse_tfr(&p.to_uppercase()) {
                st.tone.bass = Some(bass);
                st.tone.treble = Some(treble);
                st.tone.available = Some(true);
            }
        }
        "TUN" => {
            st.tuner.freq_khz = p
                .parse::<u32>()
                .ok()
                .map(|n| if n >= 3_000 { n * 10 } else { n });
        }
        "PRS" => st.tuner.preset = u8::from_str_radix(p, 16).ok().filter(|n| *n > 0),
        "DSN" | "RDS" => st.tuner.station = text(p),
        "NTI" => st.now_playing.title = text(p),
        "NAT" => st.now_playing.artist = text(p),
        "NAL" => st.now_playing.album = text(p),
        "NFI" => st.now_playing.format = text(p),
        "NTM" => {
            let (pos, dur) = p.split_once('/').unwrap_or((p, ""));
            st.now_playing.position_s = seconds(pos);
            st.now_playing.duration_s = seconds(dur);
        }
        "NST" => {
            st.now_playing.status = match p.chars().next() {
                Some('P') => Some(PlayStatus::Playing),
                Some('p') => Some(PlayStatus::Paused),
                Some('F') => Some(PlayStatus::FastForward),
                Some('R') => Some(PlayStatus::Rewind),
                Some('S') | Some('E') => Some(PlayStatus::Stopped),
                _ => None,
            }
        }
        "FLD" => st.display = decode_display(p),
        "IFA" => {
            let f = fields(p);
            st.audio = Some(AudioSignal {
                port: f[0].clone(),
                format: f[1].clone(),
                rate: f[2].clone(),
                channels: f[3].clone(),
                output_channels: f[5].clone(),
            });
        }
        "IFV" => {
            let f = fields(p);
            st.video = Some(VideoSignal {
                port: f[0].clone(),
                resolution: f[1].clone(),
                color: f[2].clone(),
                depth: f[3].clone(),
                output_resolution: f[5].clone(),
            });
        }
        _ => return false,
    }
    *st != before
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(s: &str) -> Message {
        Message::parse_compact(s).unwrap()
    }

    fn rz50() -> AmpState {
        let mut st = AmpState::default();
        nri::parse(include_str!("../fixtures/nri-tx-rz50.xml"), &mut st.caps).unwrap();
        st.caps.listening_modes = crate::modes::all();
        st
    }

    #[test]
    fn applies_zone_messages() {
        let mut st = rz50();
        assert!(apply(&m("!1MVL28"), &mut st));
        assert!(apply(&m("!1ZVL50"), &mut st));
        assert!(apply(&m("!1SLI2b"), &mut st));
        assert!(apply(&m("!1PW301"), &mut st));
        assert!(!apply(&m("!1MVL28"), &mut st));
        assert!(!apply(&m("!1IFAN/A"), &mut st));
        assert_eq!(st.main().volume, Some(40));
        assert_eq!(st.zone(Zone(2)).unwrap().volume, Some(80));
        assert_eq!(st.zone(Zone(3)).unwrap().power, Some(true));
        assert_eq!(st.input_name(Zone::MAIN).as_deref(), Some("NET"));
    }

    #[test]
    fn applies_tuner_and_network_messages() {
        let mut st = rz50();
        apply(&m("!1TUN09330"), &mut st);
        apply(&m("!1PRS04"), &mut st);
        apply(&m("!1LMD0c"), &mut st);
        apply(&m("!1NTM00:01:05/00:04:35"), &mut st);
        apply(&m("!1NTM--:--:--/00:07:53"), &mut st);
        apply(&m("!1NSTP--1"), &mut st);
        apply(&m("!1NFIWAV/44.1kHz/16bit"), &mut st);
        apply(&m("!1FLD416972506C617920202020202020"), &mut st);
        assert_eq!(st.tuner.freq_khz, Some(93_300));
        assert_eq!(st.tuner.preset, Some(4));
        assert_eq!(st.listening_mode_name().as_deref(), Some("All Ch Stereo"));
        assert_eq!(st.now_playing.position_s, None);
        assert_eq!(st.now_playing.duration_s, Some(473));
        assert_eq!(st.now_playing.status, Some(PlayStatus::Playing));
        assert_eq!(st.display.as_deref(), Some("AirPlay"));
        assert_eq!(
            decode_display("1A303120547261636B3031202020").as_deref(),
            Some("01 Track01")
        );
    }

    #[test]
    fn encodes_commands() {
        let mut st = rz50();
        let enc = |c: Command, st: &AmpState| {
            encode(&c, st).map(|v| v.iter().map(|m| m.to_iscp()).collect::<Vec<_>>())
        };
        assert_eq!(
            enc(
                Command::SetVolume {
                    zone: Zone::MAIN,
                    level: 40
                },
                &st
            )
            .unwrap(),
            ["!1MVL28"]
        );
        assert!(
            enc(
                Command::SetVolume {
                    zone: Zone::MAIN,
                    // One step above 82.0 on the panel (MVL 164).
                    level: 165
                },
                &st
            )
            .is_err()
        );
        assert_eq!(
            enc(
                Command::Mute {
                    zone: Zone(2),
                    on: None
                },
                &st
            )
            .unwrap(),
            ["!1ZMTTG"]
        );
        assert_eq!(
            enc(Command::Tune { freq_khz: 93_300 }, &st).unwrap(),
            ["!1SLI24", "!1TUN09330"]
        );
        apply(&m("!1SLI24"), &mut st);
        assert_eq!(
            enc(Command::Tune { freq_khz: 105_100 }, &st).unwrap(),
            ["!1TUN10510"]
        );
        assert!(enc(Command::Tune { freq_khz: 120_000 }, &st).is_err());
        assert_eq!(
            enc(Command::SelectPreset { number: 3 }, &st).unwrap(),
            ["!1PRS03"]
        );
        assert_eq!(
            enc(Command::SelectPreset { number: 4 }, &st).unwrap(),
            ["!1SLI33", "!1PRS04"]
        );
        assert!(enc(Command::SelectPreset { number: 41 }, &st).is_err());
        assert_eq!(
            enc(
                Command::CycleListeningMode {
                    group_id: "music".into()
                },
                &st
            )
            .unwrap(),
            ["!1LMDMUSIC"]
        );
        assert_eq!(
            enc(Command::Raw("PWRQSTN".into()), &st).unwrap(),
            ["!1PWRQSTN"]
        );
    }

    #[test]
    fn tone_controls() {
        let mut st = rz50();
        assert!(apply(&m("!1TFRB+5T+1"), &mut st));
        assert_eq!(st.tone.bass, Some(5));
        assert_eq!(st.tone.treble, Some(1));
        assert_eq!(st.tone.available, Some(true));
        apply(&m("!1TFRB-AT00"), &mut st);
        assert_eq!((st.tone.bass, st.tone.treble), (Some(-10), Some(0)));
        assert!(apply(&m("!1TFRN/A"), &mut st));
        assert_eq!(st.tone.available, Some(false));

        let enc =
            |c: Command| encode(&c, &st).map(|v| v.iter().map(|m| m.to_iscp()).collect::<Vec<_>>());
        assert_eq!(
            enc(Command::SetTone {
                bass: Some(6),
                treble: Some(-10)
            })
            .unwrap(),
            ["!1TFRB+6", "!1TFRT-A"]
        );
        assert_eq!(
            enc(Command::SetTone {
                bass: None,
                treble: Some(0)
            })
            .unwrap(),
            ["!1TFRT00"]
        );
        assert!(
            enc(Command::SetTone {
                bass: Some(11),
                treble: None
            })
            .is_err()
        );
        assert_eq!(
            follow_ups(&m("!1LMD01"))
                .iter()
                .map(|m| m.to_iscp())
                .collect::<Vec<_>>(),
            ["!1TFRQSTN", "!1IFAQSTN"]
        );
        assert!(follow_ups(&m("!1LMDN/A")).is_empty());
        assert_eq!(follow_ups(&m("!1SLI10")).len(), 2);
    }

    #[test]
    fn settings() {
        let mut st = rz50();
        assert!(initial_queries().iter().any(|q| q.to_iscp() == "!1DIMQSTN"));
        assert!(apply(&m("!1DIM01"), &mut st));
        assert!(apply(&m("!1NSBON"), &mut st));
        assert_eq!(st.settings["DIM"], "01");
        assert_eq!(st.settings["NSB"], "ON");
        let set = |code: &str, value: &str| {
            encode(
                &Command::SetSetting {
                    code: code.into(),
                    value: value.into(),
                },
                &st,
            )
            .map(|v| v.iter().map(|m| m.to_iscp()).collect::<Vec<_>>())
        };
        assert_eq!(set("dim", "02").unwrap(), ["!1DIM02"]);
        assert_eq!(set("AVS", "UP").unwrap(), ["!1AVSUP", "!1AVSQSTN"]);
        assert!(set("PWR", "00").is_err(), "power is not a setting");
        // A refused change leaves the setting as it was.
        assert!(apply(&m("!1SWL000"), &mut st));
        assert!(!apply(&m("!1SWLN/A"), &mut st));
        assert_eq!(st.settings["SWL"], "000");
    }

    #[test]
    fn signal_descriptions() {
        let mut st = rz50();
        assert!(apply(
            &m("!1IFAHDMI 1,Dolby TrueHD,48 kHz,7.1 ch,Dolby Surround,7.1.2 ch,"),
            &mut st
        ));
        let a = st.audio.clone().unwrap();
        assert_eq!(
            (a.port.as_str(), a.format.as_str()),
            ("HDMI 1", "Dolby TrueHD")
        );
        assert_eq!(
            (a.rate.as_str(), a.output_channels.as_str()),
            ("48 kHz", "7.1.2 ch")
        );
        assert_eq!(a.channel_count(), Some(8));
        // As the real receiver answers on NET: no format.
        assert!(apply(
            &m("!1IFANETWORK,,,,Dolby Audio - Surr,2.0 ch,"),
            &mut st
        ));
        assert_eq!(st.audio.as_ref().unwrap().format, "");
        assert!(apply(
            &m("!1IFVNo Video,Unknown,,24bit,MAIN,Unknown,,24bit,,,"),
            &mut st
        ));
        assert_eq!(st.video.as_ref().unwrap().port, "No Video");
        assert!(apply(&m("!1IFAN/A"), &mut st));
        assert!(st.audio.is_none());
    }

    #[test]
    fn store_preset_then_reload_the_names() {
        let st = rz50();
        let msgs = encode(&Command::StorePreset { number: 12 }, &st).unwrap();
        let msgs: Vec<String> = msgs.iter().map(|m| m.to_iscp()).collect();
        assert_eq!(msgs, ["!1PRM0C", "!1NRIQSTN"]);
        assert!(encode(&Command::StorePreset { number: 41 }, &st).is_err());
        assert!(encode(&Command::StorePreset { number: 0 }, &st).is_err());
    }

    #[test]
    fn dab_steps_through_the_station_list() {
        let mut st = rz50();
        let enc = |st: &AmpState| {
            encode(
                &Command::StepTuning {
                    direction: Direction::Up,
                },
                st,
            )
            .unwrap()
            .iter()
            .map(|m| m.to_iscp())
            .collect::<Vec<_>>()
        };
        apply(&m("!1SLI24"), &mut st);
        assert_eq!(enc(&st), ["!1TUNUP"]);
        apply(&m("!1SLI33"), &mut st);
        assert_eq!(enc(&st), ["!1TUNUP", "!1OSDENTER"]);
    }
}
