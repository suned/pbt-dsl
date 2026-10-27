//! Messages between the framework and the guest agent (ADR 0007).
//!
//! The framework sends one JSON `Request` per line on the agent's control port, and the agent answers each
//! with one JSON `Reply` per line.

use serde::{Deserialize, Serialize};

/// The vsock port the agent's control channel listens on.
pub const CONTROL_PORT: u32 = 1024;

/// The vsock port the agent forwards to the SUT's TCP port, once `Forward` has been sent.
pub const FORWARD_PORT: u32 = 2000;

/// The directory a SUT may write to. Its changes are reported by `FileEffects`.
pub const WORK_DIR: &str = "/work";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    Ping,
    /// Sets `CLOCK_REALTIME` to `unix_ns` nanoseconds since the Unix epoch.
    SetClock {
        unix_ns: i64,
    },
    /// Runs a program in the work directory to completion.
    Run {
        argv: Vec<String>,
    },
    /// Starts a SUT in the work directory and waits for it to print `listening on <port>`.
    Spawn {
        argv: Vec<String>,
    },
    /// Lists the changes made under the work directory since boot.
    FileEffects,
    /// Forwards connections on `FORWARD_PORT` to `port` on the guest's loopback interface.
    Forward {
        port: u16,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "snake_case")]
pub enum Reply {
    Pong,
    Done,
    Ran { status: i32, stdout: String },
    Spawned { port: u16 },
    FileEffects { effects: Vec<FileEffect> },
    Error { message: String },
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct FileEffect {
    /// The path relative to the work directory.
    pub path: String,
    pub change: Change,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Change {
    Created,
    Modified,
    Deleted,
}
