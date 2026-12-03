//! The guest agent (ADR 0007). It runs as `/init` (PID 1) in every SUT VM: it prepares the file systems,
//! then serves the framework's requests on a vsock port. The network is configured by the kernel from the
//! `ip=` boot parameter.

use std::ffi::CString;
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use pbt_agent_proto::{
    CONTROL_PORT, Change, FileEffect, MAX_CONTENTS, RUNTIME_API, Reply, Request,
    TRUSTED_CERTIFICATE, Version, WORK_DIR, forward_port,
};
use pbt_lambda_runtime::Api;

/// The read-only contents of the work directory, from the initrd.
const WORK_LOWER: &str = "/work-base";
/// Where the work directory's changes are kept.
const WORK_UPPER: &str = "/run/upper";
/// The SUT's root filesystem, once prepared from image layers (ADR 0010).
const ROOT: &str = "/sut-root";
/// Where the root's changes are kept, without a disk for them.
const ROOT_UPPER: &str = "/run/root-upper";
/// Where the disk that keeps the root's changes is mounted, when there is one (ADR 0030).
const ROOT_DISK: &str = "/run/root-disk";
/// The cgroup v2 hierarchy, and the SUT's cgroup in it (ADR 0030).
const CGROUPS: &str = "/sys/fs/cgroup";
const SUT_CGROUP: &str = "/sys/fs/cgroup/sut";
/// Where image layer `n` is mounted, read-only.
const LAYERS: &str = "/layers";
/// The system bundles of trusted certificate authorities: Debian's, Ubuntu's and Alpine's; Fedora's, RHEL's
/// and Amazon Linux's; and where OpenSSL and LibreSSL look on others (ADR 0049).
const BUNDLES: [&str; 3] = [
    "/etc/ssl/certs/ca-certificates.crt",
    "/etc/pki/tls/certs/ca-bundle.crt",
    "/etc/ssl/cert.pem",
];
/// The framework's name server: the gateway of the VM network (`pbt-net`).
const NAME_SERVER: &str = "10.0.2.2";

/// The TCP ports connections are forwarded to (ADR 0041).
static FORWARDED: Mutex<Vec<u16>> = Mutex::new(Vec::new());
static SUTS: Mutex<Vec<Child>> = Mutex::new(Vec::new());
/// The Lambda function the VM runs, once `StartFunction` has been sent (ADR 0044).
static FUNCTION: Mutex<Option<Function>> = Mutex::new(None);
/// The prepared root: the number of image layers and the directory that keeps its changes, or `None`
/// before `PrepareRoot`.
static ROOT_LAYERS: Mutex<Option<(usize, String)>> = Mutex::new(None);

fn main() {
    if let Err(e) = setup() {
        println!("agent: setup failed: {e}");
    }
    if let Err(e) = cgroups() {
        println!("agent: cgroups unavailable: {e}");
    }
    println!("agent: ready on vsock port {CONTROL_PORT}");
    serve(CONTROL_PORT, control);
}

fn setup() -> io::Result<()> {
    mount("proc", "/proc", "proc", 0, "")?;
    mount("sysfs", "/sys", "sysfs", 0, "")?;
    mount("devtmpfs", "/dev", "devtmpfs", 0, "")?;
    mount("tmpfs", "/run", "tmpfs", 0, "")?;
    mount("tmpfs", "/tmp", "tmpfs", 0, "")?;
    fs::create_dir_all(WORK_UPPER)?;
    fs::create_dir_all("/run/overlay-work")?;
    fs::create_dir_all(WORK_DIR)?;
    mount(
        "overlay",
        WORK_DIR,
        "overlay",
        0,
        &format!("lowerdir={WORK_LOWER},upperdir={WORK_UPPER},workdir=/run/overlay-work"),
    )
}

/// Mounts the cgroup v2 hierarchy and lets the cgroups below the root limit memory (ADR 0030).
fn cgroups() -> io::Result<()> {
    mount("cgroup2", CGROUPS, "cgroup2", 0, "")?;
    fs::write(format!("{CGROUPS}/cgroup.subtree_control"), "+memory")
}

/// The SUT's cgroup, created if need be, with `memory.max` set to `limit` (or no limit). When the kernel
/// kills for the limit, it kills every process in the group.
fn sut_cgroup(limit: Option<u64>) -> io::Result<()> {
    fs::create_dir_all(SUT_CGROUP)?;
    let max = limit.map_or("max".to_string(), |b| b.to_string());
    fs::write(format!("{SUT_CGROUP}/memory.max"), max)?;
    fs::write(format!("{SUT_CGROUP}/memory.oom.group"), "1")?;
    // There is no swap, but a kernel that has some must not use it to stretch the limit.
    let _ = fs::write(format!("{SUT_CGROUP}/memory.swap.max"), "0");
    Ok(())
}

/// Shows the SUT's cgroup at `/sys/fs/cgroup` in the root, read-only, as a container sees its own, so that
/// a runtime that sizes itself from its limit finds it there (ADR 0030).
fn show_cgroup() -> io::Result<()> {
    let target = format!("{ROOT}{CGROUPS}");
    fs::create_dir_all(&target)?;
    mount(SUT_CGROUP, &target, "", libc::MS_BIND, "")?;
    mount(
        "",
        &target,
        "",
        libc::MS_BIND | libc::MS_REMOUNT | libc::MS_RDONLY,
        "",
    )
}

/// The CPU time of the SUT's cgroup and of the whole guest, for measuring request times. A cgroup's
/// `cpu.stat` has its usage whether or not the CPU controller is enabled.
fn cpu_usage() -> io::Result<Reply> {
    let stat = fs::read_to_string(format!("{SUT_CGROUP}/cpu.stat"))?;
    let field = |name: &str| {
        stat.lines()
            .find_map(|l| l.strip_prefix(name)?.strip_prefix(' ')?.trim().parse().ok())
            .unwrap_or(0)
    };
    // `some avg10=0.00 avg60=0.00 avg300=0.00 total=<us>`
    let waited_us = fs::read_to_string(format!("{SUT_CGROUP}/cpu.pressure"))
        .ok()
        .and_then(|p| {
            p.lines()
                .find(|l| l.starts_with("some "))?
                .split_whitespace()
                .find_map(|f| f.strip_prefix("total=")?.parse().ok())
        });
    // `cpu  user nice system idle iowait irq softirq steal …`, in ticks of 10 ms.
    let proc_stat = fs::read_to_string("/proc/stat")?;
    let ticks: Vec<u64> = proc_stat
        .lines()
        .find(|l| l.starts_with("cpu "))
        .map(|l| {
            l.split_whitespace()
                .skip(1)
                .filter_map(|t| t.parse().ok())
                .collect()
        })
        .unwrap_or_default();
    let tick = |i: usize| ticks.get(i).copied().unwrap_or(0) * 10_000;
    Ok(Reply::CpuUsage {
        usage_us: field("usage_usec"),
        user_us: field("user_usec"),
        system_us: field("system_usec"),
        waited_us,
        busy_us: tick(0) + tick(1) + tick(2) + tick(5) + tick(6),
        idle_us: tick(3) + tick(4),
        steal_us: tick(7),
        instructions: instructions(),
    })
}

/// The counters of the instructions the SUT's cgroup executes in user mode, one for each CPU, opened the
/// first time they are read.
static INSTRUCTIONS: Mutex<Option<Result<Vec<fs::File>, String>>> = Mutex::new(None);

/// The instructions the SUT's cgroup has executed in user mode since they were first read.
fn instructions() -> Result<u64, String> {
    let mut counters = INSTRUCTIONS.lock().unwrap_or_else(|e| e.into_inner());
    let counters = counters.get_or_insert_with(open_instruction_counters);
    let counters = counters.as_ref().map_err(String::clone)?;
    let mut total = 0;
    for mut c in counters {
        let mut count = [0u8; 8];
        c.read_exact(&mut count)
            .map_err(|e| format!("read a counter: {e}"))?;
        total += u64::from_ne_bytes(count);
    }
    Ok(total)
}

/// `struct perf_event_attr` as of its first version (`PERF_ATTR_SIZE_VER0`).
#[repr(C)]
struct PerfEventAttr {
    kind: u32,
    size: u32,
    config: u64,
    sample_period: u64,
    sample_type: u64,
    read_format: u64,
    flags: u64,
    wakeup_events: u32,
    bp_type: u32,
    config1: u64,
}

/// The kernel's log lines about performance events, which say why it registered no PMU.
fn kernel_says_about_pmu() -> String {
    let Ok(file) = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open("/dev/kmsg")
    else {
        return "(no /dev/kmsg)".into();
    };
    let mut lines = Vec::new();
    let mut reader = BufReader::new(file);
    let mut line = String::new();
    // Each read returns one record; a nonblocking read fails once the log is exhausted.
    while reader.read_line(&mut line).is_ok_and(|n| n > 0) {
        let text = line
            .split_once(';')
            .map_or(line.as_str(), |(_, t)| t)
            .trim();
        if ["perf", "pmu", "Performance Events", "PMU"]
            .iter()
            .any(|w| text.contains(w))
        {
            lines.push(text.to_string());
        }
        line.clear();
    }
    if lines.is_empty() {
        "nothing about performance events".into()
    } else {
        lines.join(" | ")
    }
}

fn open_instruction_counters() -> Result<Vec<fs::File>, String> {
    const PERF_TYPE_HARDWARE: u32 = 0;
    const PERF_COUNT_HW_INSTRUCTIONS: u64 = 1;
    const EXCLUDE_KERNEL: u64 = 1 << 5;
    const EXCLUDE_HV: u64 = 1 << 6;
    const PERF_FLAG_PID_CGROUP: libc::c_ulong = 1 << 2;
    let cgroup = fs::File::open(SUT_CGROUP).map_err(|e| format!("open {SUT_CGROUP}: {e}"))?;
    let attr = PerfEventAttr {
        kind: PERF_TYPE_HARDWARE,
        size: std::mem::size_of::<PerfEventAttr>() as u32,
        config: PERF_COUNT_HW_INSTRUCTIONS,
        sample_period: 0,
        sample_type: 0,
        read_format: 0,
        flags: EXCLUDE_KERNEL | EXCLUDE_HV,
        wakeup_events: 0,
        bp_type: 0,
        config1: 0,
    };
    // SAFETY: sysconf takes no pointers.
    let cpus = unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) }.max(1);
    (0..cpus)
        .map(|cpu| {
            // SAFETY: `attr` outlives the call, and the kernel reads no more than its `size`.
            let fd = unsafe {
                libc::syscall(
                    libc::SYS_perf_event_open,
                    &attr as *const PerfEventAttr,
                    cgroup.as_raw_fd(),
                    cpu as libc::c_int,
                    -1 as libc::c_int,
                    PERF_FLAG_PID_CGROUP,
                )
            };
            if fd < 0 {
                let error = io::Error::last_os_error();
                let sources: Vec<String> = fs::read_dir("/sys/bus/event_source/devices")
                    .map(|d| {
                        d.flatten()
                            .map(|e| e.file_name().to_string_lossy().into_owned())
                            .collect()
                    })
                    .unwrap_or_default();
                return Err(format!(
                    "perf_event_open on CPU {cpu}: {error}; the guest's event sources: {}; the kernel \
                     says: {}",
                    sources.join(", "),
                    kernel_says_about_pmu()
                ));
            }
            // SAFETY: the kernel just gave us this descriptor, and nothing else owns it.
            Ok(unsafe { fs::File::from_raw_fd(fd as libc::c_int) })
        })
        .collect()
}

/// How many times the kernel has killed the SUT's cgroup for its memory limit.
fn oom_kills() -> u64 {
    fs::read_to_string(format!("{SUT_CGROUP}/memory.events"))
        .ok()
        .and_then(|events| {
            events.lines().find_map(|l| {
                l.strip_prefix("oom_kill ")
                    .and_then(|n| n.trim().parse().ok())
            })
        })
        .unwrap_or(0)
}

/// An amount of memory as a specification writes it.
fn size(bytes: u64) -> String {
    for (unit, n) in [("GiB", 1 << 30), ("MiB", 1 << 20), ("KiB", 1 << 10)] {
        if bytes.is_multiple_of(n) {
            return format!("{}{unit}", bytes / n);
        }
    }
    format!("{bytes}B")
}

fn mount(
    source: &str,
    target: &str,
    fstype: &str,
    flags: libc::c_ulong,
    data: &str,
) -> io::Result<()> {
    fs::create_dir_all(target)?;
    let c = |s: &str| CString::new(s).expect("no NUL in mount arguments");
    let (source, target, fstype, data) = (c(source), c(target), c(fstype), c(data));
    // SAFETY: all pointers are valid NUL-terminated strings that outlive the call.
    let rc = unsafe {
        libc::mount(
            source.as_ptr(),
            target.as_ptr(),
            fstype.as_ptr(),
            flags,
            data.as_ptr().cast(),
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Accepts vsock connections on `port` forever, handling each on its own thread.
fn serve(port: u32, handle: impl Fn(OwnedFd) + Copy + Send + 'static) {
    let listener = match vsock_listen(port) {
        Ok(fd) => fd,
        Err(e) => {
            println!("agent: cannot listen on vsock port {port}: {e}");
            return;
        }
    };
    accept(listener, handle);
}

/// Accepts connections on a listening vsock socket forever, handling each on its own thread.
fn accept(listener: i32, handle: impl Fn(OwnedFd) + Copy + Send + 'static) {
    loop {
        // SAFETY: accept on a listening socket we own; null address pointers are allowed.
        let fd = unsafe { libc::accept(listener, std::ptr::null_mut(), std::ptr::null_mut()) };
        if fd < 0 {
            continue;
        }
        // SAFETY: accept returned a new descriptor that nothing else owns.
        let conn = unsafe { OwnedFd::from_raw_fd(fd) };
        thread::spawn(move || handle(conn));
    }
}

fn vsock_listen(port: u32) -> io::Result<i32> {
    // SAFETY: plain socket calls with a correctly sized sockaddr_vm.
    unsafe {
        let fd = libc::socket(libc::AF_VSOCK, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0);
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let mut addr: libc::sockaddr_vm = std::mem::zeroed();
        addr.svm_family = libc::AF_VSOCK as libc::sa_family_t;
        addr.svm_cid = libc::VMADDR_CID_ANY;
        addr.svm_port = port;
        let len = std::mem::size_of::<libc::sockaddr_vm>() as libc::socklen_t;
        if libc::bind(fd, (&raw const addr).cast(), len) != 0 || libc::listen(fd, 16) != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(fd)
    }
}

fn control(conn: OwnedFd) {
    let stream = fs::File::from(conn);
    let mut writer = stream.try_clone().expect("clone vsock stream");
    for line in BufReader::new(stream).lines() {
        let Ok(line) = line else { break };
        let reply = match serde_json::from_str::<Request>(&line) {
            Ok(request) => handle(request).unwrap_or_else(|e| Reply::Error {
                message: e.to_string(),
            }),
            Err(e) => Reply::Error {
                message: format!("bad request: {e}"),
            },
        };
        let mut out = serde_json::to_string(&reply).expect("serialize reply");
        out.push('\n');
        if writer.write_all(out.as_bytes()).is_err() {
            break;
        }
    }
}

fn handle(request: Request) -> io::Result<Reply> {
    Ok(match request {
        Request::Ping => Reply::Pong,
        Request::SetClock { unix_ns } => {
            let ts = libc::timespec {
                tv_sec: unix_ns.div_euclid(1_000_000_000),
                tv_nsec: unix_ns.rem_euclid(1_000_000_000),
            };
            // SAFETY: ts is a valid timespec.
            if unsafe { libc::clock_settime(libc::CLOCK_REALTIME, &ts) } != 0 {
                return Err(io::Error::last_os_error());
            }
            Reply::Done
        }
        Request::PrepareRoot { disks, upper } => {
            prepare_root(&disks, upper.as_deref())?;
            Reply::Done
        }
        Request::Run { argv, cwd, env } => {
            let output = command(&argv, cwd, &env, false)?
                .stderr(Stdio::inherit())
                .output()?;
            Reply::Ran {
                status: output.status.code().unwrap_or(-1),
                stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            }
        }
        Request::Spawn {
            argv,
            cwd,
            env,
            ports,
            ready_timeout_ms,
            memory_limit,
        } => {
            sut_cgroup(memory_limit)?;
            if ROOT_LAYERS.lock().expect("root layers").is_some() {
                show_cgroup()?;
            }
            let mut child = command(&argv, cwd, &env, true)?
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()?;
            let output = Arc::new(Mutex::new(Vec::new()));
            for stream in [
                Box::new(child.stdout.take().expect("piped stdout")) as Box<dyn Read + Send>,
                Box::new(child.stderr.take().expect("piped stderr")),
            ] {
                let output = Arc::clone(&output);
                thread::spawn(move || keep_tail(stream, &output));
            }
            let ready =
                wait_until_ready(&mut child, &ports, Duration::from_millis(ready_timeout_ms));
            SUTS.lock().expect("SUT list").push(child);
            if let (Err(_), Some(limit)) = (&ready, memory_limit)
                && oom_kills() > 0
            {
                return Err(io::Error::other(format!(
                    "it was killed while it started, for needing more than its `memory_limit` of {}",
                    size(limit)
                )));
            }
            if let Err(why) = ready {
                let output = String::from_utf8_lossy(&output.lock().expect("output")).into_owned();
                return Err(io::Error::other(format!("{why}. Its output:\n{output}")));
            }
            Reply::Ready
        }
        Request::FileEffects => {
            let (upper, lowers) = match &*ROOT_LAYERS.lock().expect("root layers") {
                Some((n, upper)) => (
                    upper.clone(),
                    (0..*n).map(|i| format!("{LAYERS}/{i}")).collect(),
                ),
                None => (WORK_UPPER.to_string(), vec![WORK_LOWER.to_string()]),
            };
            let mut effects = Vec::new();
            collect_effects(Path::new(&upper), "", &lowers, &mut effects)?;
            effects.sort();
            Reply::FileEffects { effects }
        }
        Request::ReadFiles { paths } => {
            let root = if ROOT_LAYERS.lock().expect("root layers").is_some() {
                ROOT
            } else {
                WORK_DIR
            };
            let contents = paths
                .iter()
                .map(|p| {
                    let path = Path::new(root).join(p);
                    let meta = fs::symlink_metadata(&path).ok()?;
                    if !meta.is_file() || meta.len() > MAX_CONTENTS {
                        return None;
                    }
                    fs::read(path).ok()
                })
                .collect();
            Reply::Files { contents }
        }
        Request::Forward { port } => {
            let mut forwarded = FORWARDED.lock().expect("forwarded ports");
            if !forwarded.contains(&port) {
                // Listening before the reply, so that the host may connect as soon as it has it.
                let listener = vsock_listen(forward_port(port))?;
                thread::spawn(move || accept(listener, move |conn| forward(conn, port)));
                forwarded.push(port);
            }
            Reply::Done
        }
        Request::Trust { certificate } => {
            trust(&certificate)?;
            Reply::Done
        }
        Request::Sync => {
            // SAFETY: sync takes no arguments and cannot fail.
            unsafe { libc::sync() };
            Reply::Done
        }
        Request::MemoryEvents => Reply::MemoryEvents {
            oom_kills: oom_kills(),
        },
        Request::CpuUsage => cpu_usage()?,
        Request::StartFunction {
            argv,
            cwd,
            env,
            ready_timeout_ms,
            memory_limit,
            arn,
        } => {
            let mut function = FUNCTION.lock().expect("function");
            if function.is_some() {
                return Err(io::Error::other("the function is already started"));
            }
            sut_cgroup(memory_limit)?;
            if ROOT_LAYERS.lock().expect("root layers").is_some() {
                show_cgroup()?;
            }
            let listener = std::net::TcpListener::bind(RUNTIME_API)?;
            let mut started = Function {
                api: Api::serve(listener, arn),
                argv,
                cwd,
                env,
                ready_timeout: Duration::from_millis(ready_timeout_ms),
                program: None,
            };
            started.start()?;
            *function = Some(started);
            Reply::Ready
        }
        Request::Invoke {
            id,
            payload,
            timeout_ms,
        } => invoke(&id, &payload, timeout_ms)?,
        Request::NewEnvironment => {
            let mut function = FUNCTION.lock().expect("function");
            let function = function
                .as_mut()
                .ok_or_else(|| io::Error::other("no function is started"))?;
            function.stop();
            function.api.reset();
            empty_tmp()?;
            function.start()?;
            Reply::Done
        }
    })
}

/// A Lambda function's execution environment (ADR 0044): the Runtime API it is served on a listener that
/// outlives environments, and its program.
struct Function {
    api: Arc<Api>,
    argv: Vec<String>,
    cwd: Option<String>,
    env: Vec<String>,
    ready_timeout: Duration,
    program: Option<Program>,
}

/// A running program, shared with the invocation in progress, and the tail of its output.
struct Program {
    child: Arc<Mutex<Child>>,
    output: Arc<Mutex<Vec<u8>>>,
}

impl Function {
    /// Starts the program and waits until it first asks for an invocation.
    fn start(&mut self) -> io::Result<()> {
        let mut child = command(&self.argv, self.cwd.clone(), &self.env, true)?
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let output = Arc::new(Mutex::new(Vec::new()));
        for stream in [
            Box::new(child.stdout.take().expect("piped stdout")) as Box<dyn Read + Send>,
            Box::new(child.stderr.take().expect("piped stderr")),
        ] {
            let output = Arc::clone(&output);
            thread::spawn(move || keep_tail(stream, &output));
        }
        self.program = Some(Program {
            child: Arc::new(Mutex::new(child)),
            output,
        });
        let deadline = Instant::now() + self.ready_timeout;
        loop {
            let state = self.api.wait(Duration::from_millis(10));
            if let Some(body) = state.init_error {
                return Err(self.failure(&format!(
                    "the function reported an initialisation error, {}",
                    String::from_utf8_lossy(&body)
                )));
            }
            if state.ready {
                return Ok(());
            }
            if let Some(status) = self.exited() {
                return Err(self.failure(&format!(
                    "the function exited ({status}) before it asked for an invocation"
                )));
            }
            if Instant::now() > deadline {
                return Err(self.failure(&format!(
                    "the function did not ask for an invocation within {:?}",
                    self.ready_timeout
                )));
            }
        }
    }

    fn exited(&self) -> Option<std::process::ExitStatus> {
        let program = self.program.as_ref()?;
        program.child.lock().expect("program").try_wait().ok()?
    }

    fn stop(&mut self) {
        if let Some(program) = self.program.take() {
            let mut child = program.child.lock().expect("program");
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    /// An error that says `why`, with the program's output, once it is stopped.
    fn failure(&mut self, why: &str) -> io::Error {
        let output = self.program.as_ref().map(|p| Arc::clone(&p.output));
        self.stop();
        // Give the output threads a moment to collect the last of it.
        thread::sleep(Duration::from_millis(50));
        let output = output
            .map(|o| String::from_utf8_lossy(&o.lock().expect("output")).into_owned())
            .unwrap_or_default();
        io::Error::other(format!("{why}. Its output:\n{output}"))
    }
}

/// Hands an invocation to the function's program and waits for what it posts. Gives up when the program
/// exits, or when a new environment replaces it, which the framework starts once it has given up at the
/// function's timeout.
fn invoke(id: &str, payload: &[u8], timeout_ms: u64) -> io::Result<Reply> {
    let (api, child, output) = {
        let function = FUNCTION.lock().expect("function");
        let function = function
            .as_ref()
            .ok_or_else(|| io::Error::other("no function is started"))?;
        let program = function
            .program
            .as_ref()
            .ok_or_else(|| io::Error::other("the function's program is not running"))?;
        (
            Arc::clone(&function.api),
            Arc::clone(&program.child),
            Arc::clone(&program.output),
        )
    };
    let generation = api.generation();
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64);
    api.submit(id, payload, now_ms + timeout_ms as i64);
    loop {
        if let Some(posted) = api.take_result(id, Duration::from_millis(5)) {
            return Ok(match posted {
                Ok(body) => Reply::Invoked { body, error: false },
                Err(body) => Reply::Invoked { body, error: true },
            });
        }
        if api.generation() != generation {
            return Err(io::Error::other("the environment was replaced"));
        }
        let exited = child.lock().expect("program").try_wait()?;
        if let Some(status) = exited {
            thread::sleep(Duration::from_millis(50));
            let output = String::from_utf8_lossy(&output.lock().expect("output")).into_owned();
            return Err(io::Error::other(format!(
                "the function exited ({status}) during an invocation. Its output:\n{output}"
            )));
        }
    }
}

/// Empties the function's `/tmp`, which a new execution environment starts without (ADR 0044).
fn empty_tmp() -> io::Result<()> {
    let tmp = if ROOT_LAYERS.lock().expect("root layers").is_some() {
        format!("{ROOT}/tmp")
    } else {
        "/tmp".to_string()
    };
    for entry in fs::read_dir(&tmp)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            fs::remove_dir_all(entry.path())?;
        } else {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

/// How much of a SUT's output is kept for error messages.
const OUTPUT_TAIL: usize = 64 * 1024;

/// Reads `stream` to its end, keeping the last `OUTPUT_TAIL` bytes in `tail`.
fn keep_tail(mut stream: Box<dyn Read + Send>, tail: &Mutex<Vec<u8>>) {
    let mut buf = [0; 4096];
    while let Ok(n @ 1..) = stream.read(&mut buf) {
        let mut tail = tail.lock().expect("output");
        tail.extend_from_slice(&buf[..n]);
        let excess = tail.len().saturating_sub(OUTPUT_TAIL);
        tail.drain(..excess);
    }
}

/// Waits until every port accepts a connection, the SUT exits, or `timeout` passes.
fn wait_until_ready(child: &mut Child, ports: &[u16], timeout: Duration) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    let mut waiting: Vec<u16> = ports.to_vec();
    loop {
        // A connection to itself (the kernel chose the target port as the source) does not count.
        waiting.retain(|&p| {
            !TcpStream::connect(("127.0.0.1", p))
                .is_ok_and(|s| s.local_addr().ok() != s.peer_addr().ok())
        });
        if waiting.is_empty() {
            return Ok(());
        }
        let list = waiting
            .iter()
            .map(u16::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        if let Ok(Some(status)) = child.try_wait() {
            return Err(format!(
                "the service exited ({status}) before port {list} accepted connections"
            ));
        }
        if Instant::now() > deadline {
            return Err(format!(
                "port {list} did not accept connections within {:?}",
                timeout
            ));
        }
        thread::sleep(Duration::from_millis(10));
    }
}

/// Mounts each disk as a read-only EROFS layer, stacks them at `ROOT` with an upper layer on the ext4 disk
/// `upper`, or on a tmpfs without one, and gives the root its own `/proc`, `/sys` and `/dev`.
fn prepare_root(disks: &[String], upper: Option<&str>) -> io::Result<()> {
    let mut layers = ROOT_LAYERS.lock().expect("root layers");
    if layers.is_some() {
        return Err(io::Error::other("the root is already prepared"));
    }
    for (i, disk) in disks.iter().enumerate() {
        mount(disk, &format!("{LAYERS}/{i}"), "erofs", libc::MS_RDONLY, "")?;
    }
    // overlayfs lists lower layers top first.
    let lower: Vec<String> = (0..disks.len())
        .rev()
        .map(|i| format!("{LAYERS}/{i}"))
        .collect();
    let (upper_dir, work_dir) = match upper {
        Some(disk) => {
            mount(disk, ROOT_DISK, "ext4", 0, "")?;
            (format!("{ROOT_DISK}/upper"), format!("{ROOT_DISK}/work"))
        }
        None => (ROOT_UPPER.to_string(), "/run/root-work".to_string()),
    };
    fs::create_dir_all(&upper_dir)?;
    fs::create_dir_all(&work_dir)?;
    mount(
        "overlay",
        ROOT,
        "overlay",
        0,
        &format!(
            "lowerdir={},upperdir={upper_dir},workdir={work_dir}",
            lower.join(":")
        ),
    )?;
    mount("proc", &format!("{ROOT}/proc"), "proc", 0, "")?;
    mount("sysfs", &format!("{ROOT}/sys"), "sysfs", 0, "")?;
    mount(
        "/dev",
        &format!("{ROOT}/dev"),
        "",
        libc::MS_BIND | libc::MS_REC,
        "",
    )?;
    // `/tmp` stays part of the overlay, so that what the SUT writes there is an effect like any other
    // (ADR 0021), and is held as the SUT's other files are.
    fs::create_dir_all(format!("{ROOT}/tmp"))?;
    fs::set_permissions(format!("{ROOT}/tmp"), fs::Permissions::from_mode(0o1777))?;
    // The framework answers every name the SUT looks up, at the gateway (ADR 0021).
    let resolv = format!("{ROOT}/etc/resolv.conf");
    fs::create_dir_all(format!("{ROOT}/etc"))?;
    let _ = fs::remove_file(&resolv);
    fs::write(&resolv, format!("nameserver {NAME_SERVER}\n"))?;
    *layers = Some((disks.len(), upper_dir));
    Ok(())
}

/// Appends `certificate` to each system bundle the root has, once for each file however many of the paths
/// lead to it, and writes it to `TRUSTED_CERTIFICATE` (ADR 0049).
fn trust(certificate: &str) -> io::Result<()> {
    if ROOT_LAYERS.lock().expect("root layers").is_none() {
        return Err(io::Error::other("the root is not prepared"));
    }
    let mut done: Vec<PathBuf> = Vec::new();
    for bundle in BUNDLES {
        let Some(file) = in_root(bundle)? else {
            continue;
        };
        if done.contains(&file) || !fs::metadata(&file).is_ok_and(|m| m.is_file()) {
            continue;
        }
        let mut contents = fs::read(&file)?;
        if !contents.is_empty() && !contents.ends_with(b"\n") {
            contents.push(b'\n');
        }
        contents.extend_from_slice(certificate.as_bytes());
        fs::write(&file, contents)?;
        done.push(file);
    }
    let own = Path::new(ROOT).join(TRUSTED_CERTIFICATE.trim_start_matches('/'));
    fs::create_dir_all(own.parent().expect("a directory"))?;
    fs::write(own, certificate)
}

/// Where the absolute path `path` of the root leads, following symbolic links as a program in the root
/// would, so that an absolute link leads within the root rather than out of it. `None` if it leads nowhere.
fn in_root(path: &str) -> io::Result<Option<PathBuf>> {
    let mut rest: Vec<String> = components(path);
    rest.reverse();
    let mut resolved: Vec<String> = Vec::new();
    let mut links = 0;
    while let Some(part) = rest.pop() {
        if part == ".." {
            resolved.pop();
            continue;
        }
        let here: PathBuf = Path::new(ROOT).join(resolved.join("/")).join(&part);
        match fs::symlink_metadata(&here) {
            Ok(m) if m.file_type().is_symlink() => {
                links += 1;
                if links > 40 {
                    return Ok(None);
                }
                let target = fs::read_link(&here)?;
                let target = target.to_string_lossy();
                if target.starts_with('/') {
                    resolved.clear();
                }
                let mut parts = components(&target);
                parts.reverse();
                rest.extend(parts);
            }
            Ok(_) => resolved.push(part),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        }
    }
    Ok(Some(Path::new(ROOT).join(resolved.join("/"))))
}

/// A path's names, without the root and `.`.
fn components(path: &str) -> Vec<String> {
    Path::new(path)
        .components()
        .filter_map(|c| match c {
            Component::Normal(n) => Some(n.to_string_lossy().into_owned()),
            Component::ParentDir => Some("..".to_string()),
            _ => None,
        })
        .collect()
}

/// A program to run. With `in_sut_cgroup`, it joins the SUT's cgroup before it starts, so that nothing it
/// does escapes the cgroup's limit.
fn command(
    argv: &[String],
    cwd: Option<String>,
    env: &[String],
    in_sut_cgroup: bool,
) -> io::Result<Command> {
    let (program, args) = argv
        .split_first()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "empty argv"))?;
    let mut cmd = Command::new(program);
    cmd.args(args).stdin(Stdio::null());
    if in_sut_cgroup {
        let procs = CString::new(format!("{SUT_CGROUP}/cgroup.procs")).expect("no NUL");
        // SAFETY: open, write and close are async-signal-safe, and the string outlives the closure.
        // Writing "0" moves the writing process. This runs before a `chroot`, outside of which the
        // cgroup file is.
        unsafe {
            cmd.pre_exec(move || {
                let fd = libc::open(procs.as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC);
                if fd < 0 {
                    return Err(io::Error::last_os_error());
                }
                let written = libc::write(fd, b"0".as_ptr().cast(), 1);
                libc::close(fd);
                if written != 1 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    if !env.is_empty() {
        cmd.env_clear();
        for entry in env {
            let (name, value) = entry.split_once('=').unwrap_or((entry, ""));
            cmd.env(name, value);
        }
    }
    if ROOT_LAYERS.lock().expect("root layers").is_some() {
        let dir = CString::new(cwd.unwrap_or_else(|| "/".into())).map_err(io::Error::other)?;
        let root = CString::new(ROOT).expect("no NUL");
        // SAFETY: chroot and chdir are async-signal-safe, and the strings outlive the closure.
        unsafe {
            cmd.pre_exec(move || {
                if libc::chroot(root.as_ptr()) != 0 || libc::chdir(dir.as_ptr()) != 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
    } else {
        cmd.current_dir(cwd.unwrap_or_else(|| WORK_DIR.into()));
    }
    Ok(cmd)
}

/// Walks an overlay's upper directory. A whiteout (a 0/0 character device) marks a deleted file; any other
/// file is created or modified, depending on whether a lower layer has it.
fn collect_effects(
    dir: &Path,
    prefix: &str,
    lowers: &[String],
    out: &mut Vec<FileEffect>,
) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        let meta = entry.metadata()?;
        let change = if meta.file_type().is_char_device() && meta.rdev() == 0 {
            Change::Deleted
        } else if meta.is_dir() {
            collect_effects(&entry.path(), &path, lowers, out)?;
            continue;
        } else if lowers.iter().any(|l| Path::new(l).join(&path).exists()) {
            Change::Modified
        } else {
            Change::Created
        };
        let version = (change != Change::Deleted).then(|| Version {
            inode: meta.ino(),
            size: meta.size(),
            mtime_ns: meta.mtime() * 1_000_000_000 + meta.mtime_nsec(),
            ctime_ns: meta.ctime() * 1_000_000_000 + meta.ctime_nsec(),
        });
        out.push(FileEffect {
            path,
            change,
            version,
        });
    }
    Ok(())
}

/// Passes bytes both ways between a vsock connection and a new connection to `port` on the loopback
/// interface.
fn forward(conn: OwnedFd, port: u16) {
    let Ok(tcp) = TcpStream::connect(("127.0.0.1", port)) else {
        return;
    };
    let vsock = fs::File::from(conn);
    let (mut vsock_r, mut tcp_w) = (
        vsock.try_clone().expect("clone"),
        tcp.try_clone().expect("clone"),
    );
    let (mut tcp_r, mut vsock_w) = (tcp, vsock);
    let up = thread::spawn(move || {
        let _ = io::copy(&mut vsock_r, &mut tcp_w);
        let _ = tcp_w.shutdown(std::net::Shutdown::Write);
    });
    let _ = io::copy(&mut tcp_r, &mut vsock_w);
    // Pass the SUT's close on at once: an HTTP client waits for it before closing its own side.
    // SAFETY: shutting down the write side of a socket we own.
    unsafe { libc::shutdown(vsock_w.as_raw_fd(), libc::SHUT_WR) };
    let _ = up.join();
}
