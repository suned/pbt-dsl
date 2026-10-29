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

use pbt_agent_proto::{CONTROL_PORT, FORWARD_PORT, Reply, Request};
use pbt_net::{Mock, Network, Outbound};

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
}

impl Vm {
    /// Boots a fresh VM and waits until its agent answers.
    pub fn boot(config: &VmConfig, mocks: Vec<Mock>) -> io::Result<Vm> {
        let mut vm = Vm::launch(config, mocks)?;
        vm.control("start")?;
        vm.wait_for_agent(Duration::from_secs(10))?;
        Ok(vm)
    }

    /// Boots a VM, prepares the root from the image layers on its disks (if any), starts the SUT, waits
    /// until its port accepts connections, forwards the port, and saves the VM to `state`. Restoring `state` then gives a VM whose SUT is ready.
    pub fn snapshot(config: &VmConfig, start: &Start, state: &Path) -> io::Result<()> {
        let mut vm = Vm::boot(config, Vec::new())?;
        if !config.disks.is_empty() {
            let disks = (0..config.disks.len())
                .map(|i| format!("/dev/vd{}", (b'a' + i as u8) as char))
                .collect();
            expect_done(vm.agent().request(&Request::PrepareRoot { disks })?)?;
        }
        match vm.agent().request(&Request::Spawn {
            argv: start.argv.clone(),
            cwd: start.cwd.clone(),
            env: start.env.clone(),
            ports: vec![start.port],
            ready_timeout_ms: start.ready_timeout.as_millis() as u64,
        })? {
            Reply::Ready => {}
            Reply::Error { message } => {
                return Err(io::Error::other(format!("{:?}: {message}", start.argv)));
            }
            other => return Err(io::Error::other(format!("{:?}: {other:?}", start.argv))),
        }
        expect_done(vm.agent().request(&Request::Forward { port: start.port })?)?;
        // Close the agent connection first, so that no host connection is open in the saved state: a
        // restored guest would otherwise start with a vsock connection whose host side no longer exists.
        vm.agent = None;
        std::thread::sleep(Duration::from_millis(50));
        vm.pause()?;
        vm.save(state)
    }

    /// Starts a VM from a saved state, resumes it, and waits until its agent answers.
    pub fn restore(config: &VmConfig, state: &Path, mocks: Vec<Mock>) -> io::Result<Vm> {
        let mut vm = Vm::launch(config, mocks)?;
        vm.control(&format!("restore {}", state.display()))?;
        vm.control("resume")?;
        vm.wait_for_agent(Duration::from_secs(10))?;
        Ok(vm)
    }

    fn launch(config: &VmConfig, mocks: Vec<Mock>) -> io::Result<Vm> {
        // Unix socket paths are limited to 104 bytes on macOS, so keep the directory short.
        let dir = PathBuf::from(format!(
            "/tmp/pbt-vm-{}-{}",
            std::process::id(),
            NEXT_VM.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        let network = Network::start(&dir.join("net"), mocks)?;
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
