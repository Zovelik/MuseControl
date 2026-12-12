//! Receiver-independent interface between the application and a receiver module.
//!
//! A module (such as `onkyo`) describes what the receiver can do ([`Capabilities`]),
//! keeps an up-to-date [`AmpState`] and executes [`Command`]s. The application only
//! talks to an [`AmpHandle`]: it never sees the protocol.
//!
//! Nothing here depends on the user interface toolkit.

mod caps;
mod command;
mod state;

pub use caps::*;
pub use command::*;
pub use state::*;

use std::time::Duration;

use tokio::sync::{broadcast, mpsc, watch};

/// Something worth logging that is not part of the state: protocol traffic and warnings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// A message received from the receiver, in the module's own notation.
    Received(String),
    /// A message sent to the receiver.
    Sent(String),
    Warning(String),
}

/// The application's side of a running receiver module. Cheap to clone.
#[derive(Clone)]
pub struct AmpHandle {
    commands: mpsc::UnboundedSender<Command>,
    events: broadcast::Sender<Event>,
    state: watch::Receiver<AmpState>,
}

/// The module's side of the channels behind an [`AmpHandle`].
pub struct AmpBackend {
    pub commands: mpsc::UnboundedReceiver<Command>,
    pub events: broadcast::Sender<Event>,
    pub state: watch::Sender<AmpState>,
}

/// Creates the channels shared by a module and the application.
pub fn channel() -> (AmpHandle, AmpBackend) {
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (ev_tx, _) = broadcast::channel(1024);
    let (st_tx, st_rx) = watch::channel(AmpState::default());
    (
        AmpHandle {
            commands: cmd_tx,
            events: ev_tx.clone(),
            state: st_rx,
        },
        AmpBackend {
            commands: cmd_rx,
            events: ev_tx,
            state: st_tx,
        },
    )
}

/// The module behind a handle has stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stopped;

impl std::fmt::Display for Stopped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the receiver module has stopped")
    }
}

impl std::error::Error for Stopped {}

impl AmpHandle {
    pub fn send(&self, command: Command) -> Result<(), Stopped> {
        self.commands.send(command).map_err(|_| Stopped)
    }

    /// A receiver of the state: `changed()` on it wakes on every update.
    pub fn state(&self) -> watch::Receiver<AmpState> {
        self.state.clone()
    }

    pub fn snapshot(&self) -> AmpState {
        self.state.borrow().clone()
    }

    pub fn events(&self) -> broadcast::Receiver<Event> {
        self.events.subscribe()
    }

    /// Waits until `pred` holds for the state. On timeout, returns the last state as the error.
    pub async fn wait_for(
        &self,
        timeout: Duration,
        mut pred: impl FnMut(&AmpState) -> bool,
    ) -> Result<AmpState, Box<AmpState>> {
        let mut rx = self.state.clone();
        let found = match tokio::time::timeout(timeout, rx.wait_for(|s| pred(s))).await {
            Ok(Ok(s)) => Some(s.clone()),
            _ => None,
        };
        found.ok_or_else(|| Box::new(rx.borrow().clone()))
    }
}
