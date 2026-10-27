//! Prepares a SUT's OCI image for a VM (ADR 0010): the image is flattened for the guest's platform and
//! written as a read-only EROFS disk image, and each extra local directory becomes another EROFS layer.
//! Results are cached by content, so a prepared layer's file never changes, and saved VM states that refer
//! to it stay valid.
//!
//! Uses `crane` and `mkfs.erofs` from the development environment.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Deserialize;
use sha2::{Digest, Sha256};

/// Options passed to every `mkfs.erofs` call so that the same input always gives the same bytes.
const REPRODUCIBLE: [&str; 3] = ["-T0", "-Uc0ffee00-0000-4000-8000-000000000000", "-zlz4hc"];

/// A directory to add to the image as a layer of its own.
#[derive(Debug, Clone)]
pub struct Layer {
    pub dir: PathBuf,
    /// Where the directory's contents appear in the SUT's filesystem, such as `sut`.
    pub prefix: String,
}

/// A prepared image: its layers, bottom first, and the defaults from its config.
#[derive(Debug, Clone)]
pub struct Image {
    pub layers: Vec<PathBuf>,
    pub env: Vec<String>,
    pub working_dir: String,
    pub cmd: Vec<String>,
}

#[derive(Deserialize)]
struct ConfigFile {
    config: Config,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "PascalCase")]
struct Config {
    #[serde(default)]
    env: Option<Vec<String>>,
    #[serde(default)]
    working_dir: Option<String>,
    #[serde(default)]
    entrypoint: Option<Vec<String>>,
    #[serde(default)]
    cmd: Option<Vec<String>>,
}

/// Pins `reference` to a digest. A reference that already names a digest is returned as it is. A tag is
/// resolved through the registry to the digest it names now (for a multi-platform image, the index's
/// digest), and returned as `name:tag@digest` (ADR 0013).
pub fn resolve(reference: &str) -> io::Result<String> {
    if reference.contains('@') {
        return Ok(reference.to_string());
    }
    let out = run(Command::new("crane").args(["digest", reference]))?;
    let digest = String::from_utf8_lossy(&out).trim().to_string();
    if !digest.starts_with("sha256:") {
        return Err(io::Error::other(format!(
            "could not resolve {reference}: {digest:?}"
        )));
    }
    Ok(format!("{reference}@{digest}"))
}

/// Prepares `reference` (which must be pinned by digest; see `resolve`) for `platform`, such as `linux/arm64`, with
/// `extra` layers on top, caching under `cache`.
pub fn prepare(
    reference: &str,
    platform: &str,
    extra: &[Layer],
    cache: &Path,
) -> io::Result<Image> {
    let digest = reference
        .split_once('@')
        .map(|(_, d)| d)
        .filter(|d| d.starts_with("sha256:"))
        .ok_or_else(|| io::Error::other(format!("image {reference} must be pinned by digest")))?;
    fs::create_dir_all(cache)?;
    let key = format!(
        "{}-{}",
        digest.trim_start_matches("sha256:"),
        platform.replace('/', "-")
    );

    let config_path = cache.join(format!("{key}.config.json"));
    if !config_path.exists() {
        let json = run(Command::new("crane").args(["config", "--platform", platform, reference]))?;
        write_atomically(&config_path, &json)?;
    }
    let config: ConfigFile =
        serde_json::from_slice(&fs::read(&config_path)?).map_err(io::Error::other)?;

    let base = cache.join(format!("{key}.erofs"));
    if !base.exists() {
        let mut export = Command::new("crane")
            .args(["export", "--platform", platform, reference, "-"])
            .stdout(Stdio::piped())
            .spawn()?;
        let tmp = temporary(&base);
        let status = Command::new("mkfs.erofs")
            .args(REPRODUCIBLE)
            .arg("--tar=f")
            .arg("--quiet")
            .arg(&tmp)
            .stdin(export.stdout.take().expect("piped stdout"))
            .status()?;
        if !export.wait()?.success() || !status.success() {
            return Err(io::Error::other(format!(
                "could not export {reference} for {platform}"
            )));
        }
        fs::rename(&tmp, &base)?;
    }

    let mut layers = vec![base];
    for layer in extra {
        layers.push(directory_layer(layer, cache)?);
    }

    let c = config.config;
    Ok(Image {
        layers,
        env: c.env.unwrap_or_default(),
        working_dir: c
            .working_dir
            .filter(|d| !d.is_empty())
            .unwrap_or_else(|| "/".into()),
        cmd: [c.entrypoint.unwrap_or_default(), c.cmd.unwrap_or_default()].concat(),
    })
}

/// Writes `layer` as an EROFS image named after a hash of its contents.
fn directory_layer(layer: &Layer, cache: &Path) -> io::Result<PathBuf> {
    let tar = tar_of(&layer.dir, &layer.prefix)?;
    let hash = format!("{:x}", Sha256::digest(&tar));
    let path = cache.join(format!("layer-{}.erofs", &hash[..16]));
    if path.exists() {
        return Ok(path);
    }
    let tmp = temporary(&path);
    let mut mkfs = Command::new("mkfs.erofs")
        .args(REPRODUCIBLE)
        .arg("--tar=f")
        .arg("--quiet")
        .arg(&tmp)
        .stdin(Stdio::piped())
        .spawn()?;
    mkfs.stdin.take().expect("piped stdin").write_all(&tar)?;
    if !mkfs.wait()?.success() {
        return Err(io::Error::other(format!(
            "mkfs.erofs failed for {}",
            layer.dir.display()
        )));
    }
    fs::rename(&tmp, &path)?;
    Ok(path)
}

/// A tar of `dir` with every path under `prefix`, owned by root, with fixed timestamps. Hidden files and
/// `__pycache__` directories are left out.
fn tar_of(dir: &Path, prefix: &str) -> io::Result<Vec<u8>> {
    let mut builder = tar::Builder::new(Vec::new());
    builder.mode(tar::HeaderMode::Deterministic);
    let mut dir_header = header(tar::EntryType::Directory, 0o755, 0);
    builder.append_data(&mut dir_header, prefix, io::empty())?;
    add_dir(&mut builder, dir, Path::new(prefix))?;
    builder.into_inner()
}

fn add_dir(builder: &mut tar::Builder<Vec<u8>>, dir: &Path, prefix: &Path) -> io::Result<()> {
    let mut entries: Vec<_> = fs::read_dir(dir)?.collect::<Result<_, _>>()?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with('.') || name_str == "__pycache__" {
            continue;
        }
        let path = prefix.join(&name);
        let meta = entry.metadata()?;
        if meta.is_dir() {
            let mut header = header(tar::EntryType::Directory, 0o755, 0);
            builder.append_data(&mut header, &path, io::empty())?;
            add_dir(builder, &entry.path(), &path)?;
        } else if meta.is_file() {
            use std::os::unix::fs::PermissionsExt;
            let mode = if meta.permissions().mode() & 0o111 != 0 {
                0o755
            } else {
                0o644
            };
            let mut header = header(tar::EntryType::Regular, mode, meta.len());
            builder.append_data(&mut header, &path, fs::File::open(entry.path())?)?;
        }
    }
    Ok(())
}

/// A header owned by root with a zero timestamp. Every numeric field is set explicitly: `mkfs.erofs`
/// rejects the empty fields `Header::new_gnu` starts with.
fn header(kind: tar::EntryType, mode: u32, size: u64) -> tar::Header {
    let mut header = tar::Header::new_gnu();
    header.set_entry_type(kind);
    header.set_mode(mode);
    header.set_size(size);
    header.set_uid(0);
    header.set_gid(0);
    header.set_mtime(0);
    header
}

fn run(command: &mut Command) -> io::Result<Vec<u8>> {
    let output = command.stderr(Stdio::inherit()).output()?;
    if !output.status.success() {
        return Err(io::Error::other(format!("{command:?} failed")));
    }
    Ok(output.stdout)
}

/// A temporary name next to `path`, unique to this writer, to be renamed to `path` once complete. Several
/// runs may prepare the same image at once; with a shared temporary name, one would rename a file that
/// another is still writing.
fn temporary(path: &Path) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".{}-{n}.tmp", std::process::id()));
    PathBuf::from(name)
}

fn write_atomically(path: &Path, data: &[u8]) -> io::Result<()> {
    let tmp = temporary(path);
    fs::write(&tmp, data)?;
    fs::rename(tmp, path)
}
