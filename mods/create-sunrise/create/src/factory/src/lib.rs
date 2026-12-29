//! The new factory core: dense storage for belt lines in the spirit of Factorio, a change journal
//! instead of copy comparison, and a conservation ledger.
//!
//! No dependency on the engine (`create-engine`) or the game (`mod_api`): its own small types for
//! positions, directions and item keys, so it builds and tests in seconds in any checkout. The
//! glue (`G/factory/`) translates between these types and the engine's.
//!
//! Design: `docs/superpowers/specs/2026-12-13-factory-core-design.md`, section 4. The public API
//! re-exported here is the contract every front builds on; change it only through the integrator.

pub mod ids;
pub mod interner;
pub mod journal;
pub mod ledger;
pub mod lines;
pub mod net;
pub mod save;
pub mod surroundings;

pub use ids::{Dir, ItemId, LineId, Pos, Slope, Uid};
pub use interner::Interner;
pub use journal::{Journal, Record, RemoveReason};
pub use ledger::Ledger;
pub use lines::{ItemView, LineShape, Lines, NewItem};
pub use surroundings::{Ending, FunnelOnBelt, Points, Process, Surroundings, TunnelStep};

#[cfg(any(test, feature = "math"))]
pub mod math;
