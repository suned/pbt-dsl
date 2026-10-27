//! Runs a SUT as a plain child process, without isolation.
//!
//! This is a stand-in for the virtualization layer (ADR 0007 is still proposed). The SUT must print
//! `listening on <port>` as its first line on stdout (ADR 0006). Dropping a `Process` kills it.

use std::io::{self, BufRead, BufReader};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

#[derive(Debug)]
pub struct Process {
    child: Child,
    addr: SocketAddr,
}

impl Process {
    pub fn start(argv: &[String], cwd: &Path, timeout: Duration) -> io::Result<Self> {
        let (program, args) = argv
            .split_first()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "empty argv"))?;
        let mut child = Command::new(program)
            .args(args)
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()?;

        // Read the first line on a thread, so a SUT that never prints cannot block us past the timeout.
        // The thread keeps draining stdout afterwards so the SUT never blocks on a full pipe.
        let stdout = child.stdout.take().expect("piped stdout");
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let mut lines = BufReader::new(stdout).lines();
            let _ = tx.send(lines.next());
            for _ in lines {}
        });

        let port = match rx.recv_timeout(timeout) {
            Ok(Some(Ok(line))) => parse_port(&line),
            Ok(Some(Err(e))) => Err(e),
            Ok(None) => Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "SUT exited before listening",
            )),
            Err(_) => Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "SUT did not announce its port",
            )),
        };
        match port {
            Ok(port) => Ok(Process {
                child,
                addr: SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
            }),
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                Err(e)
            }
        }
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn parse_port(line: &str) -> io::Result<u16> {
    line.strip_prefix("listening on ")
        .and_then(|p| p.trim().parse().ok())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unexpected first line {line:?}"),
            )
        })
}
