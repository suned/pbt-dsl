//! The arguments every driver takes (see `main.rs`).

use std::path::PathBuf;

pub struct Args {
    pub kernel: PathBuf,
    pub initrd: PathBuf,
    pub cmdline: String,
    pub cpus: usize,
    pub memory_mib: u64,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub machine_id: PathBuf,
    pub console: PathBuf,
    pub net: PathBuf,
    pub vsock: PathBuf,
    pub disks: Vec<PathBuf>,
    pub rw_disk: Option<PathBuf>,
}

fn number<T: std::str::FromStr>(value: String, name: &str) -> Result<T, String> {
    value
        .parse()
        .map_err(|_| format!("--{name} must be a number"))
}

impl Args {
    pub fn parse() -> Result<Args, String> {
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
}
