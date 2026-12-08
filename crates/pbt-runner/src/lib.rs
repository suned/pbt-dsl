//! SUT runners. The `Sut` trait is what protocol adapters see of a running SUT: a way to open a byte
//! stream to it. `Process` runs a SUT as a plain child process, without isolation; `pbt-vm` runs one in
//! a microVM (ADR 0007).
//!
//! A SUT is ready once its port accepts connections (ADR 0013). Dropping a `Process` kills it.

use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// A byte stream to a SUT.
pub trait Stream: Read + Write + Send {
    /// Sets how long a read or a write may wait for the SUT before it fails with `WouldBlock` or
    /// `TimedOut`. `None` waits indefinitely.
    fn set_timeout(&self, timeout: Option<Duration>) -> io::Result<()>;
}

impl Stream for TcpStream {
    fn set_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.set_read_timeout(timeout)?;
        self.set_write_timeout(timeout)
    }
}

impl Stream for std::os::unix::net::UnixStream {
    fn set_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.set_read_timeout(timeout)?;
        self.set_write_timeout(timeout)
    }
}

/// How long a request to a SUT may take when the specification states no bound (ADR 0030).
pub const IO_TIMEOUT: Duration = Duration::from_secs(5);

/// How much of a SUT's output is kept between two times it is asked for, for error messages and the
/// report (ADR 0079).
pub const OUTPUT_TAIL: usize = 64 * 1024;

/// A running SUT.
pub trait Sut {
    /// Opens a new byte stream to the SUT's port.
    fn connect(&self) -> io::Result<Box<dyn Stream>>;

    /// Sets the SUT's wall clock to `unix_ms` milliseconds since the Unix epoch (ADR 0020). A SUT whose
    /// clock cannot be set ignores this; `pbt run` refuses a specification that uses time without
    /// isolation.
    fn set_clock(&mut self, unix_ms: i64) -> io::Result<()> {
        let _ = unix_ms;
        Ok(())
    }

    /// The effects the SUT has had since the previous call, or since it was ready (ADR 0021). `None` for a
    /// SUT whose effects cannot be observed; `pbt run` refuses a specification that expects effects
    /// without isolation.
    fn effects(&mut self) -> io::Result<Option<Vec<Effect>>> {
        Ok(None)
    }

    /// The effects `effects` would return now, without taking them: the next call to either sees them
    /// again, with any that happened since. The framework calls it repeatedly while it waits for an effect
    /// with a time bound (ADR 0030).
    fn peek_effects(&mut self) -> io::Result<Option<Vec<Effect>>> {
        Ok(None)
    }

    /// Whether the SUT is still at work with other services of the specification: a request to one waits
    /// for its answer, or traffic between them has not yet been quiet for a moment (ADR 0041). A step ends
    /// only once no SUT is busy. A SUT whose traffic cannot be seen never is.
    fn busy(&mut self) -> bool {
        false
    }

    /// Whether the kernel has killed the SUT for needing more memory than its limit, since it started
    /// (ADR 0030). A SUT without a limit is never killed for it.
    fn out_of_memory(&mut self) -> io::Result<bool> {
        Ok(false)
    }

    /// Whether the SUT thrashed at its memory limit during the step the last `out_of_memory` ended
    /// (ADR 0078): the kernel reclaimed from it at its limit, and the file pages it evicted, such as the
    /// SUT's own code, were read again. A SUT without a limit never does.
    fn thrashed(&mut self) -> bool {
        false
    }

    /// The CPU time the SUT has used since it started, when it can be measured: only while
    /// `PBT_REQUEST_TIMES` records request times.
    fn cpu_usage(&mut self) -> io::Result<Option<CpuUsage>> {
        Ok(None)
    }

    /// What the SUT has written to its standard output and standard error since this was last asked, or
    /// since it started (ADR 0079). A SUT that runs nothing, such as an imitation's entry point, writes
    /// nothing.
    fn output(&mut self) -> io::Result<Output> {
        Ok(Output::default())
    }
}

/// What a SUT wrote, its standard output and standard error merged in the order they were read: the last
/// `OUTPUT_TAIL` bytes of it, and how many bytes before those were not kept.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Output {
    pub text: Vec<u8>,
    pub lost: u64,
}

impl Output {
    /// Adds what was read, keeping the last `OUTPUT_TAIL` bytes.
    pub fn keep(&mut self, read: &[u8]) {
        self.text.extend_from_slice(read);
        let excess = self.text.len().saturating_sub(OUTPUT_TAIL);
        self.text.drain(..excess);
        self.lost += excess as u64;
    }
}

/// CPU time a SUT has used, and its machine's, in microseconds since some moment: only differences
/// between two readings mean anything.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CpuUsage {
    /// Used by the SUT's processes, in all and in user and kernel mode.
    pub usage: u64,
    pub user: u64,
    pub system: u64,
    /// How long some of the SUT's processes were ready to run but waited for a CPU, if the kernel reports
    /// pressure.
    pub waited: Option<u64>,
    /// The whole machine's time busy, idle, and stolen by its host, to the kernel's tick (10 ms).
    pub machine_busy: u64,
    pub machine_idle: u64,
    pub machine_steal: u64,
}

/// Something a SUT did outside its responses (ADR 0021).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// A file created, changed or deleted, by its absolute path in the SUT's filesystem. `contents` is the
    /// file afterwards, when it exists and could be read.
    File {
        path: String,
        change: FileChange,
        contents: Option<Vec<u8>>,
    },
    /// An outbound TCP connection, to `destination`: `<host>:<port>`, with the host name the SUT looked up
    /// or the address it connected to.
    Connection {
        destination: String,
        received: Received,
        /// When it happened, as a line about it counts it (ADR 0030): for an HTTP request, when it was
        /// received in full; otherwise, when the connection was opened. `None` when the runner does not
        /// know, and then the check that first saw it counts.
        at: Option<Instant>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileChange {
    Created,
    Changed,
    Deleted,
}

impl FileChange {
    pub fn as_str(self) -> &'static str {
        match self {
            FileChange::Created => "created",
            FileChange::Changed => "changed",
            FileChange::Deleted => "deleted",
        }
    }
}

/// How the framework reads and answers what a SUT sends on a connection to a destination it expects
/// (ADR 0021, 0026). The network keeps the connection and its reads; a protocol adapter says when a
/// request is complete, what it was, and what to answer.
pub trait Server: Send + Sync {
    /// Where the request in `read` ends, once all of it has been read. When `closed`, the SUT has closed its
    /// side, so what was read is all there is.
    fn request_end(&self, read: &[u8], closed: bool) -> Option<usize>;

    /// What was received, as the connection's log records it, and the bytes to answer with.
    fn answer(&self, request: &[u8]) -> (Received, Vec<u8>);
}

/// What the framework read on a connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Received {
    /// Nothing: the destination is not one the specification expects, so the connection was refused.
    Refused,
    /// An HTTP request, on a connection to an HTTP destination.
    Http {
        method: String,
        path: String,
        /// Each header as it was sent, in order.
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    },
    /// The bytes sent until the SUT closed its side, on a connection to any other expected destination.
    Bytes(Vec<u8>),
}

#[derive(Debug)]
pub struct Process {
    child: Child,
    addr: SocketAddr,
    /// What it has written since its output was last taken.
    output: Arc<Mutex<Output>>,
}

/// How to start a SUT as a host process.
#[derive(Debug, Clone)]
pub struct Launch {
    pub argv: Vec<String>,
    pub cwd: PathBuf,
    /// Variables added to the host's environment.
    pub env: Vec<(String, String)>,
    pub port: u16,
    pub ready_timeout: Duration,
}

impl Process {
    /// Starts the SUT and waits until its port accepts connections on 127.0.0.1. Fails if the port is
    /// already in use, if the SUT exits first, or if `ready_timeout` passes; the error then carries the
    /// SUT's output so far.
    pub fn start(launch: &Launch) -> io::Result<Self> {
        let (program, args) = launch
            .argv
            .split_first()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "empty command"))?;
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, launch.port));
        if accepts(addr) {
            return Err(io::Error::new(
                io::ErrorKind::AddrInUse,
                format!("port {} is already in use on this host", launch.port),
            ));
        }
        let spawned = spawn(
            Command::new(program)
                .args(args)
                .current_dir(&launch.cwd)
                .envs(launch.env.iter().map(|(k, v)| (k, v)))
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped()),
        );
        let mut child =
            spawned.map_err(|e| io::Error::new(e.kind(), format!("start {program}: {e}")))?;

        // Drain the output on threads, so the SUT never blocks on a full pipe, keeping its tail.
        let output = Arc::new(Mutex::new(Output::default()));
        let stdout = child.stdout.take().expect("piped stdout");
        let stderr = child.stderr.take().expect("piped stderr");
        for stream in [Box::new(stdout) as Box<dyn Read + Send>, Box::new(stderr)] {
            let output = Arc::clone(&output);
            thread::spawn(move || keep_tail(stream, &output));
        }

        let deadline = Instant::now() + launch.ready_timeout;
        loop {
            if accepts(addr) {
                return Ok(Process {
                    child,
                    addr,
                    output,
                });
            }
            let why = if let Some(status) = child.try_wait()? {
                format!(
                    "the service exited ({status}) before port {} accepted connections",
                    launch.port
                )
            } else if Instant::now() > deadline {
                let _ = child.kill();
                let _ = child.wait();
                format!(
                    "port {} did not accept connections within {:?}",
                    launch.port, launch.ready_timeout
                )
            } else {
                thread::sleep(Duration::from_millis(10));
                continue;
            };
            // Give the output threads a moment to collect the last of it.
            thread::sleep(Duration::from_millis(50));
            let output = String::from_utf8_lossy(&output.lock().expect("output").text).into_owned();
            return Err(io::Error::other(format!("{why}. Its output:\n{output}")));
        }
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }
}

/// Whether something accepts connections at `addr`. On the loopback interface, connecting to a port in
/// the ephemeral range that nothing listens on can succeed when the kernel picks the same port as the
/// source: the socket connects to itself. That does not count.
fn accepts(addr: SocketAddr) -> bool {
    TcpStream::connect_timeout(&addr, Duration::from_millis(100))
        .is_ok_and(|s| s.local_addr().ok() != s.peer_addr().ok())
}

/// Ports handed out by `free_port` whose `Process` is still running, so that two SUTs of this process
/// (tests running in parallel) never get the same port before either has bound it.
static RESERVED: Mutex<Vec<u16>> = Mutex::new(Vec::new());

/// Spawns a program that may outlive the moment, as every SUT, function and VM driver does. Every such
/// spawn in the process holds one lock, the one `free_port` binds under. On macOS a pipe or socket is made
/// close-on-exec by a second call after it is created, so a program spawned by another thread in between
/// inherits it: the pipe on which `spawn` learns that its child has started, which it then reads until the
/// other program exits, or a port `free_port` let go of, which then stays bound.
pub fn spawn(command: &mut Command) -> io::Result<std::process::Child> {
    let _reserved = RESERVED.lock().expect("reserved ports");
    command.spawn()
}

/// Where `free_port` looks: below the ephemeral ranges of macOS (49152–65535) and Linux (32768–60999),
/// so that the operating system does not hand the port to an outgoing connection meanwhile.
const FREE_PORTS: std::ops::Range<u16> = 20000..32768;

static NEXT_CANDIDATE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// A port that is free on 127.0.0.1 right now, and not handed out to another SUT of this process. It stays
/// reserved until the `Process` started on it is dropped.
///
/// Candidates are checked against the reserved ports before they are bound: binding a reserved port, even
/// for a moment, would be a listener that another SUT's readiness check could mistake for its own.
///
/// The test bind holds the same lock as spawning a SUT. On macOS a socket is made close-on-exec by a
/// second call after it is created, so a SUT spawned by another thread in between inherits it, and the
/// port then stays bound in that SUT after this function has closed its copy.
pub fn free_port() -> io::Result<u16> {
    let span = u32::from(FREE_PORTS.end - FREE_PORTS.start);
    let start = (std::process::id().wrapping_mul(7919))
        .wrapping_add(NEXT_CANDIDATE.fetch_add(1, std::sync::atomic::Ordering::SeqCst));
    let mut reserved = RESERVED.lock().expect("reserved ports");
    for i in 0..span {
        let port = FREE_PORTS.start + ((start.wrapping_add(i)) % span) as u16;
        if reserved.contains(&port) {
            continue;
        }
        if TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok() {
            reserved.push(port);
            return Ok(port);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AddrInUse,
        "no free port between 20000 and 32767",
    ))
}

fn keep_tail(mut stream: Box<dyn Read + Send>, output: &Mutex<Output>) {
    let mut buf = [0; 4096];
    while let Ok(n @ 1..) = stream.read(&mut buf) {
        output.lock().expect("output").keep(&buf[..n]);
    }
}

impl Sut for Process {
    fn connect(&self) -> io::Result<Box<dyn Stream>> {
        let stream = TcpStream::connect_timeout(&self.addr, IO_TIMEOUT)?;
        stream.set_timeout(Some(IO_TIMEOUT))?;
        Ok(Box::new(stream))
    }

    fn output(&mut self) -> io::Result<Output> {
        Ok(std::mem::take(&mut *self.output.lock().expect("output")))
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        RESERVED
            .lock()
            .expect("reserved ports")
            .retain(|&p| p != self.addr.port());
    }
}
