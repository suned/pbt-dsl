//! Runs a SUT in a microVM (ADR 0007): starts the VM driver, connects to the guest agent over vsock, and
//! serves the VM's network with `pbt-net`.
//!
//! The driver, `pbt-vmm`, uses Virtualization.framework on macOS and Firecracker on Linux.

use std::io::{self, BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use std::collections::BTreeMap;

use pbt_agent_proto::{CONTROL_PORT, Change, FileEffect, Reply, Request, Version, forward_port};
pub use pbt_net::Endpoint;
use pbt_net::{Mock, Network, Outbound};
use pbt_runner::{Effect, FileChange};
use pbt_runtime::timing;

/// What every VM of one kind is booted from.
#[derive(Debug, Clone)]
pub struct VmConfig {
    /// The signed `pbt-vmm` binary.
    pub vmm: PathBuf,
    pub kernel: PathBuf,
    pub initrd: PathBuf,
    pub cpus: usize,
    pub memory_mib: u64,
    /// The machine identity file. A saved state restores only into a VM with the same identity.
    pub machine_id: PathBuf,
    /// Read-only disk images, attached as `/dev/vda`, `/dev/vdb`, …: the SUT's image layers (ADR 0010).
    pub disks: Vec<PathBuf>,
    /// An ext4 disk image, attached writable after `disks`, that keeps the changes to the SUT's files
    /// (ADR 0030). `snapshot` writes to it, and `restore` gives each VM a copy-on-write clone of it, so
    /// that every VM starts from the disk as it was saved.
    pub writable: Option<PathBuf>,
}

/// How to start a SUT inside a VM.
#[derive(Debug, Clone)]
pub struct Start {
    pub argv: Vec<String>,
    pub cwd: Option<String>,
    pub env: Vec<String>,
    /// The ports the SUT listens on. It is ready once every one accepts connections (ADR 0013), and each is
    /// forwarded, so that the framework and other services reach it (ADR 0041).
    pub ports: Vec<u16>,
    pub ready_timeout: Duration,
    /// A hard limit on the memory of the SUT's processes, in bytes (ADR 0030).
    pub memory_limit: Option<u64>,
    /// For a Lambda function, its ARN: the agent serves the program the Runtime API, and the program is
    /// ready once it first asks for an invocation (ADR 0044). A function has no `ports`.
    pub function: Option<String>,
    /// The certificate of the run's authority, in PEM, added to the image's trust store before anything
    /// starts, when an imitation is served over TLS (ADR 0049).
    pub trust: Option<String>,
}

/// What a program run to completion with `Vm::run_once` did.
#[derive(Debug, Clone)]
pub struct RunOnce {
    pub status: i32,
    /// Its standard output, and the VM's console, where its standard error goes.
    pub output: String,
    /// The file it was asked to write, if it did.
    pub file: Option<Vec<u8>>,
}

/// The kernel command line: the guest's static address on the VM network, with a host name.
/// Without one the kernel names the guest by its address, and Go's resolver, finding no `search` line,
/// takes the domain from that name (`0.2.15`) and looks up `store.0.2.15` before `store`. The driver adds
/// the console.
const CMDLINE: &str = "quiet ip=10.0.2.15::10.0.2.2:255.255.255.0:sut:eth0:off";

static NEXT_VM: AtomicUsize = AtomicUsize::new(0);

/// How many times a restore is tried before it fails, and the longest wait between two tries.
const RESTORE_ATTEMPTS: usize = 10;
const RESTORE_BACKOFF: Duration = Duration::from_secs(2);

/// How long traffic between services must have stopped for a step to be over (ADR 0041).
const QUIET: Duration = Duration::from_millis(10);

pub struct Vm {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    dir: PathBuf,
    network: Network,
    agent: Option<Agent>,
    /// The port `connect` reaches: the service's entry point.
    entry: u16,
    /// What `effects` last saw: the agent's file list and the number of connections, or `None` before the
    /// first call.
    seen: Option<(Vec<FileEffect>, usize)>,
    /// Whether the service thrashed at its memory limit, as the last `out_of_memory` found (ADR 0077).
    thrashed: bool,
}

impl Vm {
    /// Boots a fresh VM and waits until its agent answers.
    pub fn boot(config: &VmConfig, mocks: Vec<Mock>) -> io::Result<Vm> {
        let mut vm = Vm::launch(config, mocks, Vec::new(), false, 0)?;
        vm.control("start")?;
        vm.wait_for_agent(Duration::from_secs(10))?;
        Ok(vm)
    }

    /// Boots a VM, prepares the root from the image layers on its disks (if any), starts the SUT, waits
    /// until its ports accept connections, forwards them, and saves the VM to `state`. Restoring
    /// `state` then gives a VM whose SUT is ready. The writable disk, if any, is left as the saved VM
    /// knows it.
    pub fn snapshot(config: &VmConfig, start: &Start, state: &Path) -> io::Result<()> {
        Vm::start(config, start, Vec::new())?.save_to(config, state)
    }

    /// Boots a VM whose network accepts connections to `endpoints`, starts the SUT as `snapshot` does, and
    /// leaves it running, so that others can reach it before it is saved with `save_to` (ADR 0045).
    pub fn start(config: &VmConfig, start: &Start, endpoints: Vec<Endpoint>) -> io::Result<Vm> {
        let mut vm = Vm::launch(config, Vec::new(), endpoints, false, 0)?;
        timing::time("vm.start.boot", || {
            vm.control("start")?;
            vm.wait_for_agent(Duration::from_secs(10))
        })?;
        vm.start_sut(config, start)?;
        Ok(vm)
    }

    /// Saves a VM that `start` started to `state`, and stops it. Every forwarded connection is closed
    /// first, so that none is open in the saved state whose other end belongs to this run.
    pub fn save_to(mut self, config: &VmConfig, state: &Path) -> io::Result<()> {
        if !self.network.close_forwarded(Duration::from_secs(5)) {
            return Err(io::Error::other(
                "a connection to another VM was still open after it was closed",
            ));
        }
        // The disk and the guest's memory are saved separately, so they must agree: nothing the guest
        // has written may be on its way to the disk.
        expect_done(self.agent().request(&Request::Sync)?)?;
        // Close the agent connection first, so that no host connection is open in the saved state: a
        // restored guest would otherwise start with a vsock connection whose host side no longer exists.
        self.agent = None;
        std::thread::sleep(Duration::from_millis(50));
        // A request the guest is still writing on a held connection is waited for. One still being written
        // after that is not kept, so that the restored guest's connection is reset rather than half a
        // request answered (ADR 0067).
        let complete = self
            .network
            .wait_held_quiet(Duration::from_millis(50), Duration::from_secs(1));
        self.pause()?;
        // The connections held open without an answer, which the network of a restored VM takes over and
        // answers (ADR 0067).
        let held: String = self
            .network
            .held()
            .into_iter()
            .map(|mut h| {
                if !complete {
                    h.request.clear();
                }
                h.to_line() + "\n"
            })
            .collect();
        std::fs::write(held_path(state), held)?;
        let saved = self.save(state);
        drop(self);
        // The VM is gone, but what it wrote may still be in the host's cache. A clone must see it.
        if let Some(disk) = &config.writable {
            std::fs::File::open(disk)?.sync_all()?;
        }
        saved
    }

    /// Boots a VM whose network accepts connections to `endpoints`, prepares the root from the image
    /// layers, and runs a program to completion, as a setup is run (ADR 0045): its exit status, its output,
    /// and the contents of the file `read` (an absolute path in the root), if it wrote one. `read`'s
    /// directory is made first. Fails if the program has not finished within `timeout`.
    pub fn run_once(
        config: &VmConfig,
        endpoints: Vec<Endpoint>,
        run: &Start,
        read: &str,
        timeout: Duration,
    ) -> io::Result<RunOnce> {
        let mut vm = Vm::launch(config, Vec::new(), endpoints, false, 0)?;
        vm.control("start")?;
        vm.wait_for_agent(Duration::from_secs(10))?;
        vm.prepare_root(config)?;
        vm.trust(run)?;
        let dir = Path::new(read).parent().unwrap_or(Path::new("/"));
        let mkdir = Request::Run {
            argv: vec!["mkdir".into(), "-p".into(), dir.display().to_string()],
            cwd: None,
            env: Vec::new(),
        };
        match vm.agent().request(&mkdir)? {
            Reply::Ran { status: 0, .. } => {}
            other => {
                return Err(io::Error::other(format!(
                    "could not make {} with the image's `mkdir`: {other:?}",
                    dir.display()
                )));
            }
        }
        let request = Request::Run {
            argv: run.argv.clone(),
            cwd: run.cwd.clone(),
            env: run.env.clone(),
        };
        let (status, stdout) = match vm.agent().request_within(&request, timeout) {
            Ok(Reply::Ran { status, stdout }) => (status, stdout),
            Ok(other) => return Err(io::Error::other(format!("{:?}: {other:?}", run.argv))),
            Err(e)
                if e.kind() == io::ErrorKind::WouldBlock || e.kind() == io::ErrorKind::TimedOut =>
            {
                return Err(io::Error::other(format!(
                    "{:?} had not finished after {timeout:?}",
                    run.argv
                )));
            }
            Err(e) => return Err(e),
        };
        let relative = read.trim_start_matches('/').to_string();
        let file = match vm.agent().request(&Request::ReadFiles {
            paths: vec![relative],
        })? {
            Reply::Files { mut contents } => contents.pop().flatten(),
            other => return Err(io::Error::other(format!("{other:?}"))),
        };
        // What it wrote to standard error goes to the console.
        let console = std::fs::read_to_string(vm.dir.join("console.log")).unwrap_or_default();
        Ok(RunOnce {
            status,
            output: format!("{stdout}{console}"),
            file,
        })
    }

    /// Builds the SUT's root from the image layers on the VM's disks, if it has any.
    fn prepare_root(&mut self, config: &VmConfig) -> io::Result<()> {
        let device = |i: usize| format!("/dev/vd{}", (b'a' + i as u8) as char);
        if !config.disks.is_empty() {
            let disks = (0..config.disks.len()).map(device).collect();
            let upper = config.writable.as_ref().map(|_| device(config.disks.len()));
            expect_done(
                self.agent()
                    .request(&Request::PrepareRoot { disks, upper })?,
            )?;
        }
        Ok(())
    }

    /// Adds the authority `start` names to the root's trust store (ADR 0049).
    fn trust(&mut self, start: &Start) -> io::Result<()> {
        match &start.trust {
            Some(certificate) => expect_done(self.agent().request(&Request::Trust {
                certificate: certificate.clone(),
            })?),
            None => Ok(()),
        }
    }

    fn start_sut(&mut self, config: &VmConfig, start: &Start) -> io::Result<()> {
        let vm = self;
        let _timer = timing::start("vm.start.sut");
        timing::time("vm.start.sut: root", || vm.prepare_root(config))?;
        vm.trust(start)?;
        let ready_timeout_ms = start.ready_timeout.as_millis() as u64;
        let request = match &start.function {
            Some(arn) => Request::StartFunction {
                argv: start.argv.clone(),
                cwd: start.cwd.clone(),
                env: start.env.clone(),
                ready_timeout_ms,
                memory_limit: start.memory_limit,
                arn: arn.clone(),
            },
            None => Request::Spawn {
                argv: start.argv.clone(),
                cwd: start.cwd.clone(),
                env: start.env.clone(),
                ports: start.ports.clone(),
                ready_timeout_ms,
                memory_limit: start.memory_limit,
            },
        };
        let spawned = timing::time("vm.start.sut: spawn until ready", || {
            vm.agent().request(&request)
        })?;
        match spawned {
            Reply::Ready => {}
            Reply::Error { message } => {
                return Err(io::Error::other(format!("{:?}: {message}", start.argv)));
            }
            other => return Err(io::Error::other(format!("{:?}: {other:?}", start.argv))),
        }
        for &port in &start.ports {
            expect_done(vm.agent().request(&Request::Forward { port })?)?;
        }
        Ok(())
    }

    /// Starts a VM from a saved state, resumes it, and waits until its agent answers. Connections to
    /// `endpoints` are accepted (ADR 0021), and `connect` reaches port `entry`.
    pub fn restore(
        config: &VmConfig,
        state: &Path,
        mocks: Vec<Mock>,
        endpoints: Vec<Endpoint>,
        entry: u16,
    ) -> io::Result<Vm> {
        let _timer = timing::start("vm.restore");
        let mut vm = Vm::restore_paused(config, state, mocks, entry)?;
        vm.resume_with(state, endpoints)?;
        Ok(vm)
    }

    /// Restores a VM from `state` and leaves it paused, its network serving no endpoint yet: the guest runs
    /// nothing until `resume_with` gives it its test case's. A VM can so be restored ahead of the test case
    /// it is for, while another runs.
    pub fn restore_paused(
        config: &VmConfig,
        state: &Path,
        mocks: Vec<Mock>,
        entry: u16,
    ) -> io::Result<Vm> {
        // Virtualization.framework refuses to restore ("permission denied") while the screen is locked,
        // which no retry helps, and now and then when the Mac is short of memory, which a new driver
        // restores once some is free.
        let mut attempts = 0;
        loop {
            attempts += 1;
            let mut vm = Vm::launch(config, mocks.clone(), Vec::new(), true, entry)?;
            let restored = timing::time("vm.restore.restore", || {
                vm.control(&format!("restore {}", state.display()))
            });
            match restored {
                Ok(()) => return Ok(vm),
                Err(e) if screen_locked() => {
                    return Err(io::Error::other(format!(
                        "{e}: the screen is locked, and macOS does not restore VMs while it is; unlock it \
                         and run again (a run keeps it from locking)"
                    )));
                }
                Err(e) if attempts < RESTORE_ATTEMPTS => {
                    eprintln!("restore {}: {e}; trying again", state.display());
                    let _retry = timing::start("vm.restore.retry");
                    drop(vm);
                    std::thread::sleep(
                        RESTORE_BACKOFF.min(Duration::from_millis(100) * (1 << attempts)),
                    );
                }
                Err(e) => return Err(e),
            }
        }
    }

    /// Resumes a VM `restore_paused` restored from `state`, its network serving `endpoints`, and takes over
    /// the connections held open at the save (ADR 0067).
    pub fn resume_with(&mut self, state: &Path, endpoints: Vec<Endpoint>) -> io::Result<()> {
        self.network.retarget(endpoints);
        timing::time("vm.restore.resume", || self.control("resume"))?;
        self.network.adopt(read_held(state));
        timing::time("vm.restore.agent", || {
            self.wait_for_agent(Duration::from_secs(10))
        })
    }

    /// Starts the VM driver. With `clone`, the writable disk is a copy-on-write clone of the configured
    /// one, in the VM's own directory; otherwise it is the configured one.
    fn launch(
        config: &VmConfig,
        mocks: Vec<Mock>,
        endpoints: Vec<Endpoint>,
        clone: bool,
        entry: u16,
    ) -> io::Result<Vm> {
        // Unix socket paths are limited to 104 bytes on macOS, so keep the directory short.
        let dir = PathBuf::from(format!(
            "/tmp/pbt-vm-{}-{}",
            std::process::id(),
            NEXT_VM.fetch_add(1, Ordering::SeqCst)
        ));
        let network = timing::time("vm.launch.network", || {
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir)?;
            Network::start(&dir.join("net"), mocks, endpoints)
        })?;
        let writable = match &config.writable {
            Some(disk) if clone => {
                let copy = dir.join("disk");
                timing::time("vm.launch.clone disk", || clone_file(disk, &copy))?;
                Some(copy)
            }
            other => other.clone(),
        };
        let _driver = timing::start("vm.launch.driver");
        let mut command = Command::new(&config.vmm);
        command
            .arg("--kernel")
            .arg(&config.kernel)
            .arg("--initrd")
            .arg(&config.initrd)
            .arg("--cmdline")
            .arg(CMDLINE)
            .arg("--cpus")
            .arg(config.cpus.to_string())
            .arg("--memory-mib")
            .arg(config.memory_mib.to_string())
            .arg("--machine-id")
            .arg(&config.machine_id)
            .arg("--console")
            .arg(dir.join("console.log"))
            .arg("--net")
            .arg(dir.join("net"))
            .args(
                config
                    .disks
                    .iter()
                    .flat_map(|d| [std::ffi::OsStr::new("--disk"), d.as_os_str()]),
            )
            .args(
                writable
                    .iter()
                    .flat_map(|d| [std::ffi::OsStr::new("--rw-disk"), d.as_os_str()]),
            )
            .arg("--vsock")
            .arg(dir.join("vsock"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        let mut child = pbt_runner::spawn(&mut command)?;
        let stdin = child.stdin.take().expect("piped stdin");
        let mut stdout = BufReader::new(child.stdout.take().expect("piped stdout"));
        // The driver reports save/restore support, then `ready`.
        loop {
            let mut line = String::new();
            if stdout.read_line(&mut line)? == 0 {
                return Err(io::Error::other("pbt-vmm exited during startup"));
            }
            if line.trim() == "ready" {
                break;
            }
        }
        Ok(Vm {
            child,
            stdin,
            stdout,
            dir,
            network,
            agent: None,
            entry,
            seen: None,
            thrashed: false,
        })
    }

    /// Sends a command to the driver and waits for its answer.
    fn control(&mut self, command: &str) -> io::Result<()> {
        writeln!(self.stdin, "{command}")?;
        self.stdin.flush()?;
        let mut line = String::new();
        self.stdout.read_line(&mut line)?;
        let name = command.split(' ').next().unwrap_or(command);
        match line.trim().strip_prefix("ok ") {
            Some(n) if n == name => Ok(()),
            _ => Err(io::Error::other(format!(
                "pbt-vmm {command}: {}",
                line.trim()
            ))),
        }
    }

    fn wait_for_agent(&mut self, timeout: Duration) -> io::Result<()> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Ok(mut agent) = self.connect_vsock(CONTROL_PORT).map(Agent::new)
                && agent
                    .request(&Request::Ping)
                    .is_ok_and(|r| r == Reply::Pong)
            {
                self.agent = Some(agent);
                return Ok(());
            }
            if Instant::now() > deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "the guest agent did not answer",
                ));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Opens a stream to a vsock port in the guest.
    pub fn connect_vsock(&self, port: u32) -> io::Result<UnixStream> {
        vsock_connect(&self.vsock_path(), port)
    }

    /// Opens a stream to a port the SUT listens on, through the agent's forwarder.
    pub fn connect_port(&self, port: u16) -> io::Result<UnixStream> {
        self.connect_vsock(forward_port(port))
    }

    /// Where `connect_vsock` connects: the driver's vsock socket, which a `Relay` may use while this VM
    /// runs.
    pub fn vsock_path(&self) -> PathBuf {
        self.dir.join("vsock")
    }

    pub fn agent(&mut self) -> &mut Agent {
        self.agent.as_mut().expect("connected agent")
    }

    pub fn outbound(&self) -> Vec<Outbound> {
        self.network.outbound()
    }

    /// The agent's list of the files changed since boot.
    fn file_list(&mut self) -> io::Result<Vec<FileEffect>> {
        match self.agent().request(&Request::FileEffects)? {
            Reply::FileEffects { effects } => Ok(effects),
            other => Err(io::Error::other(format!("file effects: {other:?}"))),
        }
    }

    pub fn pause(&mut self) -> io::Result<()> {
        self.control("pause")
    }

    /// Saves the paused VM's state to `path`, replacing any file there. (Virtualization.framework refuses
    /// to overwrite a file.)
    pub fn save(&mut self, path: &Path) -> io::Result<()> {
        match std::fs::remove_file(path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        self.control(&format!("save {}", path.display()))
    }

    /// The guest's console output so far.
    pub fn console(&self) -> String {
        std::fs::read_to_string(self.dir.join("console.log")).unwrap_or_default()
    }
}

impl pbt_runner::Sut for Vm {
    fn connect(&self) -> io::Result<Box<dyn pbt_runner::Stream>> {
        let stream = self.connect_port(self.entry)?;
        stream.set_read_timeout(Some(pbt_runner::IO_TIMEOUT))?;
        stream.set_write_timeout(Some(pbt_runner::IO_TIMEOUT))?;
        Ok(Box::new(stream))
    }

    /// Sets the guest's `CLOCK_REALTIME` through the agent.
    fn set_clock(&mut self, unix_ms: i64) -> io::Result<()> {
        let unix_ns = unix_ms.checked_mul(1_000_000).ok_or_else(|| {
            io::Error::other(format!("{unix_ms} ms is outside the clock's range"))
        })?;
        expect_done(self.agent().request(&Request::SetClock { unix_ns })?)
    }

    /// The files changed since the previous call, by comparing the agent's lists, with the contents of
    /// those that exist; then the connections made since. The first call only takes the baseline.
    fn effects(&mut self) -> io::Result<Option<Vec<Effect>>> {
        let (effects, files, connections) = self.observe()?;
        if self.seen.replace((files, connections)).is_none() {
            return Ok(Some(Vec::new()));
        }
        Ok(Some(effects))
    }

    fn peek_effects(&mut self) -> io::Result<Option<Vec<Effect>>> {
        if self.seen.is_none() {
            return Ok(Some(Vec::new()));
        }
        Ok(Some(self.observe()?.0))
    }

    /// Whether a request to another service waits for its answer, or bytes passed between services a moment
    /// ago (ADR 0041).
    fn busy(&mut self) -> bool {
        let (awaiting, last) = self.network.service_traffic();
        awaiting > 0 || last.is_some_and(|t| t.elapsed() < QUIET)
    }

    fn out_of_memory(&mut self) -> io::Result<bool> {
        match self.agent().request(&Request::MemoryEvents)? {
            Reply::MemoryEvents {
                oom_kills,
                thrashed,
            } => {
                self.thrashed = thrashed;
                Ok(oom_kills > 0)
            }
            other => Err(io::Error::other(format!("memory events: {other:?}"))),
        }
    }

    fn thrashed(&mut self) -> bool {
        self.thrashed
    }

    fn output(&mut self) -> io::Result<pbt_runner::Output> {
        match self.agent().request(&Request::Output)? {
            Reply::Output { text, lost } => Ok(pbt_runner::Output { text, lost }),
            other => Err(io::Error::other(format!("output: {other:?}"))),
        }
    }

    fn cpu_usage(&mut self) -> io::Result<Option<pbt_runner::CpuUsage>> {
        if !pbt_runtime::request_times::enabled() {
            return Ok(None);
        }
        match self.agent().request(&Request::CpuUsage)? {
            Reply::CpuUsage {
                usage_us,
                user_us,
                system_us,
                waited_us,
                busy_us,
                idle_us,
                steal_us,
            } => Ok(Some(pbt_runner::CpuUsage {
                usage: usage_us,
                user: user_us,
                system: system_us,
                waited: waited_us,
                machine_busy: busy_us,
                machine_idle: idle_us,
                machine_steal: steal_us,
            })),
            other => Err(io::Error::other(format!("CPU usage: {other:?}"))),
        }
    }
}

impl Vm {
    /// The effects since `seen`, and the agent's file list and the number of connections they reach to.
    /// A connection still being read, and every one after it, is left for a later call, so that a request
    /// that arrives during one action is not reported half-read.
    fn observe(&mut self) -> io::Result<(Vec<Effect>, Vec<FileEffect>, usize)> {
        let files = self.file_list()?;
        let connections = self.network.connections();
        let (before, seen) = match &self.seen {
            Some((before, seen)) => (before.clone(), *seen),
            None => (files.clone(), 0),
        };
        let changed = file_changes(&before, &files);
        let readable: Vec<String> = changed
            .iter()
            .filter(|(_, c)| *c != FileChange::Deleted)
            .map(|(p, _)| p.clone())
            .collect();
        let mut contents = if readable.is_empty() {
            Vec::new()
        } else {
            match self.agent().request(&Request::ReadFiles {
                paths: readable.clone(),
            })? {
                Reply::Files { contents } => readable.into_iter().zip(contents).collect(),
                other => return Err(io::Error::other(format!("read files: {other:?}"))),
            }
        };
        let mut effects: Vec<Effect> = changed
            .into_iter()
            .map(|(path, change)| {
                let contents = match contents.iter().position(|(p, _)| *p == path) {
                    Some(i) => contents.remove(i).1,
                    None => None,
                };
                Effect::File {
                    path: format!("/{path}"),
                    change,
                    contents,
                }
            })
            .collect();
        let complete: Vec<_> = connections
            .into_iter()
            .skip(seen)
            .take_while(|c| c.complete.is_some())
            .collect();
        let reached = seen + complete.len();
        effects.extend(complete.into_iter().map(|c| {
            let at = match c.received {
                pbt_runner::Received::Http { .. } => c.complete,
                _ => Some(c.opened),
            };
            Effect::Connection {
                destination: c.destination,
                received: c.received,
                at,
            }
        }));
        Ok((effects, files, reached))
    }
}

/// How each file changed between two of the agent's lists (ADR 0021). A list holds the files that differ
/// from the image: a file not in a list is as the image has it.
fn file_changes(before: &[FileEffect], after: &[FileEffect]) -> Vec<(String, FileChange)> {
    #[derive(PartialEq)]
    enum State {
        Absent,
        AsInImage,
        Present(Option<Version>),
    }
    let index = |list: &[FileEffect]| -> BTreeMap<String, FileEffect> {
        list.iter().map(|e| (e.path.clone(), e.clone())).collect()
    };
    let (before, after) = (index(before), index(after));
    let state =
        |list: &BTreeMap<String, FileEffect>, path: &str, in_image: bool| match list.get(path) {
            Some(e) if e.change == Change::Deleted => State::Absent,
            Some(e) => State::Present(e.version),
            None if in_image => State::AsInImage,
            None => State::Absent,
        };
    let paths: std::collections::BTreeSet<&String> = before.keys().chain(after.keys()).collect();
    let mut changes = Vec::new();
    for path in paths {
        // A file the image has is `modified` or `deleted` in a list, never `created`.
        let in_image = before
            .get(path)
            .or_else(|| after.get(path))
            .is_some_and(|e| e.change != Change::Created);
        let (b, a) = (
            state(&before, path, in_image),
            state(&after, path, in_image),
        );
        let change = match (&b, &a) {
            (State::Absent, State::Absent) => continue,
            (State::Absent, _) => FileChange::Created,
            (_, State::Absent) => FileChange::Deleted,
            (b, a) if b == a => continue,
            _ => FileChange::Changed,
        };
        changes.push((path.clone(), change));
    }
    changes
}

impl Drop for Vm {
    fn drop(&mut self) {
        timing::time("vm.drop.driver", || {
            let _ = self.child.kill();
            let _ = self.child.wait();
        });
        timing::time("vm.drop.dir", || {
            let _ = std::fs::remove_dir_all(&self.dir);
        });
    }
}

/// Copies a disk image cheaply. On APFS, `copy` clones the file, which copies nothing.
#[cfg(not(target_os = "linux"))]
pub fn clone_file(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::copy(from, to).map(|_| ())
}

/// Copies a disk image cheaply: by cloning it where the file system can (btrfs, XFS), and otherwise by
/// copying only the parts that hold data, so that the copy stays as sparse as the original. A plain `copy`
/// writes out the holes, a whole gigabyte for the writable disk.
#[cfg(target_os = "linux")]
pub fn clone_file(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::FileExt;
    /// `FICLONE`, from `linux/fs.h`.
    const FICLONE: libc::c_ulong = 0x4004_9409;
    let source = std::fs::File::open(from)?;
    let copy = std::fs::File::create(to)?;
    // SAFETY: FICLONE takes the source's descriptor.
    if unsafe { libc::ioctl(copy.as_raw_fd(), FICLONE as _, source.as_raw_fd()) } == 0 {
        return Ok(());
    }
    let length = source.metadata()?.len();
    copy.set_len(length)?;
    let seek = |offset: u64, whence| {
        // SAFETY: lseek on a file we own.
        let at = unsafe { libc::lseek(source.as_raw_fd(), offset as libc::off_t, whence) };
        if at >= 0 {
            Ok(Some(at as u64))
        } else {
            let e = io::Error::last_os_error();
            // No data after `offset`.
            if e.raw_os_error() == Some(libc::ENXIO) {
                Ok(None)
            } else {
                Err(e)
            }
        }
    };
    let mut buffer = vec![0; 1 << 20];
    let mut at = 0;
    while let Some(data) = seek(at, libc::SEEK_DATA)? {
        let hole = seek(data, libc::SEEK_HOLE)?.unwrap_or(length);
        let mut offset = data;
        while offset < hole {
            let n = buffer.len().min((hole - offset) as usize);
            source.read_exact_at(&mut buffer[..n], offset)?;
            copy.write_all_at(&buffer[..n], offset)?;
            offset += n as u64;
        }
        at = hole;
    }
    Ok(())
}

/// Whether the user's screen is locked, as macOS says in its I/O registry.
fn screen_locked() -> bool {
    Command::new("/usr/sbin/ioreg")
        .args(["-n", "Root", "-d1"])
        .output()
        .is_ok_and(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .any(|l| l.contains("\"IOConsoleLocked\" = Yes"))
        })
}

/// A host port whose connections are passed, byte for byte, to a port of a service in a VM (ADR 0041).
/// Another VM's network forwards to it. It listens before the VM it reaches is restored, so that every
/// VM can be given every other's address; until `attach`, its connections are refused by closing them.
pub struct Relay {
    addr: SocketAddr,
    target: Arc<Mutex<Option<(PathBuf, u32)>>>,
    stopped: Arc<AtomicBool>,
}

impl Relay {
    pub fn bind() -> io::Result<Relay> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let addr = listener.local_addr()?;
        let target: Arc<Mutex<Option<(PathBuf, u32)>>> = Arc::new(Mutex::new(None));
        let stopped = Arc::new(AtomicBool::new(false));
        let (t, s) = (Arc::clone(&target), Arc::clone(&stopped));
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if s.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(stream) = stream else { continue };
                let target = t.lock().expect("relay target").clone();
                if let Some((vsock, port)) = target {
                    std::thread::spawn(move || relay(stream, &vsock, port));
                }
            }
        });
        Ok(Relay {
            addr,
            target,
            stopped,
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// From now on, passes connections to `port` in `vm`.
    pub fn attach(&self, vm: &Vm, port: u16) {
        *self.target.lock().expect("relay target") = Some((vm.vsock_path(), forward_port(port)));
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::SeqCst);
        // Wakes the listener, so that it sees it is stopped.
        let _ = TcpStream::connect(self.addr);
    }
}

/// Passes bytes both ways between `stream` and vsock port `port` of the VM whose driver listens at
/// `vsock`, until both sides have closed.
fn relay(stream: TcpStream, vsock: &Path, port: u32) {
    let Ok(guest) = vsock_connect(vsock, port) else {
        return;
    };
    let _ = stream.set_nodelay(true);
    let (Ok(mut from_host), Ok(mut to_guest)) = (stream.try_clone(), guest.try_clone()) else {
        return;
    };
    let up = std::thread::spawn(move || {
        let _ = io::copy(&mut from_host, &mut to_guest);
        let _ = to_guest.shutdown(std::net::Shutdown::Write);
    });
    let (mut from_guest, mut to_host) = (guest, stream);
    let _ = io::copy(&mut from_guest, &mut to_host);
    let _ = to_host.shutdown(std::net::Shutdown::Write);
    let _ = up.join();
}

/// Opens a stream to vsock port `port` through the driver's socket at `vsock`.
fn vsock_connect(vsock: &Path, port: u32) -> io::Result<UnixStream> {
    let stream = UnixStream::connect(vsock)?;
    let mut writer = stream.try_clone()?;
    writeln!(writer, "connect {port}")?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    if line.trim() != "ok" {
        return Err(io::Error::other(format!(
            "vsock connect {port}: {}",
            line.trim()
        )));
    }
    Ok(stream)
}

/// A Lambda function's execution environment in a VM (ADR 0044): the agent serves the program the Runtime
/// API, and each invocation and each new environment is a request to it on a connection of its own.
pub struct FunctionEnvironment {
    vsock: PathBuf,
}

impl FunctionEnvironment {
    /// The environment `vm` was restored with.
    pub fn restored(vm: &Vm) -> FunctionEnvironment {
        FunctionEnvironment {
            vsock: vm.vsock_path(),
        }
    }

    /// Starts a new environment in the VM whose driver listens at `vsock`, as `restored` gives it, and
    /// waits until its program asks for an invocation, up to `ready_timeout` and a moment.
    pub fn start(vsock: &Path, ready_timeout: Duration) -> io::Result<FunctionEnvironment> {
        let stream = vsock_connect(vsock, CONTROL_PORT)?;
        stream.set_read_timeout(Some(ready_timeout + Duration::from_secs(5)))?;
        expect_done(Agent::new(stream).request(&Request::NewEnvironment)?)?;
        Ok(FunctionEnvironment {
            vsock: vsock.to_path_buf(),
        })
    }

    pub fn vsock(&self) -> &Path {
        &self.vsock
    }
}

impl pbt_lambda::Environment for FunctionEnvironment {
    fn invoke(&mut self, id: &str, payload: &[u8], timeout: Duration) -> pbt_lambda::Outcome {
        use pbt_lambda::Outcome;
        let request = Request::Invoke {
            id: id.to_string(),
            payload: payload.to_vec(),
            timeout_ms: timeout.as_millis() as u64,
        };
        let reply = vsock_connect(&self.vsock, CONTROL_PORT).and_then(|stream| {
            // The timeout is measured here, on the host (ADR 0043).
            stream.set_read_timeout(Some(timeout))?;
            Agent::new(stream).request(&request)
        });
        match reply {
            Ok(Reply::Invoked { body, error: false }) => Outcome::Response(body),
            Ok(Reply::Invoked { body, error: true }) => Outcome::Error(body),
            Ok(Reply::Error { message }) => Outcome::Failed(message),
            Ok(other) => Outcome::Failed(format!("invoke: {other:?}")),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                Outcome::TimedOut(timeout)
            }
            Err(e) => Outcome::Failed(e.to_string()),
        }
    }
}

/// The control channel to the guest agent.
pub struct Agent {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
}

impl Agent {
    fn new(stream: UnixStream) -> Agent {
        let writer = stream.try_clone().expect("clone agent stream");
        Agent {
            reader: BufReader::new(stream),
            writer,
        }
    }

    pub fn request(&mut self, request: &Request) -> io::Result<Reply> {
        let mut line = serde_json::to_string(request).map_err(io::Error::other)?;
        line.push('\n');
        self.writer.write_all(line.as_bytes())?;
        let mut reply = String::new();
        if self.reader.read_line(&mut reply)? == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "the agent closed the connection",
            ));
        }
        serde_json::from_str(&reply).map_err(io::Error::other)
    }

    /// `request`, failing with `WouldBlock` or `TimedOut` if no answer comes within `timeout`.
    pub fn request_within(&mut self, request: &Request, timeout: Duration) -> io::Result<Reply> {
        self.reader.get_ref().set_read_timeout(Some(timeout))?;
        let reply = self.request(request);
        self.reader.get_ref().set_read_timeout(None)?;
        reply
    }

    /// Runs a program in the guest's work directory and returns its standard output.
    pub fn run(&mut self, argv: &[&str]) -> io::Result<String> {
        match self.request(&Request::Run {
            argv: argv.iter().map(|s| s.to_string()).collect(),
            cwd: None,
            env: Vec::new(),
        })? {
            Reply::Ran { status: 0, stdout } => Ok(stdout),
            other => Err(io::Error::other(format!("{argv:?}: {other:?}"))),
        }
    }
}

fn expect_done(reply: Reply) -> io::Result<()> {
    match reply {
        Reply::Done => Ok(()),
        other => Err(io::Error::other(format!("{other:?}"))),
    }
}

/// Where the connections a saved VM held open are listed, next to its state (ADR 0067).
fn held_path(state: &Path) -> PathBuf {
    state.with_extension("held")
}

/// The connections the VM saved at `state` held open; none if they were not listed.
fn read_held(state: &Path) -> Vec<pbt_net::Held> {
    std::fs::read_to_string(held_path(state))
        .unwrap_or_default()
        .lines()
        .filter_map(pbt_net::Held::from_line)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str, change: Change, inode: u64) -> FileEffect {
        FileEffect {
            path: path.into(),
            change,
            version: (change != Change::Deleted).then_some(Version {
                inode,
                size: 0,
                mtime_ns: 0,
                ctime_ns: 0,
            }),
        }
    }

    #[test]
    fn compares_two_lists_of_changes_since_boot() {
        let before = [
            entry("data/a", Change::Created, 1),
            entry("data/b", Change::Created, 2),
            entry("etc/conf", Change::Modified, 3),
            entry("etc/gone", Change::Deleted, 0),
        ];
        let after = [
            // `a` written again: a new inode.
            entry("data/a", Change::Created, 4),
            // `b` deleted: it was not in the image, so it leaves the list.
            entry("etc/conf", Change::Modified, 3),
            entry("etc/gone", Change::Modified, 5),
            entry("data/c", Change::Created, 6),
            // A file of the image, deleted.
            entry("usr/old", Change::Deleted, 0),
        ];
        assert_eq!(
            file_changes(&before, &after),
            vec![
                ("data/a".into(), FileChange::Changed),
                ("data/b".into(), FileChange::Deleted),
                ("data/c".into(), FileChange::Created),
                ("etc/gone".into(), FileChange::Created),
                ("usr/old".into(), FileChange::Deleted),
            ]
        );
        assert_eq!(file_changes(&after, &after), vec![]);
    }
}
