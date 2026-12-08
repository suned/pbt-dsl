//! The AWS Lambda platform (ADR 0043).
//!
//! A function's program is not a server: it asks the Lambda Runtime API for work. The framework serves that
//! API for each execution environment, at `AWS_LAMBDA_RUNTIME_API`, and starts the program with the other
//! variables Lambda sets: on the host, without isolation, or through the guest agent inside the function's
//! VM (ADR 0044), whose environments the caller provides as an `Environment`. An invocation is handed to the program's waiting `GET …/invocation/next`, and is
//! over when the program posts its response or its error. One environment handles one invocation at a time.
//!
//! The environment is discarded when an invocation outlives the function's timeout, measured on the host,
//! or when the program exits, and the next invocation starts a new one, as Lambda does. `new_environment`
//! discards it on purpose, which Lambda may do between any two invocations.
//!
//! `url` serves a function URL in front of the function: an HTTP listener that turns each request into an
//! event in payload format 2.0 and the function's response back into HTTP. `rest` is payload format 1.0,
//! which API Gateway's REST APIs send, for the gateway's imitation (ADR 0048), `http_api` payload format 2.0
//! as its HTTP APIs send it, and `websocket` the events of its WebSocket APIs.

pub mod base64;
pub mod event_source;
pub mod http_api;
pub mod rest;
pub mod url;
pub mod websocket;

use std::io::{self, Read};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use pbt_lambda_runtime::Api;

/// How much of a program's output is kept for error messages.
const OUTPUT_TAIL: usize = 64 * 1024;

/// How to run a function's program on the host.
#[derive(Debug, Clone)]
pub struct FunctionLaunch {
    /// The function's name, which `AWS_LAMBDA_FUNCTION_NAME` and the function's ARN carry.
    pub name: String,
    pub argv: Vec<String>,
    pub cwd: PathBuf,
    /// Variables the specification sets, added to the host's environment and to Lambda's.
    pub env: Vec<(String, String)>,
    /// How long an invocation may take before it is stopped.
    pub timeout: Duration,
    /// `_HANDLER`, which AWS's runtime interface clients read.
    pub handler: Option<String>,
    pub region: String,
    pub memory_mib: u64,
    /// How long a new environment may take to ask for its first invocation.
    pub ready_timeout: Duration,
}

/// The variables Lambda sets for a function, which the specification may not set (ADR 0043).
pub const RESERVED_VARIABLES: &[&str] = &[
    "AWS_LAMBDA_RUNTIME_API",
    "AWS_LAMBDA_FUNCTION_NAME",
    "AWS_LAMBDA_FUNCTION_VERSION",
    "AWS_LAMBDA_FUNCTION_MEMORY_SIZE",
    "AWS_REGION",
    "AWS_DEFAULT_REGION",
    "AWS_ACCESS_KEY_ID",
    "AWS_SECRET_ACCESS_KEY",
    "AWS_SESSION_TOKEN",
    "_HANDLER",
    "LAMBDA_TASK_ROOT",
    "TZ",
];

/// How an invocation ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The program posted its response.
    Response(Vec<u8>),
    /// The program posted an error, with its body.
    Error(Vec<u8>),
    /// The invocation outlived the function's timeout, and its environment was discarded.
    TimedOut(Duration),
    /// The program exited, or a new environment could not be started; the environment was discarded. The
    /// text says why, with the program's output.
    Failed(String),
}

impl Outcome {
    /// Whether the invocation is a function error: anything but a response.
    pub fn is_error(&self) -> bool {
        !matches!(self, Outcome::Response(_))
    }
}

/// An execution environment, wherever its program runs.
pub trait Environment: Send {
    /// Hands invocation `id` with `payload` to the program and waits for its outcome, at most `timeout`.
    /// The deadline the program is given is `timeout` from now on the environment's own clock.
    fn invoke(&mut self, id: &str, payload: &[u8], timeout: Duration) -> Outcome;
}

/// Starts a new environment and waits until its program asks for an invocation.
pub type Start = Box<dyn Fn(&FunctionLaunch) -> io::Result<Box<dyn Environment>> + Send + Sync>;

/// A function, with at most one execution environment at a time.
pub struct Function {
    launch: FunctionLaunch,
    start: Start,
    environment: Mutex<Option<Box<dyn Environment>>>,
    invocations: AtomicU64,
    /// Environments started, the first included.
    started: AtomicU64,
    /// The timeouts of the invocations stopped at them since `take_timeouts` was last called.
    timeouts: Mutex<Vec<Duration>>,
    /// What its programs on the host have written since `take_output` was last called (ADR 0079). A
    /// program in a VM writes to its VM's agent instead.
    output: Arc<Mutex<pbt_runner::Output>>,
}

impl Function {
    /// Starts the function's first environment and waits until its program asks for an invocation. Fails if
    /// the program exits or reports an initialisation error first, or if `ready_timeout` passes; the error
    /// then carries the program's output.
    pub fn start(launch: FunctionLaunch) -> io::Result<Function> {
        let output = Arc::new(Mutex::new(pbt_runner::Output::default()));
        let written = Arc::clone(&output);
        let mut function = Function::with_start(
            launch,
            Box::new(move |launch| {
                Ok(Box::new(HostEnvironment::start(launch, &written)?) as Box<dyn Environment>)
            }),
        );
        function.output = output;
        let environment = function.new_environment_now()?;
        *function.environment.lock().expect("environment") = Some(environment);
        Ok(function)
    }

    /// A function whose environments `start` starts, and whose first environment, `first`, is already
    /// running, such as one restored with its VM (ADR 0044).
    pub fn with_environment(
        launch: FunctionLaunch,
        first: Box<dyn Environment>,
        start: Start,
    ) -> Function {
        let function = Function::with_start(launch, start);
        function.started.store(1, Ordering::SeqCst);
        *function.environment.lock().expect("environment") = Some(first);
        function
    }

    fn with_start(launch: FunctionLaunch, start: Start) -> Function {
        Function {
            launch,
            start,
            environment: Mutex::new(None),
            invocations: AtomicU64::new(0),
            started: AtomicU64::new(0),
            timeouts: Mutex::new(Vec::new()),
            output: Arc::default(),
        }
    }

    /// What its programs on the host have written since this was last called (ADR 0079).
    pub fn take_output(&self) -> pbt_runner::Output {
        std::mem::take(&mut *self.output.lock().expect("output"))
    }

    pub fn name(&self) -> &str {
        &self.launch.name
    }

    /// How long an invocation may take.
    pub fn timeout(&self) -> Duration {
        self.launch.timeout
    }

    /// How many environments have been started, the first included.
    pub fn environments_started(&self) -> u64 {
        self.started.load(Ordering::SeqCst)
    }

    /// Discards the current environment, so that the next invocation starts a new one.
    pub fn new_environment(&self) {
        self.environment.lock().expect("environment").take();
    }

    /// Invokes the function with `payload` and waits for the outcome, starting a new environment first if
    /// there is none.
    pub fn invoke(&self, payload: &[u8]) -> Outcome {
        let mut slot = self.environment.lock().expect("environment");
        if slot.is_none() {
            let _timer = pbt_runtime::timing::start("lambda.new environment");
            match self.new_environment_now() {
                Ok(e) => *slot = Some(e),
                Err(e) => return Outcome::Failed(e.to_string()),
            }
        }
        let environment = slot.as_mut().expect("an environment");
        let n = self.invocations.fetch_add(1, Ordering::SeqCst);
        let id = format!("00000000-0000-4000-8000-{n:012x}");
        let outcome = pbt_runtime::timing::time("lambda.invoke", || {
            environment.invoke(&id, payload, self.launch.timeout)
        });
        if let Outcome::TimedOut(t) = outcome {
            self.timeouts.lock().expect("timeouts").push(t);
        }
        if matches!(outcome, Outcome::TimedOut(_) | Outcome::Failed(_)) {
            slot.take();
        }
        outcome
    }

    /// The timeouts of the invocations stopped at them since the last call, for reports.
    pub fn take_timeouts(&self) -> Vec<Duration> {
        std::mem::take(&mut *self.timeouts.lock().expect("timeouts"))
    }

    /// Stops the current environment's program, if there is one.
    pub fn stop(&self) {
        self.new_environment();
    }

    fn new_environment_now(&self) -> io::Result<Box<dyn Environment>> {
        self.started.fetch_add(1, Ordering::SeqCst);
        (self.start)(&self.launch)
    }
}

impl FunctionLaunch {
    /// The function's ARN, as Lambda gives it to the program.
    pub fn arn(&self) -> String {
        format!(
            "arn:aws:lambda:{}:000000000000:function:{}",
            self.region, self.name
        )
    }

    /// The variables the program is started with: Lambda's, with the Runtime API at `runtime_api`, then the
    /// specification's.
    pub fn variables(&self, runtime_api: &str) -> Vec<(String, String)> {
        let mut env: Vec<(String, String)> = vec![
            ("AWS_LAMBDA_RUNTIME_API".into(), runtime_api.to_string()),
            ("AWS_LAMBDA_FUNCTION_NAME".into(), self.name.clone()),
            ("AWS_LAMBDA_FUNCTION_VERSION".into(), "$LATEST".into()),
            (
                "AWS_LAMBDA_FUNCTION_MEMORY_SIZE".into(),
                self.memory_mib.to_string(),
            ),
            ("AWS_REGION".into(), self.region.clone()),
            ("AWS_DEFAULT_REGION".into(), self.region.clone()),
            // Stand-ins for an execution role's credentials.
            ("AWS_ACCESS_KEY_ID".into(), "AKIAIOSFODNN7EXAMPLE".into()),
            (
                "AWS_SECRET_ACCESS_KEY".into(),
                "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY".into(),
            ),
            ("AWS_SESSION_TOKEN".into(), "pbt".into()),
            ("LAMBDA_TASK_ROOT".into(), "/var/task".into()),
            ("TZ".into(), ":UTC".into()),
        ];
        if let Some(handler) = &self.handler {
            env.push(("_HANDLER".into(), handler.clone()));
        }
        env.extend(self.env.iter().cloned());
        env
    }
}

/// An execution environment on the host: the Runtime API it is served, and the program's process.
struct HostEnvironment {
    api: Arc<Api>,
    child: Child,
    output: Arc<Mutex<Vec<u8>>>,
}

impl HostEnvironment {
    fn start(
        launch: &FunctionLaunch,
        written: &Arc<Mutex<pbt_runner::Output>>,
    ) -> io::Result<HostEnvironment> {
        let (program, args) = launch
            .argv
            .split_first()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "empty command"))?;
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let addr = listener.local_addr()?;
        let api = Api::serve(listener, launch.arn());
        let env = launch.variables(&addr.to_string());
        let spawned = pbt_runner::spawn(
            Command::new(program)
                .args(args)
                .current_dir(&launch.cwd)
                .envs(env)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped()),
        );
        let mut child = match spawned {
            Ok(c) => c,
            Err(e) => {
                api.close();
                return Err(io::Error::new(e.kind(), format!("start {program}: {e}")));
            }
        };
        let output = Arc::new(Mutex::new(Vec::new()));
        let stdout = child.stdout.take().expect("piped stdout");
        let stderr = child.stderr.take().expect("piped stderr");
        for stream in [Box::new(stdout) as Box<dyn Read + Send>, Box::new(stderr)] {
            let output = Arc::clone(&output);
            let written = Arc::clone(written);
            thread::spawn(move || keep_tail(stream, &output, &written));
        }
        let mut environment = HostEnvironment { api, child, output };
        let deadline = Instant::now() + launch.ready_timeout;
        loop {
            let state = environment.api.wait(Duration::from_millis(10));
            if let Some(body) = state.init_error {
                return Err(environment.failure(&format!(
                    "the function reported an initialisation error, {}",
                    String::from_utf8_lossy(&body)
                )));
            }
            if state.ready {
                return Ok(environment);
            }
            if let Some(status) = environment.child.try_wait()? {
                return Err(environment.failure(&format!(
                    "the function exited ({status}) before it asked for an invocation"
                )));
            }
            if Instant::now() > deadline {
                return Err(environment.failure(&format!(
                    "the function did not ask for an invocation within {:?}",
                    launch.ready_timeout
                )));
            }
        }
    }

    /// An error that says `why`, with the program's output so far.
    fn failure(&mut self, why: &str) -> io::Error {
        let _ = self.child.kill();
        let _ = self.child.wait();
        // Give the output threads a moment to collect the last of it.
        thread::sleep(Duration::from_millis(50));
        let output = String::from_utf8_lossy(&self.output.lock().expect("output")).into_owned();
        io::Error::other(format!("{why}. Its output:\n{output}"))
    }
}

impl Environment for HostEnvironment {
    fn invoke(&mut self, id: &str, payload: &[u8], timeout: Duration) -> Outcome {
        self.api
            .submit(id, payload, unix_ms() + timeout.as_millis() as i64);
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(result) = self.api.take_result(id, Duration::from_millis(5)) {
                return match result {
                    Ok(body) => Outcome::Response(body),
                    Err(body) => Outcome::Error(body),
                };
            }
            match self.child.try_wait() {
                Ok(Some(status)) => {
                    return Outcome::Failed(
                        self.failure(&format!(
                            "the function exited ({status}) during an invocation"
                        ))
                        .to_string(),
                    );
                }
                Ok(None) => {}
                Err(e) => return Outcome::Failed(e.to_string()),
            }
            if Instant::now() > deadline {
                return Outcome::TimedOut(timeout);
            }
        }
    }
}

impl Drop for HostEnvironment {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.api.close();
    }
}

/// Reads `stream` to its end, keeping the last `OUTPUT_TAIL` bytes in `tail`, and in `written` what was
/// read since the function's output was last taken.
fn keep_tail(
    mut stream: Box<dyn Read + Send>,
    tail: &Mutex<Vec<u8>>,
    written: &Mutex<pbt_runner::Output>,
) {
    let mut buf = [0; 4096];
    while let Ok(n @ 1..) = stream.read(&mut buf) {
        let mut tail = tail.lock().expect("output");
        tail.extend_from_slice(&buf[..n]);
        let excess = tail.len().saturating_sub(OUTPUT_TAIL);
        tail.drain(..excess);
        written.lock().expect("output").keep(&buf[..n]);
    }
}

fn unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// Wakes a thread blocked in `accept` on `addr`, so that it can see it should stop.
fn wake(addr: SocketAddr) {
    let _ = TcpStream::connect_timeout(&addr, Duration::from_millis(100));
}
