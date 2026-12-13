//! A simulated TX-RZ50, for tests and for working on the interface without the receiver.
//!
//! It reproduces what the reconnaissance found on the real one: it answers queries with
//! its state, echoes every change, describes itself with the recorded NRI, and only the
//! newest connection is served (older ones stay open but get no answer).

use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use eiscp::{FrameDecoder, Message};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, mpsc};

/// The description recorded on a real TX-RZ50.
pub const TX_RZ50_NRI: &str = include_str!("../fixtures/nri-tx-rz50.xml");

const FM_RANGE: (u32, u32) = (87_500, 108_000);
const FM_STEP: u32 = 50;
/// In MVL steps: 82.0 on the front panel, counted in half steps.
const VOLUME_MAX: u16 = 164;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimState {
    pub power: [bool; 3],
    pub volume: [u16; 3],
    pub muted: [bool; 3],
    pub input: [String; 3],
    pub listening_mode: String,
    pub freq_khz: u32,
    pub preset: u8,
    /// FM presets: number and frequency.
    pub fm_presets: Vec<(u8, u32)>,
    /// DAB services, the one tuned, and the cursor of the list on the front panel.
    pub dab_stations: Vec<String>,
    pub dab_station: usize,
    pub dab_cursor: usize,
    /// Front bass and treble, -10..=10.
    pub bass: i8,
    pub treble: i8,
    /// The settings of the real receiver (docs/RECEIVER-SETTINGS.md), by code.
    pub settings: std::collections::BTreeMap<String, String>,
}

impl Default for SimState {
    fn default() -> Self {
        Self {
            power: [true, false, false],
            volume: [40, 80, 80],
            muted: [false; 3],
            input: ["2B".into(), "80".into(), "80".into()],
            listening_mode: "00".into(),
            freq_khz: 93_300,
            preset: 3,
            fm_presets: vec![(3, 93_300)],
            dab_stations: vec!["FIP".into(), "HOT".into(), "FUN DAB".into()],
            dab_station: 0,
            dab_cursor: 0,
            settings: [
                ("DIM", "00"),
                ("SLP", "OFF"),
                ("LTN", "00"),
                ("MOT", "01"),
                ("RAS", "00"),
                ("CTS", "00"),
                ("DGF", "03"),
                ("AVS", "0000"),
                ("DLC", "00"),
                ("DCE", "00"),
                ("SWL", "000"),
                ("CTL", "000"),
                ("CEC", "01"),
                ("ARC", "01"),
                ("HAO", "02"),
                ("HDO", "01"),
                ("NSB", "ON"),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect(),
            bass: 5,
            treble: 1,
        }
    }
}

pub struct SimReceiver {
    addr: SocketAddr,
    state: Arc<Mutex<SimState>>,
    log: broadcast::Sender<String>,
}

impl SimReceiver {
    /// Listens on `bind` (port 0 picks a free one).
    pub async fn start(bind: SocketAddr) -> std::io::Result<Self> {
        let listener = TcpListener::bind(bind).await?;
        let addr = listener.local_addr()?;
        let state = Arc::new(Mutex::new(SimState::default()));
        let (log, _) = broadcast::channel(1024);
        let active = Arc::new(AtomicU64::new(0));
        let (st, lg) = (state.clone(), log.clone());
        tokio::spawn(async move {
            let mut next_id = 0u64;
            while let Ok((stream, peer)) = listener.accept().await {
                next_id += 1;
                let id = next_id;
                active.store(id, Ordering::SeqCst);
                let _ = lg.send(format!(
                    "connection #{id} from {peer}; earlier ones go silent"
                ));
                tokio::spawn(serve(stream, id, active.clone(), st.clone(), lg.clone()));
            }
        });
        Ok(Self { addr, state, log })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn state(&self) -> SimState {
        self.state.lock().unwrap().clone()
    }

    pub fn set_state(&self, f: impl FnOnce(&mut SimState)) {
        f(&mut self.state.lock().unwrap());
    }

    /// Every message received and sent, for display or tests.
    pub fn log(&self) -> broadcast::Receiver<String> {
        self.log.subscribe()
    }
}

async fn serve(
    stream: tokio::net::TcpStream,
    id: u64,
    active: Arc<AtomicU64>,
    state: Arc<Mutex<SimState>>,
    log: broadcast::Sender<String>,
) {
    let (mut rd, mut wr) = stream.into_split();
    let (tx, mut rx) = mpsc::unbounded_channel::<Message>();
    tokio::spawn(async move {
        while let Some(m) = rx.recv().await {
            if wr.write_all(&m.encode()).await.is_err() {
                return;
            }
        }
    });
    let mut dec = FrameDecoder::new();
    let mut buf = [0u8; 4096];
    loop {
        let n = match rd.read(&mut buf).await {
            Ok(0) | Err(_) => return,
            Ok(n) => n,
        };
        dec.push(&buf[..n]);
        while let Ok(Some(msg)) = dec.next_frame() {
            if active.load(Ordering::SeqCst) != id {
                let _ = log.send(format!("#{id} (silent) -> {msg}"));
                continue;
            }
            let _ = log.send(format!("#{id} -> {msg}"));
            let replies = handle(&msg, &mut state.lock().unwrap());
            for r in replies {
                let _ = log.send(format!("#{id} <- {r}"));
                let _ = tx.send(r);
            }
        }
    }
}

fn hex2(n: u16) -> String {
    format!("{n:02X}")
}

fn zone_index(code: &str) -> Option<(usize, &'static str)> {
    const CODES: [[&str; 4]; 3] = [
        ["PWR", "MVL", "AMT", "SLI"],
        ["ZPW", "ZVL", "ZMT", "SLZ"],
        ["PW3", "VL3", "MT3", "SL3"],
    ];
    for (z, codes) in CODES.iter().enumerate() {
        for (k, kind) in codes.iter().zip(["power", "volume", "mute", "input"]) {
            if *k == code {
                return Some((z, kind));
            }
        }
    }
    None
}

/// The sound each input of the simulator receives: connector, format, rate, channels.
fn sim_signal(input: &str) -> (&'static str, &'static str, &'static str, &'static str) {
    match input {
        "10" => ("HDMI 1", "Dolby TrueHD", "48 kHz", "7.1 ch"),
        "02" => ("HDMI 2", "PCM", "48 kHz", "2.0 ch"),
        "01" => ("HDMI 3", "DTS-HD Master Audio", "48 kHz", "5.1 ch"),
        "11" => ("HDMI 4", "Dolby Digital Plus", "48 kHz", "5.1 ch"),
        "12" => ("HDMI ARC", "Dolby Digital", "48 kHz", "5.1 ch"),
        "23" => ("COAXIAL", "PCM", "44.1 kHz", "2.0 ch"),
        "05" | "03" | "22" => ("ANALOG", "", "", ""),
        "24" | "33" => ("TUNER", "", "", ""),
        "2E" => ("BLUETOOTH", "", "", ""),
        _ => ("NETWORK", "", "", ""),
    }
}

fn sim_audio(s: &SimState) -> String {
    let (port, format, rate, channels) = sim_signal(&s.input[0]);
    let out = if s.listening_mode == "00" {
        "2.0 ch"
    } else {
        "7.1.2 ch"
    };
    format!(
        "{port},{format},{rate},{channels},Mode {},{out},",
        s.listening_mode
    )
}

fn sim_video(input: &str) -> String {
    match input {
        "10" | "11" | "01" => "HDMI 1,3840 x 2160p 24 Hz,YCbCr 4:2:0,10bit,MAIN,3840 x 2160p 24 Hz,YCbCr 4:2:0,10bit,,,".into(),
        "02" => "HDMI 2,3840 x 2160p 120 Hz,RGB,10bit,MAIN,3840 x 2160p 120 Hz,RGB,10bit,,,".into(),
        _ => "No Video,Unknown,,24bit,MAIN,Unknown,,24bit,,,".into(),
    }
}

/// Whether the simulator takes a listening mode with the sound of `input`: what the
/// availability table allows, except Theater-Dimensional on the Blu-ray player, which it
/// refuses (to try the window's memory of refused modes).
fn sim_accepts(mode: &str, input: &str) -> bool {
    let (port, format, rate, channels) = sim_signal(input);
    if input == "10" && mode == "0D" {
        return false;
    }
    let sig = amp::AudioSignal {
        port: port.into(),
        format: format.into(),
        rate: rate.into(),
        channels: channels.into(),
        output_channels: String::new(),
    };
    crate::modes::coding(&sig).is_none_or(|c| crate::modes::available(mode, c))
}

/// A setting's new value, None when refused: levels refuse changes in Stereo (as the
/// real receiver does with no centre or subwoofer playing); A/V sync steps by 5 ms.
fn sim_setting(code: &str, asked: &str, now: &str, mode: &str) -> Option<String> {
    let step = match asked {
        "UP" => 1,
        "DOWN" => -1,
        v => return Some(v.to_owned()),
    };
    let signed = |v: &str| -> i32 {
        let (sign, digits) = v.split_at(1);
        let n = i32::from_str_radix(digits, 16).unwrap_or(0);
        if sign == "-" { -n } else { n }
    };
    match code {
        "AVS" => {
            let ms = (now
                .trim_start_matches(['+', '0'])
                .parse::<i32>()
                .unwrap_or(0)
                + 5 * step)
                .clamp(0, 500);
            Some(if ms == 0 {
                "0000".into()
            } else {
                format!("+{ms:03}")
            })
        }
        "SWL" | "CTL" if mode == "00" => None,
        "SWL" | "CTL" => {
            let v = (signed(now) + step).clamp(-24, 24);
            Some(match v {
                0 => "000".into(),
                v if v > 0 => format!("+{v:02X}"),
                v => format!("-{:02X}", -v),
            })
        }
        _ => None,
    }
}

fn tun(khz: u32) -> Message {
    Message::new("TUN", &format!("{:05}", khz / 10))
}

/// The receiver's answers to one message.
fn handle(msg: &Message, s: &mut SimState) -> Vec<Message> {
    let code = msg.command.to_uppercase();
    let p = msg.param.to_uppercase();
    let q = p == "QSTN";
    if let Some((z, kind)) = zone_index(&code) {
        match kind {
            "power" => {
                if !q {
                    s.power[z] = p == "01";
                }
                return vec![Message::new(&code, if s.power[z] { "01" } else { "00" })];
            }
            "volume" => {
                let v = &mut s.volume[z];
                match p.as_str() {
                    "QSTN" => {}
                    "UP" | "UP1" => *v = (*v + 1).min(VOLUME_MAX),
                    "DOWN" | "DOWN1" => *v = v.saturating_sub(1),
                    _ => match u16::from_str_radix(&p, 16) {
                        Ok(n) if n <= VOLUME_MAX => *v = n,
                        _ => return vec![Message::new(&code, "N/A")],
                    },
                }
                return vec![Message::new(&code, &hex2(*v))];
            }
            "mute" => {
                match p.as_str() {
                    "QSTN" => {}
                    "TG" => s.muted[z] = !s.muted[z],
                    _ => s.muted[z] = p == "01",
                }
                return vec![Message::new(&code, if s.muted[z] { "01" } else { "00" })];
            }
            _ => {
                if !q {
                    s.input[z] = p;
                }
                return vec![Message::new(&code, &s.input[z])];
            }
        }
    }
    match (code.as_str(), q) {
        ("NRI", true) => vec![Message::new("NRI", TX_RZ50_NRI)],
        ("LMD", _) => {
            if !q {
                let asked: String = match p.as_str() {
                    "MOVIE" => "80".into(),
                    "MUSIC" => "0C".into(),
                    "GAME" => "03".into(),
                    "THX" => "04".into(),
                    _ => p,
                };
                if !sim_accepts(&asked, &s.input[0]) {
                    return vec![Message::new("LMD", "N/A")];
                }
                s.listening_mode = asked;
            }
            vec![Message::new("LMD", &s.listening_mode)]
        }
        (c, _) if s.settings.contains_key(c) => {
            if !q {
                match sim_setting(c, &p, &s.settings[c], &s.listening_mode) {
                    Some(v) => {
                        s.settings.insert(c.to_owned(), v);
                    }
                    None => return vec![Message::new(c, "N/A")],
                }
            }
            vec![Message::new(c, &s.settings[c])]
        }
        ("IFA", true) if s.power[0] => vec![Message::new("IFA", &sim_audio(s))],
        ("IFV", true) if s.power[0] => vec![Message::new("IFV", &sim_video(&s.input[0]))],
        ("IFA" | "IFV", true) => vec![Message::new(&code, "N/A")],
        ("TUN", _) if s.input[0] == "33" => {
            // DAB: the receiver answers no frequency; UP/DOWN move the list cursor.
            let n = s.dab_stations.len().max(1);
            match p.as_str() {
                "UP" => s.dab_cursor = (s.dab_cursor + 1) % n,
                "DOWN" => s.dab_cursor = (s.dab_cursor + n - 1) % n,
                _ => {}
            }
            vec![Message::new("TUN", "")]
        }
        ("OSD", false) if p == "ENTER" && s.input[0] == "33" => {
            s.dab_station = s.dab_cursor;
            s.preset = 0;
            vec![
                Message::new("DSN", &s.dab_stations[s.dab_station]),
                Message::new("PRS", "00"),
            ]
        }
        ("DSN", true) => match s.input[0].as_str() {
            "33" => vec![Message::new("DSN", &s.dab_stations[s.dab_station])],
            _ => vec![Message::new("DSN", "N/A")],
        },
        ("TUN", _) => {
            if s.input[0] != "24" {
                return vec![Message::new("TUN", "")];
            }
            match p.as_str() {
                "QSTN" => {}
                "UP" => {
                    s.freq_khz = if s.freq_khz + FM_STEP > FM_RANGE.1 {
                        FM_RANGE.0
                    } else {
                        s.freq_khz + FM_STEP
                    }
                }
                "DOWN" => {
                    s.freq_khz = if s.freq_khz < FM_RANGE.0 + FM_STEP {
                        FM_RANGE.1
                    } else {
                        s.freq_khz - FM_STEP
                    }
                }
                _ => match p.parse::<u32>() {
                    Ok(n) if (FM_RANGE.0..=FM_RANGE.1).contains(&(n * 10)) => s.freq_khz = n * 10,
                    _ => return vec![Message::new("TUN", "N/A")],
                },
            }
            if !q {
                s.preset = s
                    .fm_presets
                    .iter()
                    .find(|(_, f)| *f == s.freq_khz)
                    .map_or(0, |(n, _)| *n);
                return vec![tun(s.freq_khz), Message::new("PRS", &hex2(s.preset as u16))];
            }
            vec![tun(s.freq_khz)]
        }
        ("PRS", _) => {
            match p.as_str() {
                "QSTN" => {}
                "UP" => s.preset = s.preset % 40 + 1,
                "DOWN" => s.preset = if s.preset <= 1 { 40 } else { s.preset - 1 },
                _ => match u8::from_str_radix(&p, 16) {
                    Ok(n) if (1..=40).contains(&n) => s.preset = n,
                    _ => return vec![Message::new("PRS", "N/A")],
                },
            }
            let mut out = vec![Message::new("PRS", &hex2(s.preset as u16))];
            if !q && let Some((_, f)) = s.fm_presets.iter().find(|(n, _)| *n == s.preset) {
                s.freq_khz = *f;
                out.push(tun(s.freq_khz));
            }
            out
        }
        ("TFR", _) => {
            // Direct and Pure Direct bypass the tone controls.
            if matches!(s.listening_mode.as_str(), "01" | "11") {
                return vec![Message::new("TFR", "N/A")];
            }
            let step = |v: &mut i8, rest: &str| -> bool {
                let n = match rest {
                    "UP" => (*v + 1).min(10),
                    "DOWN" => (*v - 1).max(-10),
                    "00" => 0,
                    _ => match (
                        rest.get(..1),
                        rest.get(1..).map(|d| i8::from_str_radix(d, 16)),
                    ) {
                        (Some("+"), Some(Ok(n))) => n,
                        (Some("-"), Some(Ok(n))) => -n,
                        _ => return false,
                    },
                };
                if !(-10..=10).contains(&n) {
                    return false;
                }
                *v = n;
                true
            };
            let ok = match p.split_at(if q { 0 } else { 1 }) {
                _ if q => true,
                ("B", rest) => step(&mut s.bass, rest),
                ("T", rest) => step(&mut s.treble, rest),
                _ => false,
            };
            if !ok {
                return vec![Message::new("TFR", "N/A")];
            }
            let t = |v: i8| match v {
                0 => "00".to_string(),
                v if v > 0 => format!("+{v:X}"),
                v => format!("-{:X}", v.unsigned_abs()),
            };
            vec![Message::new(
                "TFR",
                &format!("B{}T{}", t(s.bass), t(s.treble)),
            )]
        }
        ("PRM", false) => match u8::from_str_radix(&p, 16) {
            Ok(n) if (1..=40).contains(&n) => {
                if s.input[0] == "24" {
                    s.fm_presets.retain(|(k, _)| *k != n);
                    s.fm_presets.push((n, s.freq_khz));
                }
                s.preset = n;
                vec![Message::new("PRS", &hex2(n as u16))]
            }
            _ => vec![Message::new("PRM", "N/A")],
        },
        ("NTI" | "NAT" | "NAL", true) => vec![Message::new(&code, "")],
        ("NST", true) => vec![Message::new("NST", "S--1")],
        // The real receiver stays silent on commands it does not know.
        _ => Vec::new(),
    }
}
