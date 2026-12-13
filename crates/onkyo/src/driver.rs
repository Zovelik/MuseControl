//! The connection task: keeps the state in sync, executes commands, reconnects.

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::time::Duration;

use amp::{AmpBackend, AmpHandle, AmpState, Command, Event, Link};
use eiscp::{Connection, Incoming, Message};
use tokio::time::Instant;

use crate::{codec, modes};

#[derive(Debug, Clone)]
pub struct Config {
    pub addr: SocketAddr,
    /// Silence after which the driver checks the connection with a query.
    pub keepalive: Duration,
    /// How long that query may stay unanswered before the connection counts as taken.
    pub reply_timeout: Duration,
    pub connect_timeout: Duration,
    /// Longest wait between two reconnection attempts.
    pub max_backoff: Duration,
    /// A session shorter than this does not reset the wait between attempts, and
    /// several in a row closed by the receiver count as another client fighting for it.
    pub stable: Duration,
}

impl Config {
    pub fn new(addr: SocketAddr) -> Self {
        Self {
            addr,
            keepalive: Duration::from_secs(10),
            reply_timeout: Duration::from_secs(3),
            connect_timeout: Duration::from_secs(3),
            max_backoff: Duration::from_secs(30),
            stable: Duration::from_secs(30),
        }
    }
}

/// Starts the module on the current Tokio runtime.
pub fn spawn(config: Config) -> AmpHandle {
    let (handle, backend) = amp::channel();
    tokio::spawn(Driver::new(config, backend).run());
    handle
}

/// Short sessions in a row, each answered then closed by the receiver, after which the
/// driver stops reconnecting on its own: another client keeps taking the receiver, and
/// taking it back each time would make both reconnect without end (which once left the
/// receiver's network module unresponsive).
const MAX_SHORT_SESSIONS: u32 = 3;

/// Most commands kept while disconnected; older ones are dropped.
const MAX_PENDING: usize = 32;

enum End {
    /// The application dropped every handle.
    Exit,
    Lost(String),
    /// Connected, but nothing ever came back.
    NoAnswer,
    Evicted,
    Reconnect,
}

struct Driver {
    cfg: Config,
    be: AmpBackend,
    st: AmpState,
    pending: VecDeque<Command>,
    /// The current session got at least one answer.
    answered: bool,
}

impl Driver {
    fn new(cfg: Config, be: AmpBackend) -> Self {
        let mut st = AmpState::default();
        st.caps.listening_modes = modes::all();
        Self {
            cfg,
            be,
            st,
            pending: VecDeque::new(),
            answered: false,
        }
    }

    fn publish(&self) {
        self.be.state.send_replace(self.st.clone());
    }

    fn set_link(&mut self, link: Link) {
        if self.st.link != link {
            self.st.link = link;
            self.publish();
        }
    }

    fn warn(&self, text: String) {
        let _ = self.be.events.send(Event::Warning(text));
    }

    fn queue(&mut self, cmd: Command) {
        if matches!(cmd, Command::Reconnect | Command::Refresh) {
            return;
        }
        if self.pending.len() == MAX_PENDING {
            self.pending.pop_front();
        }
        self.pending.push_back(cmd);
    }

    async fn run(mut self) {
        let mut backoff = Duration::from_secs(1);
        let mut short_sessions = 0;
        loop {
            self.set_link(Link::Connecting);
            let mut end = match Connection::connect(self.cfg.addr, self.cfg.connect_timeout).await {
                Ok(conn) => {
                    let started = Instant::now();
                    let end = self.session(conn).await;
                    if started.elapsed() >= self.cfg.stable {
                        backoff = Duration::from_secs(1);
                        short_sessions = 0;
                    } else if self.answered && matches!(end, End::Lost(_)) {
                        short_sessions += 1;
                    }
                    end
                }
                Err(e) => End::Lost(e.to_string()),
            };
            if let End::Lost(reason) = &end {
                self.warn(format!("connection lost: {reason}"));
                if short_sessions >= MAX_SHORT_SESSIONS {
                    short_sessions = 0;
                    end = End::Evicted;
                }
            }
            match end {
                End::Exit => return,
                End::Reconnect => continue,
                end @ (End::Lost(_) | End::NoAnswer) => {
                    if let End::Lost(reason) = end {
                        self.set_link(Link::Lost(reason));
                    } else {
                        self.set_link(Link::NoAnswer);
                        self.warn("the receiver accepts the connection but does not answer".into());
                    }
                    // Wait before retrying, keeping the commands that arrive meanwhile.
                    let deadline = Instant::now() + backoff;
                    backoff = (backoff * 2).min(self.cfg.max_backoff);
                    loop {
                        tokio::select! {
                            _ = tokio::time::sleep_until(deadline) => break,
                            cmd = self.be.commands.recv() => match cmd {
                                None => return,
                                Some(Command::Reconnect) => break,
                                Some(c) => self.queue(c),
                            }
                        }
                    }
                }
                End::Evicted => {
                    self.set_link(Link::Evicted);
                    self.warn("another application took the connection to the receiver".into());
                    // Taking it back would evict the other application: wait to be asked.
                    match self.be.commands.recv().await {
                        None => return,
                        Some(Command::Reconnect) => {}
                        Some(c) => self.queue(c),
                    }
                    backoff = Duration::from_secs(1);
                }
            }
        }
    }

    async fn send(&mut self, conn: &mut Connection, msg: &Message) -> Result<(), End> {
        let _ = self.be.events.send(Event::Sent(msg.to_iscp()));
        conn.send(msg).await.map_err(|e| End::Lost(e.to_string()))
    }

    async fn execute(&mut self, conn: &mut Connection, cmd: &Command) -> Result<(), End> {
        match codec::encode(cmd, &self.st) {
            Ok(msgs) => {
                for m in msgs {
                    self.send(conn, &m).await?;
                }
            }
            Err(e) => self.warn(e),
        }
        Ok(())
    }

    async fn session(&mut self, mut conn: Connection) -> End {
        self.set_link(Link::Connected);
        for q in codec::initial_queries() {
            if let Err(end) = self.send(&mut conn, &q).await {
                return end;
            }
        }
        while let Some(cmd) = self.pending.pop_front() {
            if let Err(end) = self.execute(&mut conn, &cmd).await {
                self.pending.push_front(cmd);
                return end;
            }
        }

        let mut last_rx = Instant::now();
        // An unanswered query means eviction only if the receiver answered here before:
        // a receiver that never answers is stuck, not taken by another application.
        self.answered = false;
        let mut ping_sent: Option<Instant> = None;
        let tick_every =
            (self.cfg.reply_timeout.min(self.cfg.keepalive) / 4).max(Duration::from_millis(20));
        let mut tick = tokio::time::interval(tick_every);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                incoming = conn.recv() => match incoming {
                    Some(Incoming::Message(m)) => {
                        last_rx = Instant::now();
                        self.answered = true;
                        ping_sent = None;
                        let _ = self.be.events.send(Event::Received(m.to_iscp()));
                        if codec::apply(&m, &mut self.st) {
                            self.publish();
                        }
                        for q in codec::follow_ups(&m) {
                            if let Err(end) = self.send(&mut conn, &q).await {
                                return end;
                            }
                        }
                    }
                    Some(Incoming::BadFrame(e)) => self.warn(e),
                    Some(Incoming::Closed(e)) => {
                        return End::Lost(e.map_or_else(|| "closed by the receiver".into(), |e| e.to_string()));
                    }
                    None => return End::Lost("reader stopped".into()),
                },
                cmd = self.be.commands.recv() => match cmd {
                    None => return End::Exit,
                    Some(Command::Reconnect) => return End::Reconnect,
                    Some(c) => {
                        if let Err(end) = self.execute(&mut conn, &c).await {
                            self.queue(c);
                            return end;
                        }
                    }
                },
                _ = tick.tick() => {
                    match ping_sent {
                        Some(t) if t.elapsed() >= self.cfg.reply_timeout => {
                            return if self.answered { End::Evicted } else { End::NoAnswer };
                        }
                        None if last_rx.elapsed() >= self.cfg.keepalive => {
                            ping_sent = Some(Instant::now());
                            if let Err(end) = self.send(&mut conn, &Message::new("PWR", "QSTN")).await {
                                return end;
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }
}
