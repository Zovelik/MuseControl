//! Icon in the notification area and keyboard shortcuts that work everywhere (Windows).
//!
//! Both deliver their events on other threads; each event is handed to the window's
//! event loop, where it presses the same buttons as the window does.

use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use slint::ComponentHandle;
use std::cell::RefCell;
use std::sync::Mutex;

use tray_icon::menu::{
    CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu,
};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::config::Hotkeys;
use crate::{Amp, AppWindow};

thread_local! {
    /// The outputs submenu and its lines, rebuilt when the outputs change.
    static OUTPUTS: RefCell<Option<(Submenu, Vec<CheckMenuItem>)>> = const { RefCell::new(None) };
    /// The icon, while it is shown.
    static ICON: RefCell<Option<TrayIcon>> = const { RefCell::new(None) };
    /// The shortcuts, while they are on.
    static HOTKEYS: RefCell<Option<GlobalHotKeyManager>> = const { RefCell::new(None) };
}

/// Whether the icon is in the notification area (closing the window then hides it).
pub fn shown() -> bool {
    ICON.with(|i| i.borrow().is_some())
}

/// Shows or removes the icon. Returns whether it is shown.
pub fn set_icon(ui: &AppWindow, on: bool) -> bool {
    if on == shown() {
        return on;
    }
    if !on {
        ICON.with(|i| i.borrow_mut().take());
        OUTPUTS.with(|o| o.borrow_mut().take());
        return false;
    }
    let Some(icon) = install(ui) else {
        return false;
    };
    ICON.with(|i| *i.borrow_mut() = Some(icon));
    crate::music_ui::show_outputs(ui);
    true
}

/// Makes the icon's menu again, in the language now in use.
pub fn retranslate(ui: &AppWindow) {
    if shown() {
        set_icon(ui, false);
        set_icon(ui, true);
    }
}

/// Registers the shortcuts, or removes them.
pub fn set_hotkeys(ui: &AppWindow, hotkeys: &Hotkeys) {
    HOTKEYS.with(|h| {
        // The old ones are released first, so the same keys can be taken again.
        h.borrow_mut().take();
        *h.borrow_mut() = hotkeys.enabled.then(|| register(ui, hotkeys)).flatten();
    });
}

/// The menu ids of the outputs' lines, in order (read by the menu's event handler).
static OUTPUT_IDS: Mutex<Vec<MenuId>> = Mutex::new(Vec::new());

/// Shows these outputs in the icon's menu, the chosen one ticked.
pub fn set_outputs(labels: &[String], chosen: usize) {
    OUTPUTS.with(|o| {
        let mut o = o.borrow_mut();
        let Some((menu, items)) = o.as_mut() else {
            return;
        };
        let same =
            items.len() == labels.len() && items.iter().zip(labels).all(|(i, l)| i.text() == *l);
        if !same {
            for i in items.drain(..) {
                let _ = menu.remove(&i);
            }
            for l in labels {
                let item = CheckMenuItem::new(l, true, false, None);
                let _ = menu.append(&item);
                items.push(item);
            }
            *OUTPUT_IDS.lock().unwrap() = items.iter().map(|i| i.id().clone()).collect();
        }
        for (n, i) in items.iter().enumerate() {
            i.set_checked(n == chosen);
        }
    });
}

#[derive(Clone, Copy)]
enum Action {
    ShowHide,
    Show,
    Mute,
    PcSound,
    VolumeUp,
    VolumeDown,
    Quit,
}

fn run(ui: &AppWindow, action: Action) {
    let amp = ui.global::<Amp>();
    match action {
        Action::ShowHide if ui.window().is_visible() => {
            let _ = ui.hide();
        }
        Action::ShowHide | Action::Show => {
            let _ = ui.show();
            ui.window().set_minimized(false);
        }
        Action::Mute => amp.invoke_toggle_mute(),
        Action::PcSound => ui.global::<crate::Music>().invoke_toggle_live(),
        Action::VolumeUp => amp.invoke_step_volume(1),
        Action::VolumeDown => amp.invoke_step_volume(-1),
        Action::Quit => {
            let _ = slint::quit_event_loop();
        }
    }
}

fn dispatch(ui: &slint::Weak<AppWindow>, action: Action) {
    let _ = ui.upgrade_in_event_loop(move |ui| run(&ui, action));
}

use crate::i18n::tr;

/// Makes the icon and its menu; `None` when the icon cannot be made.
fn install(ui: &AppWindow) -> Option<TrayIcon> {
    let show = MenuItem::new(tr("Afficher / masquer"), true, None);
    let mute = MenuItem::new(tr("Muet"), true, None);
    let pc = MenuItem::new(tr("Son du PC sur l'ampli : marche / arrêt"), true, None);
    let outputs = Submenu::new(tr("Sortie envoyée à l'ampli"), true);
    let quit = MenuItem::new(tr("Quitter"), true, None);
    let menu = Menu::new();
    menu.append_items(&[
        &show,
        &mute,
        &pc,
        &outputs,
        &PredefinedMenuItem::separator(),
        &quit,
    ])
    .ok()?;
    let items = [
        (show.id().clone(), Action::ShowHide),
        (mute.id().clone(), Action::Mute),
        (pc.id().clone(), Action::PcSound),
        (quit.id().clone(), Action::Quit),
    ];

    let icon = TrayIconBuilder::new()
        .with_tooltip("MuseControl")
        .with_icon(icon())
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .build()
        .ok()?;

    OUTPUTS.with(|o| *o.borrow_mut() = Some((outputs, Vec::new())));
    let weak = ui.as_weak();
    MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |e: MenuEvent| {
        if let Some((_, action)) = items.iter().find(|(id, _)| *id == e.id) {
            dispatch(&weak, *action);
        } else if let Some(n) = OUTPUT_IDS.lock().unwrap().iter().position(|id| *id == e.id) {
            let _ = weak.upgrade_in_event_loop(move |ui| {
                crate::music_ui::choose_output(&ui, n);
            });
        }
    })));
    let weak = ui.as_weak();
    TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| match e {
        TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } => dispatch(&weak, Action::ShowHide),
        TrayIconEvent::DoubleClick { .. } => dispatch(&weak, Action::Show),
        _ => {}
    }));

    Some(icon)
}

/// Shortcuts that cannot be registered (taken by another program) are skipped.
fn register(ui: &AppWindow, hotkeys: &Hotkeys) -> Option<GlobalHotKeyManager> {
    let manager = GlobalHotKeyManager::new().ok()?;
    let mut keys = Vec::new();
    for (text, action) in [
        (&hotkeys.volume_up, Action::VolumeUp),
        (&hotkeys.volume_down, Action::VolumeDown),
        (&hotkeys.mute, Action::Mute),
    ] {
        let Ok(key) = text.parse::<HotKey>() else {
            continue;
        };
        if manager.register(key).is_ok() {
            keys.push((key.id(), action));
        }
    }
    let weak = ui.as_weak();
    GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
        if e.state == HotKeyState::Pressed
            && let Some((_, action)) = keys.iter().find(|(id, _)| *id == e.id)
        {
            dispatch(&weak, *action);
        }
    }));
    Some(manager)
}

/// The program's own icon (its resource 1, from assets/icon/musecontrol.ico), at the size
/// of the notification area; the knob drawn plainly if it cannot be read.
fn icon() -> Icon {
    // SAFETY: a plain system metric query.
    let side = unsafe {
        windows::Win32::UI::WindowsAndMessaging::GetSystemMetrics(
            windows::Win32::UI::WindowsAndMessaging::SM_CXSMICON,
        )
    }
    .max(16) as u32;
    Icon::from_resource(1, Some((side, side))).unwrap_or_else(|_| drawn())
}

fn drawn() -> Icon {
    const N: u32 = 32;
    let mut rgba = Vec::with_capacity((N * N * 4) as usize);
    let c = (N as f32 - 1.0) / 2.0;
    for y in 0..N {
        for x in 0..N {
            let (dx, dy) = (x as f32 - c, y as f32 - c);
            let r = (dx * dx + dy * dy).sqrt();
            let (px, py) = (c + 6.0, c - 6.0);
            let dot = ((x as f32 - px).powi(2) + (y as f32 - py).powi(2)).sqrt();
            let px = if dot < 2.6 {
                [0xff, 0xb3, 0x47, 0xff]
            } else if r < 13.0 {
                [0x2c, 0x2f, 0x34, 0xff]
            } else if r < 15.5 {
                [0x6e, 0xe6, 0xe1, 0xff]
            } else {
                [0, 0, 0, 0]
            };
            rgba.extend_from_slice(&px);
        }
    }
    Icon::from_rgba(rgba, N, N).expect("32×32 RGBA")
}
