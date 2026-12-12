//! Onkyo receiver module: drives a receiver over eISCP behind the [`amp`] interface.
//!
//! Profiled on the TX-RZ50, but nothing in the protocol handling is specific to it:
//! the receiver describes its inputs, zones, presets and tuner itself (the NRI message),
//! and the module builds the [`amp::Capabilities`] from that description.
//!
//! The TX-RZ50 serves one eISCP client at a time: when another application connects,
//! the earlier connection stays open but goes silent. The driver notices it
//! ([`amp::Link::Evicted`]) and only takes the connection back on the next command.

pub mod codec;
pub mod modes;
pub mod nri;
pub mod sim;

mod driver;

pub use driver::{Config, spawn};
