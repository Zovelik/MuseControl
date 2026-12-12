//! The "Musique du PC" screen: library, search, queue and transport, bridged to the
//! `Music` global. Everything here runs on the window's thread; the scan runs on its
//! own thread and the player on the Tokio runtime, both reporting back through the
//! window's event loop.

use std::cell::RefCell;
use std::collections::HashMap;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use music::{Library, PlayerCommand, PlayerConfig, PlayerHandle, PlayerState, Status, Track};
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::config::Config;
use crate::{AlbumItem, AppWindow, Music, QueueItem, TrackItem};

/// How long the seek bar shows the asked position while the receiver catches up.
const SEEK_HOLD: Duration = Duration::from_secs(2);

#[derive(Default)]
struct Ctx {
    lib: Library,
    /// Albums shown (indexes in `lib.albums`), after the search.
    visible: Vec<usize>,
    /// The album shown in detail (index in `lib.albums`).
    open: Option<usize>,
    covers: HashMap<PathBuf, slint::Image>,
    player: Option<PlayerHandle>,
    last: PlayerState,
    seek: Option<(f64, Instant)>,
    folders: Vec<PathBuf>,
}

thread_local! {
    static CTX: RefCell<Ctx> = RefCell::default();
}

fn with<R>(f: impl FnOnce(&mut Ctx) -> R) -> R {
    CTX.with(|c| f(&mut c.borrow_mut()))
}

/// `m:ss`, or `h:mm:ss` past an hour.
pub fn duration_text(secs: f64) -> String {
    let s = secs.max(0.0).round() as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

fn cover(ctx: &mut Ctx, path: Option<&Path>) -> Option<slint::Image> {
    let path = path?;
    if let Some(i) = ctx.covers.get(path) {
        return Some(i.clone());
    }
    let img = slint::Image::load_from_path(path).ok()?;
    ctx.covers.insert(path.to_owned(), img.clone());
    Some(img)
}

fn album_item(ctx: &mut Ctx, a: usize) -> AlbumItem {
    let album = ctx.lib.albums[a].clone();
    let img = cover(ctx, album.cover.as_deref());
    AlbumItem {
        title: album.title.into(),
        artist: album.artist.into(),
        year: album.year.map(|y| y.to_string()).unwrap_or_default().into(),
        has_cover: img.is_some(),
        cover: img.unwrap_or_default(),
    }
}

fn show_albums(ui: &AppWindow) {
    let music = ui.global::<Music>();
    let items: Vec<AlbumItem> = with(|ctx| {
        let visible = ctx.visible.clone();
        visible.into_iter().map(|a| album_item(ctx, a)).collect()
    });
    music.set_albums(ModelRc::new(VecModel::from(items)));
    let (folders, tracks, albums) = with(|ctx| {
        (
            ctx.folders.len(),
            ctx.lib.tracks.len(),
            ctx.lib.albums.len(),
        )
    });
    music.set_no_folder(folders == 0);
    music.set_folders_text(
        format!(
            "{albums} albums · {tracks} titres · {folders} dossier{}",
            if folders > 1 { "s" } else { "" }
        )
        .into(),
    );
}

fn show_album(ui: &AppWindow) {
    let music = ui.global::<Music>();
    let Some((pos, a)) = with(|ctx| {
        let a = ctx.open?;
        Some((ctx.visible.iter().position(|v| *v == a)?, a))
    }) else {
        music.set_open_album(-1);
        return;
    };
    let (item, tracks, info) = with(|ctx| {
        let item = album_item(ctx, a);
        let album = &ctx.lib.albums[a];
        let tracks: Vec<TrackItem> = album
            .tracks
            .iter()
            .map(|&i| {
                let t = &ctx.lib.tracks[i];
                TrackItem {
                    number: t
                        .number
                        .map(|n| format!("{n:02}"))
                        .unwrap_or_default()
                        .into(),
                    title: t.title.clone().into(),
                    artist: t
                        .artist
                        .clone()
                        .filter(|ar| *ar != album.artist)
                        .unwrap_or_default()
                        .into(),
                    duration: duration_text(t.duration_s).into(),
                }
            })
            .collect();
        let total: f64 = album
            .tracks
            .iter()
            .map(|&i| ctx.lib.tracks[i].duration_s)
            .sum();
        let info = format!(
            "{} titre{} · {}",
            tracks.len(),
            if tracks.len() > 1 { "s" } else { "" },
            duration_text(total)
        );
        (item, tracks, info)
    });
    music.set_album(item);
    music.set_album_tracks(ModelRc::new(VecModel::from(tracks)));
    music.set_album_info(info.into());
    music.set_open_album(pos as i32);
}

fn show_player(ui: &AppWindow) {
    let music = ui.global::<Music>();
    let (st, seek) = with(|ctx| {
        let seek = ctx
            .seek
            .filter(|(_, at)| at.elapsed() < SEEK_HOLD)
            .map(|(s, _)| s);
        if seek.is_none() {
            ctx.seek = None;
        }
        (ctx.last.clone(), seek)
    });
    music.set_status(match st.status {
        Status::Idle => 0,
        Status::Loading => 1,
        Status::Playing => 2,
        Status::Paused => 3,
        Status::Stopped => 4,
    });
    let current = st.queue.current_track().cloned();
    let t = current.as_ref();
    music.set_title(t.map(|t| t.title.clone()).unwrap_or_default().into());
    music.set_artist(t.and_then(|t| t.artist.clone()).unwrap_or_default().into());
    music.set_album_line(
        t.map(|t| match t.year {
            Some(y) => format!("{} · {y}", t.album_title()),
            None => t.album_title(),
        })
        .unwrap_or_default()
        .into(),
    );
    let img = with(|ctx| cover(ctx, t.and_then(|t| t.cover.as_deref())));
    music.set_has_cover(img.is_some());
    music.set_cover(img.unwrap_or_default());
    let position = seek.unwrap_or(st.position_s);
    music.set_position(position as f32);
    music.set_duration(st.duration_s as f32);
    music.set_position_text(duration_text(position).into());
    music.set_duration_text(duration_text(st.duration_s).into());
    music.set_error(st.error.clone().unwrap_or_default().into());
    let queue: Vec<QueueItem> = st
        .queue
        .tracks
        .iter()
        .enumerate()
        .map(|(i, t)| QueueItem {
            title: t.title.clone().into(),
            artist: t.artist.clone().unwrap_or_default().into(),
            duration: duration_text(t.duration_s).into(),
            current: st.queue.current == Some(i),
        })
        .collect();
    music.set_queue(ModelRc::new(VecModel::from(queue)));
}

fn set_library(ui: &AppWindow, lib: Library) {
    with(|ctx| {
        let open = ctx
            .open
            .and_then(|a| ctx.lib.albums.get(a))
            .map(|a| (a.title.clone(), a.artist.clone()));
        ctx.lib = lib;
        ctx.open = open.and_then(|(t, ar)| {
            ctx.lib
                .albums
                .iter()
                .position(|a| a.title == t && a.artist == ar)
        });
    });
    let query = ui.global::<Music>().get_query();
    with(|ctx| ctx.visible = ctx.lib.search(&query));
    show_albums(ui);
    show_album(ui);
}

/// Scans the folders on a thread of its own; the window shows the progress.
fn rescan(ui: &AppWindow) {
    let folders = with(|ctx| ctx.folders.clone());
    if folders.is_empty() {
        return;
    }
    let music = ui.global::<Music>();
    music.set_scanning(true);
    music.set_scan_text("Lecture des dossiers…".into());
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let progress_ui = weak.clone();
        let lib = Library::scan(&folders, &Config::cache_dir(), move |done, total| {
            let _ = progress_ui.upgrade_in_event_loop(move |ui| {
                ui.global::<Music>()
                    .set_scan_text(format!("Lecture : {done} / {total} fichiers").into());
            });
        });
        let _ = weak.upgrade_in_event_loop(move |ui| {
            set_library(&ui, lib);
            ui.global::<Music>().set_scanning(false);
        });
    });
}

fn send(c: PlayerCommand) {
    with(|ctx| {
        if let Some(p) = &ctx.player {
            p.send(c);
        }
    });
}

fn album_tracks(pos: i32) -> Vec<Track> {
    with(|ctx| {
        let Some(&a) = usize::try_from(pos).ok().and_then(|p| ctx.visible.get(p)) else {
            return Vec::new();
        };
        ctx.lib.albums[a]
            .tracks
            .iter()
            .map(|&i| ctx.lib.tracks[i].clone())
            .collect()
    })
}

/// Shows the saved library at once, then reads the folders again in the background.
pub fn setup(ui: &AppWindow, cfg: &Config) {
    let lib = Library::load(&Config::cache_dir());
    with(|ctx| ctx.folders = cfg.music_folders.clone());
    set_library(ui, lib);
    rescan(ui);

    let music = ui.global::<Music>();
    music.on_choose_folder({
        let weak = ui.as_weak();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            let Some(dir) = rfd::FileDialog::new()
                .set_title("Dossier de musique")
                .pick_folder()
            else {
                return;
            };
            let cfg = Config::update(|c| {
                if !c.music_folders.contains(&dir) {
                    c.music_folders.push(dir);
                }
            });
            with(|ctx| ctx.folders = cfg.music_folders);
            show_albums(&ui);
            rescan(&ui);
        }
    });
    music.on_forget_folders({
        let weak = ui.as_weak();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            Config::update(|c| c.music_folders.clear());
            with(|ctx| ctx.folders.clear());
            set_library(&ui, Library::default());
        }
    });
    music.on_rescan({
        let weak = ui.as_weak();
        move || {
            if let Some(ui) = weak.upgrade() {
                rescan(&ui);
            }
        }
    });
    music.on_search({
        let weak = ui.as_weak();
        move |q| {
            let Some(ui) = weak.upgrade() else { return };
            with(|ctx| {
                ctx.visible = ctx.lib.search(&q);
                ctx.open = None;
            });
            show_albums(&ui);
            show_album(&ui);
        }
    });
    music.on_open({
        let weak = ui.as_weak();
        move |pos| {
            let Some(ui) = weak.upgrade() else { return };
            with(|ctx| {
                ctx.open = usize::try_from(pos)
                    .ok()
                    .and_then(|p| ctx.visible.get(p).copied());
            });
            show_album(&ui);
        }
    });
    music.on_close_album({
        let weak = ui.as_weak();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            with(|ctx| ctx.open = None);
            show_album(&ui);
        }
    });
    music.on_play_album(|pos, start| {
        let tracks = album_tracks(pos);
        if !tracks.is_empty() {
            send(PlayerCommand::Play {
                tracks,
                start: start.max(0) as usize,
            });
        }
    });
    music.on_add_album(|pos| send(PlayerCommand::Add(album_tracks(pos))));
    music.on_add_track(|pos, n| {
        if let Some(t) = album_tracks(pos).get(n.max(0) as usize) {
            send(PlayerCommand::Add(vec![t.clone()]));
        }
    });
    music.on_toggle_pause(|| send(PlayerCommand::TogglePause));
    music.on_next(|| send(PlayerCommand::Next));
    music.on_previous(|| send(PlayerCommand::Previous));
    music.on_jump(|i| send(PlayerCommand::Jump(i.max(0) as usize)));
    music.on_remove(|i| send(PlayerCommand::Remove(i.max(0) as usize)));
    music.on_clear_queue(|| send(PlayerCommand::Clear));
    music.on_seek({
        let weak = ui.as_weak();
        move |s| {
            let s = f64::from(s);
            with(|ctx| ctx.seek = Some((s, Instant::now())));
            send(PlayerCommand::Seek(s));
            if let Some(ui) = weak.upgrade() {
                show_player(&ui);
            }
        }
    });
}

/// Starts the player once the receiver's address is known (on the Tokio runtime) and
/// forwards its state to the window.
pub fn start_player(host: IpAddr, ui: slint::Weak<AppWindow>) {
    let renderer = Config::load().renderer;
    let player = music::player::spawn(PlayerConfig { host, renderer });
    let mut rx = player.state();
    let handle = player.clone();
    let _ = ui.upgrade_in_event_loop(move |_| with(|ctx| ctx.player = Some(handle)));
    tokio::spawn(async move {
        let mut saved = Config::load().renderer;
        while rx.changed().await.is_ok() {
            let st = rx.borrow_and_update().clone();
            if st.renderer.is_some() && st.renderer != saved {
                saved = st.renderer.clone();
                let loc = saved.clone();
                Config::update(|c| c.renderer = loc);
            }
            let alive = ui.upgrade_in_event_loop(move |ui| {
                with(|ctx| ctx.last = st);
                show_player(&ui);
            });
            if alive.is_err() {
                return;
            }
        }
    });
}

/// Keeps the screen's own state (the seek target) moving between player updates.
pub fn tick(ui: &AppWindow) {
    if with(|ctx| ctx.seek.is_some()) {
        show_player(ui);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(duration_text(0.0), "0:00");
        assert_eq!(duration_text(205.4), "3:25");
        assert_eq!(duration_text(3725.0), "1:02:05");
    }
}
