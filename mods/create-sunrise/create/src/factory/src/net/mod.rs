//! Front F3 (network and client) owns this directory: the `create:belt2` events and line
//! snapshots, their sequence numbers and the key dictionary. Design 4.8; the glue side is
//! `G/factory/net.rs` and `G/factory/client.rs`. Plan:
//! `docs/superpowers/plans/2026-12-13-factory-f3-net.md`.
//!
//! - [`proto`]: the messages and their bytes ([`wire`]).
//! - [`server`]: the publisher (numbers per line, safety snapshots) and the per-player key
//!   dictionary, reading lines through [`View`].
//! - [`replica`]: the client's copy of the lines, writing through [`Store`].
//! - [`lines_impl`]: [`View`] and [`Store`] over the core's own `Lines`.
//! - [`double`]: a small stand-in line store for tests, both sides.

pub mod double;
pub mod flow;
pub mod lines_impl;
pub mod playback;
pub mod proto;
pub mod replica;
pub mod server;
pub mod wire;

pub use lines_impl::LinesView;
pub use proto::{CHANNEL, Event, Frame, Message, Snapshot};
pub use replica::{HoldAtEnd, Replica, Store};
pub use server::{Dictionary, Flip, Part, Publisher, View};
