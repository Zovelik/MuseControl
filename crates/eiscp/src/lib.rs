//! eISCP transport: the network protocol of recent Onkyo, Pioneer and Integra receivers.
//!
//! An eISCP frame is a 16-byte binary header followed by a text ISCP message:
//!
//! ```text
//! "ISCP" | header size (u32 BE = 16) | data size (u32 BE) | version (0x01) | 3 reserved bytes
//! "!1" + command (3 letters) + parameter + end of line
//! ```
//!
//! This crate knows no command in particular: it splits and builds frames,
//! discovers devices by UDP broadcast and keeps a TCP connection.

pub mod discovery;
pub mod frame;

mod connection;

pub use connection::{Connection, Incoming};
pub use discovery::{DiscoveredDevice, discover};
pub use frame::{FrameDecoder, Message};

/// Standard eISCP TCP and UDP port.
pub const DEFAULT_PORT: u16 = 60128;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("network error: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid eISCP frame: {0}")]
    BadFrame(String),
    #[error("connection closed by the device")]
    Closed,
}

pub type Result<T> = std::result::Result<T, Error>;
