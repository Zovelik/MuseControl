//! The play queue, and the task that plays it on a DLNA renderer.
//!
//! The next track is announced to the renderer in advance (SetNextAVTransportURI) so it
//! follows without a gap; when the renderer ignores it, the end of a track (STOPPED
//! after PLAYING) starts the next one.
//!
//! The computer's sound can be played instead of the queue ([`PlayerCommand::Live`]):
//! an endless stream, which a queue command replaces and Stop ends.

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use dlna::{FileServer, PcmSource, Renderer, TrackMeta, TransportState};
use tokio::sync::{mpsc, watch};

use crate::library::Track;

/// Tracks to play and the one playing.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Queue {
    pub tracks: Vec<Track>,
    pub current: Option<usize>,
}

impl Queue {
    /// Replaces the queue and starts at `start`.
    pub fn play(&mut self, tracks: Vec<Track>, start: usize) {
        self.current = (start < tracks.len()).then_some(start);
        self.tracks = tracks;
    }

    pub fn add(&mut self, tracks: Vec<Track>) {
        self.tracks.extend(tracks);
    }

    /// Puts the tracks right after the current one and moves to the first of them.
    pub fn play_now(&mut self, tracks: Vec<Track>) {
        if tracks.is_empty() {
            return;
        }
        let at = self.current.map_or(self.tracks.len(), |c| c + 1);
        self.tracks.splice(at..at, tracks);
        self.current = Some(at);
    }

    /// Puts the tracks at `at` (the end when past it); the current track stays current.
    /// Returns true when the queue was empty, so the first of them becomes current.
    pub fn insert(&mut self, at: usize, tracks: Vec<Track>) -> bool {
        if tracks.is_empty() {
            return false;
        }
        let at = at.min(self.tracks.len());
        let n = tracks.len();
        self.tracks.splice(at..at, tracks);
        match self.current {
            Some(c) if c >= at => {
                self.current = Some(c + n);
                false
            }
            Some(_) => false,
            None => {
                self.current = Some(at);
                true
            }
        }
    }

    /// Moves one track so it lands before the track now at `to` (the end when past it);
    /// the current track stays current.
    pub fn move_track(&mut self, from: usize, to: usize) {
        if from >= self.tracks.len() {
            return;
        }
        let to = to.min(self.tracks.len());
        let dest = if to > from { to - 1 } else { to };
        if dest == from {
            return;
        }
        let t = self.tracks.remove(from);
        self.tracks.insert(dest, t);
        self.current = self.current.map(|c| {
            if c == from {
                dest
            } else if from < c && c <= dest {
                c - 1
            } else if dest <= c && c < from {
                c + 1
            } else {
                c
            }
        });
    }

    pub fn clear(&mut self) {
        self.tracks.clear();
        self.current = None;
    }

    /// Removes one track; the current one stays current when another is removed.
    pub fn remove(&mut self, index: usize) {
        if index >= self.tracks.len() {
            return;
        }
        self.tracks.remove(index);
        self.current = match self.current {
            Some(c) if c > index => Some(c - 1),
            Some(c) if c == index => (c < self.tracks.len()).then_some(c),
            c => c,
        };
    }

    pub fn current_track(&self) -> Option<&Track> {
        self.tracks.get(self.current?)
    }

    pub fn next_track(&self) -> Option<&Track> {
        self.tracks.get(self.current? + 1)
    }

    /// Moves to the next track; false at the end of the queue.
    pub fn advance(&mut self) -> bool {
        match self.current {
            Some(c) if c + 1 < self.tracks.len() => {
                self.current = Some(c + 1);
                true
            }
            _ => false,
        }
    }

    pub fn back(&mut self) -> bool {
        match self.current {
            Some(c) if c > 0 => {
                self.current = Some(c - 1);
                true
            }
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Status {
    #[default]
    Idle,
    /// Looking for the renderer or starting a track.
    Loading,
    Playing,
    Paused,
    Stopped,
}

#[derive(Debug, Clone, Default)]
pub struct PlayerState {
    pub status: Status,
    pub queue: Queue,
    pub position_s: f64,
    pub duration_s: f64,
    /// The renderer's description address, once found (worth remembering).
    pub renderer: Option<String>,
    pub error: Option<String>,
    /// The computer's sound is what plays (or starts), not the queue.
    pub live: bool,
}

/// The computer's sound, for [`PlayerCommand::Live`].
#[derive(Clone)]
pub struct LiveSource(pub Arc<dyn PcmSource>);

impl std::fmt::Debug for LiveSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "LiveSource({} Hz)", self.0.rate())
    }
}

#[derive(Debug, Clone)]
pub enum PlayerCommand {
    Play {
        tracks: Vec<Track>,
        start: usize,
    },
    Add(Vec<Track>),
    /// Tracks dropped into the queue before position `at`.
    Insert {
        at: usize,
        tracks: Vec<Track>,
    },
    /// A track of the queue moved before position `to`.
    Move {
        from: usize,
        to: usize,
    },
    PlayNow(Vec<Track>),
    Jump(usize),
    Remove(usize),
    Clear,
    TogglePause,
    Stop,
    Next,
    Previous,
    Seek(f64),
    /// Plays the computer's sound instead of the queue (kept as it is).
    Live(LiveSource),
}

#[derive(Clone)]
pub struct PlayerHandle {
    tx: mpsc::UnboundedSender<PlayerCommand>,
    state: watch::Receiver<PlayerState>,
}

impl PlayerHandle {
    pub fn send(&self, c: PlayerCommand) {
        let _ = self.tx.send(c);
    }

    pub fn state(&self) -> watch::Receiver<PlayerState> {
        self.state.clone()
    }
}

/// Where to find the renderer: the receiver's address, and its description address if
/// it was found before.
#[derive(Debug, Clone)]
pub struct PlayerConfig {
    pub host: IpAddr,
    pub renderer: Option<String>,
}

/// Starts the player task (on the current Tokio runtime).
pub fn spawn(cfg: PlayerConfig) -> PlayerHandle {
    let (tx, rx) = mpsc::unbounded_channel();
    // The remembered renderer is tried first (it was ignored before: found again each
    // start by a search).
    let st = PlayerState {
        renderer: cfg.renderer.clone(),
        ..PlayerState::default()
    };
    let (state_tx, state) = watch::channel(st.clone());
    tokio::spawn(
        Player {
            cfg,
            st,
            out: state_tx,
            renderer: None,
            server: None,
            next_url: None,
            seen_playing: false,
            user_stopped: false,
        }
        .run(rx),
    );
    PlayerHandle { tx, state }
}

const POLL: Duration = Duration::from_secs(1);

struct Player {
    cfg: PlayerConfig,
    st: PlayerState,
    out: watch::Sender<PlayerState>,
    renderer: Option<Arc<Renderer>>,
    server: Option<FileServer>,
    /// Address of the track announced as next, to notice when the renderer moved on.
    next_url: Option<String>,
    /// The current track was seen playing (a STOPPED after that is its end).
    seen_playing: bool,
    user_stopped: bool,
}

impl Player {
    async fn run(mut self, mut rx: mpsc::UnboundedReceiver<PlayerCommand>) {
        let mut poll = tokio::time::interval(POLL);
        poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                c = rx.recv() => match c {
                    Some(c) => self.command(c).await,
                    None => return,
                },
                _ = poll.tick() => self.poll().await,
            }
            self.out.send_replace(self.st.clone());
        }
    }

    fn fail(&mut self, e: impl std::fmt::Display) {
        self.st.error = Some(e.to_string());
    }

    async fn connect(&mut self) -> Option<(Arc<Renderer>, FileServer)> {
        if self.renderer.is_none() {
            self.st.status = Status::Loading;
            self.out.send_replace(self.st.clone());
            let found = match &self.st.renderer {
                Some(loc) => match Renderer::open(loc).await {
                    Ok(r) => Ok(r),
                    Err(_) => Renderer::find(self.cfg.host, Duration::from_secs(3)).await,
                },
                None => Renderer::find(self.cfg.host, Duration::from_secs(3)).await,
            };
            match found {
                Ok(r) => {
                    self.st.renderer = Some(r.location().to_owned());
                    self.renderer = Some(Arc::new(r));
                }
                Err(e) => {
                    self.st.status = Status::Stopped;
                    self.fail(format!("Lecteur réseau de l'ampli introuvable : {e}"));
                    return None;
                }
            }
        }
        if self.server.is_none() {
            let ip = match dlna::local_ip_towards(self.cfg.host) {
                Ok(ip) => ip,
                Err(e) => {
                    self.fail(e);
                    return None;
                }
            };
            match FileServer::start(ip).await {
                Ok(s) => self.server = Some(s),
                Err(e) => {
                    self.fail(format!("Serveur de fichiers : {e}"));
                    return None;
                }
            }
        }
        Some((self.renderer.clone()?, self.server.clone()?))
    }

    fn meta(server: &FileServer, t: &Track) -> Option<TrackMeta> {
        Some(TrackMeta {
            title: t.title.clone(),
            artist: t.artist.clone(),
            album: t.album.clone(),
            track_number: t.number,
            duration_s: (t.duration_s > 0.0).then_some(t.duration_s),
            url: server.serve(&t.path)?,
            mime: t.mime().to_owned(),
            size: Some(t.size),
            cover_url: t.cover.as_deref().and_then(|c| server.serve(c)),
            live: false,
        })
    }

    /// Starts the current track of the queue.
    async fn start_current(&mut self) {
        let Some(track) = self.st.queue.current_track().cloned() else {
            self.stop().await;
            return;
        };
        let Some((r, server)) = self.connect().await else {
            return;
        };
        let Some(meta) = Self::meta(&server, &track) else {
            self.fail(format!(
                "Format non pris en charge : {}",
                track.path.display()
            ));
            return;
        };
        self.end_live(&server);
        self.st.error = None;
        self.st.status = Status::Loading;
        self.st.position_s = 0.0;
        self.st.duration_s = track.duration_s;
        self.seen_playing = false;
        self.user_stopped = false;
        self.next_url = None;
        self.out.send_replace(self.st.clone());
        // Stop first: some renderers refuse a new track while playing.
        let _ = r.stop().await;
        if let Err(e) = r.set_track(&meta).await {
            self.st.status = Status::Stopped;
            self.fail(e);
            return;
        }
        if let Err(e) = r.play().await {
            self.st.status = Status::Stopped;
            self.fail(e);
            return;
        }
        self.announce_next().await;
    }

    async fn announce_next(&mut self) {
        let (Some(r), Some(server)) = (self.renderer.clone(), self.server.clone()) else {
            return;
        };
        let next = self
            .st
            .queue
            .next_track()
            .and_then(|t| Self::meta(&server, t));
        if r.set_next(next.as_ref()).await.is_ok() {
            self.next_url = next.map(|m| m.url);
        } else {
            self.next_url = None;
        }
    }

    /// The computer's sound no longer plays: its stream ends.
    fn end_live(&mut self, server: &FileServer) {
        if self.st.live {
            server.stop_live();
            self.st.live = false;
        }
    }

    async fn start_live(&mut self, source: Arc<dyn PcmSource>) {
        self.st.live = true;
        self.st.error = None;
        self.st.status = Status::Loading;
        self.st.position_s = 0.0;
        self.st.duration_s = 0.0;
        self.out.send_replace(self.st.clone());
        let Some((r, server)) = self.connect().await else {
            self.st.live = false;
            return;
        };
        let rate = source.rate();
        let meta = TrackMeta {
            title: "Son du PC".into(),
            artist: Some("Ce que joue l'ordinateur".into()),
            url: server.serve_live(source),
            mime: dlna::live::mime(rate),
            live: true,
            ..TrackMeta::default()
        };
        self.seen_playing = false;
        self.user_stopped = false;
        self.next_url = None;
        let _ = r.stop().await;
        let res = match r.set_track(&meta).await {
            Ok(()) => r.play().await,
            Err(e) => Err(e),
        };
        if let Err(e) = res {
            self.end_live(&server);
            self.st.status = Status::Stopped;
            self.fail(e);
        }
    }

    async fn stop(&mut self) {
        self.user_stopped = true;
        if let Some(r) = &self.renderer {
            let _ = r.stop().await;
        }
        if let Some(server) = self.server.clone() {
            self.end_live(&server);
        }
        self.st.status = if self.st.queue.tracks.is_empty() {
            Status::Idle
        } else {
            Status::Stopped
        };
        self.st.position_s = 0.0;
    }

    async fn command(&mut self, c: PlayerCommand) {
        match c {
            PlayerCommand::Live(LiveSource(source)) => self.start_live(source).await,
            // The stream has no pause: the button stops it.
            PlayerCommand::TogglePause if self.st.live => self.stop().await,
            PlayerCommand::Seek(_) if self.st.live => {}
            // While the computer's sound plays, the queue is only edited: nothing starts,
            // stops or is announced to the renderer (it plays the stream).
            PlayerCommand::Add(tracks) if self.st.live => self.st.queue.add(tracks),
            PlayerCommand::Insert { at, tracks } if self.st.live => {
                // Into an empty queue: no track becomes current, none is playing.
                if self.st.queue.insert(at, tracks) {
                    self.st.queue.current = None;
                }
            }
            PlayerCommand::Move { from, to } if self.st.live => self.st.queue.move_track(from, to),
            PlayerCommand::Remove(i) if self.st.live => self.st.queue.remove(i),
            PlayerCommand::Clear if self.st.live => self.st.queue.clear(),
            PlayerCommand::Play { tracks, start } => {
                self.st.queue.play(tracks, start);
                self.start_current().await;
            }
            PlayerCommand::Add(tracks) => {
                let was_empty = self.st.queue.current.is_none();
                let at = self.st.queue.tracks.len();
                self.st.queue.add(tracks);
                if was_empty && at < self.st.queue.tracks.len() {
                    self.st.queue.current = Some(at);
                    self.start_current().await;
                } else if self.st.queue.current.is_some_and(|c| c + 1 == at) {
                    self.announce_next().await;
                }
            }
            PlayerCommand::Insert { at, tracks } => {
                if self.st.queue.insert(at, tracks) {
                    self.start_current().await;
                } else {
                    self.announce_next().await;
                }
            }
            PlayerCommand::Move { from, to } => {
                self.st.queue.move_track(from, to);
                self.announce_next().await;
            }
            PlayerCommand::PlayNow(tracks) => {
                self.st.queue.play_now(tracks);
                self.start_current().await;
            }
            PlayerCommand::Jump(i) if i < self.st.queue.tracks.len() => {
                self.st.queue.current = Some(i);
                self.start_current().await;
            }
            PlayerCommand::Jump(_) => {}
            PlayerCommand::Remove(i) => {
                let was = self.st.queue.current;
                self.st.queue.remove(i);
                if was == Some(i) {
                    self.start_current().await;
                } else {
                    self.announce_next().await;
                }
            }
            PlayerCommand::Clear => {
                self.stop().await;
                self.st.queue.clear();
                self.st.status = Status::Idle;
            }
            PlayerCommand::TogglePause => {
                let Some(r) = self.renderer.clone() else {
                    if self.st.queue.current.is_some() {
                        self.start_current().await;
                    }
                    return;
                };
                let res = match self.st.status {
                    Status::Playing => r.pause().await.map(|_| Status::Paused),
                    Status::Paused => r.play().await.map(|_| Status::Playing),
                    _ => {
                        self.start_current().await;
                        return;
                    }
                };
                match res {
                    Ok(s) => self.st.status = s,
                    Err(e) => self.fail(e),
                }
            }
            PlayerCommand::Stop => self.stop().await,
            PlayerCommand::Next | PlayerCommand::Previous if self.st.live => {}
            PlayerCommand::Next => {
                if self.st.queue.advance() {
                    self.start_current().await;
                }
            }
            PlayerCommand::Previous => {
                // Like a CD player: back to the start first, then the previous track.
                if self.st.position_s > 3.0 || !self.st.queue.back() {
                    if let Some(r) = &self.renderer {
                        let _ = r.seek(0.0).await;
                    }
                } else {
                    self.start_current().await;
                }
            }
            PlayerCommand::Seek(s) => {
                if let Some(r) = &self.renderer {
                    match r.seek(s).await {
                        Ok(()) => self.st.position_s = s,
                        Err(e) => self.fail(e),
                    }
                }
            }
        }
    }

    async fn poll(&mut self) {
        let Some(r) = self.renderer.clone() else {
            return;
        };
        if matches!(self.st.status, Status::Idle) {
            return;
        }
        let Ok(state) = r.transport_state().await else {
            return;
        };
        if self.st.live {
            match state {
                TransportState::Playing => {
                    self.seen_playing = true;
                    self.st.status = Status::Playing;
                }
                // Stopped from elsewhere (the receiver's remote, another source).
                TransportState::Stopped | TransportState::NoMedia if self.seen_playing => {
                    if let Some(server) = self.server.clone() {
                        self.end_live(&server);
                    }
                    self.st.status = Status::Stopped;
                }
                _ => {}
            }
            return;
        }
        let pos = r.position().await.ok();
        if let Some(p) = &pos {
            // The renderer moved on to the track announced as next.
            if let Some(next) = &self.next_url
                && p.track_uri == *next
                && self.st.queue.advance()
            {
                self.next_url = None;
                self.st.duration_s = self.st.queue.current_track().map_or(0.0, |t| t.duration_s);
                self.announce_next().await;
            }
            if let Some(s) = p.position_s {
                self.st.position_s = s;
            }
            if let Some(d) = p.duration_s {
                self.st.duration_s = d;
            }
        }
        match state {
            TransportState::Playing => {
                self.seen_playing = true;
                self.st.status = Status::Playing;
            }
            TransportState::Paused => self.st.status = Status::Paused,
            TransportState::Stopped | TransportState::NoMedia => {
                if self.seen_playing && !self.user_stopped {
                    // End of the track without a gapless follow-up.
                    self.seen_playing = false;
                    if self.st.queue.advance() {
                        self.start_current().await;
                        return;
                    }
                    self.st.position_s = 0.0;
                }
                if self.st.status != Status::Loading || self.seen_playing {
                    self.st.status = Status::Stopped;
                }
            }
            TransportState::Transitioning | TransportState::Other => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(name: &str) -> Track {
        Track {
            path: format!("{name}.mp3").into(),
            title: name.into(),
            artist: None,
            album: None,
            album_artist: None,
            number: None,
            disc: None,
            year: None,
            genre: None,
            duration_s: 1.0,
            size: 1,
            modified: 0,
            cover: None,
        }
    }

    fn titles(q: &Queue) -> Vec<&str> {
        q.tracks.iter().map(|t| t.title.as_str()).collect()
    }

    #[test]
    fn drops_and_moves_keep_the_current_track() {
        let mut q = Queue::default();
        assert!(q.insert(5, vec![t("a"), t("b")]), "an empty queue starts");
        assert_eq!(q.current, Some(0));
        q.advance();
        assert!(!q.insert(1, vec![t("x")]));
        assert_eq!(titles(&q), ["a", "x", "b"]);
        assert_eq!(q.current_track().unwrap().title, "b");

        // Down: before the track now at 3, i.e. to the end.
        q.move_track(0, 3);
        assert_eq!(titles(&q), ["x", "b", "a"]);
        assert_eq!(q.current_track().unwrap().title, "b");
        // Up, the current track itself.
        q.move_track(1, 0);
        assert_eq!(titles(&q), ["b", "x", "a"]);
        assert_eq!(q.current, Some(0));
        // In place and out of range change nothing.
        q.move_track(1, 2);
        q.move_track(9, 0);
        assert_eq!(titles(&q), ["b", "x", "a"]);
    }

    #[test]
    fn queue() {
        let mut q = Queue::default();
        q.play(vec![t("a"), t("b"), t("c")], 1);
        assert_eq!(q.current_track().unwrap().title, "b");
        assert_eq!(q.next_track().unwrap().title, "c");
        q.play_now(vec![t("x")]);
        assert_eq!(titles(&q), ["a", "b", "x", "c"]);
        assert_eq!(q.current, Some(2));
        q.add(vec![t("d")]);
        assert!(q.advance());
        assert!(q.advance());
        assert!(!q.advance());
        assert_eq!(q.current_track().unwrap().title, "d");
        q.remove(0);
        assert_eq!(q.current_track().unwrap().title, "d");
        q.remove(3);
        assert_eq!(q.current, None);
        assert!(q.back() || q.current.is_none());
        q.clear();
        assert!(q.tracks.is_empty());
        q.play(vec![], 0);
        assert_eq!(q.current, None);
    }
}
