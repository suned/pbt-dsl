//! The Firecracker driver, for Linux (ADR 0068). It runs `firecracker`, found on `PATH`, and drives it
//! through its API socket. It needs `/dev/kvm`, and unprivileged user namespaces.
//!
//! Firecracker attaches a VM's network device only to a tap device, and making one needs `CAP_NET_ADMIN`.
//! So the driver first enters a user namespace and a network namespace of its own, where it has that right.
//! It makes the tap device there, and bridges it to `--net` through a packet socket bound to it: what the
//! guest sends arrives on the packet socket, and what is sent on the packet socket reaches the guest. The
//! namespace has no addresses and no routes, so its kernel answers nothing itself. Firecracker runs in the
//! same namespaces.
//!
//! A saved state names the files the VM had open. So Firecracker runs in a directory of its own,
//! `<vsock>.fc/`, and is given relative names there: its vsock socket, and links to the disks. They are the
//! same in every VM, so a state saved by one VM restores in another. `save <path>` writes the machine state
//! to `<path>` and the guest's memory to `<path>.mem`.
//!
//! `--machine-id` is ignored: Firecracker restores a state into any VM.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::symlink;
use std::os::unix::net::{UnixDatagram, UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::args::Args;

/// The guest's MAC address: the same as on macOS.
const GUEST_MAC: &str = "02:00:00:00:00:0f";
/// The tap device, in the driver's own network namespace.
const TAP: &str = "tap0";
const GUEST_CID: u32 = 3;
/// Added to the kernel command line: the console is Firecracker's serial port, and the guest's network
/// device does not offload checksums or segmentation. With offloads, the guest would send frames with
/// checksums left to the host and segments larger than the MTU, and `pbt-net` expects neither.
const CMDLINE_EXTRA: &str = " console=ttyS0 virtio_net.csum=0 virtio_net.gso=0";

pub fn main() {
    let args = Args::parse().unwrap_or_else(|e| {
        eprintln!("pbt-vmm: {e}");
        std::process::exit(2)
    });
    let mut vm = launch(&args).unwrap_or_else(|e| {
        eprintln!("pbt-vmm: {e}");
        std::process::exit(1)
    });

    println!("save_restore supported");
    println!("ready");
    for line in io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let (command, arg) = line.split_once(' ').unwrap_or((&line, ""));
        let result = match command {
            "start" => vm.start(&args),
            "pause" => vm.api("PATCH", "/vm", json!({"state": "Paused"})),
            "resume" => vm.api("PATCH", "/vm", json!({"state": "Resumed"})),
            "save" => vm.save(Path::new(arg)),
            "restore" => vm.restore(Path::new(arg)),
            "stop" => {
                vm.kill();
                Ok(())
            }
            _ => Err("unknown command".to_string()),
        };
        let mut out = io::stdout().lock();
        let _ = match result {
            Ok(()) => writeln!(out, "ok {command}"),
            Err(e) => writeln!(out, "error {command} {}", e.replace('\n', " ")),
        };
        let _ = out.flush();
    }
    vm.kill();
    let _ = fs::remove_file(&args.vsock);
    let _ = fs::remove_dir_all(&vm.dir);
}

/// Enters the driver's namespaces, makes the network, starts Firecracker and serves `--vsock`.
fn launch(args: &Args) -> Result<Firecracker, String> {
    enter_namespaces().map_err(|e| format!("cannot enter a user and network namespace: {e}"))?;
    let packet = make_tap().map_err(|e| format!("tap device: {e}"))?;
    bridge(&args.net, packet).map_err(|e| format!("net {}: {e}", args.net.display()))?;

    let dir = PathBuf::from(format!("{}.fc", args.vsock.display()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for (name, disk) in disk_names(args) {
        let disk = fs::canonicalize(disk).map_err(|e| format!("disk {}: {e}", disk.display()))?;
        symlink(&disk, dir.join(&name)).map_err(|e| format!("disk {}: {e}", disk.display()))?;
    }
    let vm = Firecracker::spawn(args, dir)?;

    let _ = fs::remove_file(&args.vsock);
    let listener = UnixListener::bind(&args.vsock)
        .map_err(|e| format!("bind {}: {e}", args.vsock.display()))?;
    let uds = vm.dir.join("v.sock");
    thread::spawn(move || proxy_vsock(listener, uds));
    Ok(vm)
}

/// Each disk's name in Firecracker's directory, in the order they are attached: the read-only disks, then
/// the writable one.
fn disk_names(args: &Args) -> Vec<(String, &Path)> {
    let read_only = args.disks.iter().enumerate();
    let mut names: Vec<_> = read_only
        .map(|(i, d)| (format!("disk{i}"), d.as_path()))
        .collect();
    names.extend(
        args.rw_disk
            .iter()
            .map(|d| ("rw_disk".to_string(), d.as_path())),
    );
    names
}

struct Firecracker {
    child: Option<Child>,
    dir: PathBuf,
    started: Instant,
}

impl Firecracker {
    fn spawn(args: &Args, dir: PathBuf) -> Result<Firecracker, String> {
        let console = File::create(&args.console).map_err(|e| format!("console: {e}"))?;
        File::create(dir.join("firecracker.log")).map_err(|e| format!("log: {e}"))?;
        let mut command = Command::new("firecracker");
        command
            .current_dir(&dir)
            .args(["--api-sock", "api.sock", "--log-path", "firecracker.log"])
            .args(["--level", "Warning"])
            .stdin(Stdio::null())
            .stdout(console);
        // SAFETY: prctl is async-signal-safe. Firecracker dies with the driver.
        unsafe {
            command.pre_exec(|| {
                check(libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL))?;
                Ok(())
            });
        }
        let child = command
            .spawn()
            .map_err(|e| format!("cannot run firecracker: {e}"))?;
        let mut vm = Firecracker {
            child: Some(child),
            dir,
            started: Instant::now(),
        };
        let deadline = Instant::now() + Duration::from_secs(10);
        while UnixStream::connect(vm.dir.join("api.sock")).is_err() {
            if let Some(Ok(Some(status))) = vm.child.as_mut().map(Child::try_wait) {
                return Err(format!("firecracker exited ({status}): {}", vm.log()));
            }
            if Instant::now() > deadline {
                return Err("firecracker's API socket did not appear".to_string());
            }
            thread::sleep(Duration::from_millis(1));
        }
        Ok(vm)
    }

    fn start(&self, args: &Args) -> Result<(), String> {
        let path = |p: &Path| {
            fs::canonicalize(p)
                .map(|p| p.display().to_string())
                .map_err(|e| format!("{}: {e}", p.display()))
        };
        self.api(
            "PUT",
            "/boot-source",
            json!({
                "kernel_image_path": path(&args.kernel)?,
                "initrd_path": path(&args.initrd)?,
                "boot_args": format!("{}{CMDLINE_EXTRA}", args.cmdline),
            }),
        )?;
        self.api(
            "PUT",
            "/machine-config",
            json!({"vcpu_count": args.cpus, "mem_size_mib": args.memory_mib}),
        )?;
        for (name, _) in disk_names(args) {
            let read_only = name != "rw_disk";
            self.api(
                "PUT",
                &format!("/drives/{name}"),
                json!({
                    "drive_id": name,
                    "path_on_host": name,
                    "is_root_device": false,
                    "is_read_only": read_only,
                }),
            )?;
        }
        self.api(
            "PUT",
            "/network-interfaces/eth0",
            json!({"iface_id": "eth0", "host_dev_name": TAP, "guest_mac": GUEST_MAC}),
        )?;
        self.api(
            "PUT",
            "/vsock",
            json!({"guest_cid": GUEST_CID, "uds_path": "v.sock"}),
        )?;
        self.api("PUT", "/entropy", json!({}))?;
        self.api("PUT", "/actions", json!({"action_type": "InstanceStart"}))
    }

    fn save(&self, path: &Path) -> Result<(), String> {
        let (state, memory) = state_files(path)?;
        for file in [&state, &memory] {
            match fs::remove_file(file) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.to_string()),
                _ => {}
            }
        }
        self.api(
            "PUT",
            "/snapshot/create",
            json!({"snapshot_type": "Full", "snapshot_path": state, "mem_file_path": memory}),
        )
    }

    fn restore(&self, path: &Path) -> Result<(), String> {
        let (state, memory) = state_files(path)?;
        self.api(
            "PUT",
            "/snapshot/load",
            json!({
                "snapshot_path": state,
                "mem_backend": {"backend_type": "File", "backend_path": memory},
                "resume_vm": false,
            }),
        )?;
        // TEMPORARY: PBT_PREFAULT=none turns prefaulting off, for measuring it.
        if std::env::var("PBT_PREFAULT").is_ok_and(|v| v == "none") {
            return Ok(());
        }
        let pid = self.child.as_ref().map(Child::id).ok_or("firecracker has stopped")?;
        let t = Instant::now();
        let bytes = prefault(pid, Path::new(&memory)).map_err(|e| format!("prefault: {e}"))?;
        if std::env::var_os("PBT_PROFILE").is_some() {
            eprintln!("[prefault] {} MiB in {:?}", bytes >> 20, t.elapsed());
        }
        Ok(())
    }

    /// Sends one request to Firecracker's API and waits for its answer.
    fn api(&self, method: &str, path: &str, body: Value) -> Result<(), String> {
        let request = || -> io::Result<(u16, String)> {
            let mut stream = UnixStream::connect(self.dir.join("api.sock"))?;
            let body = body.to_string();
            write!(
                stream,
                "{method} {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\n\
                 Accept: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )?;
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            reader.read_line(&mut line)?;
            let status = line
                .split(' ')
                .nth(1)
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| io::Error::other(format!("bad status line {line:?}")))?;
            let mut length = 0;
            loop {
                line.clear();
                if reader.read_line(&mut line)? == 0 || line.trim().is_empty() {
                    break;
                }
                if let Some((name, value)) = line.split_once(':')
                    && name.eq_ignore_ascii_case("content-length")
                {
                    length = value.trim().parse().unwrap_or(0);
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body)?;
            Ok((status, String::from_utf8_lossy(&body).into_owned()))
        };
        match request() {
            Ok((status, _)) if status < 300 => Ok(()),
            Ok((status, body)) => {
                let fault = serde_json::from_str::<Value>(&body)
                    .ok()
                    .and_then(|v| v["fault_message"].as_str().map(str::to_string))
                    .unwrap_or(body);
                Err(format!("{method} {path}: {status} {fault}"))
            }
            Err(e) => Err(format!("{method} {path}: {e}; {}", self.log())),
        }
    }

    /// What Firecracker has logged.
    fn log(&self) -> String {
        fs::read_to_string(self.dir.join("firecracker.log"))
            .unwrap_or_default()
            .trim()
            .replace('\n', " | ")
    }

    fn kill(&mut self) {
        // TEMPORARY: with PBT_PROFILE set, what the Firecracker process used over its life.
        if std::env::var_os("PBT_PROFILE").is_some()
            && let Some(child) = &self.child
            && let Ok(stat) = fs::read_to_string(format!("/proc/{}/stat", child.id()))
            && let Some((_, rest)) = stat.rsplit_once(") ")
        {
            let f: Vec<&str> = rest.split(' ').collect();
            let ticks = 100.0;
            let n = |i: usize| f.get(i - 3).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
            eprintln!(
                "[fc] lived {:.3}s user {:.2}s sys {:.2}s guest {:.2}s minflt {} majflt {}",
                self.started.elapsed().as_secs_f64(),
                n(14) / ticks,
                n(15) / ticks,
                n(43) / ticks,
                n(10),
                n(12)
            );
        }
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Maps every page of the restored guest's memory into Firecracker before the guest runs, by reading
/// Firecracker's mapping of the memory file. Firecracker maps the file lazily, so otherwise the guest
/// faults its memory in while it serves the first requests after a restore, which then take far longer
/// than they do on macOS, where Virtualization.framework restores memory whole.
fn prefault(pid: u32, memory: &Path) -> io::Result<usize> {
    let memory = fs::canonicalize(memory)?;
    let memory = memory.to_string_lossy();
    let maps = fs::read_to_string(format!("/proc/{pid}/maps"))?;
    let mut buffer = vec![0u8; 8 << 20];
    let mut total = 0;
    for line in maps.lines().filter(|l| l.ends_with(&*memory)) {
        let range = line.split(' ').next().unwrap_or_default();
        let Some((start, end)) = range.split_once('-') else {
            continue;
        };
        let parse = |h: &str| usize::from_str_radix(h, 16).map_err(io::Error::other);
        let (mut at, end) = (parse(start)?, parse(end)?);
        while at < end {
            let n = buffer.len().min(end - at);
            let local = libc::iovec {
                iov_base: buffer.as_mut_ptr().cast(),
                iov_len: n,
            };
            let remote = libc::iovec {
                iov_base: at as *mut libc::c_void,
                iov_len: n,
            };
            // SAFETY: reads into our own buffer, of the length given.
            let read = unsafe { libc::process_vm_readv(pid as libc::pid_t, &local, 1, &remote, 1, 0) };
            if read <= 0 {
                return Err(io::Error::last_os_error());
            }
            if std::env::var_os("PBT_PREFAULT_WRITE").is_some() {
                let local = libc::iovec {
                    iov_base: buffer.as_mut_ptr().cast(),
                    iov_len: read as usize,
                };
                // SAFETY: writes back what was just read.
                if unsafe { libc::process_vm_writev(pid as libc::pid_t, &local, 1, &remote, 1, 0) } < 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            at += read as usize;
            total += read as usize;
        }
    }
    Ok(total)
}

/// The machine state's file and the guest memory's file, as absolute paths, since Firecracker runs in
/// another directory.
fn state_files(path: &Path) -> Result<(String, String), String> {
    let state = std::path::absolute(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let state = state.display().to_string();
    let memory = format!("{state}.mem");
    Ok((state, memory))
}

fn check(rc: libc::c_int) -> io::Result<libc::c_int> {
    if rc < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(rc)
    }
}

/// Moves the driver into a new user namespace, where it is root, and a new network namespace that the user
/// namespace owns. Must be called while the process has one thread.
fn enter_namespaces() -> io::Result<()> {
    // SAFETY: plain system calls.
    let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
    // SAFETY: the process has a single thread here.
    check(unsafe { libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNET) })?;
    fs::write("/proc/self/setgroups", "deny")?;
    fs::write("/proc/self/uid_map", format!("0 {uid} 1"))?;
    fs::write("/proc/self/gid_map", format!("0 {gid} 1"))?;
    Ok(())
}

/// `struct ifreq`, with the one member used here.
#[repr(C)]
struct IfReq {
    name: [u8; libc::IFNAMSIZ],
    flags: libc::c_short,
    _rest: [u8; 22],
}

impl IfReq {
    fn new(name: &str) -> IfReq {
        let mut req = IfReq {
            name: [0; libc::IFNAMSIZ],
            flags: 0,
            _rest: [0; 22],
        };
        req.name[..name.len()].copy_from_slice(name.as_bytes());
        req
    }
}

const TUNSETIFF: libc::c_ulong = 0x4004_54ca;
const TUNSETPERSIST: libc::c_ulong = 0x4004_54cb;
/// `PACKET_IGNORE_OUTGOING`, from `linux/if_packet.h`.
const PACKET_IGNORE_OUTGOING: libc::c_int = 23;

/// Makes the tap device Firecracker attaches to, brings it up, and returns a packet socket bound to it.
fn make_tap() -> io::Result<OwnedFd> {
    // No IPv6 in the namespace, so that its kernel sends nothing to the guest of its own accord.
    for conf in ["all", "default"] {
        let _ = fs::write(format!("/proc/sys/net/ipv6/conf/{conf}/disable_ipv6"), "1");
    }
    let tun = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/net/tun")?;
    let mut req = IfReq::new(TAP);
    req.flags = (libc::IFF_TAP | libc::IFF_NO_PI | libc::IFF_VNET_HDR) as libc::c_short;
    // SAFETY: TUNSETIFF reads and writes an ifreq; TUNSETPERSIST takes an integer.
    unsafe {
        check(libc::ioctl(tun.as_raw_fd(), TUNSETIFF as _, &mut req))?;
        check(libc::ioctl(
            tun.as_raw_fd(),
            TUNSETPERSIST as _,
            1 as libc::c_ulong,
        ))?;
    }
    drop(tun);

    // SAFETY: socket returns a new descriptor or -1.
    let inet =
        unsafe { OwnedFd::from_raw_fd(check(libc::socket(libc::AF_INET, libc::SOCK_DGRAM, 0))?) };
    let mut req = IfReq::new(TAP);
    // SAFETY: SIOCGIFFLAGS and SIOCSIFFLAGS read and write an ifreq.
    unsafe {
        check(libc::ioctl(
            inet.as_raw_fd(),
            libc::SIOCGIFFLAGS as _,
            &mut req,
        ))?;
        req.flags |= libc::IFF_UP as libc::c_short;
        check(libc::ioctl(
            inet.as_raw_fd(),
            libc::SIOCSIFFLAGS as _,
            &mut req,
        ))?;
    }

    let all = (libc::ETH_P_ALL as u16).to_be();
    // SAFETY: socket returns a new descriptor or -1.
    let packet = unsafe {
        OwnedFd::from_raw_fd(check(libc::socket(
            libc::AF_PACKET,
            libc::SOCK_RAW,
            all as libc::c_int,
        ))?)
    };
    let name = std::ffi::CString::new(TAP).expect("no NUL");
    // SAFETY: a valid C string.
    let index = unsafe { libc::if_nametoindex(name.as_ptr()) };
    if index == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: an all-zero sockaddr_ll is valid.
    let mut addr: libc::sockaddr_ll = unsafe { std::mem::zeroed() };
    addr.sll_family = libc::AF_PACKET as u16;
    addr.sll_protocol = all;
    addr.sll_ifindex = index as libc::c_int;
    let on: libc::c_int = 1;
    // SAFETY: bind and setsockopt with correctly sized arguments on a socket we own.
    unsafe {
        check(libc::bind(
            packet.as_raw_fd(),
            (&raw const addr).cast(),
            std::mem::size_of::<libc::sockaddr_ll>() as libc::socklen_t,
        ))?;
        // Without this, the socket would also receive every frame sent through it.
        check(libc::setsockopt(
            packet.as_raw_fd(),
            libc::SOL_PACKET,
            PACKET_IGNORE_OUTGOING,
            (&raw const on).cast(),
            std::mem::size_of::<libc::c_int>() as libc::socklen_t,
        ))?;
    }
    Ok(packet)
}

/// Passes frames between the packet socket and the framework's socket at `net`, each way on a thread of
/// its own.
fn bridge(net: &Path, packet: OwnedFd) -> io::Result<()> {
    let ours = PathBuf::from(format!("{}.vmm", net.display()));
    let _ = fs::remove_file(&ours);
    let socket = UnixDatagram::bind(&ours)?;
    socket.connect(net)?;
    let packet = File::from(packet);
    let (mut from_guest, mut to_guest) = (packet.try_clone()?, packet);
    let (to_host, from_host) = (socket.try_clone()?, socket);
    thread::spawn(move || {
        let mut frame = vec![0; 65536];
        while let Ok(n) = from_guest.read(&mut frame) {
            // A frame the framework cannot take is lost, as on a real network.
            let _ = to_host.send(&frame[..n]);
        }
    });
    thread::spawn(move || {
        let mut frame = vec![0; 65536];
        while let Ok(n) = from_host.recv(&mut frame) {
            let _ = to_guest.write(&frame[..n]);
        }
    });
    Ok(())
}

fn proxy_vsock(listener: UnixListener, uds: PathBuf) {
    for client in listener.incoming().flatten() {
        let uds = uds.clone();
        thread::spawn(move || {
            if let Err(e) = proxy_one(client, &uds) {
                eprintln!("pbt-vmm: vsock proxy: {e}");
            }
        });
    }
}

fn proxy_one(client: UnixStream, uds: &Path) -> io::Result<()> {
    let mut line = String::new();
    BufReader::new(client.try_clone()?).read_line(&mut line)?;
    let mut reply = client.try_clone()?;
    let port: u32 = match line
        .trim()
        .strip_prefix("connect ")
        .and_then(|p| p.parse().ok())
    {
        Some(port) => port,
        None => return writeln!(reply, "error expected `connect <port>`"),
    };
    let guest = match connect(uds, port) {
        Ok(guest) => guest,
        Err(e) => return writeln!(reply, "error {e}"),
    };
    writeln!(reply, "ok")?;

    let (mut guest_r, mut client_w) = (guest.try_clone()?, client.try_clone()?);
    let (mut client_r, mut guest_w) = (client, guest);
    let down = thread::spawn(move || {
        let _ = io::copy(&mut guest_r, &mut client_w);
        let _ = client_w.shutdown(std::net::Shutdown::Write);
    });
    let _ = io::copy(&mut client_r, &mut guest_w);
    let _ = guest_w.shutdown(std::net::Shutdown::Write);
    let _ = down.join();
    Ok(())
}

/// Connects to a vsock port in the guest through Firecracker's socket: `CONNECT <port>`, answered by
/// `OK <host port>`, or by closing the connection when nothing in the guest listens.
fn connect(uds: &Path, port: u32) -> io::Result<UnixStream> {
    let mut stream = UnixStream::connect(uds)?;
    // In one write: Firecracker reads the command without waiting, and drops the connection when only
    // part of it has arrived. `writeln!` may write it in pieces.
    stream.write_all(format!("CONNECT {port}\n").as_bytes())?;
    // One byte at a time, so that nothing the guest sends after the answer is read here.
    let mut answer = Vec::new();
    let mut byte = [0];
    loop {
        if stream.read(&mut byte)? == 0 {
            return Err(io::Error::other(format!(
                "nothing in the guest accepted a connection to port {port}"
            )));
        }
        if byte[0] == b'\n' {
            break;
        }
        answer.push(byte[0]);
    }
    if !answer.starts_with(b"OK ") {
        return Err(io::Error::other(format!(
            "firecracker answered {:?}",
            String::from_utf8_lossy(&answer)
        )));
    }
    Ok(stream)
}
