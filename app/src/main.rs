//! MuseControl: desktop remote for the Onkyo TX-RZ50.
//!
//! The window (Slint) runs on the main thread. The receiver module runs on a Tokio
//! runtime in the background; each state change is turned into a [`view::View`] and
//! pushed to the window, and each button press becomes an [`amp::Command`].

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod browse_nav;
mod config;
mod desktop;
mod i18n;
mod intent;
mod music_ui;
mod prefs;
mod settings;
#[cfg(windows)]
mod tray;
#[cfg(test)]
mod ui_tests;
mod update;
mod update_ui;
mod view;

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, SocketAddr};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use amp::{AmpHandle, AmpState, Command, Direction, Event, Zone};
use anyhow::Result;
use clap::Parser;
use intent::Switch;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use tokio::sync::watch;

slint::include_modules!();

#[derive(Parser)]
#[command(
    name = "musecontrol",
    version,
    about = "Desktop remote for the Onkyo TX-RZ50"
)]
struct Args {
    /// Receiver IP address (or the RZ50_HOST variable). When left out: the one used last
    /// time, else the one found on the network.
    #[arg(long, env = "RZ50_HOST")]
    host: Option<IpAddr>,
    /// eISCP port.
    #[arg(long, default_value_t = eiscp::DEFAULT_PORT)]
    port: u16,
}

/// What both threads share: the handle once connected, and the last state and address.
#[derive(Default)]
struct Shared {
    amp: Option<AmpHandle>,
    state: AmpState,
    host: String,
    lists: Option<view::Lists>,
    /// What the user just asked for, shown until the receiver catches up.
    intents: intent::Intents,
    /// Latest volume target; a task sends it at a limited rate.
    volume_tx: Option<watch::Sender<Option<(Zone, u16)>>>,
    /// Latest bass and treble targets, sent the same way.
    tone_tx: [Option<watch::Sender<Option<i8>>>; 2],
    /// Latest FM frequency (kHz) the dial was dragged to, sent the same way.
    tune_tx: Option<watch::Sender<Option<u32>>>,
    /// Listening modes the receiver refused, by incoming sound ([`view::signal_key`]).
    refused: HashMap<String, HashSet<String>>,
    /// The inputs shown for the selected zone.
    inputs_shown: Option<(Zone, Vec<view::InputItem>)>,
    /// Receiver settings the user just changed.
    settings: settings::Targets,
    settings_shown: Vec<(&'static str, Vec<settings::Item>)>,
}

/// Shortest time between two volume commands: the knob's targets in between are dropped.
const VOLUME_SEND_EVERY: Duration = Duration::from_millis(100);
/// While the FM dial is dragged: the receiver retunes, so fewer steps are sent.
const TUNE_SEND_EVERY: Duration = Duration::from_millis(150);

type SharedRef = Arc<Mutex<Shared>>;

fn main() -> Result<()> {
    let mut args = Args::parse();
    config::migrate();
    let cfg = config::Config::load();
    args.host = args.host.or(cfg.host);
    // The software renderer: the default GPU one (femtovg) sometimes draws a letter
    // from its glyph cache corrupted ("NET" with a broken N). SLINT_BACKEND still wins.
    if std::env::var_os("SLINT_BACKEND").is_none() {
        slint::BackendSelector::new()
            .backend_name("winit".into())
            .renderer_name("software".into())
            .select()?;
    }
    let ui = AppWindow::new()?;
    // Once the window exists: Slint knows its languages then (it chose by the locale).
    i18n::select(i18n::resolve(&cfg.language));
    // Started again (the icon clicked while it runs, even minimized or in the
    // notification area): the running window comes to the front instead.
    if !desktop::single_instance(&ui) {
        return Ok(());
    }
    let shared: SharedRef = Arc::default();

    connect_callbacks(&ui, &shared);
    music_ui::setup(&ui, &cfg);
    back_and_forward(&ui);

    let runtime = tokio::runtime::Runtime::new()?;
    let (host_tx, host_rx) = watch::channel(None);
    prefs::setup(&ui, &cfg, host_tx);
    ui.global::<Prefs>().on_set_language({
        let weak = ui.as_weak();
        let shared = shared.clone();
        move |i| {
            let Some(ui) = weak.upgrade() else { return };
            let setting = [i18n::AUTO, i18n::FRENCH, i18n::ENGLISH_CODE]
                .get(i as usize)
                .copied()
                .unwrap_or(i18n::AUTO);
            config::Config::update(|c| c.language = setting.to_owned());
            ui.global::<Prefs>().set_language(i);
            i18n::select(i18n::resolve(setting));
            retranslate(&ui, &shared);
        }
    });
    runtime.spawn(run_receiver(args, shared.clone(), ui.as_weak(), host_rx));
    update_ui::setup(&ui, &cfg, runtime.handle().clone());
    update_ui::check_at_start(&ui, &cfg, runtime.handle());

    // While a target or a notice is waiting to expire, refresh the window regularly.
    let last_limits = std::cell::Cell::new((0.0f32, 0.0f32));
    let timer = slint::Timer::default();
    timer.start(slint::TimerMode::Repeated, Duration::from_millis(100), {
        let shared = shared.clone();
        let ui = ui.as_weak();
        move || {
            // The lock must be released before `refresh` takes it again.
            let active = {
                let s = shared.lock().unwrap();
                s.intents.active() || s.settings.active()
            };
            if let Some(ui) = ui.upgrade() {
                if active {
                    refresh(&ui, &shared);
                }
                music_ui::tick(&ui);
                // The window exists once shown: then the taskbar preview gets its buttons.
                desktop::install(&ui);
                desktop::tick(&ui);
                // The content's limits must stay put (docs/UI-GUIDELINES.md, rule 3):
                // a change is logged so it can be traced to what was shown.
                let limits = (ui.get_content_min_width(), ui.get_content_min_height());
                if limits != last_limits.replace(limits) {
                    log_line(&format!(
                        "## content minimum {:.0}x{:.0}",
                        limits.0, limits.1
                    ));
                }
            }
        }
    });

    // With the icon in the notification area, closing the window only hides it;
    // "Quitter" in the icon's menu ends the program. Both can change in the settings.
    ui.window().on_close_requested(|| {
        if !prefs::icon_shown() {
            let _ = slint::quit_event_loop();
        }
        slint::CloseRequestResponse::HideWindow
    });
    if !(cfg.start_minimized && prefs::icon_shown()) {
        ui.show()?;
        if cfg.start_minimized {
            ui.window().set_minimized(true);
        }
    }
    slint::run_event_loop_until_quit()?;
    runtime.shutdown_timeout(Duration::from_millis(200));
    Ok(())
}

/// Finds the receiver, starts its module and forwards every state change to the window.
/// A new address chosen in the settings (`host_rx`) leaves the receiver for that one.
async fn run_receiver(
    args: Args,
    shared: SharedRef,
    ui: slint::Weak<AppWindow>,
    mut host_rx: watch::Receiver<Option<IpAddr>>,
) {
    let mut next = args.host;
    loop {
        let addr = match next {
            Some(ip) => SocketAddr::new(ip, args.port),
            None => loop {
                match discover().await {
                    Some(addr) => break addr,
                    None => {
                        let _ = ui.upgrade_in_event_loop(|ui| {
                            let amp = ui.global::<Amp>();
                            amp.set_link(4);
                            amp.set_link_text("Ampli introuvable · nouvelle recherche…".into());
                        });
                        tokio::select! {
                            _ = tokio::time::sleep(Duration::from_secs(5)) => {}
                            Ok(()) = host_rx.changed() => {}
                        }
                        if let Some(ip) = *host_rx.borrow_and_update() {
                            break SocketAddr::new(ip, args.port);
                        }
                    }
                }
            },
        };
        let tasks = connect(addr, &shared, &ui);
        let mut rx = shared.lock().unwrap().amp.as_ref().unwrap().state();
        loop {
            shared.lock().unwrap().state = rx.borrow_and_update().clone();
            let sh = shared.clone();
            if ui
                .upgrade_in_event_loop(move |ui| refresh(&ui, &sh))
                .is_err()
            {
                return;
            }
            tokio::select! {
                changed = rx.changed() => if changed.is_err() { return },
                Ok(()) = host_rx.changed() => break,
            }
        }
        // Another receiver: this one's module ends with its last handle.
        next = *host_rx.borrow_and_update();
        for t in tasks {
            t.abort();
        }
        let mut s = shared.lock().unwrap();
        s.amp = None;
        s.volume_tx = None;
        s.tone_tx = [None, None];
        s.tune_tx = None;
        s.state = AmpState::default();
        s.lists = None;
        s.inputs_shown = None;
    }
}

/// Starts the receiver's module and the tasks that feed it.
fn connect(
    addr: SocketAddr,
    shared: &SharedRef,
    ui: &slint::Weak<AppWindow>,
) -> Vec<tokio::task::JoinHandle<()>> {
    config::Config::remember_host(addr.ip());
    music_ui::start_player(addr.ip(), ui.clone());
    let ip = addr.ip().to_string();
    let _ = ui.upgrade_in_event_loop(move |ui| ui.global::<Prefs>().set_host(ip.into()));
    let amp = onkyo::spawn(onkyo::Config::new(addr));
    let (volume_tx, volume_rx) = watch::channel(None);
    let (bass_tx, bass_rx) = watch::channel(None);
    let (treble_tx, treble_rx) = watch::channel(None);
    let (tune_tx, tune_rx) = watch::channel(None);
    let tasks = vec![
        tokio::spawn(send_volume(amp.clone(), volume_rx)),
        tokio::spawn(send_tone(amp.clone(), bass_rx, |v| Command::SetTone {
            bass: Some(v),
            treble: None,
        })),
        tokio::spawn(send_tone(amp.clone(), treble_rx, |v| Command::SetTone {
            bass: None,
            treble: Some(v),
        })),
        tokio::spawn(send_tune(amp.clone(), tune_rx)),
        tokio::spawn(log_events(amp.events(), shared.clone())),
    ];
    let mut s = shared.lock().unwrap();
    s.amp = Some(amp);
    s.host = addr.ip().to_string();
    s.volume_tx = Some(volume_tx);
    s.tone_tx = [Some(bass_tx), Some(treble_tx)];
    s.tune_tx = Some(tune_tx);
    tasks
}

/// Sends the latest volume target, at most once every [`VOLUME_SEND_EVERY`]: while the
/// knob turns, only the values the receiver can keep up with are sent, and the last one
/// always is.
async fn send_volume(amp: AmpHandle, mut rx: watch::Receiver<Option<(Zone, u16)>>) {
    while rx.changed().await.is_ok() {
        let target = *rx.borrow_and_update();
        if let Some((zone, level)) = target {
            let _ = amp.send(Command::SetVolume { zone, level });
        }
        tokio::time::sleep(VOLUME_SEND_EVERY).await;
    }
}

/// Sends the latest target of one tone control, like [`send_volume`].
async fn send_tone(
    amp: AmpHandle,
    mut rx: watch::Receiver<Option<i8>>,
    make: impl Fn(i8) -> Command,
) {
    while rx.changed().await.is_ok() {
        let target = *rx.borrow_and_update();
        if let Some(v) = target {
            let _ = amp.send(make(v));
        }
        tokio::time::sleep(VOLUME_SEND_EVERY).await;
    }
}

/// Sends the latest frequency the FM dial was dragged to, at most once every
/// [`TUNE_SEND_EVERY`]; the last one always is.
async fn send_tune(amp: AmpHandle, mut rx: watch::Receiver<Option<u32>>) {
    while rx.changed().await.is_ok() {
        let target = *rx.borrow_and_update();
        if let Some(freq_khz) = target {
            let _ = amp.send(Command::Tune { freq_khz });
        }
        tokio::time::sleep(TUNE_SEND_EVERY).await;
    }
}

/// Writes the traffic with the receiver to %TEMP%\musecontrol.log (UTC times), and notices
/// when the receiver refuses a listening mode.
/// The mouse's back and forward buttons, and Alt+Left / Alt+Right, anywhere in the
/// window: they reach every control first, so they are caught before Slint sees them.
fn back_and_forward(ui: &AppWindow) {
    use slint::winit_030::winit::event::{ElementState, MouseButton, WindowEvent};
    use slint::winit_030::winit::keyboard::{Key, NamedKey};
    use slint::winit_030::{EventResult, WinitWindowAccessor};
    let weak = ui.as_weak();
    let alt = std::cell::Cell::new(false);
    ui.window().on_winit_window_event(move |_, event| {
        let back = match event {
            WindowEvent::ModifiersChanged(m) => {
                alt.set(m.state().alt_key());
                return EventResult::Propagate;
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Back,
                ..
            } => true,
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Forward,
                ..
            } => false,
            WindowEvent::KeyboardInput { event: k, .. }
                if alt.get() && k.state == ElementState::Pressed =>
            {
                match k.logical_key {
                    Key::Named(NamedKey::ArrowLeft) => true,
                    Key::Named(NamedKey::ArrowRight) => false,
                    _ => return EventResult::Propagate,
                }
            }
            _ => return EventResult::Propagate,
        };
        if let Some(ui) = weak.upgrade() {
            if back {
                music_ui::go_back(&ui);
            } else {
                music_ui::go_forward(&ui);
            }
        }
        EventResult::PreventDefault
    });
}

/// Appends one line to the log in the temporary folder.
fn log_line(line: &str) {
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(std::env::temp_dir().join("musecontrol.log"))
    {
        let _ = writeln!(f, "{} {line}", clock());
    }
}

async fn log_events(mut events: tokio::sync::broadcast::Receiver<Event>, shared: SharedRef) {
    use std::io::Write;
    let path = std::env::temp_dir().join("musecontrol.log");
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .ok();
    loop {
        let line = match events.recv().await {
            Ok(Event::Sent(m)) => format!("-> {m}"),
            Ok(Event::Received(m)) => {
                let upper = m.to_uppercase();
                if let Some(code) = upper
                    .strip_prefix("!1")
                    .and_then(|r| r.strip_suffix("N/A"))
                    .filter(|c| onkyo::codec::is_setting(c))
                {
                    let mut s = shared.lock().unwrap();
                    if s.settings.refuse(code) {
                        let title = settings::def(code).map_or(code, |d| d.title);
                        s.intents.tell(
                            format!("L'ampli refuse de changer « {title} » pour le moment"),
                            Instant::now(),
                        );
                    }
                }
                if upper.ends_with("LMDN/A") {
                    let mut s = shared.lock().unwrap();
                    if let Some(id) = s.intents.refuse_mode(Instant::now()) {
                        // Not offered again with this sound.
                        let key = view::signal_key(&s.state);
                        s.refused.entry(key).or_default().insert(id);
                    }
                }
                format!("<- {}", m.chars().take(300).collect::<String>())
            }
            Ok(Event::Warning(w)) => format!("!! {w}"),
            Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                format!("!! {n} events lost")
            }
            Err(_) => break,
        };
        if let Some(f) = file.as_mut() {
            let _ = writeln!(f, "{} {line}", clock());
        }
    }
}

/// UTC time of day with milliseconds.
fn clock() -> String {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let s = t.as_secs() % 86_400;
    format!(
        "{:02}:{:02}:{:02}.{:03}",
        s / 3600,
        s / 60 % 60,
        s % 60,
        t.subsec_millis()
    )
}

async fn discover() -> Option<SocketAddr> {
    let found = eiscp::discover(&[], Duration::from_secs(2)).await.ok()?;
    let dev = found
        .iter()
        .find(|d| d.model.contains("RZ50"))
        .or(found.first())?;
    Some(dev.control_addr())
}

/// Shows the last state in the window.
/// After a change of language: the texts made here are made again.
fn retranslate(ui: &AppWindow, shared: &SharedRef) {
    {
        let mut s = shared.lock().unwrap();
        s.lists = None;
        s.inputs_shown = None;
        s.settings_shown.clear();
    }
    refresh(ui, shared);
    music_ui::retranslate(ui);
    prefs::show_hotkey_texts(ui, &config::Config::load().hotkeys);
    #[cfg(windows)]
    tray::retranslate(ui);
}

fn refresh(ui: &AppWindow, shared: &SharedRef) {
    let amp = ui.global::<Amp>();
    let zone = Zone(amp.get_zone().clamp(1, 3) as u8);
    let mut s = shared.lock().unwrap();
    let mut v = view::view(&s.state, zone, &s.host);

    // The user's own targets take the place of the receiver's state for a while.
    let now = Instant::now();
    let actual = u16::try_from(v.volume).ok();
    v.volume = s.intents.volume(zone, actual, now).map_or(-1, i32::from);
    let actual_mode = (!v.mode_id.is_empty()).then(|| v.mode_id.clone());
    let pending = s.intents.pending_mode(actual_mode.as_deref(), now);
    let notice = s.intents.notice(now).unwrap_or_default();
    let bass = s.intents.tone(intent::Tone::Bass, v.bass, now);
    let treble = s.intents.tone(intent::Tone::Treble, v.treble, now);
    // Clicked controls show their new position at once (docs/UI-GUIDELINES.md, rule 1).
    let (power, power_pending) = s
        .intents
        .switch(Switch::Power, zone, &v.power.to_string(), now);
    v.power = power.parse().unwrap_or(v.power);
    let (muted, mute_pending) = s.intents.switch(Switch::Mute, zone, flag(v.muted), now);
    v.muted = muted == "1";
    let (band, band_pending) = s.intents.switch(Switch::Band, zone, &v.band, now);
    v.band = band;
    let (preset, preset_pending) =
        s.intents
            .switch(Switch::Preset, zone, &v.preset.to_string(), now);
    v.preset = preset.parse().unwrap_or(v.preset);
    let (_, tuning_pending) = s.intents.switch(Switch::Tuning, zone, &tuned(&v), now);
    let (_, cycle_pending) = s.intents.switch(Switch::Cycle, zone, &v.mode_id, now);
    let store_slot = s
        .intents
        .before(Switch::Store)
        .and_then(|b| b.split('|').next()?.parse::<i32>().ok());
    let stored_text = store_slot
        .map(|n| slot_text(&s.state.caps, n))
        .unwrap_or_default();
    let (_, store_pending) = s.intents.switch(Switch::Store, zone, &stored_text, now);

    let filter = view::ModeFilter {
        coding: s.state.audio.as_ref().and_then(onkyo::modes::coding),
        refused: s
            .refused
            .get(&view::signal_key(&s.state))
            .cloned()
            .unwrap_or_default(),
        all: amp.get_all_modes(),
    };
    let lists = view::lists(&s.state.caps, &filter);
    let (input_id, input_pending) = s.intents.switch(Switch::Input, zone, &v.input_id, now);
    let inputs: Vec<view::InputItem> = lists
        .inputs
        .iter()
        .filter(|i| i.zones.contains(&zone))
        .cloned()
        .collect();
    if s.inputs_shown.as_ref() != Some(&(zone, inputs.clone())) {
        amp.set_inputs(model(
            inputs
                .iter()
                .map(|i| InputItem {
                    id: i.id.clone().into(),
                    name: i.name.clone().into(),
                    icon: i.icon.into(),
                })
                .collect(),
        ));
        s.inputs_shown = Some((zone, inputs));
    }
    if s.lists.as_ref() != Some(&lists) {
        apply_lists(ui, &lists);
        s.lists = Some(lists);
    }
    let settings = &s.state.settings.clone();
    let groups = s.settings.groups(settings, now);
    if groups != s.settings_shown {
        amp.set_setting_groups(model(
            groups
                .iter()
                .map(|(title, items)| SettingGroup {
                    title: i18n::tr(title).into(),
                    items: model(
                        items
                            .iter()
                            .map(|i| SettingItem {
                                code: i.code.into(),
                                title: i18n::tr(i.title).into(),
                                note: i18n::tr(&i.note).into(),
                                kind: i.kind,
                                labels: model(
                                    i.labels.iter().map(|l| i18n::tr(l).into()).collect(),
                                ),
                                index: i.index,
                                text: i18n::decimal(&i.text).into(),
                                pending: i.pending,
                                risky: i.risky,
                            })
                            .collect(),
                    ),
                })
                .collect(),
        ));
        s.settings_shown = groups;
    }
    drop(s);
    amp.set_input_id(input_id.into());
    amp.set_input_pending(input_pending);
    // The signal is described for the main zone only.
    let main_zone = zone == Zone::MAIN;
    amp.set_audio_line(
        if main_zone {
            v.audio_line.clone()
        } else {
            String::new()
        }
        .into(),
    );
    amp.set_video_line(
        if main_zone {
            v.video_line.clone()
        } else {
            String::new()
        }
        .into(),
    );
    if slint::Model::iter(&amp.get_zone_powers()).ne(v.zone_powers.iter().copied()) {
        amp.set_zone_powers(model(v.zone_powers.clone()));
    }

    amp.set_link(v.link);
    amp.set_link_text(v.link_text.into());
    amp.set_model(v.model.into());
    amp.set_firmware(v.firmware.into());
    amp.set_power(v.power);
    amp.set_volume(v.volume);
    amp.set_volume_max(v.volume_max);
    amp.set_volume_text(view::volume_text(v.volume, v.volume_scale).into());
    amp.set_volume_max_text(view::volume_text(v.volume_max, v.volume_scale).into());
    amp.set_muted(v.muted);
    amp.set_input_name(v.input_name.into());
    amp.set_band(v.band.into());
    amp.set_frequency(v.frequency.into());
    amp.set_needle(v.needle);
    amp.set_station(v.station.into());
    amp.set_rds(v.rds);
    amp.set_preset(v.preset);
    amp.set_mode_pending(pending.is_some() || cycle_pending);
    amp.set_power_pending(power_pending);
    amp.set_mute_pending(mute_pending);
    amp.set_band_pending(band_pending);
    amp.set_preset_pending(preset_pending);
    amp.set_tuning_pending(tuning_pending);
    amp.set_storing_slot(if store_pending {
        store_slot.unwrap_or(0)
    } else {
        0
    });
    match pending {
        Some(p) => {
            amp.set_mode_id(p.id.into());
            amp.set_mode_name(p.name.into());
        }
        None => {
            amp.set_mode_id(v.mode_id.into());
            amp.set_mode_name(v.mode_name.into());
        }
    }
    amp.set_notice(notice.into());
    amp.set_tone_min(v.tone_min);
    amp.set_tone_max(v.tone_max);
    amp.set_tone_available(v.tone_available);
    amp.set_bass(bass.map_or(0, i32::from));
    amp.set_treble(treble.map_or(0, i32::from));
    amp.set_tone_known(bass.is_some() && treble.is_some());
    amp.set_mode_family(v.mode_family.into());
}

fn flag(on: bool) -> &'static str {
    if on { "1" } else { "0" }
}

/// What a tuner step changes: the frequency or the station.
fn tuned(v: &view::View) -> String {
    format!("{}|{}", v.frequency, v.station)
}

/// What a preset slot holds, to see when storing has changed it.
fn slot_text(caps: &amp::Capabilities, n: i32) -> String {
    let lists = view::lists(caps, &view::ModeFilter::default());
    let p = lists.presets.iter().find(|p| p.0 == n);
    format!("{n}|{:?}", p)
}

/// Records a clicked control so it shows its new position at once.
fn press(
    ui: &slint::Weak<AppWindow>,
    shared: &SharedRef,
    which: Switch,
    before: &str,
    target: &str,
) {
    let Some(ui) = ui.upgrade() else { return };
    let zone = Zone(ui.global::<Amp>().get_zone().clamp(1, 3) as u8);
    shared
        .lock()
        .unwrap()
        .intents
        .press(which, zone, before, target, Instant::now());
    refresh(&ui, shared);
}

/// Sends a new value of a receiver setting and shows it at once (a step: pending until
/// the value changes).
fn change_setting(
    ui: &slint::Weak<AppWindow>,
    shared: &SharedRef,
    code: &'static str,
    value: String,
    target: Option<String>,
) {
    {
        let mut s = shared.lock().unwrap();
        let before = s.state.settings.get(code).cloned();
        if target.is_some() && target == before {
            return;
        }
        s.settings.ask(code, target, before, Instant::now());
        if let Some(amp) = &s.amp {
            let _ = amp.send(Command::SetSetting {
                code: code.to_owned(),
                value,
            });
        }
    }
    if let Some(ui) = ui.upgrade() {
        refresh(&ui, shared);
    }
}

/// A tuner step waits for the frequency or the station to change.
/// The frequency at `frac` along a dial from `lo` to `hi` kHz, on the band's step.
fn dial_khz(frac: f32, lo: u32, hi: u32, step: u32) -> u32 {
    let step = step.max(1);
    let f = lo as f64 + f64::from(frac.clamp(0.0, 1.0)) * f64::from(hi - lo);
    let n = ((f - lo as f64) / step as f64).round() as u32;
    (lo + n * step).min(hi)
}

fn press_tuning(ui: &slint::Weak<AppWindow>, shared: &SharedRef) {
    if let Some(u) = ui.upgrade() {
        let a = u.global::<Amp>();
        let before = format!("{}|{}", a.get_frequency(), a.get_station());
        press(ui, shared, Switch::Tuning, &before, "");
    }
}

fn model<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    ModelRc::from(Rc::new(VecModel::from(items)))
}

fn apply_lists(ui: &AppWindow, l: &view::Lists) {
    let amp = ui.global::<Amp>();
    amp.set_zones(model(
        l.zones
            .iter()
            .map(|(number, name)| ZoneItem {
                number: *number,
                name: name.into(),
            })
            .collect(),
    ));
    amp.set_bands(model(
        l.bands
            .iter()
            .map(|id| BandItem { id: id.into() })
            .collect(),
    ));
    amp.set_presets(model(
        l.presets
            .iter()
            .map(|(number, used, name, detail)| PresetItem {
                number: *number,
                used: *used,
                name: name.into(),
                detail: detail.into(),
            })
            .collect(),
    ));
    amp.set_presets_used(l.presets_used);
    amp.set_hidden_modes(l.hidden_modes);
    let groups = |column: &[view::ModeGroup]| {
        model(
            column
                .iter()
                .map(|(title, modes)| ModeGroupItem {
                    title: title.into(),
                    modes: model(
                        modes
                            .iter()
                            .map(|(id, name)| ModeItem {
                                id: id.into(),
                                name: name.into(),
                            })
                            .collect(),
                    ),
                })
                .collect(),
        )
    };
    amp.set_mode_groups_left(groups(&l.mode_groups[0]));
    amp.set_mode_groups_right(groups(&l.mode_groups[1]));
    amp.set_quick_modes(model(
        l.quick_modes
            .iter()
            .map(|(id, name)| QuickModeItem {
                id: id.into(),
                name: name.into(),
            })
            .collect(),
    ));
    // The zone list may have shrunk.
    if !l.zones.is_empty() && !l.zones.iter().any(|(n, _)| *n == amp.get_zone()) {
        amp.set_zone(1);
    }
}

fn direction(d: i32) -> Direction {
    if d >= 0 {
        Direction::Up
    } else {
        Direction::Down
    }
}

fn connect_callbacks(ui: &AppWindow, shared: &SharedRef) {
    let amp = ui.global::<Amp>();

    // Sends a command built from the last state and the selected zone.
    let send = {
        let shared = shared.clone();
        let ui = ui.as_weak();
        move |make: &dyn Fn(&AmpState, Zone) -> Option<Command>| {
            let Some(ui) = ui.upgrade() else { return };
            let zone = Zone(ui.global::<Amp>().get_zone().clamp(1, 3) as u8);
            let s = shared.lock().unwrap();
            if let (Some(amp), Some(cmd)) = (&s.amp, make(&s.state, zone)) {
                let _ = amp.send(cmd);
            }
        }
    };
    let send = Rc::new(send);

    amp.on_select_zone({
        let shared = shared.clone();
        let ui = ui.as_weak();
        move |z| {
            if let Some(ui) = ui.upgrade() {
                ui.global::<Amp>().set_zone(z);
                shared.lock().unwrap().intents.drop_volume();
                refresh(&ui, &shared);
            }
        }
    });
    amp.on_toggle_power({
        let send = send.clone();
        let shared = shared.clone();
        let ui = ui.as_weak();
        move || {
            if let Some(u) = ui.upgrade() {
                let p = u.global::<Amp>().get_power();
                if p >= 0 {
                    press(&ui, &shared, Switch::Power, &p.to_string(), flag(p == 0));
                }
            }
            send(&|st, zone| {
                let on = st.zone(zone)?.power?;
                Some(Command::Power { zone, on: !on })
            })
        }
    });
    // The knob and the wheel move a target; a task sends it to the receiver.
    amp.on_set_volume({
        let shared = shared.clone();
        let ui = ui.as_weak();
        move |level| change_volume(&ui, &shared, |_, _, _| Some(level))
    });
    amp.on_step_volume({
        let shared = shared.clone();
        let ui = ui.as_weak();
        move |d| {
            change_volume(&ui, &shared, |intents, actual, zone| {
                intents
                    .step_volume(zone, actual, d.signum(), u16::MAX, Instant::now())
                    .map(i32::from)
            })
        }
    });
    amp.on_toggle_mute({
        let send = send.clone();
        let shared = shared.clone();
        let ui = ui.as_weak();
        move || {
            if let Some(u) = ui.upgrade() {
                let m = u.global::<Amp>().get_muted();
                press(&ui, &shared, Switch::Mute, flag(m), flag(!m));
            }
            send(&|_, zone| Some(Command::Mute { zone, on: None }))
        }
    });
    // The receiver does not switch to NET by itself when DLNA starts playing.
    amp.on_use_network_input({
        let send = send.clone();
        move || {
            send(&|st, _| {
                let net = st
                    .caps
                    .inputs
                    .iter()
                    .find(|i| i.name.eq_ignore_ascii_case("NET"))?;
                let now = st.zone(Zone::MAIN)?.input_id.as_deref();
                (now.map(str::to_ascii_lowercase) != Some(net.id.to_ascii_lowercase())).then(|| {
                    Command::SelectInput {
                        zone: Zone::MAIN,
                        input_id: net.id.clone(),
                    }
                })
            })
        }
    });
    amp.on_select_input({
        let send = send.clone();
        let shared = shared.clone();
        let ui = ui.as_weak();
        move |id: SharedString| {
            if let Some(u) = ui.upgrade() {
                let now = u.global::<Amp>().get_input_id();
                press(&ui, &shared, Switch::Input, &now, &id.to_uppercase());
            }
            send(&|_, zone| {
                Some(Command::SelectInput {
                    zone,
                    input_id: id.to_string(),
                })
            })
        }
    });
    amp.on_choose_setting({
        let shared = shared.clone();
        let ui = ui.as_weak();
        move |code, index| {
            let Some(d) = settings::def(&code) else {
                return;
            };
            let value = match d.kind {
                settings::Kind::Toggle(off, on) => {
                    if index == 1 {
                        on
                    } else {
                        off
                    }
                }
                settings::Kind::Choice(choices) => match choices.get(index as usize) {
                    Some((v, _)) => v,
                    None => return,
                },
                settings::Kind::Step(_) => return,
            };
            change_setting(
                &ui,
                &shared,
                d.code,
                value.to_owned(),
                Some(value.to_owned()),
            );
        }
    });
    amp.on_step_setting({
        let shared = shared.clone();
        let ui = ui.as_weak();
        move |code, dir| {
            let Some(d) = settings::def(&code) else {
                return;
            };
            let value = if dir > 0 { "UP" } else { "DOWN" };
            change_setting(&ui, &shared, d.code, value.to_owned(), None);
        }
    });
    amp.on_modes_filter_changed({
        let shared = shared.clone();
        let ui = ui.as_weak();
        move || {
            if let Some(u) = ui.upgrade() {
                refresh(&u, &shared);
            }
        }
    });
    amp.on_select_band({
        let send = send.clone();
        let shared = shared.clone();
        let ui = ui.as_weak();
        move |id: SharedString| {
            if let Some(u) = ui.upgrade() {
                let b = u.global::<Amp>().get_band();
                press(&ui, &shared, Switch::Band, &b, &id);
            }
            let kind = view::band_kind(&id);
            send(&|st, zone| {
                let band = st.caps.tuner.as_ref()?.band(kind?)?;
                Some(Command::SelectInput {
                    zone,
                    input_id: band.input_id.clone(),
                })
            })
        }
    });
    amp.on_step_tuning({
        let send = send.clone();
        let shared = shared.clone();
        let ui = ui.as_weak();
        move |d| {
            press_tuning(&ui, &shared);
            send(&|_, _| {
                Some(Command::StepTuning {
                    direction: direction(d),
                })
            })
        }
    });
    amp.on_jump_tuning({
        let send = send.clone();
        let shared = shared.clone();
        let ui = ui.as_weak();
        move |d| {
            press_tuning(&ui, &shared);
            send(&|st, _| {
                let fm = st.caps.tuner.as_ref()?.band(amp::BandKind::Fm)?;
                let (lo, hi) = fm.range_khz?;
                let f = st.tuner.freq_khz? as i64 + 500 * d.signum() as i64;
                Some(Command::Tune {
                    freq_khz: (f.clamp(lo as i64, hi as i64)) as u32,
                })
            })
        }
    });
    // The FM dial dragged to `frac` (0 to 1 along the scale): the frequency under it,
    // on the band's step, shown at once and sent at a limited rate.
    amp.on_tune_drag({
        let shared = shared.clone();
        let ui = ui.as_weak();
        move |frac, done| {
            let Some(u) = ui.upgrade() else { return };
            let khz = {
                let s = shared.lock().unwrap();
                let Some(fm) = s
                    .state
                    .caps
                    .tuner
                    .as_ref()
                    .and_then(|t| t.band(amp::BandKind::Fm))
                else {
                    return;
                };
                let Some((lo, hi)) = fm.range_khz else { return };
                dial_khz(frac, lo, hi, fm.step_khz)
            };
            u.global::<Amp>()
                .set_drag_frequency(format!("{:.2}", khz as f64 / 1000.0).into());
            // The last position is sent in any case; the same one is not sent twice.
            let _ = done;
            if let Some(tx) = &shared.lock().unwrap().tune_tx {
                tx.send_if_modified(|v| {
                    let new = *v != Some(khz);
                    *v = Some(khz);
                    new
                });
            }
        }
    });
    amp.on_select_preset({
        let send = send.clone();
        let shared = shared.clone();
        let ui = ui.as_weak();
        move |n| {
            if let Some(u) = ui.upgrade() {
                let p = u.global::<Amp>().get_preset();
                press(&ui, &shared, Switch::Preset, &p.to_string(), &n.to_string());
            }
            send(&|_, _| Some(Command::SelectPreset { number: n as u8 }))
        }
    });
    amp.on_select_mode({
        let send = send.clone();
        let shared = shared.clone();
        let ui = ui.as_weak();
        move |id: SharedString| {
            {
                let mut s = shared.lock().unwrap();
                let name = s
                    .state
                    .caps
                    .listening_modes
                    .iter()
                    .find(|m| m.id.eq_ignore_ascii_case(&id))
                    .map_or_else(|| id.to_string(), |m| m.name.clone());
                s.intents.select_mode(&id, &name, Instant::now());
            }
            if let Some(ui) = ui.upgrade() {
                refresh(&ui, &shared);
            }
            send(&|_, _| {
                Some(Command::SetListeningMode {
                    mode_id: id.to_string(),
                })
            })
        }
    });
    amp.on_cycle_mode({
        let send = send.clone();
        let shared = shared.clone();
        let ui = ui.as_weak();
        move |id: SharedString| {
            if let Some(u) = ui.upgrade() {
                let m = u.global::<Amp>().get_mode_id();
                press(&ui, &shared, Switch::Cycle, &m, "");
            }
            send(&|_, _| {
                Some(Command::CycleListeningMode {
                    group_id: id.to_string(),
                })
            })
        }
    });
    amp.on_set_tone({
        let shared = shared.clone();
        let ui = ui.as_weak();
        move |which, value| {
            let Some(ui) = ui.upgrade() else { return };
            let which = if which == 0 {
                intent::Tone::Bass
            } else {
                intent::Tone::Treble
            };
            {
                let mut s = shared.lock().unwrap();
                let Some(caps) = s.state.caps.tone else {
                    return;
                };
                let v = value.clamp(i32::from(caps.min), i32::from(caps.max)) as i8;
                s.intents.set_tone(which, v, Instant::now());
                if let Some(tx) = &s.tone_tx[which as usize] {
                    tx.send_replace(Some(v));
                }
            }
            refresh(&ui, &shared);
        }
    });
    amp.on_store_preset({
        let send = send.clone();
        let shared = shared.clone();
        let ui = ui.as_weak();
        move |n| {
            let before = slot_text(&shared.lock().unwrap().state.caps, n);
            press(&ui, &shared, Switch::Store, &before, "");
            send(&|_, _| Some(Command::StorePreset { number: n as u8 }))
        }
    });
    amp.on_reconnect({
        let send = send.clone();
        move || send(&|_, _| Some(Command::Reconnect))
    });
}

/// Moves the volume target of the selected zone and hands it to the sending task.
/// `pick` gets the targets, the receiver's volume and the zone, and returns the new
/// level (clamped here to the zone's range).
fn change_volume(
    ui: &slint::Weak<AppWindow>,
    shared: &SharedRef,
    pick: impl FnOnce(&mut intent::Intents, Option<u16>, Zone) -> Option<i32>,
) {
    let Some(ui) = ui.upgrade() else { return };
    let zone = Zone(ui.global::<Amp>().get_zone().clamp(1, 3) as u8);
    {
        let mut s = shared.lock().unwrap();
        let Some(z) = s.state.zone(zone) else { return };
        let actual = z.volume;
        // Without the receiver's range, the knob does nothing.
        let Some(max) = s.state.caps.zone(zone).map(|c| c.volume_max) else {
            return;
        };
        let Some(level) = pick(&mut s.intents, actual, zone) else {
            return;
        };
        let level = level.clamp(0, i32::from(max)) as u16;
        s.intents.set_volume(zone, level, Instant::now());
        if let Some(tx) = &s.volume_tx {
            tx.send_replace(Some((zone, level)));
        }
    }
    refresh(&ui, shared);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dial_snaps_to_the_step() {
        assert_eq!(dial_khz(0.0, 87_500, 108_000, 50), 87_500);
        assert_eq!(dial_khz(1.0, 87_500, 108_000, 50), 108_000);
        assert_eq!(dial_khz(0.5, 87_500, 108_000, 50), 97_750);
        assert_eq!(dial_khz(0.4512, 87_500, 108_000, 50), 96_750);
        assert_eq!(dial_khz(2.0, 87_500, 108_000, 100), 108_000);
    }
}
