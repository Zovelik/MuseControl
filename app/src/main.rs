//! TX-RZ50: desktop remote for the Onkyo TX-RZ50.
//!
//! The window (Slint) runs on the main thread. The receiver module runs on a Tokio
//! runtime in the background; each state change is turned into a [`view::View`] and
//! pushed to the window, and each button press becomes an [`amp::Command`].

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod view;

use std::net::{IpAddr, SocketAddr};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use amp::{AmpHandle, AmpState, Command, Direction, Zone};
use anyhow::Result;
use clap::Parser;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

slint::include_modules!();

#[derive(Parser)]
#[command(
    name = "tx-rz50",
    version,
    about = "Desktop remote for the Onkyo TX-RZ50"
)]
struct Args {
    /// Receiver IP address (or the RZ50_HOST variable). Found on the network when left out.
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
}

type SharedRef = Arc<Mutex<Shared>>;

fn main() -> Result<()> {
    let args = Args::parse();
    let ui = AppWindow::new()?;
    let shared: SharedRef = Arc::default();

    connect_callbacks(&ui, &shared);

    let runtime = tokio::runtime::Runtime::new()?;
    runtime.spawn(run_receiver(args, shared.clone(), ui.as_weak()));

    ui.run()?;
    runtime.shutdown_timeout(Duration::from_millis(200));
    Ok(())
}

/// Finds the receiver, starts its module and forwards every state change to the window.
async fn run_receiver(args: Args, shared: SharedRef, ui: slint::Weak<AppWindow>) {
    let addr = match args.host {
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
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
            }
        },
    };

    let amp = onkyo::spawn(onkyo::Config::new(addr));
    let mut rx = amp.state();
    {
        let mut s = shared.lock().unwrap();
        s.amp = Some(amp);
        s.host = addr.ip().to_string();
    }
    loop {
        shared.lock().unwrap().state = rx.borrow_and_update().clone();
        let shared = shared.clone();
        if ui
            .upgrade_in_event_loop(move |ui| refresh(&ui, &shared))
            .is_err()
        {
            break;
        }
        if rx.changed().await.is_err() {
            break;
        }
    }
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
fn refresh(ui: &AppWindow, shared: &SharedRef) {
    let amp = ui.global::<Amp>();
    let zone = Zone(amp.get_zone().clamp(1, 3) as u8);
    let mut s = shared.lock().unwrap();
    let v = view::view(&s.state, zone, &s.host);

    let lists = view::lists(&s.state.caps);
    if s.lists.as_ref() != Some(&lists) {
        apply_lists(ui, &lists);
        s.lists = Some(lists);
    }
    drop(s);

    amp.set_link(v.link);
    amp.set_link_text(v.link_text.into());
    amp.set_model(v.model.into());
    amp.set_firmware(v.firmware.into());
    amp.set_power(v.power);
    amp.set_volume(v.volume);
    amp.set_volume_max(v.volume_max);
    amp.set_muted(v.muted);
    amp.set_input_name(v.input_name.into());
    amp.set_band(v.band.into());
    amp.set_frequency(v.frequency.into());
    amp.set_needle(v.needle);
    amp.set_station(v.station.into());
    amp.set_rds(v.rds);
    amp.set_preset(v.preset);
    amp.set_mode_id(v.mode_id.into());
    amp.set_mode_name(v.mode_name.into());
    amp.set_mode_family(v.mode_family.into());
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
                refresh(&ui, &shared);
            }
        }
    });
    amp.on_toggle_power({
        let send = send.clone();
        move || {
            send(&|st, zone| {
                let on = st.zone(zone)?.power?;
                Some(Command::Power { zone, on: !on })
            })
        }
    });
    amp.on_set_volume({
        let send = send.clone();
        move |level| {
            send(&|st, zone| {
                (st.zone(zone)?.volume != Some(level as u16)).then_some(Command::SetVolume {
                    zone,
                    level: level.max(0) as u16,
                })
            })
        }
    });
    amp.on_step_volume({
        let send = send.clone();
        move |d| {
            send(&|_, zone| {
                Some(Command::StepVolume {
                    zone,
                    direction: direction(d),
                })
            })
        }
    });
    amp.on_toggle_mute({
        let send = send.clone();
        move || send(&|_, zone| Some(Command::Mute { zone, on: None }))
    });
    amp.on_select_band({
        let send = send.clone();
        move |id: SharedString| {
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
        move |d| {
            send(&|_, _| {
                Some(Command::StepTuning {
                    direction: direction(d),
                })
            })
        }
    });
    amp.on_jump_tuning({
        let send = send.clone();
        move |d| {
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
    amp.on_select_preset({
        let send = send.clone();
        move |n| send(&|_, _| Some(Command::SelectPreset { number: n as u8 }))
    });
    amp.on_select_mode({
        let send = send.clone();
        move |id: SharedString| {
            send(&|_, _| {
                Some(Command::SetListeningMode {
                    mode_id: id.to_string(),
                })
            })
        }
    });
    amp.on_cycle_mode({
        let send = send.clone();
        move |id: SharedString| {
            send(&|_, _| {
                Some(Command::CycleListeningMode {
                    group_id: id.to_string(),
                })
            })
        }
    });
    amp.on_reconnect({
        let send = send.clone();
        move || send(&|_, _| Some(Command::Reconnect))
    });
}
