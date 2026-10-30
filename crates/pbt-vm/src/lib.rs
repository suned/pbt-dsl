//! Runs a SUT in a microVM (ADR 0007): starts the VM driver, connects to the guest agent over vsock, and
//! serves the VM's network with `pbt-net`.
//!
//! Only the macOS driver (`pbt-vmm`, Virtualization.framework) exists so far.

use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use std::collections::BTreeMap;

use pbt_agent_proto::{CONTROL_PORT, Change, FORWARD_PORT, FileEffect, Reply, Request, Version};
pub use pbt_net::Endpoint;
use pbt_net::{Mock, Network, Outbound};
use pbt_runner::{Effect, FileChange};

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
    /// (ADR 0024). `snapshot` writes to it, and `restore` gives each VM a copy-on-write clone of it, so
    /// that every VM starts from the disk as it was saved.
    pub writable: Option<PathBuf>,
}

/// How to start a SUT inside a VM.
#[derive(Debug, Clone)]
pub struct Start {
    pub argv: Vec<String>,
    pub cwd: Option<String>,
    pub env: Vec<String>,
    /// The port the SUT listens on. It is ready once the port accepts connections (ADR 0013).
    pub port: u16,
    pub ready_timeout: Duration,
    /// A hard limit on the memory of the SUT's processes, in bytes (ADR 0024).
    pub memory_limit: Option<u64>,
}

/// The kernel command line: the console, and the guest's static address on the VM network.
const CMDLINE: &str = "console=hvc0 quiet ip=10.0.2.15::10.0.2.2:255.255.255.0::eth0:off";

static NEXT_VM: AtomicUsize = AtomicUsize::new(0);

pub struct Vm {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    dir: PathBuf,
    network: Network,
    agent: Option<Agent>,
    /// What `effects` last saw: the agent's file list and the number of connections, or `None` before the
    /// first call.
    seen: Option<(Vec<FileEffect>, usize)>,
}

impl Vm {
    /// Boots a fresh VM and waits until its agent answers.
    pub fn boot(config: &VmConfig, mocks: Vec<Mock>) -> io::Result<Vm> {
        let mut vm = Vm::launch(config, mocks, Vec::new(), false)?;
        vm.control("start")?;
        vm.wait_for_agent(Duration::from_secs(10))?;
        Ok(vm)
    }

    /// Boots a VM, prepares the root from the image layers on its disks (if any), starts the SUT, waits
    /// until its port accepts connections, forwards the port, and saves the VM to `state`. Restoring
    /// `state` then gives a VM whose SUT is ready. The writable disk, if any, is left as the saved VM
    /// knows it.
    pub fn snapshot(config: &VmConfig, start: &Start, state: &Path) -> io::Result<()> {
        let mut vm = Vm::boot(config, Vec::new())?;
        let saved = vm.start_and_save(config, start, state);
        drop(vm);
        // The VM is gone, but what it wrote may still be in the host's cache. A clone must see it.
        if let Some(disk) = &config.writable {
            std::fs::File::open(disk)?.sync_all()?;
        }
        saved
    }

    fn start_and_save(&mut self, config: &VmConfig, start: &Start, state: &Path) -> io::Result<()> {
        let vm = self;
        let device = |i: usize| format!("/dev/vd{}", (b'a' + i as u8) as char);
        if !config.disks.is_empty() {
            let disks = (0..config.disks.len()).map(device).collect();
            let upper = config.writable.as_ref().map(|_| device(config.disks.len()));
            expect_done(vm.agent().request(&Request::PrepareRoot { disks, upper })?)?;
        }
        match vm.agent().request(&Request::Spawn {
            argv: start.argv.clone(),
            cwd: start.cwd.clone(),
            env: start.env.clone(),
            ports: vec![start.port],
            ready_timeout_ms: start.ready_timeout.as_millis() as u64,
            memory_limit: start.memory_limit,
        })? {
            Reply::Ready => {}
            Reply::Error { message } => {
                return Err(io::Error::other(format!("{:?}: {message}", start.argv)));
            }
            other => return Err(io::Error::other(format!("{:?}: {other:?}", start.argv))),
        }
        expect_done(vm.agent().request(&Request::Forward { port: start.port })?)?;
        // The disk and the guest's memory are saved separately, so they must agree: nothing the guest
        // has written may be on its way to the disk.
        expect_done(vm.agent().request(&Request::Sync)?)?;
        // Close the agent connection first, so that no host connection is open in the saved state: a
        // restored guest would otherwise start with a vsock connection whose host side no longer exists.
        vm.agent = None;
        std::thread::sleep(Duration::from_millis(50));
        vm.pause()?;
        vm.save(state)
    }

    /// Starts a VM from a saved state, resumes it, and waits until its agent answers. Connections to
    /// `endpoints` are accepted (ADR 0021).
    pub fn restore(
        config: &VmConfig,
        state: &Path,
        mocks: Vec<Mock>,
        endpoints: Vec<Endpoint>,
    ) -> io::Result<Vm> {
        let mut vm = Vm::launch(config, mocks, endpoints, true)?;
        vm.control(&format!("restore {}", state.display()))?;
        vm.control("resume")?;
        vm.wait_for_agent(Duration::from_secs(10))?;
        Ok(vm)
    }

    /// Starts the VM driver. With `clone`, the writable disk is a copy-on-write clone of the configured
    /// one, in the VM's own directory; otherwise it is the configured one.
    fn launch(
        config: &VmConfig,
        mocks: Vec<Mock>,
        endpoints: Vec<Endpoint>,
        clone: bool,
    ) -> io::Result<Vm> {
        // Unix socket paths are limited to 104 bytes on macOS, so keep the directory short.
        let dir = PathBuf::from(format!(
            "/tmp/pbt-vm-{}-{}",
            std::process::id(),
            NEXT_VM.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        let network = Network::start(&dir.join("net"), mocks, endpoints)?;
        let writable = match &config.writable {
            Some(disk) if clone => {
                // On APFS, `copy` clones the file, which copies nothing.
                let copy = dir.join("disk");
                std::fs::copy(disk, &copy)?;
                Some(copy)
            }
            other => other.clone(),
        };
        let mut child = Command::new(&config.vmm)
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
            .stdout(Stdio::piped())
            .spawn()?;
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
            seen: None,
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
        let stream = UnixStream::connect(self.dir.join("vsock"))?;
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

    /// Opens a stream to the SUT's port, through the agent's forwarder.
    pub fn connect_sut(&self) -> io::Result<UnixStream> {
        self.connect_vsock(FORWARD_PORT)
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
        let stream = self.connect_sut()?;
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

    fn out_of_memory(&mut self) -> io::Result<bool> {
        match self.agent().request(&Request::MemoryEvents)? {
            Reply::MemoryEvents { oom_kills } => Ok(oom_kills > 0),
            other => Err(io::Error::other(format!("memory events: {other:?}"))),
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
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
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
