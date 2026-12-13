//! The "Musique du PC" screen: library, search, queue and transport, bridged to the
//! `Music` global. Everything here runs on the window's thread; the scan runs on its
//! own thread and the player on the Tokio runtime, both reporting back through the
//! window's event loop.

use std::cell::RefCell;
use std::collections::HashMap;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use music::browse::{self, Column, Group};
use music::{
    Library, PlayerCommand, PlayerConfig, PlayerHandle, PlayerState, Queue, Status, Track,
};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use crate::browse_nav::{History, Place, Selection, TypeAhead, View};
use crate::config::Config;
use crate::i18n::{fill, plural, tr};
use crate::{AlbumItem, AppWindow, GroupItem, MenuEntry, Music, QueueItem, TitleRow, TrackItem};

/// How long the seek bar shows the asked position while the receiver catches up.
const SEEK_HOLD: Duration = Duration::from_secs(2);
/// The delay between the computer and the receiver for its sound: the receiver's own
/// buffer, measured in phase 0 (about 1.8 s), plus the stream's 0.2 s head start.
const LIVE_DELAY: &str = "2 s";
/// How long a command may wait for the renderer before the window gives up on it.
const PENDING_HOLD: Duration = Duration::from_secs(15);

/// What the user just asked the player, shown at once (docs/UI-GUIDELINES.md, rule 1)
/// until the player's state matches it.
#[derive(Debug, Clone)]
pub struct Pending {
    pub queue: Queue,
    /// The state the renderer should reach (`None`: only the queue changed).
    pub target: Option<Status>,
    /// Whether the computer's sound plays then.
    pub live: bool,
    pub at: Instant,
}

/// The queue and state a command leads to, computed locally.
pub fn predict(
    shown: &Queue,
    status: Status,
    position: f64,
    c: &PlayerCommand,
) -> (Queue, Option<Status>) {
    let mut q = shown.clone();
    let target = match c {
        PlayerCommand::Play { tracks, start } => {
            q.play(tracks.clone(), *start);
            Some(Status::Playing)
        }
        PlayerCommand::PlayNow(tracks) => {
            q.play_now(tracks.clone());
            Some(Status::Playing)
        }
        PlayerCommand::Add(tracks) => {
            let start = q.current.is_none() && !tracks.is_empty();
            let at = q.tracks.len();
            q.add(tracks.clone());
            if start {
                q.current = Some(at);
                Some(Status::Playing)
            } else {
                None
            }
        }
        PlayerCommand::Jump(i) if *i < q.tracks.len() => {
            q.current = Some(*i);
            Some(Status::Playing)
        }
        PlayerCommand::Insert { at, tracks } => {
            q.insert(*at, tracks.clone()).then_some(Status::Playing)
        }
        PlayerCommand::Move { from, to } => {
            q.move_track(*from, *to);
            None
        }
        PlayerCommand::Next => q.advance().then_some(Status::Playing),
        PlayerCommand::Previous => {
            if position <= 3.0 {
                q.back();
            }
            Some(Status::Playing)
        }
        PlayerCommand::Remove(i) => {
            let was = q.current;
            q.remove(*i);
            (was == Some(*i) && q.current.is_some()).then_some(Status::Playing)
        }
        PlayerCommand::Clear => {
            q.clear();
            Some(Status::Idle)
        }
        PlayerCommand::TogglePause => match status {
            Status::Playing => Some(Status::Paused),
            _ if q.current.is_some() => Some(Status::Playing),
            _ => None,
        },
        PlayerCommand::Stop => Some(Status::Stopped),
        PlayerCommand::Live(_) => Some(Status::Playing),
        PlayerCommand::Jump(_) | PlayerCommand::Seek(_) => None,
    };
    (q, target)
}

/// [`predict`], also saying whether the computer's sound plays after the command
/// (`live`: it plays now).
pub fn predict_live(
    shown: &Queue,
    status: Status,
    live: bool,
    position: f64,
    c: &PlayerCommand,
) -> (Queue, Option<Status>, bool) {
    let rest = if shown.tracks.is_empty() {
        Status::Idle
    } else {
        Status::Stopped
    };
    match c {
        PlayerCommand::Live(_) => (shown.clone(), Some(Status::Playing), true),
        // The stream has no pause: the button stops it.
        PlayerCommand::TogglePause | PlayerCommand::Stop if live => {
            (shown.clone(), Some(rest), false)
        }
        PlayerCommand::Next | PlayerCommand::Previous | PlayerCommand::Seek(_) if live => {
            (shown.clone(), None, true)
        }
        // Queue edits only edit the queue while it plays.
        PlayerCommand::Add(_)
        | PlayerCommand::Insert { .. }
        | PlayerCommand::Move { .. }
        | PlayerCommand::Remove(_)
        | PlayerCommand::Clear
            if live =>
        {
            let (mut q, _) = predict(shown, status, position, c);
            // Adding to an empty queue picks no track to play.
            if shown.current.is_none() {
                q.current = None;
            }
            (q, None, true)
        }
        _ => {
            let (q, t) = predict(shown, status, position, c);
            // Anything that starts the queue, or stops, ends the stream.
            let ends = t.is_some() || matches!(c, PlayerCommand::Clear | PlayerCommand::Stop);
            (q, t, live && !ends)
        }
    }
}

/// What is being dragged, as the screen names it: "album:3", "track:3:5", "queue:2",
/// "title:12" (a track of the list, by its index in the library) or "selection" (the
/// tracks selected in the list).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Drag {
    Album(i32),
    Track(i32, usize),
    Queued(usize),
    Title(usize),
    Selection,
}

pub fn parse_drag(s: &str) -> Option<Drag> {
    if s == "selection" {
        return Some(Drag::Selection);
    }
    let mut p = s.split(':');
    let kind = p.next()?;
    let a: i64 = p.next()?.parse().ok()?;
    let b: Option<i64> = p.next().map(str::parse).transpose().ok()?;
    match (kind, b) {
        ("album", None) => Some(Drag::Album(i32::try_from(a).ok()?)),
        ("track", Some(n)) => Some(Drag::Track(
            i32::try_from(a).ok()?,
            usize::try_from(n).ok()?,
        )),
        ("queue", None) => Some(Drag::Queued(usize::try_from(a).ok()?)),
        ("title", None) => Some(Drag::Title(usize::try_from(a).ok()?)),
        _ => None,
    }
}

/// True once the player shows what was asked.
pub fn settled(p: &Pending, st: &PlayerState) -> bool {
    let same_queue = st.queue.current == p.queue.current
        && st.queue.tracks.len() == p.queue.tracks.len()
        && st
            .queue
            .tracks
            .iter()
            .zip(&p.queue.tracks)
            .all(|(a, b)| a.path == b.path);
    same_queue
        && st.live == p.live
        && match p.target {
            None => true,
            // Stopped for an empty queue reads as idle.
            Some(Status::Idle) => matches!(st.status, Status::Idle | Status::Stopped),
            Some(t) => st.status == t,
        }
}

#[derive(Default)]
struct Ctx {
    lib: Library,
    /// Albums shown (indexes in `lib.albums`), after the search.
    visible: Vec<usize>,
    /// The album shown in detail (index in `lib.albums`).
    open: Option<usize>,
    covers: HashMap<PathBuf, slint::Image>,
    /// Small covers for dragging, made on first use.
    thumbs: HashMap<PathBuf, slint::Image>,
    /// The way through the library, and the artist or genre chosen in it (by name).
    view: View,
    groups: Vec<Group>,
    group: Option<String>,
    /// The artists of the chosen genre, and the one chosen (none: all of them).
    subs: Vec<Group>,
    sub: Option<String>,
    /// The track list (indexes in `lib.tracks`) as sorted, its selection, and the rows
    /// the window shows (first, how many).
    titles: Vec<usize>,
    sort: Column,
    descending: bool,
    selection: Selection,
    window: (usize, usize),
    /// The track playing when the rows were last made (to mark it).
    playing: Option<PathBuf>,
    history: History,
    typed: TypeAhead,
    scroll_serial: i32,
    /// The capture of the computer's sound, while it plays on the receiver.
    capture: Option<pcsound::Capture>,
    /// The computer's outputs, as last listed, and when.
    outputs: Vec<pcsound::Output>,
    outputs_at: Option<Instant>,
    /// The output chosen for the receiver (`None`: Windows' default one).
    output: Option<String>,
    /// The capture's fall back to the default output was told.
    fell_back_told: bool,
    player: Option<PlayerHandle>,
    last: PlayerState,
    seek: Option<(f64, Instant)>,
    pending: Option<Pending>,
    /// The player's error before the pending command: a new one ends the wait.
    error_before: Option<String>,
    folders: Vec<PathBuf>,
    /// What the right-click menu acts on.
    menu_for: MenuFor,
}

#[derive(Default, Clone)]
enum MenuFor {
    #[default]
    Nothing,
    /// Tracks (indexes in `lib.tracks`), and the album they come from when it is one.
    Tracks(Vec<usize>, Option<usize>),
    Queued(usize),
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

/// Side of the thumbnail shown under the pointer while an album is dragged.
const THUMB: u32 = 56;

/// A square, centred crop of an image scaled down to `side` pixels (box filter).
pub fn thumbnail(
    src: &slint::SharedPixelBuffer<slint::Rgba8Pixel>,
    side: u32,
) -> slint::SharedPixelBuffer<slint::Rgba8Pixel> {
    let (w, h) = (src.width(), src.height());
    let mut out = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(side, side);
    let crop = w.min(h);
    if crop == 0 || side == 0 {
        return out;
    }
    let (x0, y0) = ((w - crop) / 2, (h - crop) / 2);
    let pixels = src.as_slice();
    let dst = out.make_mut_slice();
    for ty in 0..side {
        for tx in 0..side {
            let (sx0, sx1) = (
                x0 + tx * crop / side,
                x0 + ((tx + 1) * crop / side).max(tx * crop / side + 1),
            );
            let (sy0, sy1) = (
                y0 + ty * crop / side,
                y0 + ((ty + 1) * crop / side).max(ty * crop / side + 1),
            );
            let mut acc = [0u32; 4];
            let mut n = 0u32;
            for sy in sy0..sy1.min(h) {
                for sx in sx0..sx1.min(w) {
                    let p = pixels[(sy * w + sx) as usize];
                    acc[0] += u32::from(p.r);
                    acc[1] += u32::from(p.g);
                    acc[2] += u32::from(p.b);
                    acc[3] += u32::from(p.a);
                    n += 1;
                }
            }
            let n = n.max(1);
            dst[(ty * side + tx) as usize] = slint::Rgba8Pixel {
                r: (acc[0] / n) as u8,
                g: (acc[1] / n) as u8,
                b: (acc[2] / n) as u8,
                a: (acc[3] / n) as u8,
            };
        }
    }
    out
}

/// The stand-in for an album without a cover, as the grid draws it: a dark square with
/// a note.
pub fn placeholder(side: u32) -> slint::SharedPixelBuffer<slint::Rgba8Pixel> {
    let mut out = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(side, side);
    let s = side as f32;
    let dst = out.make_mut_slice();
    for y in 0..side {
        for x in 0..side {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            // Diagonal gradient #2a2d32 → #17191c, as in the grid.
            let t = (fx + fy) / (2.0 * s);
            let mix = |a: f32, b: f32| (a + (b - a) * t) as u8;
            let mut p = slint::Rgba8Pixel {
                r: mix(42.0, 23.0),
                g: mix(45.0, 25.0),
                b: mix(50.0, 28.0),
                a: 255,
            };
            // The note: an oval head, a stem and a flag, in units of the side.
            let (u, v) = (fx / s, fy / s);
            let head = ((u - 0.42) / 0.10).powi(2) + ((v - 0.66) / 0.075).powi(2) <= 1.0;
            let stem = (0.49..0.53).contains(&u) && (0.26..0.66).contains(&v);
            let flag = (0.49..0.66).contains(&u) && (v - (0.26 + (u - 0.49) * 0.6)).abs() < 0.035;
            if head || stem || flag {
                p = slint::Rgba8Pixel {
                    r: 108,
                    g: 113,
                    b: 119,
                    a: 255,
                };
            }
            dst[(y * side + x) as usize] = p;
        }
    }
    out
}

/// The small cover of a visible album, or the placeholder when it has none.
fn drag_thumb(pos: i32) -> slint::Image {
    with(|ctx| {
        let Some(&a) = usize::try_from(pos).ok().and_then(|p| ctx.visible.get(p)) else {
            return slint::Image::default();
        };
        let none = PathBuf::new();
        let path = ctx.lib.albums[a].cover.clone().unwrap_or_default();
        if let Some(t) = ctx.thumbs.get(&path) {
            return t.clone();
        }
        let pixels = if path == none {
            None
        } else {
            cover(ctx, Some(&path)).and_then(|i| i.to_rgba8())
        };
        let Some(pixels) = pixels else {
            let t = slint::Image::from_rgba8(placeholder(THUMB));
            ctx.thumbs.insert(path, t.clone());
            return t;
        };
        let t = slint::Image::from_rgba8(thumbnail(&pixels, THUMB));
        ctx.thumbs.insert(path, t.clone());
        t
    })
}

/// The mouse's back button or Alt+Left: the place in the library seen before.
pub fn go_back(ui: &AppWindow) {
    if ui.get_page() != 2 {
        return;
    }
    if let Some(p) = with(|ctx| ctx.history.back()) {
        go_to(ui, p);
    }
}

/// The mouse's forward button or Alt+Right: the place left by going back.
pub fn go_forward(ui: &AppWindow) {
    if ui.get_page() != 2 {
        return;
    }
    if let Some(p) = with(|ctx| ctx.history.forward()) {
        go_to(ui, p);
    }
}

fn here(ctx: &Ctx) -> Place {
    Place {
        view: ctx.view,
        group: ctx.group.clone(),
        sub: ctx.sub.clone(),
        open: ctx.open,
    }
}

/// Notes the place now shown, for back and forward.
fn visited() {
    with(|ctx| {
        let p = here(ctx);
        ctx.history.visit(p);
    });
}

fn go_to(ui: &AppWindow, p: Place) {
    with(|ctx| {
        ctx.view = p.view;
        ctx.group = p.group;
        ctx.sub = p.sub;
        ctx.open = p.open;
    });
    refresh(ui);
}

/// Works out what the view shows (after the search) and shows it.
fn refresh(ui: &AppWindow) {
    let query = ui.global::<Music>().get_query();
    with(|ctx| {
        let matched = ctx.lib.search(&query);
        ctx.groups.clear();
        ctx.subs.clear();
        match ctx.view {
            View::Albums | View::Titles => ctx.visible = matched,
            View::Artists | View::Genres => {
                ctx.groups = if ctx.view == View::Artists {
                    ctx.lib.artists(&matched)
                } else {
                    ctx.lib.genres(&matched)
                };
                let g = chosen(&ctx.groups, &ctx.group).or((!ctx.groups.is_empty()).then_some(0));
                ctx.group = g.map(|g| ctx.groups[g].name.clone());
                ctx.visible = g.map(|g| ctx.groups[g].albums.clone()).unwrap_or_default();
                if ctx.view == View::Genres && g.is_some() {
                    ctx.subs = ctx.lib.artists(&ctx.visible);
                    match chosen(&ctx.subs, &ctx.sub) {
                        Some(s) => ctx.visible = ctx.subs[s].albums.clone(),
                        None => ctx.sub = None,
                    }
                }
            }
        }
        if ctx.view == View::Titles {
            let mut titles = ctx.lib.search_tracks(&query);
            ctx.lib.sort_tracks(&mut titles, ctx.sort, ctx.descending);
            ctx.selection.keep(&titles);
            ctx.titles = titles;
        }
        if ctx.open.is_some_and(|a| !ctx.visible.contains(&a)) || ctx.view == View::Titles {
            ctx.open = None;
        }
    });
    show_groups(ui, &query);
    show_albums(ui);
    show_album(ui);
    show_titles(ui);
}

/// Everything this screen writes from Rust, written again in the language now in use.
pub fn retranslate(ui: &AppWindow) {
    refresh(ui);
    show_player(ui);
    show_outputs(ui);
}

fn chosen(groups: &[Group], name: &Option<String>) -> Option<usize> {
    let name = name.as_ref()?;
    groups.iter().position(|g| &g.name == name)
}

/// A group's name as shown: the library's own names for the albums without an artist or
/// a genre are translated, the others are the files' own.
fn group_name(name: &str) -> String {
    if [browse::VARIOUS, browse::UNKNOWN_ARTIST, browse::NO_GENRE].contains(&name) {
        tr(name)
    } else {
        name.to_owned()
    }
}

fn group_items(groups: &[Group]) -> Vec<GroupItem> {
    groups
        .iter()
        .map(|g| GroupItem {
            name: group_name(&g.name).into(),
            count: g.albums.len().to_string().into(),
        })
        .collect()
}

fn show_groups(ui: &AppWindow, query: &str) {
    let music = ui.global::<Music>();
    let (view, groups, group, subs, sub, all_untagged, empty_titles) = with(|ctx| {
        (
            ctx.view,
            group_items(&ctx.groups),
            chosen(&ctx.groups, &ctx.group),
            ctx.subs.clone(),
            chosen(&ctx.subs, &ctx.sub),
            !ctx.groups.is_empty() && ctx.groups.iter().all(|g| g.name == browse::NO_GENRE),
            ctx.titles.is_empty(),
        )
    });
    music.set_view(view.index());
    music.set_groups(ModelRc::new(VecModel::from(groups.clone())));
    music.set_group_index(group.map_or(-1, |g| g as i32));
    // "Tous les artistes" first: index 0 is the whole genre.
    let mut sub_items = vec![GroupItem {
        name: tr("Tous les artistes").into(),
        count: subs
            .iter()
            .map(|g| g.albums.len())
            .sum::<usize>()
            .to_string()
            .into(),
    }];
    sub_items.extend(group_items(&subs));
    music.set_sub_groups(ModelRc::new(VecModel::from(sub_items)));
    music.set_sub_index(sub.map_or(0, |s| s as i32 + 1));
    let nothing = |none: &str| {
        if query.trim().is_empty() {
            tr(none)
        } else {
            fill("Rien ne correspond à « {} ».", &[&query.trim()])
        }
    };
    let no_album = "Aucun album dans la bibliothèque.";
    let empty = match view {
        View::Albums if with(|ctx| ctx.visible.is_empty()) => nothing(no_album),
        View::Artists | View::Genres if groups.is_empty() => nothing(no_album),
        View::Titles if empty_titles => nothing("Aucun titre dans la bibliothèque."),
        _ => String::new(),
    };
    music.set_empty_text(empty.into());
    music.set_note(
        if view == View::Genres && all_untagged {
            tr("Vos fichiers n'indiquent aucun genre dans leurs étiquettes : tout est rangé dans « Sans genre ».")
        } else {
            String::new()
        }
        .into(),
    );
}

/// Rows a little past the visible part, so a short scroll shows no gap.
const SPARE_ROWS: usize = 12;

fn show_titles(ui: &AppWindow) {
    let music = ui.global::<Music>();
    let (rows, count, sort, desc, sel) = with(|ctx| {
        let (first, shown) = ctx.window;
        let from = first.saturating_sub(SPARE_ROWS);
        let to = (first + shown.max(30) + SPARE_ROWS).min(ctx.titles.len());
        let playing = (!ctx.last.live)
            .then(|| ctx.last.queue.current_track().map(|t| t.path.clone()))
            .flatten();
        ctx.playing = playing.clone();
        let lib = &ctx.lib;
        let rows: Vec<TitleRow> = (from..to.max(from))
            .map(|row| {
                let i = ctx.titles[row];
                let t = &lib.tracks[i];
                TitleRow {
                    row: row as i32,
                    track: i as i32,
                    title: t.title.clone().into(),
                    artist: lib.cell(i, Column::Artist).into(),
                    album: t.album_title().into(),
                    genre: t
                        .genre
                        .as_deref()
                        .map(|g| browse::split_genres(g).join(", "))
                        .unwrap_or_default()
                        .into(),
                    year: t.year.map(|y| y.to_string()).unwrap_or_default().into(),
                    duration: duration_text(t.duration_s).into(),
                    selected: ctx.selection.tracks.contains(&i),
                    playing: playing.as_ref() == Some(&t.path),
                }
            })
            .collect();
        let n = ctx.selection.tracks.len();
        let sel = match n {
            0 => plural(ctx.titles.len(), "{} titre", "{} titres"),
            _ => fill(
                "{} sur {}",
                &[
                    &plural(n, "{} sélectionné", "{} sélectionnés"),
                    &ctx.titles.len(),
                ],
            ),
        };
        (rows, ctx.titles.len(), ctx.sort, ctx.descending, sel)
    });
    music.set_title_count(count as i32);
    // The rows change in place when the same rows stay shown: recreating them (a new
    // model) would lose the press in progress, and a double click with it.
    let old = music.get_title_rows();
    match old.as_any().downcast_ref::<VecModel<TitleRow>>() {
        Some(model)
            if model.row_count() == rows.len()
                && rows.first().map(|r| r.row) == model.row_data(0).map(|r| r.row) =>
        {
            for (i, r) in rows.into_iter().enumerate() {
                if model.row_data(i).as_ref() != Some(&r) {
                    model.set_row_data(i, r);
                }
            }
        }
        _ => music.set_title_rows(ModelRc::new(VecModel::from(rows))),
    }
    music.set_sort_column(sort.index());
    music.set_sort_descending(desc);
    music.set_selection_text(sel.into());
}

/// Brings a row of a list into view.
fn scroll_to(ui: &AppWindow, list: i32, row: usize) {
    let serial = with(|ctx| {
        ctx.scroll_serial += 1;
        ctx.scroll_serial
    });
    let music = ui.global::<Music>();
    music.set_scroll_list(list);
    music.set_scroll_row(row as i32);
    music.set_scroll_serial(serial);
}

/// Shows another way through the library, remembered for the next start.
fn show_view(ui: &AppWindow, view: View) {
    with(|ctx| {
        if ctx.view != view {
            ctx.view = view;
            ctx.open = None;
            ctx.window = (0, 0);
        }
    });
    Config::update(|c| c.music_view = view.key().to_owned());
    refresh(ui);
    visited();
}

fn choose_group(ui: &AppWindow, i: usize, sub: bool) {
    with(|ctx| {
        if sub {
            // Index 0 is "Tous les artistes".
            ctx.sub = i
                .checked_sub(1)
                .and_then(|s| ctx.subs.get(s))
                .map(|g| g.name.clone());
        } else if let Some(g) = ctx.groups.get(i) {
            ctx.group = Some(g.name.clone());
            ctx.sub = None;
        }
        ctx.open = None;
    });
    refresh(ui);
}

/// The tracks a row of the list stands for: the selection when the row is part of a
/// selection of several, else that row's track.
fn row_tracks(row: usize) -> Vec<usize> {
    with(|ctx| {
        let Some(&t) = ctx.titles.get(row) else {
            return Vec::new();
        };
        if ctx.selection.tracks.len() > 1 && ctx.selection.tracks.contains(&t) {
            ctx.selection.in_order(&ctx.titles)
        } else {
            vec![t]
        }
    })
}

fn tracks_of(ids: &[usize]) -> Vec<Track> {
    with(|ctx| {
        ids.iter()
            .filter_map(|&i| ctx.lib.tracks.get(i).cloned())
            .collect()
    })
}

/// Plays from a row of the list: the selection from that track when the row is part of
/// one, else the list from that row on.
fn play_row(row: usize) {
    let (tracks, start) = with(|ctx| {
        let Some(&t) = ctx.titles.get(row) else {
            return (Vec::new(), 0);
        };
        if ctx.selection.tracks.len() > 1 && ctx.selection.tracks.contains(&t) {
            let sel = ctx.selection.in_order(&ctx.titles);
            let start = sel.iter().position(|&s| s == t).unwrap_or(0);
            (sel, start)
        } else {
            (ctx.titles[row..].to_vec(), 0)
        }
    });
    let tracks = tracks_of(&tracks);
    if !tracks.is_empty() {
        send(PlayerCommand::Play { tracks, start });
    }
}

/// Keys in a list: arrows, Home and End move, Enter plays, Ctrl+A selects every track,
/// letters jump to the first name that starts with them.
fn list_key(ui: &AppWindow, list: i32, key: &str) {
    let len = with(|ctx| match list {
        0 => ctx.groups.len(),
        1 => ctx.subs.len() + 1,
        _ => ctx.titles.len(),
    });
    if len == 0 {
        return;
    }
    let current = with(|ctx| match list {
        0 => chosen(&ctx.groups, &ctx.group),
        1 => Some(chosen(&ctx.subs, &ctx.sub).map_or(0, |s| s + 1)),
        _ => ctx.selection.anchor,
    });
    let target = match key {
        "up" => Some(current.map_or(0, |c| c.saturating_sub(1))),
        "down" => Some(current.map_or(0, |c| (c + 1).min(len - 1))),
        "home" => Some(0),
        "end" => Some(len - 1),
        "enter" => {
            if list == 2
                && let Some(c) = current
            {
                play_row(c);
            }
            None
        }
        "all" => {
            if list == 2 {
                with(|ctx| {
                    let titles = ctx.titles.clone();
                    ctx.selection.all(&titles);
                });
                show_titles(ui);
            }
            None
        }
        // Letters, digits and the like; not the keys Slint names with private codes.
        text if text.is_empty()
            || text
                .chars()
                .any(|c| c.is_control() || ('\u{e000}'..='\u{f8ff}').contains(&c)) =>
        {
            None
        }
        text => with(|ctx| {
            let typed = ctx.typed.push(text, Instant::now()).to_owned();
            match list {
                0 => browse::type_ahead(ctx.groups.iter().map(|g| g.name.as_str()), &typed),
                1 => browse::type_ahead(ctx.subs.iter().map(|g| g.name.as_str()), &typed)
                    .map(|s| s + 1),
                _ => {
                    let column = match ctx.sort {
                        Column::Year | Column::Duration => Column::Title,
                        c => c,
                    };
                    let cells: Vec<String> = ctx
                        .titles
                        .iter()
                        .map(|&t| ctx.lib.cell(t, column))
                        .collect();
                    browse::type_ahead(cells.iter().map(String::as_str), &typed)
                }
            }
        }),
    };
    let Some(target) = target else {
        return;
    };
    match list {
        0 | 1 => choose_group(ui, target, list == 1),
        _ => {
            with(|ctx| {
                let titles = ctx.titles.clone();
                ctx.selection.click(&titles, target, false, false);
            });
            show_titles(ui);
        }
    }
    scroll_to(ui, list, target);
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
    let paths: Vec<SharedString> = with(|ctx| {
        ctx.folders
            .iter()
            .map(|f| f.display().to_string().into())
            .collect()
    });
    if music.get_folders().iter().ne(paths.iter().cloned()) {
        music.set_folders(ModelRc::new(VecModel::from(paths)));
    }
    music.set_folders_text(
        format!(
            "{} · {} · {}",
            plural(albums, "{} album", "{} albums"),
            plural(tracks, "{} titre", "{} titres"),
            plural(folders, "{} dossier", "{} dossiers"),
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
            "{} · {}",
            plural(tracks.len(), "{} titre", "{} titres"),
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
    let (mut st, seek, pending) = with(|ctx| {
        // The wait ends when the player shows what was asked, reports an error, or
        // takes too long.
        if let Some(p) = &ctx.pending
            && (settled(p, &ctx.last)
                || p.at.elapsed() > PENDING_HOLD
                || (ctx.last.error.is_some() && ctx.last.error != ctx.error_before))
        {
            ctx.pending = None;
        }
        let seek = ctx
            .seek
            .filter(|(_, at)| at.elapsed() < SEEK_HOLD)
            .map(|(s, _)| s);
        if seek.is_none() {
            ctx.seek = None;
        }
        (ctx.last.clone(), seek, ctx.pending.clone())
    });
    if let Some(p) = &pending {
        if let Some(t) = p.target {
            st.status = t;
        }
        let playing_path = st.queue.current_track().map(|t| t.path.clone());
        if p.queue.current_track().map(|t| &t.path) != playing_path.as_ref() {
            st.duration_s = p.queue.current_track().map_or(0.0, |t| t.duration_s);
        }
        st.queue = p.queue.clone();
    }
    music.set_pending(pending.is_some());
    music.set_status(match st.status {
        Status::Idle => 0,
        Status::Loading => 1,
        Status::Playing => 2,
        Status::Paused => 3,
        Status::Stopped => 4,
    });
    let live = pending.as_ref().map_or(st.live, |p| p.live);
    music.set_live(live);
    let current = (!live).then(|| st.queue.current_track().cloned()).flatten();
    let t = current.as_ref();
    if live {
        music.set_title(tr("Son du PC").into());
        music.set_artist(tr("Ce que joue l'ordinateur").into());
        music.set_album_line(fill("En direct · décalage ≈ {}", &[&LIVE_DELAY]).into());
    } else {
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
    }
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
    let playing = (!st.live)
        .then(|| st.queue.current_track().map(|t| t.path.clone()))
        .flatten();
    if with(|ctx| ctx.view == View::Titles && ctx.playing != playing) {
        show_titles(ui);
    }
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
    refresh(ui);
}

/// Scans the folders on a thread of its own; the window shows the progress.
fn rescan(ui: &AppWindow) {
    let folders = with(|ctx| ctx.folders.clone());
    if folders.is_empty() {
        return;
    }
    let music = ui.global::<Music>();
    music.set_scanning(true);
    music.set_scan_text(tr("Lecture des dossiers…").into());
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let progress_ui = weak.clone();
        let lib = Library::scan(&folders, &Config::cache_dir(), move |done, total| {
            let _ = progress_ui.upgrade_in_event_loop(move |ui| {
                ui.global::<Music>()
                    .set_scan_text(fill("Lecture : {} / {} fichiers", &[&done, &total]).into());
            });
        });
        let _ = weak.upgrade_in_event_loop(move |ui| {
            set_library(&ui, lib);
            ui.global::<Music>().set_scanning(false);
        });
    });
}

/// Sends a command and shows its outcome at once, marked as pending.
fn send(c: PlayerCommand) {
    let starts = with(|ctx| {
        let Some(p) = ctx.player.clone() else {
            return false;
        };
        let (shown, status, live) = match &ctx.pending {
            Some(pe) => (
                pe.queue.clone(),
                pe.target.unwrap_or(ctx.last.status),
                pe.live,
            ),
            None => (ctx.last.queue.clone(), ctx.last.status, ctx.last.live),
        };
        let (queue, target, live) = predict_live(&shown, status, live, ctx.last.position_s, &c);
        let moved =
            queue.current_track().map(|t| &t.path) != shown.current_track().map(|t| &t.path);
        if moved {
            ctx.seek = Some((0.0, Instant::now()));
        }
        ctx.error_before = ctx.last.error.clone();
        let starts = target == Some(Status::Playing);
        ctx.pending = Some(Pending {
            queue,
            target,
            live,
            at: Instant::now(),
        });
        p.send(c);
        starts
    });
    if let Some(ui) = UI.with(|u| u.borrow().upgrade()) {
        if starts {
            ui.global::<crate::Amp>().invoke_use_network_input();
        }
        show_player(&ui);
    }
}

thread_local! {
    static UI: RefCell<slint::Weak<AppWindow>> = RefCell::default();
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

// Drawn icons of the right-click menu (24-unit boxes, stroked).
mod menu_icon {
    pub const PLAY: &str = "M 6 4 L 19 12 L 6 20 Z";
    pub const NEXT: &str = "M 3 5 L 11 10 L 3 15 Z M 14 6 L 21 6 M 14 12 L 21 12 M 3 19 L 21 19";
    pub const ADD: &str = "M 12 5 L 12 19 M 5 12 L 19 12";
    pub const ALBUM: &str =
        "M 12 3 A 9 9 0 1 0 12 21 A 9 9 0 1 0 12 3 M 12 10 A 2 2 0 1 0 12 14 A 2 2 0 1 0 12 10";
    pub const ARTIST: &str =
        "M 12 4 A 4 4 0 1 0 12 12 A 4 4 0 1 0 12 4 M 4 21 Q 4 14 12 14 Q 20 14 20 21";
    pub const FOLDER: &str = "M 3 6 L 9 6 L 11 8 L 21 8 L 21 19 L 3 19 Z";
    pub const REMOVE: &str = "M 7 7 L 17 17 M 17 7 L 7 17";
    pub const TOP: &str = "M 5 4 L 19 4 M 12 20 L 12 8 M 7 13 L 12 8 L 17 13";
    pub const END: &str = "M 5 20 L 19 20 M 12 4 L 12 16 M 7 11 L 12 16 L 17 11";
}

fn entry(label: &str, icon: &str, action: &str, separator: bool) -> MenuEntry {
    MenuEntry {
        label: tr(label).into(),
        icon: icon.into(),
        action: action.into(),
        separator,
    }
}

/// Opens the right-click menu for a track of the list (`title`, by row), a track of the
/// album shown (`track`), an album (`album`, by place) or a queued track (`queue`).
fn open_menu(ui: &AppWindow, kind: &str, id: i32, sub: i32) {
    let id = id.max(0) as usize;
    let target = with(|ctx| match kind {
        "title" => {
            let Some(&t) = ctx.titles.get(id) else {
                return MenuFor::Nothing;
            };
            let ids = if ctx.selection.tracks.len() > 1 && ctx.selection.tracks.contains(&t) {
                ctx.selection.in_order(&ctx.titles)
            } else {
                vec![t]
            };
            MenuFor::Tracks(ids, None)
        }
        "track" | "album" => {
            let Some(&a) = ctx.visible.get(id) else {
                return MenuFor::Nothing;
            };
            let tracks = &ctx.lib.albums[a].tracks;
            if kind == "track" {
                tracks
                    .get(sub.max(0) as usize)
                    .map_or(MenuFor::Nothing, |&t| MenuFor::Tracks(vec![t], None))
            } else {
                MenuFor::Tracks(tracks.clone(), Some(a))
            }
        }
        "queue" => MenuFor::Queued(id),
        _ => MenuFor::Nothing,
    });
    let in_album = kind == "track";
    let entries = match &target {
        MenuFor::Nothing => return,
        MenuFor::Tracks(ids, album) => {
            let n = ids.len();
            let (play, next, add) = if album.is_some() {
                (
                    tr("Lire l'album"),
                    tr("Lire l'album ensuite"),
                    tr("Ajouter l'album à la file"),
                )
            } else if n > 1 {
                (
                    fill("Lire les {} titres", &[&n]),
                    fill("Lire les {} titres ensuite", &[&n]),
                    fill("Ajouter les {} titres à la file", &[&n]),
                )
            } else {
                (
                    tr("Lire maintenant"),
                    tr("Lire ensuite"),
                    tr("Ajouter à la file"),
                )
            };
            let mut v = vec![
                entry(&play, menu_icon::PLAY, "play", false),
                entry(&next, menu_icon::NEXT, "next", false),
                entry(&add, menu_icon::ADD, "add", false),
            ];
            if album.is_some() {
                v.push(entry("Ouvrir l'album", menu_icon::ALBUM, "album", true));
            } else if !in_album {
                v.push(entry("Aller à l'album", menu_icon::ALBUM, "album", true));
            }
            v.push(entry(
                "Aller à l'artiste",
                menu_icon::ARTIST,
                "artist",
                in_album,
            ));
            v.push(entry(
                "Afficher dans l'Explorateur",
                menu_icon::FOLDER,
                "reveal",
                false,
            ));
            v
        }
        MenuFor::Queued(_) => vec![
            entry("Lire maintenant", menu_icon::PLAY, "play", false),
            entry("Retirer de la file", menu_icon::REMOVE, "remove", false),
            entry("Monter en tête", menu_icon::TOP, "top", true),
            entry("Descendre à la fin", menu_icon::END, "end", false),
        ],
    };
    with(|ctx| ctx.menu_for = target);
    let music = ui.global::<Music>();
    music.set_menu(ModelRc::new(VecModel::from(entries)));
    music.set_menu_open(true);
}

/// The album of a track, as an index in `lib.albums`.
fn album_of(ctx: &Ctx, track: usize) -> Option<usize> {
    ctx.lib
        .albums
        .iter()
        .position(|a| a.tracks.contains(&track))
}

/// Shows an album in detail, from the album grid, whatever the view and search were.
fn go_to_album(ui: &AppWindow, album: usize) {
    ui.global::<Music>().set_query("".into());
    with(|ctx| {
        ctx.view = View::Albums;
        ctx.open = None;
    });
    refresh(ui);
    with(|ctx| ctx.open = Some(album).filter(|a| ctx.visible.contains(a)));
    Config::update(|c| c.music_view = View::Albums.key().to_owned());
    show_album(ui);
    visited();
}

/// Shows the artist of an album in the Artistes view.
fn go_to_artist(ui: &AppWindow, album: usize) {
    ui.global::<Music>().set_query("".into());
    with(|ctx| {
        ctx.view = View::Artists;
        ctx.open = None;
        ctx.groups = ctx.lib.artists(&ctx.lib.search(""));
        ctx.group = ctx
            .groups
            .iter()
            .find(|g| g.albums.contains(&album))
            .map(|g| g.name.clone());
    });
    Config::update(|c| c.music_view = View::Artists.key().to_owned());
    refresh(ui);
    if let Some(g) = with(|ctx| chosen(&ctx.groups, &ctx.group)) {
        scroll_to(ui, 0, g);
    }
    visited();
}

fn menu_pick(ui: &AppWindow, action: &str) {
    let target = with(|ctx| std::mem::take(&mut ctx.menu_for));
    match target {
        MenuFor::Nothing => {}
        MenuFor::Queued(i) => match action {
            "play" => send(PlayerCommand::Jump(i)),
            "remove" => send(PlayerCommand::Remove(i)),
            "top" => send(PlayerCommand::Move { from: i, to: 0 }),
            "end" => {
                let len = with(|ctx| ctx.last.queue.tracks.len());
                send(PlayerCommand::Move { from: i, to: len });
            }
            _ => {}
        },
        MenuFor::Tracks(ids, album) => {
            let Some(&first) = ids.first() else { return };
            match action {
                "play" => send(PlayerCommand::PlayNow(tracks_of(&ids))),
                "next" => {
                    let at = with(|ctx| {
                        let q = &ctx.last.queue;
                        q.current.map_or(q.tracks.len(), |c| c + 1)
                    });
                    send(PlayerCommand::Insert {
                        at,
                        tracks: tracks_of(&ids),
                    });
                }
                "add" => send(PlayerCommand::Add(tracks_of(&ids))),
                "album" | "artist" => {
                    let Some(a) = album.or_else(|| with(|ctx| album_of(ctx, first))) else {
                        return;
                    };
                    if action == "album" {
                        go_to_album(ui, a);
                    } else {
                        go_to_artist(ui, a);
                    }
                }
                "reveal" => {
                    // Every chosen track of the first one's folder selected there.
                    crate::prefs::show_files(tracks_of(&ids).into_iter().map(|t| t.path).collect());
                }
                _ => {}
            }
        }
    }
}

/// Shows the saved library at once, then reads the folders again in the background.
pub fn setup(ui: &AppWindow, cfg: &Config) {
    UI.with(|u| *u.borrow_mut() = ui.as_weak());
    let lib = Library::load(&Config::cache_dir());
    with(|ctx| {
        ctx.folders = cfg.music_folders.clone();
        ctx.output = cfg.pc_sound_output.clone();
        ctx.view = View::from_key(&cfg.music_view);
    });
    set_library(ui, lib);
    visited();

    rescan(ui);

    let music = ui.global::<Music>();
    music.on_choose_folder({
        let weak = ui.as_weak();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            let Some(dir) = rfd::FileDialog::new()
                .set_title(tr("Dossier de musique"))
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
    music.on_remove_folder({
        let weak = ui.as_weak();
        move |i| {
            let Some(ui) = weak.upgrade() else { return };
            let Some(dir) = with(|ctx| ctx.folders.get(i as usize).cloned()) else {
                return;
            };
            let cfg = Config::update(|c| c.music_folders.retain(|f| *f != dir));
            with(|ctx| ctx.folders = cfg.music_folders);
            if with(|ctx| ctx.folders.is_empty()) {
                set_library(&ui, Library::default());
            } else {
                show_albums(&ui);
                rescan(&ui);
            }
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
            let _ = q;
            with(|ctx| {
                ctx.open = None;
                ctx.window = (0, 0);
            });
            refresh(&ui);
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
            visited();
        }
    });
    music.on_close_album({
        let weak = ui.as_weak();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            with(|ctx| ctx.open = None);
            show_album(&ui);
            visited();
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
    music.on_choose_output({
        let weak = ui.as_weak();
        move |i| {
            if let Some(ui) = weak.upgrade() {
                choose_output(&ui, i.max(0) as usize);
            }
        }
    });
    music.on_toggle_live({
        let weak = ui.as_weak();
        move || {
            if let Some(ui) = weak.upgrade() {
                toggle_live(&ui);
            }
        }
    });
    music.on_next(|| send(PlayerCommand::Next));
    music.on_previous(|| send(PlayerCommand::Previous));
    music.on_jump(|i| send(PlayerCommand::Jump(i.max(0) as usize)));
    music.on_remove(|i| send(PlayerCommand::Remove(i.max(0) as usize)));
    music.on_payload(|name| name.into());
    music.on_drag_thumb(drag_thumb);
    // Something dragged onto the queue, to go before position `at`.
    music.on_drop(|what, at| {
        let at = at.max(0) as usize;
        match parse_drag(&what) {
            Some(Drag::Album(pos)) => send(PlayerCommand::Insert {
                at,
                tracks: album_tracks(pos),
            }),
            Some(Drag::Track(pos, n)) => {
                if let Some(t) = album_tracks(pos).get(n) {
                    send(PlayerCommand::Insert {
                        at,
                        tracks: vec![t.clone()],
                    });
                }
            }
            Some(Drag::Queued(from)) => send(PlayerCommand::Move { from, to: at }),
            Some(Drag::Title(t)) => send(PlayerCommand::Insert {
                at,
                tracks: tracks_of(&[t]),
            }),
            Some(Drag::Selection) => {
                let ids = with(|ctx| ctx.selection.in_order(&ctx.titles));
                send(PlayerCommand::Insert {
                    at,
                    tracks: tracks_of(&ids),
                });
            }
            None => {}
        }
    });
    music.on_move_item(|from, to| {
        send(PlayerCommand::Move {
            from: from.max(0) as usize,
            to: to.max(0) as usize,
        })
    });
    music.on_clear_queue(|| send(PlayerCommand::Clear));
    music.on_context({
        let weak = ui.as_weak();
        move |kind, id, sub| {
            if let Some(ui) = weak.upgrade() {
                open_menu(&ui, &kind, id, sub);
            }
        }
    });
    music.on_menu_pick({
        let weak = ui.as_weak();
        move |action| {
            if let Some(ui) = weak.upgrade() {
                menu_pick(&ui, &action);
            }
        }
    });
    music.on_show_view({
        let weak = ui.as_weak();
        move |v| {
            if let Some(ui) = weak.upgrade() {
                show_view(&ui, View::from_index(v));
            }
        }
    });
    for sub in [false, true] {
        let weak = ui.as_weak();
        let choose = move |i: i32| {
            if let Some(ui) = weak.upgrade() {
                choose_group(&ui, i.max(0) as usize, sub);
                visited();
            }
        };
        if sub {
            music.on_choose_sub(choose);
        } else {
            music.on_choose_group(choose);
        }
    }
    music.on_list_key({
        let weak = ui.as_weak();
        move |list, key| {
            if let Some(ui) = weak.upgrade() {
                list_key(&ui, list, &key);
            }
        }
    });
    music.on_titles_scrolled({
        let weak = ui.as_weak();
        move |first, shown| {
            let Some(ui) = weak.upgrade() else { return };
            let window = (first.max(0) as usize, shown.max(0) as usize);
            // New rows only when the shown part nears the edge of those made.
            let remake = with(|ctx| {
                let (old, old_shown) = ctx.window;
                let moved = window.0.abs_diff(old) >= SPARE_ROWS / 2 || window.1 > old_shown;
                if moved {
                    ctx.window = window;
                }
                moved
            });
            if remake {
                show_titles(&ui);
            }
        }
    });
    music.on_sort_titles({
        let weak = ui.as_weak();
        move |c| {
            let Some(ui) = weak.upgrade() else { return };
            with(|ctx| {
                let column = Column::from_index(c);
                // The same column again turns the order around.
                ctx.descending = ctx.sort == column && !ctx.descending;
                ctx.sort = column;
                let mut titles = std::mem::take(&mut ctx.titles);
                ctx.lib.sort_tracks(&mut titles, ctx.sort, ctx.descending);
                ctx.titles = titles;
                ctx.selection.anchor = None;
            });
            show_titles(&ui);
        }
    });
    music.on_title_click({
        let weak = ui.as_weak();
        move |row, ctrl, shift| {
            let Some(ui) = weak.upgrade() else { return };
            with(|ctx| {
                let titles = ctx.titles.clone();
                ctx.selection
                    .click(&titles, row.max(0) as usize, ctrl, shift);
            });
            show_titles(&ui);
        }
    });
    music.on_title_play(|row| play_row(row.max(0) as usize));
    music.on_title_add(|row| {
        let tracks = tracks_of(&row_tracks(row.max(0) as usize));
        if !tracks.is_empty() {
            send(PlayerCommand::Add(tracks));
        }
    });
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

/// Starts the computer's sound on the receiver, or stops it.
fn toggle_live(ui: &AppWindow) {
    let live = with(|ctx| ctx.pending.as_ref().map_or(ctx.last.live, |p| p.live));
    if live {
        send(PlayerCommand::Stop);
        return;
    }
    if with(|ctx| ctx.player.is_none()) {
        ui.global::<Music>()
            .set_error(tr("L'ampli n'est pas encore trouvé.").into());
        return;
    }
    let chosen = with(|ctx| ctx.output.clone());
    match pcsound::Capture::start(chosen.as_deref()) {
        Ok(c) => {
            let feed = c.feed();
            if c.fell_back() {
                tell_fell_back(ui);
            }
            with(|ctx| {
                ctx.fell_back_told = c.fell_back();
                ctx.capture = Some(c);
            });
            send(PlayerCommand::Live(music::LiveSource(feed)));
        }
        Err(e) => ui
            .global::<Music>()
            .set_error(fill("Capture du son impossible : {}", &[&e]).into()),
    }
}

/// How often the list of outputs is read again (outputs plugged in or removed).
const OUTPUTS_EVERY: Duration = Duration::from_secs(3);

fn tell_fell_back(ui: &AppWindow) {
    ui.global::<Music>().set_error(
        tr("La sortie choisie n'est pas là : le son vient de la sortie par défaut de Windows.")
            .into(),
    );
}

/// The selector's lines: Windows' default output first, then each output by name.
pub fn output_labels(outputs: &[pcsound::Output]) -> Vec<String> {
    let default = outputs.iter().find(|o| o.default).map(|o| o.name.as_str());
    let mut v = vec![match default {
        Some(n) => fill("Sortie par défaut de Windows ({})", &[&n]),
        None => tr("Sortie par défaut de Windows"),
    }];
    v.extend(outputs.iter().map(|o| o.name.clone()));
    v
}

/// The selector's line for the chosen output (0, the default one, when it is not
/// there).
pub fn output_index(outputs: &[pcsound::Output], chosen: Option<&str>) -> usize {
    chosen
        .and_then(|id| outputs.iter().position(|o| o.id == id))
        .map_or(0, |i| i + 1)
}

/// Reads the outputs again; the selector and the icon's menu follow.
fn refresh_outputs(ui: &AppWindow) {
    let list = pcsound::outputs();
    let changed = with(|ctx| {
        ctx.outputs_at = Some(Instant::now());
        let changed = ctx.outputs != list;
        ctx.outputs = list;
        changed
    });
    if changed {
        show_outputs(ui);
    }
}

pub fn show_outputs(ui: &AppWindow) {
    let (labels, index, name) = with(|ctx| {
        let labels = output_labels(&ctx.outputs);
        let index = output_index(&ctx.outputs, ctx.output.as_deref());
        // The name of what is captured: the chosen output, else the default one.
        let name = match index {
            0 => ctx
                .outputs
                .iter()
                .find(|o| o.default)
                .map(|o| o.name.clone())
                .unwrap_or_default(),
            i => ctx.outputs[i - 1].name.clone(),
        };
        (labels, index, name)
    });
    let music = ui.global::<Music>();
    let items: Vec<slint::SharedString> = labels.iter().map(|l| l.into()).collect();
    music.set_outputs(ModelRc::new(VecModel::from(items)));
    music.set_output_index(index as i32);
    music.set_output_name(name.into());
    #[cfg(windows)]
    crate::tray::set_outputs(&labels, index);
}

/// The output chosen in the selector or the icon's menu (0: Windows' default one).
pub fn choose_output(ui: &AppWindow, index: usize) {
    let id = with(|ctx| match index {
        0 => Some(None),
        i => ctx.outputs.get(i - 1).map(|o| Some(o.id.clone())),
    });
    let Some(id) = id else { return };
    let saved = id.clone();
    Config::update(|c| c.pc_sound_output = saved);
    let switched = with(|ctx| {
        ctx.output = id.clone();
        ctx.fell_back_told = false;
        ctx.capture.as_mut().map(|c| c.switch(id.as_deref()))
    });
    match switched {
        Some(Err(e)) => ui
            .global::<Music>()
            .set_error(fill("Changement de sortie impossible : {}", &[&e]).into()),
        Some(Ok(())) if with(|ctx| ctx.capture.as_ref().is_some_and(|c| c.fell_back())) => {
            tell_fell_back(ui);
            with(|ctx| ctx.fell_back_told = true);
        }
        _ => {}
    }
    show_outputs(ui);
}

/// Keeps the screen's own state (the seek target) moving between player updates.
pub fn tick(ui: &AppWindow) {
    if with(|ctx| ctx.outputs_at.is_none_or(|t| t.elapsed() >= OUTPUTS_EVERY)) {
        refresh_outputs(ui);
    }
    // A chosen output unplugged while its sound plays: said once.
    let fell = with(|ctx| {
        let fell = !ctx.fell_back_told && ctx.capture.as_ref().is_some_and(|c| c.fell_back());
        if fell {
            ctx.fell_back_told = true;
        }
        fell
    });
    if fell {
        tell_fell_back(ui);
    }
    // The capture runs only while the sound plays (or starts) on the receiver.
    with(|ctx| {
        let live = ctx.pending.as_ref().map_or(ctx.last.live, |p| p.live);
        if !live && ctx.capture.is_some() {
            ctx.capture = None;
        }
    });
    if with(|ctx| ctx.seek.is_some() || ctx.pending.is_some()) {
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

    fn track(name: &str) -> Track {
        Track {
            path: format!("{name}.flac").into(),
            title: name.into(),
            artist: None,
            album: None,
            album_artist: None,
            number: None,
            disc: None,
            year: None,
            genre: None,
            duration_s: 100.0,
            size: 1,
            modified: 0,
            cover: None,
        }
    }

    #[test]
    fn thumbnails_are_square_crops() {
        let mut src = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(4, 2);
        for (i, p) in src.make_mut_slice().iter_mut().enumerate() {
            let v = if i % 4 < 1 || i % 4 > 2 { 0 } else { 200 };
            *p = slint::Rgba8Pixel {
                r: v,
                g: v,
                b: v,
                a: 255,
            };
        }
        // The centre 2x2 (all 200) becomes the 1x1 thumbnail.
        let t = thumbnail(&src, 1);
        assert_eq!((t.width(), t.height()), (1, 1));
        assert_eq!(t.as_slice()[0].r, 200);
        assert_eq!(thumbnail(&src, 3).width(), 3);
    }

    #[test]
    fn albums_without_cover_drag_a_placeholder() {
        let p = placeholder(56);
        assert_eq!((p.width(), p.height()), (56, 56));
        let note = slint::Rgba8Pixel {
            r: 108,
            g: 113,
            b: 119,
            a: 255,
        };
        let px = |x: u32, y: u32| p.as_slice()[(y * 56 + x) as usize];
        assert_eq!(px(23, 37), note, "the note head");
        assert_ne!(px(2, 2), note, "the background");
        assert!(p.as_slice().iter().all(|c| c.a == 255));
    }

    #[test]
    fn drags_are_named_by_the_screen() {
        assert_eq!(parse_drag("album:3"), Some(Drag::Album(3)));
        assert_eq!(parse_drag("track:3:5"), Some(Drag::Track(3, 5)));
        assert_eq!(parse_drag("queue:0"), Some(Drag::Queued(0)));
        assert_eq!(parse_drag("title:12"), Some(Drag::Title(12)));
        assert_eq!(parse_drag("selection"), Some(Drag::Selection));
        assert_eq!(parse_drag(""), None);
        assert_eq!(parse_drag("queue:-1"), None);
        assert_eq!(parse_drag("album:1:2"), None);
    }

    #[test]
    fn outputs_listed_default_first_and_chosen_by_id() {
        let o = |id: &str, name: &str, default| pcsound::Output {
            id: id.into(),
            name: name.into(),
            default,
        };
        let list = [o("a", "Casque", true), o("b", "HDMI", false)];
        assert_eq!(
            output_labels(&list),
            ["Sortie par défaut de Windows (Casque)", "Casque", "HDMI"]
        );
        assert_eq!(output_index(&list, None), 0);
        assert_eq!(output_index(&list, Some("b")), 2);
        assert_eq!(
            output_index(&list, Some("gone")),
            0,
            "unplugged: the default"
        );
        assert_eq!(output_labels(&[]), ["Sortie par défaut de Windows"]);
    }

    #[test]
    fn the_computer_sound_replaces_the_queue_and_back() {
        struct Quiet;
        impl dlna::PcmSource for Quiet {
            fn rate(&self) -> u32 {
                48_000
            }
            fn take(&self, _: usize, _: &mut Vec<i16>) {}
            fn reset(&self) {}
        }
        let mut q = Queue::default();
        q.play(vec![track("a")], 0);
        let on = PlayerCommand::Live(music::LiveSource(std::sync::Arc::new(Quiet)));
        let (q1, t1, l1) = predict_live(&q, Status::Playing, false, 0.0, &on);
        assert_eq!((t1, l1), (Some(Status::Playing), true));
        assert_eq!(q1, q, "the queue is kept for later");
        // While it plays: pause stops it, next does nothing.
        let (_, t2, l2) = predict_live(&q, Status::Playing, true, 0.0, &PlayerCommand::TogglePause);
        assert_eq!((t2, l2), (Some(Status::Stopped), false));
        let (_, t3, l3) = predict_live(&q, Status::Playing, true, 0.0, &PlayerCommand::Next);
        assert_eq!((t3, l3), (None, true));
        // Playing a track ends it; moving tracks in the queue does not.
        let jump = PlayerCommand::Jump(0);
        assert!(!predict_live(&q, Status::Playing, true, 0.0, &jump).2);
        let mv = PlayerCommand::Move { from: 0, to: 0 };
        assert!(predict_live(&q, Status::Playing, true, 0.0, &mv).2);
        // Queue edits leave it playing.
        for edit in [
            PlayerCommand::Clear,
            PlayerCommand::Remove(0),
            PlayerCommand::Add(vec![track("b")]),
            PlayerCommand::Insert {
                at: 0,
                tracks: vec![track("c")],
            },
        ] {
            let (_, t, l) = predict_live(&q, Status::Playing, true, 0.0, &edit);
            assert_eq!((t, l), (None, true), "{edit:?}");
        }
        let (qc, _, _) = predict_live(&q, Status::Playing, true, 0.0, &PlayerCommand::Clear);
        assert!(qc.tracks.is_empty());
        let (qa, _, _) = predict_live(
            &Queue::default(),
            Status::Playing,
            true,
            0.0,
            &PlayerCommand::Add(vec![track("b")]),
        );
        assert_eq!((qa.tracks.len(), qa.current), (1, None));
        // With nothing queued, stopping it leaves the player idle.
        let empty = Queue::default();
        let (_, t4, _) = predict_live(&empty, Status::Playing, true, 0.0, &PlayerCommand::Stop);
        assert_eq!(t4, Some(Status::Idle));
    }

    #[test]
    fn commands_show_at_once_until_the_player_agrees() {
        let idle = Queue::default();
        let c = PlayerCommand::Play {
            tracks: vec![track("a"), track("b")],
            start: 1,
        };
        let (q, target) = predict(&idle, Status::Idle, 0.0, &c);
        assert_eq!(q.current_track().unwrap().title, "b");
        assert_eq!(target, Some(Status::Playing));
        let p = Pending {
            queue: q.clone(),
            target,
            live: false,
            at: Instant::now(),
        };
        let mut st = PlayerState::default();
        assert!(!settled(&p, &st));
        st.queue = q.clone();
        st.status = Status::Loading;
        assert!(!settled(&p, &st), "loading is not playing yet");
        st.status = Status::Playing;
        assert!(settled(&p, &st));

        let (q2, t2) = predict(&q, Status::Playing, 50.0, &PlayerCommand::Previous);
        assert_eq!(
            q2.current,
            Some(1),
            "past 3 s, back to the start of the track"
        );
        assert_eq!(t2, Some(Status::Playing));
        let (q3, _) = predict(&q, Status::Playing, 1.0, &PlayerCommand::Previous);
        assert_eq!(q3.current, Some(0));
        let (_, t4) = predict(&q, Status::Playing, 1.0, &PlayerCommand::TogglePause);
        assert_eq!(t4, Some(Status::Paused));
        let (q5, t5) = predict(&q, Status::Playing, 1.0, &PlayerCommand::Clear);
        assert!(q5.tracks.is_empty());
        assert_eq!(t5, Some(Status::Idle));
    }
}
