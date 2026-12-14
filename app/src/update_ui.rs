//! The update banner and the "Mises à jour" card of Réglages, over [`crate::update`].

use std::cell::RefCell;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use slint::ComponentHandle;

use crate::config::Config;
use crate::i18n::{fill, tr};
use crate::update::{self, Install, Release};
use crate::{AppWindow, Prefs, Update};

thread_local! {
    /// The newer release shown in the banner.
    static FOUND: RefCell<Option<Release>> = const { RefCell::new(None) };
}

/// Banner states, as the window knows them.
const NOTHING: i32 = 0;
const AVAILABLE: i32 = 1;
const DOWNLOADING: i32 = 2;
const INSTALLING: i32 = 3;
const FAILED: i32 = 4;

/// The check at start waits for the window to be up and the receiver's link started.
const START_DELAY: Duration = Duration::from_secs(4);

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// "il y a 3 h" for the last check.
fn checked_text(at: Option<u64>) -> String {
    match at {
        None => tr("Pas encore vérifié"),
        Some(at) => {
            let hours = now().saturating_sub(at) / 3600;
            if hours == 0 {
                tr("Vérifié il y a moins d'une heure")
            } else if hours < 48 {
                fill("Vérifié il y a {} h", &[&hours])
            } else {
                fill("Vérifié il y a {} jours", &[&(hours / 24)])
            }
        }
    }
}

pub fn setup(ui: &AppWindow, cfg: &Config, rt: tokio::runtime::Handle) {
    let u = ui.global::<Update>();
    u.set_current(update::current().into());
    u.set_status(checked_text(cfg.update_checked_at).into());
    ui.global::<Prefs>().set_check_updates(cfg.check_updates);

    ui.global::<Prefs>().on_set_check_updates({
        let weak = ui.as_weak();
        move |on| {
            Config::update(|c| c.check_updates = on);
            if let Some(ui) = weak.upgrade() {
                ui.global::<Prefs>().set_check_updates(on);
            }
        }
    });
    u.on_check_now({
        let weak = ui.as_weak();
        let rt = rt.clone();
        move || check(weak.clone(), &rt, true)
    });
    u.on_notes(|| {
        if let Some(r) = FOUND.with(|f| f.borrow().clone()) {
            update::open_page(&r.page);
        }
    });
    u.on_later({
        let weak = ui.as_weak();
        move || {
            if let Some(ui) = weak.upgrade() {
                ui.global::<Update>().set_state(NOTHING);
            }
        }
    });
    u.on_skip({
        let weak = ui.as_weak();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            let skipped = ui.global::<Update>().get_version().to_string();
            Config::update(|c| c.update_skip = Some(skipped));
            ui.global::<Update>().set_state(NOTHING);
        }
    });
    u.on_install({
        let weak = ui.as_weak();
        move || install(weak.clone(), &rt)
    });
}

/// Starts the daily check, once the window is up.
pub fn check_at_start(ui: &AppWindow, cfg: &Config, rt: &tokio::runtime::Handle) {
    let due = cfg
        .update_checked_at
        .is_none_or(|at| now().saturating_sub(at) >= update::CHECK_EVERY.as_secs());
    if !cfg.check_updates || !due {
        return;
    }
    let weak = ui.as_weak();
    let inner = rt.clone();
    rt.spawn(async move {
        tokio::time::sleep(START_DELAY).await;
        let _ = weak.clone().upgrade_in_event_loop(move |ui| {
            check(ui.as_weak(), &inner, false);
        });
    });
}

/// Asks GitHub; `asked`: from Réglages (a skipped version is offered again, and the
/// result or the error is told there).
fn check(weak: slint::Weak<AppWindow>, rt: &tokio::runtime::Handle, asked: bool) {
    if let Some(ui) = weak.upgrade() {
        ui.global::<Update>().set_checking(true);
    }
    rt.spawn(async move {
        let result = tokio::task::spawn_blocking(|| {
            update::latest(update::LATEST_URL, update::CHECK_TIMEOUT)
        })
        .await
        .unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")));
        let _ = weak.upgrade_in_event_loop(move |ui| found(&ui, result, asked));
    });
}

fn found(ui: &AppWindow, result: anyhow::Result<Release>, asked: bool) {
    let u = ui.global::<Update>();
    u.set_checking(false);
    let release = match result {
        Ok(r) => r,
        Err(e) => {
            // Offline, refused, nonsense: only said when asked for.
            crate::log_line(&format!("## update check failed: {e:#}"));
            if asked {
                u.set_status(tr("Vérification impossible : pas de réponse de GitHub").into());
            }
            return;
        }
    };
    let cfg = Config::update(|c| c.update_checked_at = Some(now()));
    let version = release.version.to_string();
    match update::newer(release, update::current()) {
        Some(r) if asked || cfg.update_skip.as_deref() != Some(version.as_str()) => {
            u.set_version(version.clone().into());
            u.set_can_install(Install::detect().asset(&r).is_some());
            u.set_status(fill("La version {} est disponible", &[&version]).into());
            u.set_state(AVAILABLE);
            FOUND.with(|f| *f.borrow_mut() = Some(r));
        }
        Some(_) => u.set_status(checked_text(cfg.update_checked_at).into()),
        None => u.set_status(fill("MuseControl est à jour ({})", &[&update::current()]).into()),
    }
}

fn install(weak: slint::Weak<AppWindow>, rt: &tokio::runtime::Handle) {
    let Some(ui) = weak.upgrade() else { return };
    let Some(release) = FOUND.with(|f| f.borrow().clone()) else {
        return;
    };
    let target = Install::detect();
    let Some(asset) = target.asset(&release).cloned() else {
        // A copy that cannot replace itself: the download page.
        update::open_page(&release.page);
        ui.global::<Update>().set_state(NOTHING);
        return;
    };
    let u = ui.global::<Update>();
    u.set_progress(0.0);
    u.set_state(DOWNLOADING);
    rt.spawn(async move {
        // In the temporary folder, which the installer (a service) can always read.
        let dir = std::env::temp_dir().join("MuseControl-update");
        let shown = std::sync::atomic::AtomicI32::new(-1);
        let progress = {
            let weak = weak.clone();
            move |p: f32| {
                // One step per percent: the window is not flooded.
                let pct = (p * 100.0) as i32;
                if shown.swap(pct, std::sync::atomic::Ordering::Relaxed) != pct {
                    let _ = weak.upgrade_in_event_loop(move |ui| {
                        ui.global::<Update>().set_progress(p);
                    });
                }
            }
        };
        let result =
            tokio::task::spawn_blocking(move || update::download(&release, &asset, &dir, progress))
                .await
                .unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")));
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let u = ui.global::<Update>();
            let started = result.and_then(|file| {
                crate::log_line(&format!("## update: installing {}", file.display()));
                update::apply(&target, &file)
            });
            match started {
                Ok(()) => {
                    u.set_state(INSTALLING);
                    // A moment to show it, then away: the installer replaces the files.
                    slint::Timer::single_shot(Duration::from_millis(800), || {
                        let _ = slint::quit_event_loop();
                    });
                }
                Err(e) => {
                    crate::log_line(&format!("## update failed: {e:#}"));
                    u.set_error(e.to_string().into());
                    u.set_state(FAILED);
                }
            }
        });
    });
}
