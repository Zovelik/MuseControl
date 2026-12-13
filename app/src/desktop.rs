//! Windows desktop integration: one instance at a time, and the transport buttons in
//! the taskbar preview (as music players have them).
//!
//! Elsewhere every instance runs on its own and there is no preview toolbar.

// The symbols and the transport state serve the Windows toolbar only (and the tests).
#![cfg_attr(not(windows), allow(dead_code))]

use crate::{AppWindow, Music};
use slint::ComponentHandle;

/// The symbols of the preview buttons, drawn as filled polygons in a 24-unit box
/// (the same shapes as `Icons` in widgets.slint).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Symbol {
    Previous,
    Play,
    Pause,
    Next,
    Stop,
}

impl Symbol {
    fn polygons(self) -> &'static [&'static [(f32, f32)]] {
        match self {
            Symbol::Play => &[&[(6.0, 3.0), (21.0, 12.0), (6.0, 21.0)]],
            Symbol::Pause => &[
                &[(5.0, 3.0), (10.0, 3.0), (10.0, 21.0), (5.0, 21.0)],
                &[(14.0, 3.0), (19.0, 3.0), (19.0, 21.0), (14.0, 21.0)],
            ],
            Symbol::Previous => &[
                &[(12.0, 4.0), (1.0, 12.0), (12.0, 20.0)],
                &[(23.0, 4.0), (12.0, 12.0), (23.0, 20.0)],
            ],
            Symbol::Next => &[
                &[(1.0, 4.0), (12.0, 12.0), (1.0, 20.0)],
                &[(12.0, 4.0), (23.0, 12.0), (12.0, 20.0)],
            ],
            Symbol::Stop => &[&[(5.0, 5.0), (19.0, 5.0), (19.0, 19.0), (5.0, 19.0)]],
        }
    }
}

/// Coverage (0–255) of each pixel of a `side`×`side` square by the symbol, with a
/// small margin, sampled 4×4 per pixel for smooth edges.
pub fn coverage(symbol: Symbol, side: u32) -> Vec<u8> {
    const N: u32 = 4;
    let margin = 0.12;
    let scale = side as f32 * (1.0 - 2.0 * margin) / 24.0;
    let offset = side as f32 * margin;
    let inside = |x: f32, y: f32| {
        symbol.polygons().iter().any(|poly| {
            // Even-odd rule.
            let mut c = false;
            let mut j = poly.len() - 1;
            for i in 0..poly.len() {
                let (xi, yi) = (poly[i].0 * scale + offset, poly[i].1 * scale + offset);
                let (xj, yj) = (poly[j].0 * scale + offset, poly[j].1 * scale + offset);
                if (yi > y) != (yj > y) && x < (xj - xi) * (y - yi) / (yj - yi) + xi {
                    c = !c;
                }
                j = i;
            }
            c
        })
    };
    let mut out = Vec::with_capacity((side * side) as usize);
    for py in 0..side {
        for px in 0..side {
            let mut hits = 0;
            for sy in 0..N {
                for sx in 0..N {
                    let x = px as f32 + (sx as f32 + 0.5) / N as f32;
                    let y = py as f32 + (sy as f32 + 0.5) / N as f32;
                    hits += u32::from(inside(x, y));
                }
            }
            out.push((hits * 255 / (N * N)) as u8);
        }
    }
    out
}

/// What the preview buttons show: playing (pause offered), whether anything is queued,
/// and whether the computer's sound plays (only its stop button then, as in the window).
fn transport_state(ui: &AppWindow) -> (bool, bool, bool) {
    let music = ui.global::<Music>();
    // Loading counts as playing: the press was taken (optimistic, as the transport bar).
    let playing = matches!(music.get_status(), 1 | 2);
    let queued = slint::Model::row_count(&music.get_queue()) > 0;
    (playing, queued, music.get_live())
}

#[cfg(windows)]
pub use imp::{install, single_instance, tick};

#[cfg(not(windows))]
pub fn single_instance(_ui: &AppWindow) -> bool {
    true
}
#[cfg(not(windows))]
pub fn install(_ui: &AppWindow) {}
#[cfg(not(windows))]
pub fn tick(_ui: &AppWindow) {}

#[cfg(windows)]
mod imp {
    use super::{Symbol, coverage, transport_state};
    use crate::{AppWindow, Music};
    use slint::ComponentHandle;
    use slint::winit_030::WinitWindowAccessor;
    use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::cell::RefCell;
    use std::time::Duration;
    use windows::Win32::Foundation::{
        ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, LPARAM, LRESULT, WPARAM,
    };
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS,
        DeleteObject,
    };
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    };
    use windows::Win32::System::Threading::{
        CreateEventW, INFINITE, SetEvent, WaitForSingleObject,
    };
    use windows::Win32::UI::Shell::{
        DefSubclassProc, ITaskbarList3, SetWindowSubclass, THB_FLAGS, THB_ICON, THB_TOOLTIP,
        THBF_DISABLED, THBF_ENABLED, THBN_CLICKED, THUMBBUTTON, TaskbarList,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        ASFW_ANY, AllowSetForegroundWindow, CreateIconIndirect, GetSystemMetrics, HICON, ICONINFO,
        IsIconic, IsWindowVisible, RegisterWindowMessageW, SM_CXSMICON, SW_RESTORE, SW_SHOW,
        SetForegroundWindow, ShowWindow, WM_COMMAND,
    };
    use windows::core::{PCWSTR, w};

    /// The name shared by the instances. `MUSECONTROL_INSTANCE` gives a separate one, so a
    /// test copy (on the simulated receiver) can run beside the everyday window.
    fn show_event() -> Vec<u16> {
        let tag = std::env::var("MUSECONTROL_INSTANCE").unwrap_or_default();
        format!("Local\\MuseControl-Zovelik.show{tag}")
            .encode_utf16()
            .chain([0])
            .collect()
    }

    /// True for the first instance. A later one asks the first to come to the front and
    /// returns false: it should then end.
    pub fn single_instance(ui: &AppWindow) -> bool {
        // SAFETY: plain Win32 calls on handles this function owns.
        unsafe {
            let name = show_event();
            let Ok(event) = CreateEventW(None, false, false, PCWSTR(name.as_ptr())) else {
                return true;
            };
            if GetLastError() == ERROR_ALREADY_EXISTS {
                // Let the first instance take the foreground (this one has the right to it,
                // having just been started by the user).
                let _ = AllowSetForegroundWindow(ASFW_ANY);
                let _ = SetEvent(event);
                return false;
            }
            let raw = event.0 as isize;
            let weak = ui.as_weak();
            std::thread::spawn(move || {
                loop {
                    WaitForSingleObject(HANDLE(raw as *mut _), INFINITE);
                    let weak = weak.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = weak.upgrade() {
                            bring_to_front(&ui);
                        }
                    });
                }
            });
        }
        true
    }

    /// Shows the window (also from the notification area), restores it and focuses it.
    pub fn bring_to_front(ui: &AppWindow) {
        let _ = ui.show();
        ui.window().set_minimized(false);
        if let Some(hwnd) = hwnd(ui) {
            // SAFETY: the window handle is alive while `ui` is.
            unsafe {
                // Hidden behind Slint's back (it would think the window shown).
                if !IsWindowVisible(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_SHOW);
                }
                if IsIconic(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                }
                let _ = SetForegroundWindow(hwnd);
            }
        }
    }

    fn hwnd(ui: &AppWindow) -> Option<HWND> {
        ui.window()
            .with_winit_window(|w| match w.window_handle().ok()?.as_raw() {
                RawWindowHandle::Win32(h) => Some(HWND(h.hwnd.get() as *mut _)),
                _ => None,
            })
            .flatten()
    }

    const IDS: [u32; 3] = [1, 2, 3];

    struct Bar {
        hwnd: HWND,
        list: ITaskbarList3,
        /// Previous, Play, Pause, Next, Stop
        icons: [HICON; 5],
        added: bool,
        /// What the buttons show now (playing, queued, live); None forces an update.
        shown: Option<(bool, bool, bool)>,
        created_msg: u32,
        ui: slint::Weak<AppWindow>,
    }

    thread_local! {
        static BAR: RefCell<Option<Bar>> = const { RefCell::new(None) };
    }

    /// Hooks the window for the preview buttons, once it exists.
    pub fn install(ui: &AppWindow) {
        if BAR.with(|b| b.borrow().is_some()) {
            return;
        }
        let Some(hwnd) = hwnd(ui) else { return };
        // SAFETY: COM on the UI thread; the subclass lives as long as the window.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let Ok(list) =
                CoCreateInstance::<_, ITaskbarList3>(&TaskbarList, None, CLSCTX_INPROC_SERVER)
            else {
                return;
            };
            if list.HrInit().is_err() {
                return;
            }
            let side = GetSystemMetrics(SM_CXSMICON).clamp(16, 64) as u32;
            let icons = [
                Symbol::Previous,
                Symbol::Play,
                Symbol::Pause,
                Symbol::Next,
                Symbol::Stop,
            ]
            .map(|s| icon(&coverage(s, side), side));
            let created_msg = RegisterWindowMessageW(w!("TaskbarButtonCreated"));
            BAR.with(|b| {
                *b.borrow_mut() = Some(Bar {
                    hwnd,
                    list,
                    icons,
                    added: false,
                    shown: None,
                    created_msg,
                    ui: ui.as_weak(),
                })
            });
            let _ = SetWindowSubclass(hwnd, Some(subclass), 0x7852, 0);
        }
        tick(ui);
    }

    /// Follows the player: the play/pause symbol and whether the buttons are enabled.
    pub fn tick(ui: &AppWindow) {
        let state = transport_state(ui);
        BAR.with(|b| {
            let Ok(mut b) = b.try_borrow_mut() else {
                return;
            };
            let Some(bar) = b.as_mut() else { return };
            if bar.added && bar.shown == Some(state) {
                return;
            }
            let buttons = buttons(bar, state);
            // SAFETY: valid window and icons; the buttons array outlives the call.
            let ok = unsafe {
                if bar.added {
                    bar.list.ThumbBarUpdateButtons(bar.hwnd, &buttons).is_ok()
                } else {
                    bar.list.ThumbBarAddButtons(bar.hwnd, &buttons).is_ok()
                }
            };
            if ok {
                if !bar.added {
                    crate::log_line("## taskbar preview buttons added");
                }
                bar.added = true;
                bar.shown = Some(state);
            }
        });
    }

    fn buttons(bar: &Bar, (playing, queued, live): (bool, bool, bool)) -> [THUMBBUTTON; 3] {
        let tips = [
            crate::i18n::tr("Précédent"),
            crate::i18n::tr(if live {
                "Arrêter le son du PC"
            } else if playing {
                "Pause"
            } else {
                "Lecture"
            }),
            crate::i18n::tr("Suivant"),
        ];
        let icons = [
            bar.icons[0],
            bar.icons[if live {
                4
            } else if playing {
                2
            } else {
                1
            }],
            bar.icons[3],
        ];
        let enabled = [queued && !live, queued || live, queued && !live];
        std::array::from_fn(|i| {
            let mut b = THUMBBUTTON {
                dwMask: THB_ICON | THB_TOOLTIP | THB_FLAGS,
                iId: IDS[i],
                hIcon: icons[i],
                dwFlags: if enabled[i] {
                    THBF_ENABLED
                } else {
                    THBF_DISABLED
                },
                ..Default::default()
            };
            for (d, s) in b.szTip.iter_mut().zip(tips[i].encode_utf16()) {
                *d = s;
            }
            b
        })
    }

    unsafe extern "system" fn subclass(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _id: usize,
        _data: usize,
    ) -> LRESULT {
        let hi = (wparam.0 >> 16) as u32 & 0xffff;
        if msg == WM_COMMAND && hi == THBN_CLICKED {
            let id = (wparam.0 & 0xffff) as u32;
            let ui = BAR.with(|b| {
                b.try_borrow()
                    .ok()
                    .and_then(|b| b.as_ref().map(|b| b.ui.clone()))
            });
            if let Some(ui) = ui {
                // After this message: Slint is not re-entered from inside its event handling.
                slint::Timer::single_shot(Duration::ZERO, move || {
                    let Some(ui) = ui.upgrade() else { return };
                    let music = ui.global::<Music>();
                    match id {
                        1 => music.invoke_previous(),
                        2 => music.invoke_toggle_pause(),
                        3 => music.invoke_next(),
                        _ => {}
                    }
                    tick(&ui);
                });
            }
            return LRESULT(0);
        }
        let created = BAR.with(|b| {
            b.try_borrow()
                .ok()
                .and_then(|b| b.as_ref().map(|b| b.created_msg))
        });
        if created == Some(msg) {
            // The taskbar button was made again (window shown again, Explorer restarted).
            BAR.with(|b| {
                if let Ok(mut b) = b.try_borrow_mut()
                    && let Some(bar) = b.as_mut()
                {
                    bar.added = false;
                    bar.shown = None;
                }
            });
            let ui = BAR.with(|b| {
                b.try_borrow()
                    .ok()
                    .and_then(|b| b.as_ref().map(|b| b.ui.clone()))
            });
            if let Some(ui) = ui {
                slint::Timer::single_shot(Duration::ZERO, move || {
                    if let Some(ui) = ui.upgrade() {
                        tick(&ui);
                    }
                });
            }
        }
        // SAFETY: forwarding to the next procedure with the same arguments.
        unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
    }

    /// A white icon with the given coverage as alpha.
    fn icon(alpha: &[u8], side: u32) -> HICON {
        // SAFETY: the bitmaps are made, filled within their size, turned into an icon
        // and released here.
        unsafe {
            let header = BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: side as i32,
                biHeight: -(side as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            };
            let info = BITMAPINFO {
                bmiHeader: header,
                ..Default::default()
            };
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let Ok(color) = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0)
            else {
                return HICON::default();
            };
            let px = std::slice::from_raw_parts_mut(bits as *mut u32, (side * side) as usize);
            for (p, &a) in px.iter_mut().zip(alpha) {
                *p = (u32::from(a) << 24) | 0x00ff_ffff;
            }
            let mask_bits = vec![0u8; (side.div_ceil(16) * 2 * side) as usize];
            let mask = CreateBitmap(
                side as i32,
                side as i32,
                1,
                1,
                Some(mask_bits.as_ptr().cast()),
            );
            let info = ICONINFO {
                fIcon: true.into(),
                hbmMask: mask,
                hbmColor: color,
                ..Default::default()
            };
            let icon = CreateIconIndirect(&info).unwrap_or_default();
            let _ = DeleteObject(color.into());
            let _ = DeleteObject(mask.into());
            icon
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symbols_are_drawn_inside_their_box() {
        for s in [Symbol::Previous, Symbol::Play, Symbol::Pause, Symbol::Next] {
            let c = coverage(s, 20);
            assert_eq!(c.len(), 400);
            // Corners stay clear; something is drawn.
            assert_eq!(c[0], 0, "{s:?}");
            assert_eq!(c[399], 0, "{s:?}");
            let ink: u32 = c.iter().map(|&a| u32::from(a)).sum();
            assert!(ink > 40 * 255, "{s:?}");
        }
        // Pause has a gap in the middle; play is full there.
        let (pause, play) = (coverage(Symbol::Pause, 20), coverage(Symbol::Play, 20));
        assert_eq!(pause[10 * 20 + 10], 0);
        assert_eq!(play[10 * 20 + 10], 255);
    }
}
