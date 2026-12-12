//! Icon in the notification area and keyboard shortcuts that work everywhere (Windows).
//!
//! Both deliver their events on other threads; each event is handed to the window's
//! event loop, where it presses the same buttons as the window does.

use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use slint::ComponentHandle;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::config::Hotkeys;
use crate::{Amp, AppWindow};

/// Keeps the icon and the shortcuts alive.
pub struct Tray {
    _icon: TrayIcon,
    _hotkeys: Option<GlobalHotKeyManager>,
}

#[derive(Clone, Copy)]
enum Action {
    ShowHide,
    Show,
    Mute,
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

/// Shows the icon and registers the shortcuts. Returns `None` when the icon cannot be
/// made; shortcuts that cannot be registered (taken by another program) are skipped.
pub fn install(ui: &AppWindow, hotkeys: &Hotkeys) -> Option<Tray> {
    let show = MenuItem::new("Afficher / masquer", true, None);
    let mute = MenuItem::new("Muet", true, None);
    let up = MenuItem::new("Volume +", true, None);
    let down = MenuItem::new("Volume −", true, None);
    let quit = MenuItem::new("Quitter", true, None);
    let menu = Menu::new();
    menu.append_items(&[
        &show,
        &PredefinedMenuItem::separator(),
        &up,
        &down,
        &mute,
        &PredefinedMenuItem::separator(),
        &quit,
    ])
    .ok()?;
    let items = [
        (show.id().clone(), Action::ShowHide),
        (mute.id().clone(), Action::Mute),
        (up.id().clone(), Action::VolumeUp),
        (down.id().clone(), Action::VolumeDown),
        (quit.id().clone(), Action::Quit),
    ];

    let icon = TrayIconBuilder::new()
        .with_tooltip("TX-RZ50")
        .with_icon(icon())
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .build()
        .ok()?;

    let weak = ui.as_weak();
    MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |e: MenuEvent| {
        if let Some((_, action)) = items.iter().find(|(id, _)| *id == e.id) {
            dispatch(&weak, *action);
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

    let manager = hotkeys.enabled.then(|| register(ui, hotkeys)).flatten();
    Some(Tray {
        _icon: icon,
        _hotkeys: manager,
    })
}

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

/// A small amber knob on a dark disc, drawn here so no image file is needed.
fn icon() -> Icon {
    const N: u32 = 32;
    let mut rgba = Vec::with_capacity((N * N * 4) as usize);
    let c = (N as f32 - 1.0) / 2.0;
    for y in 0..N {
        for x in 0..N {
            let (dx, dy) = (x as f32 - c, y as f32 - c);
            let r = (dx * dx + dy * dy).sqrt();
            // Pointer of the knob, towards the upper right.
            let (px, py) = (c + 6.0, c - 6.0);
            let dot = ((x as f32 - px).powi(2) + (y as f32 - py).powi(2)).sqrt();
            let px = if dot < 2.6 {
                [0xff, 0xb3, 0x47, 0xff]
            } else if r < 13.0 {
                [0x2c, 0x2f, 0x34, 0xff]
            } else if r < 15.5 {
                [0xff, 0xb3, 0x47, 0xff]
            } else {
                [0, 0, 0, 0]
            };
            rgba.extend_from_slice(&px);
        }
    }
    Icon::from_rgba(rgba, N, N).expect("32×32 RGBA")
}
