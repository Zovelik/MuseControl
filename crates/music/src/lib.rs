//! Music from this computer played on the receiver: the library (folders scanned for
//! MP3, FLAC and WAV files, with tags and covers) and the player (a queue sent to the
//! receiver's DLNA renderer).

pub mod browse;
pub mod library;
pub mod player;

pub use library::{Album, Library, Track};
pub use player::{
    LiveSource, PlayerCommand, PlayerConfig, PlayerHandle, PlayerState, Queue, Status,
};
