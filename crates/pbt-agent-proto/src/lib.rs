//! Messages between the framework and the guest agent (ADR 0007).
//!
//! The framework sends one JSON `Request` per line on the agent's control port, and the agent answers each
//! with one JSON `Reply` per line.

use serde::{Deserialize, Serialize};

/// The vsock port the agent's control channel listens on.
pub const CONTROL_PORT: u32 = 1024;

/// The vsock port the agent forwards to TCP port `port` on the guest's loopback interface, once `Forward`
/// has been sent for it: one vsock port for each TCP port, above every port number.
pub const fn forward_port(port: u16) -> u32 {
    0x10000 + port as u32
}

/// Where the agent serves a Lambda function's program the Runtime API (ADR 0044): `AWS_LAMBDA_RUNTIME_API`.
pub const RUNTIME_API: &str = "127.0.0.1:9001";

/// Where `Trust` writes the certificate of the run's authority in the root (ADR 0049), which
/// `NODE_EXTRA_CA_CERTS` names.
pub const TRUSTED_CERTIFICATE: &str = "/pbt/ca.pem";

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
    /// bottom layer first (ADR 0010). From then on, programs run `chroot`ed into it. With `upper`, an
    /// ext4 disk keeps the root's changes, so that the files the SUT writes are page cache the kernel can
    /// reclaim, as in a container (ADR 0030); without it, a tmpfs does.
    PrepareRoot {
        disks: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        upper: Option<String>,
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
    ///
    /// The SUT runs in a cgroup of its own. With `memory_limit`, its `memory.max` is that many bytes
    /// from before the SUT starts, and the kernel kills the SUT if it needs more (ADR 0030).
    Spawn {
        argv: Vec<String>,
        #[serde(default)]
        cwd: Option<String>,
        #[serde(default)]
        env: Vec<String>,
        ports: Vec<u16>,
        ready_timeout_ms: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        memory_limit: Option<u64>,
    },
    /// Lists the changes made since boot: under the prepared root if there is one, otherwise under the work
    /// directory.
    FileEffects,
    /// Reads files, by the paths `FileEffects` reports, for their contents (ADR 0021).
    ReadFiles {
        paths: Vec<String>,
    },
    /// Forwards connections on vsock port `forward_port(port)` to `port` on the guest's loopback interface.
    /// Sent once for each port a service declares (ADR 0041).
    Forward {
        port: u16,
    },
    /// Adds `certificate`, an authority's in PEM, to each system bundle of trusted authorities the
    /// prepared root has, and writes it to `TRUSTED_CERTIFICATE` (ADR 0049). Sent after `PrepareRoot`, before
    /// anything starts.
    Trust {
        certificate: String,
    },
    /// Writes every file system's changes to its disk, so that a saved VM and its disks agree.
    Sync,
    /// How many times the kernel has killed the SUT's cgroup for needing more than its memory limit, and
    /// whether the cgroup thrashed at its limit since the last time this was asked (ADR 0077).
    MemoryEvents,
    /// The CPU time the SUT's cgroup and the whole guest have used, for measuring request times.
    CpuUsage,
    /// Starts a Lambda function's program like `Spawn`, serving it the Runtime API at `RUNTIME_API` as the
    /// function `arn` (ADR 0044), and waits until it first asks for an invocation. Fails if it reports an
    /// initialisation error or exits first, or `ready_timeout_ms` passes, with its output in the message.
    StartFunction {
        argv: Vec<String>,
        #[serde(default)]
        cwd: Option<String>,
        #[serde(default)]
        env: Vec<String>,
        ready_timeout_ms: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        memory_limit: Option<u64>,
        arn: String,
    },
    /// Hands invocation `id` to the function's program, with a deadline `timeout_ms` from now on the
    /// guest's clock, and answers with what it posts. Sent on a connection of its own, so that the framework
    /// can give up on it at the timeout and start a new environment.
    Invoke {
        id: String,
        payload: Vec<u8>,
        timeout_ms: u64,
    },
    /// Stops the function's program, empties `/tmp`, and starts the program again, waiting as
    /// `StartFunction` does: a new execution environment.
    NewEnvironment,
    /// What the SUT or the function's program has written to its standard output and standard error since
    /// this was last asked, or since it started (ADR 0079).
    Output,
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
    /// The contents of each file asked for, in the same order: `None` for a file that is gone, is not a
    /// regular file, or is larger than `MAX_CONTENTS`.
    Files {
        contents: Vec<Option<Vec<u8>>>,
    },
    /// The `oom_kill` count of the SUT's cgroup's `memory.events`: 0 when it has none. `thrashed`: since
    /// the last `MemoryEvents`, or since the SUT became ready, the cgroup reached its limit and file pages
    /// evicted from it were read again.
    MemoryEvents {
        oom_kills: u64,
        #[serde(default)]
        thrashed: bool,
    },
    /// In microseconds: the SUT's cgroup's `cpu.stat` usage, user and system times and its `cpu.pressure`
    /// `some` total, if the kernel has pressure stall information; and the guest's busy, idle and stolen
    /// time from `/proc/stat`, to the tick.
    CpuUsage {
        usage_us: u64,
        user_us: u64,
        system_us: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        waited_us: Option<u64>,
        busy_us: u64,
        idle_us: u64,
        steal_us: u64,
    },
    /// What the function's program posted for an invocation: its response, or, with `error`, its error.
    Invoked {
        body: Vec<u8>,
        error: bool,
    },
    /// The last `OUTPUT_TAIL` bytes of what was written, and how many bytes before them were not kept.
    Output {
        text: Vec<u8>,
        lost: u64,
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
    /// What tells one version of a file from the next, for a file that exists. A file changed twice since
    /// boot is reported with the same `change` both times, so this is what shows the second change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<Version>,
}

/// A file's identity and the times and size its changes update.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Version {
    pub inode: u64,
    pub size: u64,
    pub mtime_ns: i64,
    pub ctime_ns: i64,
}

/// The largest file whose contents `ReadFiles` returns.
pub const MAX_CONTENTS: u64 = 1 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Change {
    Created,
    Modified,
    Deleted,
}
