//! Engine core: persistence port, command facade, clocks, and simulation.

pub mod clock;
pub mod engine;
pub mod sim;
pub mod store;

pub use clock::{Clock, ManualClock, SystemClock};
pub use engine::Engine;
pub use sim::{Sim, DEFAULT_LEASE_MS};
pub use store::{InMemoryStore, Store};
