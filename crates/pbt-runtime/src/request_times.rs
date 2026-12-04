//! How long each request and effect took, and the CPU time the service used for it, recorded only when
//! `PBT_REQUEST_TIMES` names a file: an opt-in aid for deciding how time bounds should be stated (open
//! question "How fast the host is"). Each request appends one JSON line to the file.
//!
//! While it records, time bounds are measured but not enforced, so that a slow service shows how slow it
//! is: a request is given `IO_TIMEOUT` whatever its bound, and a step waits for its effect lines
//! `PBT_REQUEST_TIMES_SLACK` times their bounds (default 10), or until every one has matched, whichever
//! comes first. A test case then fails on time only when an effect line has matched nothing by then.

use std::fs::OpenOptions;
use std::io::Write;
use std::sync::Mutex;
use std::sync::OnceLock;

struct Recorder {
    file: Mutex<std::fs::File>,
    slack: u32,
}

fn recorder() -> Option<&'static Recorder> {
    static RECORDER: OnceLock<Option<Recorder>> = OnceLock::new();
    RECORDER
        .get_or_init(|| {
            let path = std::env::var("PBT_REQUEST_TIMES")
                .ok()
                .filter(|p| !p.is_empty())?;
            let file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .unwrap_or_else(|e| panic!("PBT_REQUEST_TIMES: cannot open {path}: {e}"));
            let slack = std::env::var("PBT_REQUEST_TIMES_SLACK")
                .ok()
                .map(|s| {
                    s.parse()
                        .expect("PBT_REQUEST_TIMES_SLACK is a whole number")
                })
                .unwrap_or(10);
            Some(Recorder {
                file: Mutex::new(file),
                slack,
            })
        })
        .as_ref()
}

/// Whether request times are recorded, and time bounds therefore not enforced.
pub fn enabled() -> bool {
    recorder().is_some()
}

/// How many times its bound a step waits for an effect line while times are recorded.
pub fn slack() -> u32 {
    recorder().map_or(1, |r| r.slack)
}

static LABEL: Mutex<String> = Mutex::new(String::new());

/// Names what is being measured, such as `canvases/slow-fill`, in every line recorded from now on.
pub fn set_label(label: &str) {
    *LABEL.lock().unwrap_or_else(|e| e.into_inner()) = label.to_string();
}

/// The name [`set_label`] gave.
pub fn label() -> String {
    LABEL.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Appends one line, a JSON object, to the file.
pub fn write(line: &str) {
    if let Some(r) = recorder() {
        let mut file = r.file.lock().unwrap_or_else(|e| e.into_inner());
        writeln!(file, "{line}").expect("PBT_REQUEST_TIMES: write");
    }
}
