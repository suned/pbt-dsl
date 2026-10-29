//! The guest agent (ADR 0007). It runs as `/init` (PID 1) in every SUT VM: it prepares the file systems,
//! then serves the framework's requests on a vsock port. The network is configured by the kernel from the
//! `ip=` boot parameter.

use std::ffi::CString;
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use pbt_agent_proto::{
    CONTROL_PORT, Change, FORWARD_PORT, FileEffect, MAX_CONTENTS, Reply, Request, Version, WORK_DIR,
};

/// The read-only contents of the work directory, from the initrd.
const WORK_LOWER: &str = "/work-base";
/// Where the work directory's changes are kept.
const WORK_UPPER: &str = "/run/upper";
/// The SUT's root filesystem, once prepared from image layers (ADR 0010).
const ROOT: &str = "/sut-root";
/// Where the root's changes are kept.
const ROOT_UPPER: &str = "/run/root-upper";
/// Where image layer `n` is mounted, read-only.
const LAYERS: &str = "/layers";
/// The framework's name server: the gateway of the VM network (`pbt-net`).
const NAME_SERVER: &str = "10.0.2.2";

static FORWARD_TO: AtomicU16 = AtomicU16::new(0);
static SUTS: Mutex<Vec<Child>> = Mutex::new(Vec::new());
/// The number of image layers in the prepared root, or `None` before `PrepareRoot`.
static ROOT_LAYERS: Mutex<Option<usize>> = Mutex::new(None);

fn main() {
    if let Err(e) = setup() {
        println!("agent: setup failed: {e}");
    }
    thread::spawn(|| serve(FORWARD_PORT, forward));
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
fn serve(port: u32, handle: fn(OwnedFd)) {
    let listener = match vsock_listen(port) {
        Ok(fd) => fd,
        Err(e) => {
            println!("agent: cannot listen on vsock port {port}: {e}");
            return;
        }
    };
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
        Request::PrepareRoot { disks } => {
            prepare_root(&disks)?;
            Reply::Done
        }
        Request::Run { argv, cwd, env } => {
            let output = command(&argv, cwd, &env)?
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
        } => {
            let mut child = command(&argv, cwd, &env)?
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
            if let Err(why) = ready {
                let output = String::from_utf8_lossy(&output.lock().expect("output")).into_owned();
                return Err(io::Error::other(format!("{why}. Its output:\n{output}")));
            }
            Reply::Ready
        }
        Request::FileEffects => {
            let (upper, lowers) = match *ROOT_LAYERS.lock().expect("root layers") {
                Some(n) => (
                    ROOT_UPPER,
                    (0..n).map(|i| format!("{LAYERS}/{i}")).collect(),
                ),
                None => (WORK_UPPER, vec![WORK_LOWER.to_string()]),
            };
            let mut effects = Vec::new();
            collect_effects(Path::new(upper), "", &lowers, &mut effects)?;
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
            FORWARD_TO.store(port, Ordering::SeqCst);
            Reply::Done
        }
    })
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

/// Mounts each disk as a read-only EROFS layer, stacks them with a tmpfs upper layer at `ROOT`, and gives
/// the root its own `/proc`, `/sys` and `/dev`.
fn prepare_root(disks: &[String]) -> io::Result<()> {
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
    fs::create_dir_all(ROOT_UPPER)?;
    fs::create_dir_all("/run/root-work")?;
    mount(
        "overlay",
        ROOT,
        "overlay",
        0,
        &format!(
            "lowerdir={},upperdir={ROOT_UPPER},workdir=/run/root-work",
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
    // (ADR 0021). The overlay's upper layer is in memory already.
    fs::create_dir_all(format!("{ROOT}/tmp"))?;
    fs::set_permissions(format!("{ROOT}/tmp"), fs::Permissions::from_mode(0o1777))?;
    // The framework answers every name the SUT looks up, at the gateway (ADR 0021).
    let resolv = format!("{ROOT}/etc/resolv.conf");
    fs::create_dir_all(format!("{ROOT}/etc"))?;
    let _ = fs::remove_file(&resolv);
    fs::write(&resolv, format!("nameserver {NAME_SERVER}\n"))?;
    *layers = Some(disks.len());
    Ok(())
}

fn command(argv: &[String], cwd: Option<String>, env: &[String]) -> io::Result<Command> {
    let (program, args) = argv
        .split_first()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "empty argv"))?;
    let mut cmd = Command::new(program);
    cmd.args(args).stdin(Stdio::null());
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

fn forward(conn: OwnedFd) {
    let port = FORWARD_TO.load(Ordering::SeqCst);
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
