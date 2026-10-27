//! The guest agent (ADR 0007). It runs as `/init` (PID 1) in every SUT VM: it prepares the file systems,
//! then serves the framework's requests on a vsock port. The network is configured by the kernel from the
//! `ip=` boot parameter.

use std::ffi::CString;
use std::fs;
use std::io::{self, BufRead, BufReader, Write};
use std::net::TcpStream;
use std::os::fd::{FromRawFd, OwnedFd};
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU16, Ordering};
use std::thread;

use pbt_agent_proto::{CONTROL_PORT, Change, FORWARD_PORT, FileEffect, Reply, Request, WORK_DIR};

/// The read-only contents of the work directory, from the initrd.
const WORK_LOWER: &str = "/work-base";
/// Where the work directory's changes are kept.
const WORK_UPPER: &str = "/run/upper";

static FORWARD_TO: AtomicU16 = AtomicU16::new(0);
static SUTS: Mutex<Vec<Child>> = Mutex::new(Vec::new());

fn main() {
    if let Err(e) = setup() {
        println!("agent: setup failed: {e}");
    }
    thread::spawn(|| serve(FORWARD_PORT, forward));
    println!("agent: ready on vsock port {CONTROL_PORT}");
    serve(CONTROL_PORT, control);
}

fn setup() -> io::Result<()> {
    mount("proc", "/proc", "proc", "")?;
    mount("sysfs", "/sys", "sysfs", "")?;
    mount("devtmpfs", "/dev", "devtmpfs", "")?;
    mount("tmpfs", "/run", "tmpfs", "")?;
    mount("tmpfs", "/tmp", "tmpfs", "")?;
    fs::create_dir_all(WORK_UPPER)?;
    fs::create_dir_all("/run/overlay-work")?;
    fs::create_dir_all(WORK_DIR)?;
    mount(
        "overlay",
        WORK_DIR,
        "overlay",
        &format!("lowerdir={WORK_LOWER},upperdir={WORK_UPPER},workdir=/run/overlay-work"),
    )
}

fn mount(source: &str, target: &str, fstype: &str, data: &str) -> io::Result<()> {
    fs::create_dir_all(target)?;
    let c = |s: &str| CString::new(s).expect("no NUL in mount arguments");
    let (source, target, fstype, data) = (c(source), c(target), c(fstype), c(data));
    // SAFETY: all pointers are valid NUL-terminated strings that outlive the call.
    let rc = unsafe {
        libc::mount(
            source.as_ptr(),
            target.as_ptr(),
            fstype.as_ptr(),
            0,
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
        Request::Run { argv } => {
            let output = command(&argv)?.stderr(Stdio::inherit()).output()?;
            Reply::Ran {
                status: output.status.code().unwrap_or(-1),
                stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            }
        }
        Request::Spawn { argv } => {
            let mut child = command(&argv)?.stdout(Stdio::piped()).spawn()?;
            let mut lines = BufReader::new(child.stdout.take().expect("piped stdout")).lines();
            let first = lines.next().transpose()?.unwrap_or_default();
            thread::spawn(move || for _ in lines {});
            SUTS.lock().expect("SUT list").push(child);
            let port = first
                .strip_prefix("listening on ")
                .and_then(|p| p.trim().parse().ok())
                .ok_or_else(|| io::Error::other(format!("unexpected first line {first:?}")))?;
            Reply::Spawned { port }
        }
        Request::FileEffects => {
            let mut effects = Vec::new();
            collect_effects(Path::new(WORK_UPPER), "", &mut effects)?;
            effects.sort();
            Reply::FileEffects { effects }
        }
        Request::Forward { port } => {
            FORWARD_TO.store(port, Ordering::SeqCst);
            Reply::Done
        }
    })
}

fn command(argv: &[String]) -> io::Result<Command> {
    let (program, args) = argv
        .split_first()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "empty argv"))?;
    let mut cmd = Command::new(program);
    cmd.args(args).current_dir(WORK_DIR).stdin(Stdio::null());
    Ok(cmd)
}

/// Walks the overlay's upper directory. A whiteout (a 0/0 character device) marks a deleted file; any other
/// file is created or modified, depending on whether the lower directory has it.
fn collect_effects(dir: &Path, prefix: &str, out: &mut Vec<FileEffect>) -> io::Result<()> {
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
            collect_effects(&entry.path(), &path, out)?;
            continue;
        } else if Path::new(WORK_LOWER).join(&path).exists() {
            Change::Modified
        } else {
            Change::Created
        };
        out.push(FileEffect { path, change });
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
    let _ = up.join();
}
