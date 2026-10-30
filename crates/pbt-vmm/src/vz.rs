//! The Virtualization.framework driver.
//!
//! Arguments:
//!
//! ```text
//! pbt-vmm --kernel PATH --initrd PATH --cmdline TEXT --cpus N --memory-mib N
//!         --machine-id PATH --console PATH --net PATH --vsock PATH [--disk PATH]... [--rw-disk PATH]
//! ```
//!
//! - `--disk`: a disk image attached read-only as a virtio block device, in order (`/dev/vda`, `/dev/vdb`, …).
//! - `--rw-disk`: a disk image attached writable, after the read-only ones.
//! - `--machine-id`: the VM's identity. Created when missing. A saved state can only be restored by a VM
//!   with the same identity.
//! - `--console`: a file that receives the guest's console output.
//! - `--net`: a Unix datagram socket bound by the framework. The VM's network device sends each Ethernet
//!   frame there as one datagram, from a socket bound at `<net>.vmm`; datagrams sent to `<net>.vmm` reach
//!   the guest.
//! - `--vsock`: a Unix stream socket this process listens on. A client sends `connect <port>\n`, gets back
//!   `ok\n` or `error <reason>\n`, and is then spliced to that vsock port in the guest.
//!
//! Control: one command per line on stdin, answered on stdout with `ok <command>` or
//! `error <command> <reason>`. Commands: `start`, `pause`, `resume`, `save <path>`, `restore <path>`
//! (only before `start`; the VM is paused afterwards) and `stop`. The process exits when stdin closes.

use std::ffi::c_int;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchQueueAttr, DispatchRetained};
use objc2::AllocAnyThread;
use objc2::rc::Retained;
use objc2_foundation::{NSArray, NSData, NSError, NSFileHandle, NSString, NSURL};
use objc2_virtualization::{
    VZDiskImageStorageDeviceAttachment, VZEntropyDeviceConfiguration,
    VZFileHandleNetworkDeviceAttachment, VZFileHandleSerialPortAttachment,
    VZGenericMachineIdentifier, VZGenericPlatformConfiguration, VZLinuxBootLoader, VZMACAddress,
    VZNetworkDeviceConfiguration, VZSerialPortConfiguration, VZSocketDeviceConfiguration,
    VZStorageDeviceConfiguration, VZVirtioBlockDeviceConfiguration,
    VZVirtioConsoleDeviceSerialPortConfiguration, VZVirtioEntropyDeviceConfiguration,
    VZVirtioNetworkDeviceConfiguration, VZVirtioSocketConnection, VZVirtioSocketDevice,
    VZVirtioSocketDeviceConfiguration, VZVirtualMachine, VZVirtualMachineConfiguration,
};

/// The guest's MAC address.
const GUEST_MAC: &str = "02:00:00:00:00:0f";

struct Args {
    kernel: PathBuf,
    initrd: PathBuf,
    cmdline: String,
    cpus: usize,
    memory_mib: u64,
    machine_id: PathBuf,
    console: PathBuf,
    net: PathBuf,
    vsock: PathBuf,
    disks: Vec<PathBuf>,
    rw_disk: Option<PathBuf>,
}

fn number<T: std::str::FromStr>(value: String, name: &str) -> Result<T, String> {
    value
        .parse()
        .map_err(|_| format!("--{name} must be a number"))
}

fn parse_args() -> Result<Args, String> {
    let mut map = std::collections::HashMap::new();
    let mut disks = Vec::new();
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        let name = flag
            .strip_prefix("--")
            .ok_or_else(|| format!("unexpected argument {flag}"))?;
        let value = it.next().ok_or_else(|| format!("{flag} needs a value"))?;
        if name == "disk" {
            disks.push(PathBuf::from(value));
        } else {
            map.insert(name.to_string(), value);
        }
    }
    let rw_disk = map.remove("rw-disk").map(PathBuf::from);
    let mut get = |name: &str| map.remove(name).ok_or_else(|| format!("missing --{name}"));
    Ok(Args {
        kernel: get("kernel")?.into(),
        initrd: get("initrd")?.into(),
        cmdline: get("cmdline")?,
        cpus: number(get("cpus")?, "cpus")?,
        memory_mib: number(get("memory-mib")?, "memory-mib")?,
        machine_id: get("machine-id")?.into(),
        console: get("console")?.into(),
        net: get("net")?.into(),
        vsock: get("vsock")?.into(),
        disks,
        rw_disk,
    })
}

/// A Virtualization.framework object that is only ever used on the VM's dispatch queue.
struct OnQueue<T>(T);
// SAFETY: every use of the wrapped object happens inside a block on the VM's serial queue, or is a
// thread-safe retain/release.
unsafe impl<T> Send for OnQueue<T> {}

pub fn main() {
    let args = parse_args().unwrap_or_else(|e| {
        eprintln!("pbt-vmm: {e}");
        std::process::exit(2)
    });
    let config = configure(&args).unwrap_or_else(|e| {
        eprintln!("pbt-vmm: invalid configuration: {e}");
        std::process::exit(1)
    });
    // SAFETY: a valid configuration.
    match unsafe { config.validateSaveRestoreSupportWithError() } {
        Ok(()) => println!("save_restore supported"),
        Err(e) => println!("save_restore unsupported {}", describe(&e)),
    }

    let queue = DispatchQueue::new("pbt-vmm", DispatchQueueAttr::SERIAL);
    // SAFETY: the configuration was validated, and the queue is serial.
    let vm = unsafe {
        VZVirtualMachine::initWithConfiguration_queue(VZVirtualMachine::alloc(), &config, &queue)
    };
    let vm = OnQueue(vm);

    let listener = UnixListener::bind(&args.vsock).unwrap_or_else(|e| {
        eprintln!("pbt-vmm: bind {}: {e}", args.vsock.display());
        std::process::exit(1)
    });
    {
        let (queue, vm) = (queue.clone(), OnQueue(vm.0.clone()));
        thread::spawn(move || proxy_vsock(listener, queue, vm));
    }

    println!("ready");
    for line in io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let (command, arg) = line.split_once(' ').unwrap_or((&line, ""));
        let path = arg.to_string();
        let result = match command {
            "start" => run(&queue, &vm, |vm, done| unsafe {
                vm.startWithCompletionHandler(&done)
            }),
            "pause" => run(&queue, &vm, |vm, done| unsafe {
                vm.pauseWithCompletionHandler(&done)
            }),
            "resume" => run(&queue, &vm, |vm, done| unsafe {
                vm.resumeWithCompletionHandler(&done)
            }),
            "stop" => run(&queue, &vm, |vm, done| unsafe {
                vm.stopWithCompletionHandler(&done)
            }),
            "save" => run(&queue, &vm, move |vm, done| unsafe {
                vm.saveMachineStateToURL_completionHandler(&file_url(&path), &done)
            }),
            "restore" => run(&queue, &vm, move |vm, done| unsafe {
                vm.restoreMachineStateFromURL_completionHandler(&file_url(&path), &done)
            }),
            _ => Err("unknown command".to_string()),
        };
        let mut out = io::stdout().lock();
        let _ = match result {
            Ok(()) => writeln!(out, "ok {command}"),
            Err(e) => writeln!(out, "error {command} {e}"),
        };
        let _ = out.flush();
    }
    let _ = fs::remove_file(&args.vsock);
}

/// Runs a VM operation on its queue and waits for its completion handler.
fn run(
    queue: &DispatchRetained<DispatchQueue>,
    vm: &OnQueue<Retained<VZVirtualMachine>>,
    op: impl FnOnce(&VZVirtualMachine, RcBlock<dyn Fn(*mut NSError)>) + Send + 'static,
) -> Result<(), String> {
    let (tx, rx) = mpsc::channel();
    let vm = OnQueue(vm.0.clone());
    let op = OnQueue(op);
    queue.exec_async(move || {
        let done = RcBlock::new(move |error: *mut NSError| {
            // SAFETY: the framework passes either null or a valid NSError.
            let _ = tx.send(unsafe { error.as_ref() }.map(describe));
        });
        let vm = vm;
        (op.0)(&vm.0, done);
    });
    match rx.recv() {
        Ok(None) => Ok(()),
        Ok(Some(e)) => Err(e),
        Err(_) => Err("completion handler was never called".to_string()),
    }
}

fn describe(e: &NSError) -> String {
    e.localizedDescription().to_string().replace('\n', " ")
}

fn file_url(path: &str) -> Retained<NSURL> {
    NSURL::fileURLWithPath(&NSString::from_str(path))
}

fn configure(args: &Args) -> Result<Retained<VZVirtualMachineConfiguration>, String> {
    // SAFETY: Virtualization.framework configuration objects are built and validated here, before any VM
    // exists. Every object passed in is valid.
    unsafe {
        let boot = VZLinuxBootLoader::initWithKernelURL(
            VZLinuxBootLoader::alloc(),
            &file_url(&args.kernel.to_string_lossy()),
        );
        boot.setInitialRamdiskURL(Some(&file_url(&args.initrd.to_string_lossy())));
        boot.setCommandLine(&NSString::from_str(&args.cmdline));

        let platform = VZGenericPlatformConfiguration::new();
        let machine_id = machine_identifier(&args.machine_id)?;
        platform.setMachineIdentifier(&machine_id);

        let console_file = File::create(&args.console).map_err(|e| format!("console: {e}"))?;
        let console_handle = NSFileHandle::initWithFileDescriptor_closeOnDealloc(
            NSFileHandle::alloc(),
            into_fd(console_file),
            true,
        );
        let console_attachment =
            VZFileHandleSerialPortAttachment::initWithFileHandleForReading_fileHandleForWriting(
                VZFileHandleSerialPortAttachment::alloc(),
                None,
                Some(&console_handle),
            );
        let console = VZVirtioConsoleDeviceSerialPortConfiguration::new();
        console.setAttachment(Some(&console_attachment));

        let net_fd = net_socket(&args.net).map_err(|e| format!("net socket: {e}"))?;
        let net_handle = NSFileHandle::initWithFileDescriptor_closeOnDealloc(
            NSFileHandle::alloc(),
            net_fd,
            true,
        );
        let net_attachment = VZFileHandleNetworkDeviceAttachment::initWithFileHandle(
            VZFileHandleNetworkDeviceAttachment::alloc(),
            &net_handle,
        );
        let net = VZVirtioNetworkDeviceConfiguration::new();
        net.setAttachment(Some(&net_attachment));
        // A fixed MAC address: a saved state only restores into an identical configuration, and the default
        // is a new random address each time. Every VM has a network of its own, so addresses never clash.
        let mac =
            VZMACAddress::initWithString(VZMACAddress::alloc(), &NSString::from_str(GUEST_MAC))
                .expect("a valid MAC address");
        net.setMACAddress(&mac);

        let config = VZVirtualMachineConfiguration::new();
        config.setBootLoader(Some(&boot));
        config.setPlatform(&platform);
        config.setCPUCount(args.cpus);
        config.setMemorySize(args.memory_mib << 20);
        let serial: &VZSerialPortConfiguration = &console;
        config.setSerialPorts(&NSArray::from_slice(&[serial]));
        let net: &VZNetworkDeviceConfiguration = &net;
        config.setNetworkDevices(&NSArray::from_slice(&[net]));
        let vsock = VZVirtioSocketDeviceConfiguration::new();
        let vsock: &VZSocketDeviceConfiguration = &vsock;
        config.setSocketDevices(&NSArray::from_slice(&[vsock]));
        let mut disks = Vec::new();
        let read_only = args.disks.iter().map(|d| (d, true));
        for (path, read_only) in read_only.chain(args.rw_disk.iter().map(|d| (d, false))) {
            let attachment = VZDiskImageStorageDeviceAttachment::initWithURL_readOnly_error(
                VZDiskImageStorageDeviceAttachment::alloc(),
                &file_url(&path.to_string_lossy()),
                read_only,
            )
            .map_err(|e| format!("disk {}: {}", path.display(), describe(&e)))?;
            disks.push(VZVirtioBlockDeviceConfiguration::initWithAttachment(
                VZVirtioBlockDeviceConfiguration::alloc(),
                &attachment,
            ));
        }
        let disks: Vec<&VZStorageDeviceConfiguration> = disks
            .iter()
            .map(|d| -> &VZStorageDeviceConfiguration { d })
            .collect();
        config.setStorageDevices(&NSArray::from_slice(&disks));
        let entropy = VZVirtioEntropyDeviceConfiguration::new();
        let entropy: &VZEntropyDeviceConfiguration = &entropy;
        config.setEntropyDevices(&NSArray::from_slice(&[entropy]));

        config.validateWithError().map_err(|e| describe(&e))?;
        Ok(config)
    }
}

/// Loads the machine identifier from `path`, creating and saving a new one if the file does not exist.
fn machine_identifier(path: &Path) -> Result<Retained<VZGenericMachineIdentifier>, String> {
    // SAFETY: plain Virtualization.framework calls with valid arguments.
    unsafe {
        if let Ok(bytes) = fs::read(path) {
            let data = NSData::with_bytes(&bytes);
            return VZGenericMachineIdentifier::initWithDataRepresentation(
                VZGenericMachineIdentifier::alloc(),
                &data,
            )
            .ok_or_else(|| format!("{} is not a machine identifier", path.display()));
        }
        let id = VZGenericMachineIdentifier::new();
        fs::write(path, id.dataRepresentation().to_vec())
            .map_err(|e| format!("machine id: {e}"))?;
        Ok(id)
    }
}

/// A Unix datagram socket bound at `<net>.vmm` and connected to the framework's socket at `net`.
fn net_socket(net: &Path) -> io::Result<c_int> {
    let ours = PathBuf::from(format!("{}.vmm", net.display()));
    let _ = fs::remove_file(&ours);
    let sock = std::os::unix::net::UnixDatagram::bind(&ours)?;
    sock.connect(net)?;
    let fd = OwnedFd::from(sock);
    // Apple recommends a receive buffer at least four times the send buffer for this attachment.
    for (option, size) in [(libc::SO_SNDBUF, 1 << 20), (libc::SO_RCVBUF, 4 << 20)] {
        // SAFETY: setsockopt on a socket we own, with a correctly sized int.
        let rc = unsafe {
            libc::setsockopt(
                fd.as_raw_fd(),
                libc::SOL_SOCKET,
                option,
                (&raw const size).cast(),
                std::mem::size_of::<c_int>() as libc::socklen_t,
            )
        };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(into_raw(fd))
}

fn into_fd(file: File) -> c_int {
    into_raw(OwnedFd::from(file))
}

fn into_raw(fd: OwnedFd) -> c_int {
    use std::os::fd::IntoRawFd;
    fd.into_raw_fd()
}

fn proxy_vsock(
    listener: UnixListener,
    queue: DispatchRetained<DispatchQueue>,
    vm: OnQueue<Retained<VZVirtualMachine>>,
) {
    for client in listener.incoming().flatten() {
        let (queue, vm) = (queue.clone(), OnQueue(vm.0.clone()));
        thread::spawn(move || {
            if let Err(e) = proxy_one(client, &queue, &vm) {
                eprintln!("pbt-vmm: vsock proxy: {e}");
            }
        });
    }
}

fn proxy_one(
    client: UnixStream,
    queue: &DispatchRetained<DispatchQueue>,
    vm: &OnQueue<Retained<VZVirtualMachine>>,
) -> io::Result<()> {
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
    let connection = match connect(queue, vm, port) {
        Ok(c) => c,
        Err(e) => return writeln!(reply, "error {e}"),
    };
    writeln!(reply, "ok")?;

    // SAFETY: the connection's descriptor stays open while `connection` is alive; we use a duplicate.
    let fd = unsafe { libc::dup(connection.0.fileDescriptor()) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: dup returned a new descriptor that nothing else owns.
    let guest = File::from(unsafe { OwnedFd::from_raw_fd(fd) });
    let (mut guest_r, mut client_w) = (guest.try_clone()?, client.try_clone()?);
    let (mut client_r, mut guest_w) = (client, guest);
    let down = thread::spawn(move || {
        let _ = io::copy(&mut guest_r, &mut client_w);
        let _ = client_w.shutdown(std::net::Shutdown::Write);
    });
    let _ = io::copy(&mut client_r, &mut guest_w);
    // SAFETY: shutting down the write side of a socket we own.
    unsafe { libc::shutdown(guest_w.as_raw_fd(), libc::SHUT_WR) };
    let _ = down.join();
    drop(connection);
    Ok(())
}

fn connect(
    queue: &DispatchRetained<DispatchQueue>,
    vm: &OnQueue<Retained<VZVirtualMachine>>,
    port: u32,
) -> Result<OnQueue<Retained<VZVirtioSocketConnection>>, String> {
    let (tx, rx) = mpsc::channel();
    let vm = OnQueue(vm.0.clone());
    queue.exec_async(move || {
        let vm = vm;
        // SAFETY: on the VM's queue, as Virtualization.framework requires.
        let device = unsafe { vm.0.socketDevices() }
            .firstObject()
            .and_then(|d| d.downcast::<VZVirtioSocketDevice>().ok());
        let Some(device) = device else {
            let _ = tx.send(Err("the VM has no vsock device".to_string()));
            return;
        };
        let done = RcBlock::new(
            move |conn: *mut VZVirtioSocketConnection, error: *mut NSError| {
                // SAFETY: the framework passes a valid connection or a valid error.
                let result = match unsafe { Retained::retain(conn) } {
                    Some(conn) => Ok(OnQueue(conn)),
                    None => {
                        Err(unsafe { error.as_ref() }.map_or("no connection".to_string(), describe))
                    }
                };
                let _ = tx.send(result);
            },
        );
        // SAFETY: on the VM's queue.
        unsafe { device.connectToPort_completionHandler(port, &done) };
    });
    rx.recv()
        .map_err(|_| "completion handler was never called".to_string())?
}
