//! The PBT runtime: generation from a recorded choice sequence, stateful command sequences, and shrinking
//! by editing the choice sequence (ADR 0008). It performs no I/O, apart from reading `PBT_TIMINGS` (`timing`)
//! and writing to `PBT_REQUEST_TIMES` (`request_times`).

pub mod choices;
pub mod generate;
pub mod request_times;
pub mod rng;
pub mod search;
pub mod stateful;
pub mod timing;

pub use choices::{Choices, Record, Span};
pub use search::{Config, Failure, Kind, Outcome, RunResult, Violation};
