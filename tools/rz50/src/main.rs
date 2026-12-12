//! `rz50`: command-line remote for the TX-RZ50, on top of the same core as the application.

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use amp::{AmpHandle, AmpState, BandKind, Command, Direction, Event, Link, PlayStatus, Zone};
use anyhow::{Context, Result, anyhow, bail};
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "rz50", version, about = "Remote control for the Onkyo TX-RZ50")]
struct Cli {
    /// Receiver IP address (or the RZ50_HOST variable). Found on the network when left out.
    #[arg(long, global = true, env = "RZ50_HOST")]
    host: Option<IpAddr>,
    /// eISCP port.
    #[arg(long, global = true, default_value_t = eiscp::DEFAULT_PORT)]
    port: u16,
    /// Zone for power, volume, mute and input (1 = main room).
    #[arg(long, short, global = true, default_value_t = 1)]
    zone: u8,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Shows the state of the receiver (default).
    Status,
    /// Follows the state as it changes; --raw also prints the protocol messages.
    Watch {
        #[arg(long)]
        raw: bool,
    },
    /// Turns the zone on.
    On,
    /// Turns the zone off (standby).
    Off,
    /// Volume: a value (40), a change (+3, -3), or up/down. Shows it when left out.
    #[command(allow_negative_numbers = true)]
    Vol { value: Option<String> },
    /// Mute: on, off, or toggle when left out.
    Mute { state: Option<String> },
    /// Selects an input by name or code (NET, PC, FM, 2B...). Lists them when left out.
    Input { name: Option<Vec<String>> },
    /// Listening mode: a family (movie, music, game, thx) or a mode by name or code. Lists them when left out.
    Mode { name: Option<Vec<String>> },
    /// Tunes FM: a frequency in MHz (93.3), or up/down.
    Tune { value: String },
    /// Recalls a preset: a number, or up/down. Lists them when left out.
    Preset { value: Option<String> },
    /// Sends raw eISCP commands (MVLQSTN, PWR01...) and prints what comes back.
    Raw { commands: Vec<String> },
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let zone = Zone(cli.zone);
    let addr = match cli.host {
        Some(ip) => SocketAddr::new(ip, cli.port),
        None => discover().await?,
    };
    let amp = onkyo::spawn(onkyo::Config::new(addr));
    let st = amp
        .wait_for(Duration::from_secs(5), |s| {
            s.link == Link::Connected && !s.caps.inputs.is_empty() && s.main().power.is_some()
        })
        .await
        .map_err(|s| anyhow!("no answer from the receiver at {addr} ({:?})", s.link))?;
    let st = settle(&amp, st).await;

    let cmd = cli.cmd.unwrap_or(Cmd::Status);
    let command = match cmd {
        Cmd::Status => None,
        Cmd::Watch { raw } => return watch(&amp, raw).await,
        Cmd::On => Some(Command::Power { zone, on: true }),
        Cmd::Off => Some(Command::Power { zone, on: false }),
        Cmd::Vol { value: None } => None,
        Cmd::Vol { value: Some(v) } => Some(volume_command(&st, zone, &v)?),
        Cmd::Mute { state } => Some(Command::Mute {
            zone,
            on: match state.as_deref() {
                None | Some("toggle") => None,
                Some("on") => Some(true),
                Some("off") => Some(false),
                Some(other) => bail!("mute takes on, off or nothing, not {other:?}"),
            },
        }),
        Cmd::Input { name: None } => {
            list_inputs(&st, zone);
            return Ok(());
        }
        Cmd::Input { name: Some(words) } => Some(Command::SelectInput {
            zone,
            input_id: find_input(&st, &words.join(" "))?,
        }),
        Cmd::Mode { name: None } => {
            list_modes(&st);
            return Ok(());
        }
        Cmd::Mode { name: Some(words) } => Some(mode_command(&st, &words.join(" "))?),
        Cmd::Tune { value } => Some(match value.as_str() {
            "up" => Command::StepTuning {
                direction: Direction::Up,
            },
            "down" => Command::StepTuning {
                direction: Direction::Down,
            },
            mhz => {
                let mhz: f64 = mhz
                    .replace(',', ".")
                    .parse()
                    .with_context(|| format!("{mhz:?} is not a frequency in MHz"))?;
                Command::Tune {
                    freq_khz: (mhz * 1000.0).round() as u32,
                }
            }
        }),
        Cmd::Preset { value: None } => {
            list_presets(&st);
            return Ok(());
        }
        Cmd::Preset { value: Some(v) } => Some(match v.as_str() {
            "up" => Command::StepPreset {
                direction: Direction::Up,
            },
            "down" => Command::StepPreset {
                direction: Direction::Down,
            },
            n => Command::SelectPreset {
                number: n
                    .parse()
                    .with_context(|| format!("{n:?} is not a preset number"))?,
            },
        }),
        Cmd::Raw { commands } => return raw(&amp, &commands).await,
    };

    let mut warnings = amp.events();
    if let Some(c) = command {
        let before = amp.snapshot();
        amp.send(c)?;
        // Wait for the receiver's answer, then a little longer for the follow-up messages.
        let _ = amp
            .wait_for(Duration::from_millis(1500), |s| *s != before)
            .await;
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    while let Ok(ev) = warnings.try_recv() {
        if let Event::Warning(w) = ev {
            eprintln!("warning: {w}");
        }
    }
    print_status(&amp.snapshot(), addr);
    Ok(())
}

/// Waits until the answers to the initial queries stop coming (200 ms of quiet, 2 s at most).
async fn settle(amp: &AmpHandle, mut st: AmpState) -> AmpState {
    let mut rx = amp.state();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_millis(200), rx.changed()).await {
            Ok(Ok(())) => st = rx.borrow_and_update().clone(),
            _ => break,
        }
    }
    st
}

async fn discover() -> Result<SocketAddr> {
    let found = eiscp::discover(&[], Duration::from_secs(2)).await?;
    let dev = found
        .iter()
        .find(|d| d.model.contains("RZ50"))
        .or(found.first())
        .context("no receiver found on the network: give --host <IP> or set RZ50_HOST")?;
    Ok(dev.control_addr())
}

fn volume_command(st: &AmpState, zone: Zone, v: &str) -> Result<Command> {
    Ok(match v {
        "up" => Command::StepVolume {
            zone,
            direction: Direction::Up,
        },
        "down" => Command::StepVolume {
            zone,
            direction: Direction::Down,
        },
        // Values are written as the front panel shows them ("36", "21.5", "+3").
        _ if v.starts_with('+') || v.starts_with('-') => {
            let caps = st.caps.zone(zone).context("zone unknown to the receiver")?;
            let delta = caps
                .parse_volume_change(v)
                .with_context(|| format!("{v:?} is not a volume change"))?;
            let current = st
                .zone(zone)
                .and_then(|z| z.volume)
                .context("current volume unknown")? as i32;
            Command::SetVolume {
                zone,
                level: (current + delta).clamp(0, i32::from(caps.volume_max)) as u16,
            }
        }
        _ => {
            let caps = st.caps.zone(zone).context("zone unknown to the receiver")?;
            let level = caps
                .parse_volume(v)
                .with_context(|| format!("{v:?} is not a volume"))?;
            if level > caps.volume_max {
                bail!(
                    "volume {v} is above the maximum {}",
                    caps.show_volume(caps.volume_max)
                );
            }
            Command::SetVolume { zone, level }
        }
    })
}

fn norm(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .collect::<String>()
        .to_lowercase()
}

fn find_input(st: &AmpState, name: &str) -> Result<String> {
    let n = norm(name);
    let inputs = &st.caps.inputs;
    let found = inputs
        .iter()
        .find(|i| norm(&i.name) == n || i.id.eq_ignore_ascii_case(name))
        .or_else(|| {
            let starts: Vec<_> = inputs
                .iter()
                .filter(|i| norm(&i.name).starts_with(&n))
                .collect();
            (starts.len() == 1).then(|| starts[0])
        });
    match found {
        Some(i) => Ok(i.id.clone()),
        None => bail!("no input matches {name:?}; `rz50 input` lists them"),
    }
}

fn mode_command(st: &AmpState, name: &str) -> Result<Command> {
    let n = norm(name);
    if let Some(g) = st
        .caps
        .mode_groups
        .iter()
        .find(|g| norm(&g.name).starts_with(&n) || g.id.eq_ignore_ascii_case(name))
    {
        return Ok(Command::CycleListeningMode {
            group_id: g.id.clone(),
        });
    }
    let modes = &st.caps.listening_modes;
    let found = modes
        .iter()
        .find(|m| norm(&m.name) == n || m.id.eq_ignore_ascii_case(name))
        .or_else(|| {
            let starts: Vec<_> = modes
                .iter()
                .filter(|m| norm(&m.name).starts_with(&n))
                .collect();
            (starts.len() == 1).then(|| starts[0])
        });
    match found {
        Some(m) => Ok(Command::SetListeningMode {
            mode_id: m.id.clone(),
        }),
        None => bail!("no listening mode matches {name:?}; `rz50 mode` lists them"),
    }
}

fn list_inputs(st: &AmpState, zone: Zone) {
    let current = st.zone(zone).and_then(|z| z.input_id.clone());
    for i in st.caps.inputs.iter().filter(|i| i.zones.contains(&zone)) {
        let mark = if current.as_deref() == Some(i.id.as_str()) {
            "*"
        } else {
            " "
        };
        println!("{mark} {:<10} ({})", i.name, i.id);
    }
}

fn list_modes(st: &AmpState) {
    println!("Families (cycle like the remote's keys):");
    for g in &st.caps.mode_groups {
        println!("  {:<12} ({})", g.name, g.id);
    }
    println!("Modes:");
    for m in &st.caps.listening_modes {
        let mark = if st.listening_mode.as_deref() == Some(m.id.as_str()) {
            "*"
        } else {
            " "
        };
        println!("{mark} {:<28} ({}, {:?})", m.name, m.id, m.family);
    }
}

fn list_presets(st: &AmpState) {
    let Some(t) = &st.caps.tuner else {
        println!("no tuner");
        return;
    };
    for p in &t.presets {
        let mark = if st.tuner.preset == Some(p.number) {
            "*"
        } else {
            " "
        };
        let where_ = match (p.band, p.freq_khz) {
            (BandKind::Fm, Some(f)) => format!("FM {:.2} MHz", f as f64 / 1000.0),
            (BandKind::Am, Some(f)) => format!("AM {f} kHz"),
            (band, _) => format!("{band:?}").to_uppercase(),
        };
        println!("{mark} {:>2}  {:<12} {where_}", p.number, p.name);
    }
}

fn yes_no(b: Option<bool>, yes: &str, no: &str) -> String {
    b.map_or("?".into(), |b| if b { yes } else { no }.into())
}

fn clock(s: Option<u32>) -> String {
    s.map_or("--:--".into(), |s| format!("{:02}:{:02}", s / 60, s % 60))
}

fn print_status(st: &AmpState, addr: SocketAddr) {
    println!(
        "{} (firmware {}) at {}: {:?}",
        st.caps.model,
        st.caps.firmware,
        addr.ip(),
        st.link
    );
    for z in &st.zones {
        let scale = st.caps.zone(z.zone).map_or(1, |c| c.volume_scale);
        let max = st
            .caps
            .zone(z.zone)
            .map_or("?".into(), |c| c.show_volume(c.volume_max));
        let name = st
            .caps
            .zone(z.zone)
            .map_or(format!("Zone {}", z.zone.0), |c| c.name.clone());
        println!(
            "{name:<6} {}, volume {}/{max}{}, input {}",
            yes_no(z.power, "on", "standby"),
            z.volume.map_or("?".into(), |v| amp::show_volume(v, scale)),
            if z.muted == Some(true) {
                " (muted)"
            } else {
                ""
            },
            st.input_name(z.zone).unwrap_or_else(|| "?".into()),
        );
    }
    if let Some(m) = st.listening_mode_name() {
        println!("Listening mode: {m}");
    }
    let main_input = st.main().input_id.unwrap_or_default();
    let band = st
        .caps
        .tuner
        .as_ref()
        .and_then(|t| t.band_of_input(&main_input))
        .map(|b| b.kind);
    if let Some(band) = band {
        let freq = match (band, st.tuner.freq_khz) {
            (BandKind::Fm, Some(f)) => format!("{:.2} MHz", f as f64 / 1000.0),
            (BandKind::Am, Some(f)) => format!("{f} kHz"),
            _ => String::new(),
        };
        let preset = st.tuner.preset.map_or(String::new(), |n| {
            let name = st
                .caps
                .tuner
                .as_ref()
                .and_then(|t| t.presets.iter().find(|p| p.number == n))
                .map(|p| p.name.clone());
            format!(
                ", preset {n}{}",
                name.map(|s| format!(" ({s})")).unwrap_or_default()
            )
        });
        let band = match band {
            BandKind::Fm => "FM",
            BandKind::Am => "AM",
            BandKind::Dab => "DAB",
        };
        println!(
            "Tuner: {band} {freq}{preset}{}",
            st.tuner
                .station
                .as_ref()
                .map(|s| format!(", {s}"))
                .unwrap_or_default()
        );
    }
    let np = &st.now_playing;
    if np.title.is_some() || np.status == Some(PlayStatus::Playing) {
        println!(
            "Playing: {}{}{} {}/{} {:?} {}",
            np.title.as_deref().unwrap_or("?"),
            np.artist
                .as_ref()
                .map(|a| format!(" - {a}"))
                .unwrap_or_default(),
            np.album
                .as_ref()
                .map(|a| format!(" ({a})"))
                .unwrap_or_default(),
            clock(np.position_s),
            clock(np.duration_s),
            np.status.unwrap_or(PlayStatus::Stopped),
            np.format.as_deref().unwrap_or(""),
        );
    }
    if let Some(d) = &st.display {
        println!("Display: {d}");
    }
}

async fn watch(amp: &AmpHandle, raw: bool) -> Result<()> {
    let mut state = amp.state();
    let mut events = amp.events();
    let mut last = state.borrow().clone();
    println!("Watching (Ctrl+C to stop)");
    loop {
        tokio::select! {
            changed = state.changed() => {
                changed?;
                let s = state.borrow().clone();
                for line in diff(&last, &s) {
                    println!("{} {line}", now());
                }
                last = s;
            }
            ev = events.recv() => match ev {
                Ok(Event::Received(m)) if raw => println!("{} <- {m}", now()),
                Ok(Event::Sent(m)) if raw => println!("{} -> {m}", now()),
                Ok(Event::Warning(w)) => println!("{} warning: {w}", now()),
                _ => {}
            },
            _ = tokio::signal::ctrl_c() => return Ok(()),
        }
    }
}

fn now() -> String {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let s = t.as_secs() % 86_400;
    format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

/// Human-readable changes between two states (UTC clock in `now`).
fn diff(a: &AmpState, b: &AmpState) -> Vec<String> {
    let mut out = Vec::new();
    if a.link != b.link {
        out.push(format!("link: {:?}", b.link));
    }
    for z in &b.zones {
        let old = a.zone(z.zone).cloned().unwrap_or_default();
        let n = z.zone.0;
        if old.power != z.power {
            out.push(format!(
                "zone {n} power: {}",
                yes_no(z.power, "on", "standby")
            ));
        }
        if old.volume != z.volume {
            let scale = b.caps.zone(z.zone).map_or(1, |c| c.volume_scale);
            out.push(format!(
                "zone {n} volume: {}",
                z.volume.map_or("?".into(), |v| amp::show_volume(v, scale))
            ));
        }
        if old.muted != z.muted {
            out.push(format!("zone {n} mute: {}", yes_no(z.muted, "on", "off")));
        }
        if old.input_id != z.input_id {
            out.push(format!(
                "zone {n} input: {}",
                b.input_name(z.zone).unwrap_or_default()
            ));
        }
    }
    if a.listening_mode != b.listening_mode {
        out.push(format!(
            "listening mode: {}",
            b.listening_mode_name().unwrap_or_default()
        ));
    }
    if a.tuner != b.tuner {
        out.push(format!("tuner: {:?}", b.tuner));
    }
    if a.now_playing.title != b.now_playing.title || a.now_playing.status != b.now_playing.status {
        out.push(format!(
            "playing: {:?} {:?}",
            b.now_playing.title, b.now_playing.status
        ));
    }
    if a.now_playing.format != b.now_playing.format {
        out.push(format!(
            "format: {}",
            b.now_playing.format.clone().unwrap_or_default()
        ));
    }
    if a.display != b.display {
        out.push(format!(
            "display: {}",
            b.display.clone().unwrap_or_default()
        ));
    }
    if a.caps != b.caps {
        out.push(format!(
            "capabilities: {} inputs, {} zones",
            b.caps.inputs.len(),
            b.caps.zones.len()
        ));
    }
    out
}

async fn raw(amp: &AmpHandle, commands: &[String]) -> Result<()> {
    let mut events = amp.events();
    for c in commands {
        amp.send(Command::Raw(c.clone()))?;
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while let Ok(Ok(ev)) = tokio::time::timeout_at(deadline, events.recv()).await {
        match ev {
            Event::Sent(m)
                if commands
                    .iter()
                    .any(|c| m.ends_with(c.trim_start_matches("!1"))) =>
            {
                println!("-> {m}")
            }
            Event::Received(m) => println!("<- {}", m.chars().take(200).collect::<String>()),
            Event::Warning(w) => eprintln!("warning: {w}"),
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use amp::ZoneCaps;

    fn state(volume: u16) -> AmpState {
        let mut st = AmpState::default();
        st.caps.zones = vec![ZoneCaps {
            zone: Zone::MAIN,
            name: "Main".into(),
            volume_max: 164,
            volume_scale: 2,
        }];
        st.zone_mut(Zone::MAIN).volume = Some(volume);
        st
    }

    fn level(st: &AmpState, v: &str) -> Option<u16> {
        match volume_command(st, Zone::MAIN, v).ok()? {
            Command::SetVolume { level, .. } => Some(level),
            _ => None,
        }
    }

    #[test]
    fn volume_values_use_the_front_panel_scale() {
        let st = state(60);
        assert_eq!(level(&st, "36"), Some(72));
        assert_eq!(level(&st, "21.5"), Some(43));
        assert_eq!(level(&st, "+3"), Some(66));
        assert_eq!(level(&st, "-3"), Some(54));
        assert_eq!(level(&st, "+0.5"), Some(61));
        // Never above the maximum: 82.0 on the panel (164 steps).
        assert_eq!(level(&st, "82"), Some(164));
        assert_eq!(level(&st, "82.5"), None);
        assert_eq!(level(&state(160), "+3"), Some(164));
        assert_eq!(level(&st, "21.3"), None);
    }
}
