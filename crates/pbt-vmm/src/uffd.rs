//! Loads a restored VM's memory through userfaultfd (ADR 0075).
//!
//! Restored with its `Uffd` memory backend, Firecracker gives the guest empty anonymous memory, registered
//! with a userfaultfd, connects to a socket the driver listens on, and sends the userfaultfd and where each
//! of the guest's memory regions is: its address in Firecracker, its size, and its offset in the memory
//! file. [`load`] then copies the whole memory file into the guest, a large piece at a time, before the
//! guest runs. The guest's pages are then its own and writable, so nothing it does after the restore
//! faults, and its first requests are as fast as any later one.
//!
//! The guest blocks on a page that is still missing until the page is supplied. So after the copy, a
//! thread keeps answering the userfaultfd for as long as the driver runs, in case a page was missed.

use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixListener;
use std::sync::mpsc;
use std::thread;

use serde_json::Value;

/// How much memory one copy moves.
const CHUNK: u64 = 2 << 20;

/// `UFFDIO_COPY` and `UFFDIO_WAKE`, from `linux/userfaultfd.h`.
const UFFDIO_COPY: libc::c_ulong = 0xc028_aa03;
const UFFDIO_WAKE: libc::c_ulong = 0x8010_aa02;
const UFFD_EVENT_PAGEFAULT: u8 = 0x12;

#[repr(C)]
struct UffdioCopy {
    dst: u64,
    src: u64,
    len: u64,
    mode: u64,
    copy: i64,
}

#[repr(C)]
struct UffdioRange {
    start: u64,
    len: u64,
}

/// One region of guest memory, as Firecracker describes it.
struct Region {
    address: u64,
    size: u64,
    offset: u64,
    page_size: u64,
}

/// Takes Firecracker's connection on `listener`, copies `memory` into the guest and then answers its
/// userfaultfd, all on a thread of its own. The receiver gets the copy's result. When the copy fails, it
/// kills Firecracker, `firecracker`, which would otherwise wait for a missing page forever.
pub fn load(
    listener: UnixListener,
    memory: File,
    firecracker: u32,
) -> mpsc::Receiver<Result<(), String>> {
    let (done, loaded) = mpsc::channel();
    thread::spawn(move || {
        let served = match receive(&listener).and_then(|(uffd, regions)| {
            let source = Mapping::new(&memory)?;
            for region in &regions {
                copy_region(&uffd, &source, region)?;
            }
            Ok((uffd, regions, source))
        }) {
            Ok(served) => served,
            Err(e) => {
                // SAFETY: a plain system call.
                unsafe { libc::kill(firecracker as libc::pid_t, libc::SIGKILL) };
                let _ = done.send(Err(format!("userfaultfd: {e}")));
                return;
            }
        };
        let _ = done.send(Ok(()));
        let (uffd, regions, source) = served;
        serve(&uffd, &source, &regions);
    });
    loaded
}

/// Firecracker's handshake: its regions as JSON, and the userfaultfd alongside them.
fn receive(listener: &UnixListener) -> io::Result<(OwnedFd, Vec<Region>)> {
    let (stream, _) = listener.accept()?;
    let mut body = vec![0u8; 65536];
    let mut control = [0u64; 8];
    let mut iov = libc::iovec {
        iov_base: body.as_mut_ptr().cast(),
        iov_len: body.len(),
    };
    // SAFETY: an all-zero msghdr is valid; its buffers outlive the call.
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &raw mut iov;
    msg.msg_iovlen = 1;
    msg.msg_control = control.as_mut_ptr().cast();
    msg.msg_controllen = std::mem::size_of_val(&control) as _;
    // SAFETY: recvmsg fills the buffers msg points to.
    let n = unsafe { libc::recvmsg(stream.as_raw_fd(), &raw mut msg, libc::MSG_CMSG_CLOEXEC) };
    if n < 0 {
        return Err(io::Error::last_os_error());
    }
    body.truncate(n as usize);

    let mut uffd = None;
    // SAFETY: walks the control messages recvmsg wrote.
    unsafe {
        let mut cmsg = libc::CMSG_FIRSTHDR(&raw const msg);
        while !cmsg.is_null() {
            if (*cmsg).cmsg_level == libc::SOL_SOCKET && (*cmsg).cmsg_type == libc::SCM_RIGHTS {
                let fd = std::ptr::read_unaligned(libc::CMSG_DATA(cmsg).cast::<libc::c_int>());
                uffd = Some(OwnedFd::from_raw_fd(fd));
            }
            cmsg = libc::CMSG_NXTHDR(&raw const msg, cmsg);
        }
    }
    let uffd = uffd.ok_or_else(|| io::Error::other("firecracker sent no userfaultfd"))?;

    let bad = |e: String| io::Error::other(format!("{e}: {}", String::from_utf8_lossy(&body)));
    let regions: Value = serde_json::from_slice(&body).map_err(|e| bad(e.to_string()))?;
    let field = |r: &Value, name: &str| {
        r[name]
            .as_u64()
            .ok_or_else(|| bad(format!("no `{name}` in a region")))
    };
    let regions = regions
        .as_array()
        .ok_or_else(|| bad("expected a list of regions".to_string()))?
        .iter()
        .map(|r| {
            Ok(Region {
                address: field(r, "base_host_virt_addr")?,
                size: field(r, "size")?,
                offset: field(r, "offset")?,
                page_size: field(r, "page_size")?,
            })
        })
        .collect::<io::Result<_>>()?;
    Ok((uffd, regions))
}

/// The memory file, mapped read-only.
struct Mapping {
    address: *mut libc::c_void,
    len: usize,
}

// SAFETY: the mapping is read-only and never unmapped while in use.
unsafe impl Send for Mapping {}

impl Mapping {
    fn new(file: &File) -> io::Result<Mapping> {
        let len = file.metadata()?.len() as usize;
        // SAFETY: maps the file read-only; the result is checked.
        let address = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ,
                libc::MAP_PRIVATE,
                file.as_raw_fd(),
                0,
            )
        };
        if address == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        Ok(Mapping { address, len })
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: unmaps what new mapped.
        unsafe { libc::munmap(self.address, self.len) };
    }
}

/// Copies a region of guest memory from the memory file. A page the guest already has is skipped.
fn copy_region(uffd: &OwnedFd, source: &Mapping, region: &Region) -> io::Result<()> {
    if region.offset + region.size > source.len as u64 {
        return Err(io::Error::other(format!(
            "the memory file has {} bytes, and a region ends at {}",
            source.len,
            region.offset + region.size
        )));
    }
    let chunk = CHUNK.max(region.page_size);
    let mut done = 0;
    while done < region.size {
        let len = chunk.min(region.size - done);
        match copy(uffd, source, region, done, len) {
            Ok(n) => done += n,
            Err(e) if e.raw_os_error() == Some(libc::EEXIST) => done += region.page_size,
            Err(e) if e.raw_os_error() == Some(libc::EAGAIN) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// One `UFFDIO_COPY` of `len` bytes at `at` in a region, which wakes whatever waits on them. Returns how
/// many bytes it copied: fewer than `len` when it reached a page the guest already has.
fn copy(uffd: &OwnedFd, source: &Mapping, region: &Region, at: u64, len: u64) -> io::Result<u64> {
    let mut copy = UffdioCopy {
        dst: region.address + at,
        src: source.address as u64 + region.offset + at,
        len,
        mode: 0,
        copy: 0,
    };
    // SAFETY: UFFDIO_COPY reads and writes a uffdio_copy; src lies in the mapping, dst in the region.
    let rc = unsafe { libc::ioctl(uffd.as_raw_fd(), UFFDIO_COPY as _, &raw mut copy) };
    match copy.copy {
        n if n > 0 => Ok(n as u64),
        n if n < 0 => Err(io::Error::from_raw_os_error(-n as i32)),
        _ if rc < 0 => Err(io::Error::last_os_error()),
        _ => Err(io::Error::other("UFFDIO_COPY copied nothing")),
    }
}

/// Answers page faults until the userfaultfd closes or fails: each with its page from the memory file.
fn serve(uffd: &OwnedFd, source: &Mapping, regions: &[Region]) {
    let mut poll = libc::pollfd {
        fd: uffd.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    let mut message = [0u8; 32];
    loop {
        // SAFETY: polls one descriptor we own.
        if unsafe { libc::poll(&raw mut poll, 1, -1) } < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return;
        }
        if poll.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
            return;
        }
        // SAFETY: reads one uffd_msg into a buffer of its size.
        let n = unsafe { libc::read(uffd.as_raw_fd(), message.as_mut_ptr().cast(), message.len()) };
        if n < 0 {
            match io::Error::last_os_error().kind() {
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted => continue,
                _ => return,
            }
        }
        if n as usize != message.len() || message[0] != UFFD_EVENT_PAGEFAULT {
            continue;
        }
        let address = u64::from_ne_bytes(message[16..24].try_into().expect("8 bytes"));
        let Some(region) = regions
            .iter()
            .find(|r| (r.address..r.address + r.size).contains(&address))
        else {
            continue;
        };
        let page = (address - region.address) & !(region.page_size - 1);
        loop {
            match copy(uffd, source, region, page, region.page_size) {
                Err(e) if e.raw_os_error() == Some(libc::EAGAIN) => continue,
                Err(e) if e.raw_os_error() == Some(libc::EEXIST) => {
                    // Copied already: only wake the thread that faulted.
                    let mut range = UffdioRange {
                        start: region.address + page,
                        len: region.page_size,
                    };
                    // SAFETY: UFFDIO_WAKE reads a uffdio_range.
                    unsafe { libc::ioctl(uffd.as_raw_fd(), UFFDIO_WAKE as _, &raw mut range) };
                }
                _ => {}
            }
            break;
        }
    }
}
