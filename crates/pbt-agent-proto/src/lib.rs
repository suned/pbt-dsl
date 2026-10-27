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
    /// Builds the SUT's root filesystem from read-only image layers on `disks` (such as `/dev/vda`),
    /// bottom layer first (ADR 0010). From then on, programs run `chroot`ed into it.
    PrepareRoot {
        disks: Vec<String>,
    },
    /// Runs a program to completion.
    ///
    /// Without a prepared root, a program runs in `WORK_DIR` with the agent's environment. With one, it runs
    /// in `cwd` (default `/`) inside the root. A non-empty `env` (`NAME=value` entries) replaces the
    /// environment.
    Run {
        argv: Vec<String>,
        #[serde(default)]
        cwd: Option<String>,
        #[serde(default)]
        env: Vec<String>,
    },
    /// Starts a SUT like `Run`, and waits until every one of `ports` accepts a TCP connection on the
    /// guest's loopback interface (ADR 0013). Fails if the SUT exits first or `ready_timeout_ms` passes,
    /// with the SUT's output so far in the message.
    Spawn {
        argv: Vec<String>,
        #[serde(default)]
        cwd: Option<String>,
        #[serde(default)]
        env: Vec<String>,
        ports: Vec<u16>,
        ready_timeout_ms: u64,
    },
    /// Lists the changes made since boot: under the prepared root if there is one, otherwise under the work
    /// directory.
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
    Ran {
        status: i32,
        stdout: String,
    },
    /// The spawned SUT accepts connections on all its ports.
    Ready,
    FileEffects {
        effects: Vec<FileEffect>,
    },
    Error {
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct FileEffect {
    /// The path relative to the prepared root or the work directory.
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
