//! The application's own settings on the Réglages screen: which receiver, the icon in
//! the notification area, the shortcuts, starting with Windows, the log. Each change is
//! saved in config.toml and takes effect at once.

use std::net::IpAddr;
use std::time::Duration;

use slint::{ComponentHandle, ModelRc, VecModel};
use tokio::sync::watch;

use crate::config::{Config, Hotkeys};
use crate::{AppWindow, FoundReceiver, Prefs};

/// Whether the icon is in the notification area.
pub fn icon_shown() -> bool {
    #[cfg(windows)]
    return crate::tray::shown();
    #[cfg(not(windows))]
    false
}

fn apply_icon(ui: &AppWindow, on: bool) -> bool {
    #[cfg(windows)]
    return crate::tray::set_icon(ui, on);
    #[cfg(not(windows))]
    {
        let _ = (ui, on);
        false
    }
}

fn apply_hotkeys(ui: &AppWindow, hotkeys: &Hotkeys) {
    #[cfg(windows)]
    crate::tray::set_hotkeys(ui, hotkeys);
    #[cfg(not(windows))]
    let _ = (ui, hotkeys);
}

/// "ctrl+alt+ArrowUp" → "Ctrl + Alt + ↑".
pub fn shortcut_text(spec: &str) -> String {
    spec.split('+')
        .map(|part| match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => "Ctrl".to_owned(),
            "alt" => "Alt".to_owned(),
            "shift" => crate::i18n::tr("Maj"),
            "super" | "win" | "meta" => "Win".to_owned(),
            "arrowup" => "↑".to_owned(),
            "arrowdown" => "↓".to_owned(),
            "arrowleft" => "←".to_owned(),
            "arrowright" => "→".to_owned(),
            _ => part
                .strip_prefix("Key")
                .or_else(|| part.strip_prefix("Digit"))
                .unwrap_or(part)
                .to_owned(),
        })
        .collect::<Vec<_>>()
        .join(" + ")
}

/// The traffic log written by the window.
pub fn log_path() -> std::path::PathBuf {
    let dir = std::env::temp_dir();
    // The long form of the folder (not C:\Users\SIEGFR~1\…), without the \\?\ prefix.
    let dir = std::fs::canonicalize(&dir)
        .ok()
        .and_then(|d| {
            let text = d.to_string_lossy().into_owned();
            text.strip_prefix(r"\\?\").map(std::path::PathBuf::from)
        })
        .unwrap_or(dir);
    dir.join("musecontrol.log")
}

/// The shortcuts as written in Réglages (their key names depend on the language).
pub fn show_hotkey_texts(ui: &AppWindow, hotkeys: &crate::config::Hotkeys) {
    let keys: Vec<slint::SharedString> = [&hotkeys.volume_up, &hotkeys.volume_down, &hotkeys.mute]
        .into_iter()
        .map(|k| shortcut_text(k).into())
        .collect();
    ui.global::<Prefs>()
        .set_hotkey_texts(ModelRc::new(VecModel::from(keys)));
}

fn language_index(setting: &str) -> i32 {
    match setting {
        crate::i18n::FRENCH => 1,
        crate::i18n::ENGLISH_CODE => 2,
        _ => 0,
    }
}

pub fn setup(ui: &AppWindow, cfg: &Config, host_tx: watch::Sender<Option<IpAddr>>) {
    let shown = apply_icon(ui, cfg.tray);
    apply_hotkeys(ui, &cfg.hotkeys);
    let p = ui.global::<Prefs>();
    p.set_host(cfg.host.map(|h| h.to_string()).unwrap_or_default().into());
    p.set_tray(shown);
    p.set_start_minimized(cfg.start_minimized);
    p.set_hotkeys(cfg.hotkeys.enabled);
    show_hotkey_texts(ui, &cfg.hotkeys);
    autostart::migrate();
    p.set_can_autostart(autostart::available());
    p.set_autostart(autostart::enabled());
    p.set_log_path(log_path().display().to_string().into());

    p.on_set_tray({
        let weak = ui.as_weak();
        move |on| {
            let Some(ui) = weak.upgrade() else { return };
            let shown = apply_icon(&ui, on);
            Config::update(|c| c.tray = on);
            ui.global::<Prefs>().set_tray(shown);
        }
    });
    p.on_set_start_minimized({
        let weak = ui.as_weak();
        move |on| {
            Config::update(|c| c.start_minimized = on);
            if let Some(ui) = weak.upgrade() {
                ui.global::<Prefs>().set_start_minimized(on);
            }
        }
    });
    p.on_set_hotkeys({
        let weak = ui.as_weak();
        move |on| {
            let Some(ui) = weak.upgrade() else { return };
            let cfg = Config::update(|c| c.hotkeys.enabled = on);
            apply_hotkeys(&ui, &cfg.hotkeys);
            ui.global::<Prefs>().set_hotkeys(on);
        }
    });
    p.on_set_autostart({
        let weak = ui.as_weak();
        move |on| {
            autostart::set(on);
            if let Some(ui) = weak.upgrade() {
                ui.global::<Prefs>().set_autostart(autostart::enabled());
            }
        }
    });
    p.set_language(language_index(&cfg.language));
    p.on_show_log(|| show_in_folder(&log_path()));
    p.on_search({
        let weak = ui.as_weak();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            let p = ui.global::<Prefs>();
            if p.get_searching() {
                return;
            }
            p.set_searching(true);
            let weak = weak.clone();
            // Discovery waits for answers: it runs on a thread of its own.
            std::thread::spawn(move || {
                let found = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .ok()
                    .and_then(|rt| {
                        rt.block_on(eiscp::discover(&[], Duration::from_secs(2)))
                            .ok()
                    })
                    .unwrap_or_default();
                let items: Vec<(String, String)> = found
                    .iter()
                    .map(|d| (d.model.clone(), d.addr.ip().to_string()))
                    .collect();
                let _ = weak.upgrade_in_event_loop(move |ui| {
                    let p = ui.global::<Prefs>();
                    p.set_searching(false);
                    p.set_searched(true);
                    let items: Vec<FoundReceiver> = items
                        .into_iter()
                        .map(|(name, address)| FoundReceiver {
                            name: name.into(),
                            address: address.into(),
                        })
                        .collect();
                    p.set_found(ModelRc::new(VecModel::from(items)));
                });
            });
        }
    });
    p.on_use_host({
        let weak = ui.as_weak();
        move |text| {
            let Ok(ip) = text.trim().parse::<IpAddr>() else {
                return false;
            };
            Config::update(|c| {
                if c.host != Some(ip) {
                    // The renderer found belongs to the other receiver.
                    c.renderer = None;
                    c.host = Some(ip);
                }
            });
            if let Some(ui) = weak.upgrade() {
                ui.global::<Prefs>().set_host(ip.to_string().into());
            }
            let _ = host_tx.send(Some(ip));
            true
        }
    });
}

/// Opens Explorer on the file's folder, the file selected.
pub fn show_in_folder(path: &std::path::Path) {
    show_files(vec![path.to_path_buf()]);
}

/// Opens the file manager on the first file's folder, with the files of that folder
/// selected (Windows; elsewhere the folder is opened).
pub fn show_files(paths: Vec<std::path::PathBuf>) {
    let Some(dir) = paths
        .first()
        .and_then(|p| p.parent())
        .map(|d| d.to_path_buf())
    else {
        return;
    };
    let files: Vec<_> = paths
        .into_iter()
        .filter(|p| p.parent() == Some(dir.as_path()))
        .collect();
    #[cfg(windows)]
    // Explorer may take a moment to answer: not on the window's thread.
    std::thread::spawn(move || {
        if !explorer::select(&dir, &files) {
            use std::os::windows::process::CommandExt;
            // Explorer reads its own command line: `/select,"C:\a b\c.flac"`. Passed as
            // one argument, Rust would quote it whole, which Explorer does not understand
            // (it then opens the Documents folder).
            let _ = std::process::Command::new("explorer.exe")
                .raw_arg(select_arg(&files[0]))
                .spawn();
        }
    });
    #[cfg(not(windows))]
    {
        let _ = files;
        let _ = std::process::Command::new("xdg-open").arg(dir).spawn();
    }
}

#[cfg(windows)]
mod explorer {
    use std::path::{Path, PathBuf};
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
    use windows::Win32::UI::Shell::Common::ITEMIDLIST;
    use windows::Win32::UI::Shell::{
        ILCreateFromPathW, ILFindLastID, ILFree, SHOpenFolderAndSelectItems,
    };
    use windows::core::HSTRING;

    /// Explorer on `dir` with `files` (all in `dir`) selected. False when the shell
    /// does not know the paths.
    pub fn select(dir: &Path, files: &[PathBuf]) -> bool {
        // SAFETY: COM is set up and released on this thread only; every item list made
        // here is freed once, after the call that reads it.
        unsafe {
            let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
            let folder = ILCreateFromPathW(&HSTRING::from(dir.as_os_str()));
            let items: Vec<*mut ITEMIDLIST> = files
                .iter()
                .map(|f| ILCreateFromPathW(&HSTRING::from(f.as_os_str())))
                .filter(|i| !i.is_null())
                .collect();
            let shown = !folder.is_null() && !items.is_empty() && {
                let children: Vec<*const ITEMIDLIST> = items
                    .iter()
                    .map(|&i| ILFindLastID(i) as *const ITEMIDLIST)
                    .collect();
                SHOpenFolderAndSelectItems(folder, Some(&children), 0).is_ok()
            };
            for i in items {
                ILFree(Some(i));
            }
            if !folder.is_null() {
                ILFree(Some(folder));
            }
            if com {
                CoUninitialize();
            }
            shown
        }
    }
}

/// Explorer's argument that opens a file's folder with the file selected.
#[cfg_attr(not(windows), allow(dead_code))]
fn select_arg(path: &std::path::Path) -> String {
    format!("/select,\"{}\"", path.display())
}

/// Starting with Windows: a value in the user's Run key, never anything for all users.
mod autostart {
    #[cfg(windows)]
    mod imp {
        use windows::Win32::System::Registry::{
            HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW,
            RegSetKeyValueW,
        };
        use windows::core::{HSTRING, w};

        const KEY: windows::core::PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
        const NAME: windows::core::PCWSTR = w!("MuseControl");

        /// A test copy (MUSECONTROL_INSTANCE) never touches it.
        pub fn available() -> bool {
            std::env::var_os("MUSECONTROL_INSTANCE").is_none_or(|v| v.is_empty())
        }

        /// The value of the versions named TX-RZ50 becomes this one's, once.
        pub fn migrate() {
            const OLD: windows::core::PCWSTR = w!("TX-RZ50");
            if !available() {
                return;
            }
            let mut size = 0u32;
            // SAFETY: only the size is asked; the pointers are valid for the call.
            let old = unsafe {
                RegGetValueW(
                    HKEY_CURRENT_USER,
                    KEY,
                    OLD,
                    RRF_RT_REG_SZ,
                    None,
                    None,
                    Some(&mut size),
                )
            };
            if old.is_ok() {
                // SAFETY: constant, NUL-terminated names.
                let _ = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, KEY, OLD) };
                set(true);
            }
        }

        pub fn enabled() -> bool {
            let mut size = 0u32;
            // SAFETY: only the size is asked; the pointers are valid for the call.
            unsafe {
                RegGetValueW(
                    HKEY_CURRENT_USER,
                    KEY,
                    NAME,
                    RRF_RT_REG_SZ,
                    None,
                    None,
                    Some(&mut size),
                )
            }
            .is_ok()
        }

        pub fn set(on: bool) {
            if !available() {
                return;
            }
            if !on {
                // SAFETY: constant, NUL-terminated names.
                let _ = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, KEY, NAME) };
                return;
            }
            let Ok(exe) = std::env::current_exe() else {
                return;
            };
            let command = HSTRING::from(format!("\"{}\"", exe.display()));
            let bytes = (command.len() + 1) * 2;
            // SAFETY: the data is the HSTRING's UTF-16 text with its terminating NUL.
            let _ = unsafe {
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    KEY,
                    NAME,
                    REG_SZ.0,
                    Some(command.as_ptr().cast()),
                    bytes as u32,
                )
            };
        }
    }

    #[cfg(not(windows))]
    mod imp {
        pub fn available() -> bool {
            false
        }
        pub fn enabled() -> bool {
            false
        }
        pub fn set(_on: bool) {}
        pub fn migrate() {}
    }

    pub use imp::{available, enabled, migrate, set};
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explorer_gets_the_path_quoted() {
        let p = std::path::Path::new(r"C:\Music\Daft Punk, 2013\01 Give Life Back.flac");
        assert_eq!(
            select_arg(p),
            r#"/select,"C:\Music\Daft Punk, 2013\01 Give Life Back.flac""#
        );
    }

    #[test]
    fn shortcuts_written_for_people() {
        assert_eq!(shortcut_text("ctrl+alt+ArrowUp"), "Ctrl + Alt + ↑");
        assert_eq!(shortcut_text("ctrl+alt+KeyM"), "Ctrl + Alt + M");
        assert_eq!(shortcut_text("shift+F9"), "Maj + F9");
    }
}
