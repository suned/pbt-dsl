//! Runs the imitated dependencies of a test case (ADR 0037, 0038). Each listens on a port of the host, where
//! the service, or the VM's network on its behalf, connects to it. The framework owns the connections: it
//! reads each request with the HTTP adapter's server direction, hands it to the imitation, and holds the
//! connection open while the imitation holds the request, until a later operation or a move of the clock
//! answers it. The imitation's state is a value, which the model keeps a copy of after every step.
//!
//! An imitation may accept a request's upgrade to a WebSocket, a session it holds (ADR 0048). The framework
//! then reads the session's frames, passes each message and the session's end to the imitation, and sends
//! what the imitation sends on it.
//!
//! At the start of every step, each imitation routes what it holds for others (ADR 0047): the framework
//! performs each forward on its target, a resource of another dependency or a function's asynchronous
//! invocation queue, and remembers that what the target made of it has the handle of what was forwarded.

use std::collections::{BTreeMap, VecDeque};
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use pbt_imitation::{
    Answer, Chooser, Client, Ending, Handled, Incoming, Instance, Invoked, Observed, Outgoing,
    Performed, Refusal, Request, SessionId, Target, Val,
};

use crate::asynchronous::Queue;
use crate::check::DependencyDef;
use crate::protocol::websocket::{self, Frame, WebSocket};

/// What the framework keeps beside the imitations' states for routing between them (ADR 0047): for each
/// thing a dependency made of a forward, by the dependency's index and its own handle, the handle of what
/// was first forwarded; and the asynchronous invocation queue of each function a target names.
#[derive(Debug, Clone, Default)]
pub struct Routing {
    pub aliases: BTreeMap<(usize, u64), (usize, u64)>,
    pub queues: BTreeMap<String, Queue>,
}

impl Routing {
    /// The handle a dependency's own handle stands for: the one first forwarded, or itself.
    pub fn origin(&self, dependency: usize, handle: u64) -> (usize, u64) {
        self.aliases
            .get(&(dependency, handle))
            .copied()
            .unwrap_or((dependency, handle))
    }
}

/// Answers now due to held requests, by the dependency's index.
pub type Due = Vec<(usize, Vec<(u64, Answer)>)>;

/// Performs `operation` with `fields` on resource `resource` of dependency `dependency`, as a forward of
/// `origin`, and remembers what it made under that handle.
#[allow(clippy::too_many_arguments)]
fn forward_to(
    instances: &mut [&mut (dyn Instance + 'static)],
    routing: &mut Routing,
    dependencies: &[DependencyDef],
    from: &str,
    (dependency, resource): (&str, &str),
    operation: &str,
    fields: &[(String, Val)],
    origin: (usize, u64),
    now: i64,
    c: &mut dyn Chooser,
    due: &mut Due,
) -> Result<(), String> {
    let t = dependencies
        .iter()
        .position(|d| d.name == dependency)
        .ok_or_else(|| format!("{from} forwards to `{dependency}`, which is not a dependency"))?;
    let performed = instances[t]
        .perform(now, operation, resource, fields, c)
        .map_err(|r| {
            let (Refusal::Mistake(why) | Refusal::Refused(why)) = r;
            format!("{from} forwarded to `{dependency}.{resource}`, which refused it: {why}")
        })?;
    if let Some(Val::Handle(m)) = performed.binds.first() {
        routing.aliases.insert((t, *m), origin);
    }
    due.push((t, performed.answers));
    Ok(())
}

/// Sends the invocation record of an event that failed for good to its function's on-failure destination,
/// as Lambda does (ADR 0047).
#[allow(clippy::too_many_arguments)]
pub fn send_record(
    instances: &mut [&mut (dyn Instance + 'static)],
    routing: &mut Routing,
    dependencies: &[DependencyDef],
    function: &str,
    origin: (usize, u64),
    record: String,
    now: i64,
    c: &mut dyn Chooser,
    due: &mut Due,
) -> Result<(), String> {
    let Some((d, q)) = routing.queues[function].on_failure.clone() else {
        return Ok(());
    };
    forward_to(
        instances,
        routing,
        dependencies,
        &format!("`{function}`'s asynchronous invocation"),
        (&d, &q),
        "send",
        &[("body".to_string(), Val::Text(record))],
        origin,
        now,
        c,
        due,
    )
}

/// Routes what each imitation holds for others, at `now` (ADR 0047): gives up on the events of functions
/// that have waited too long, then performs each imitation's forwards, in the order of the dependencies.
/// A target that refuses a forward is a mistake in the specification, such as a FIFO queue without a
/// `group`.
pub fn route_all(
    instances: &mut [&mut (dyn Instance + 'static)],
    routing: &mut Routing,
    dependencies: &[DependencyDef],
    now: i64,
    c: &mut dyn Chooser,
) -> Result<Due, String> {
    let mut due = Vec::new();
    let functions: Vec<String> = routing.queues.keys().cloned().collect();
    for f in functions {
        let expired = routing.queues.get_mut(&f).expect("a queue").expire(now);
        for (origin, record) in expired {
            send_record(
                instances,
                routing,
                dependencies,
                &f,
                origin,
                record,
                now,
                c,
                &mut due,
            )?;
        }
    }
    for i in 0..instances.len() {
        let from = format!("`{}`", dependencies[i].name);
        for f in instances[i].route(now, c) {
            let origin = routing.origin(i, f.handle);
            match &f.target {
                Target::Resource {
                    dependency,
                    resource,
                } => forward_to(
                    instances,
                    routing,
                    dependencies,
                    &from,
                    (dependency, resource),
                    f.operation,
                    &f.fields,
                    origin,
                    now,
                    c,
                    &mut due,
                )?,
                Target::Function(name) => {
                    let payload = f
                        .fields
                        .iter()
                        .find(|(n, _)| n == "event")
                        .map(|(_, v)| v.to_body())
                        .unwrap_or_default();
                    routing
                        .queues
                        .get_mut(name)
                        .ok_or_else(|| {
                            format!("{from} forwards to `{name}`, which is not a function")
                        })?
                        .enqueue(origin, payload, now);
                }
            }
        }
    }
    Ok(due)
}

/// How long the service must have sent nothing new before a step counts as done, once every imitation is
/// idle: what it does in reply to its last answer comes this soon or not as part of the step.
const QUIET: Duration = Duration::from_millis(25);

/// The imitated dependencies of one test case, in the order the specification declares them.
pub struct Infra {
    hosts: Vec<Host>,
    /// The functions an imitation may invoke (ADR 0048).
    invoker: Arc<Invoker>,
    /// The framework's own consumers of each dependency, by its index: Lambda's pollers (ADR 0043), each
    /// with whether it is waiting for messages.
    consumers: Mutex<Vec<(usize, Consumer)>>,
    dependencies: Vec<DependencyDef>,
    routing: Mutex<Routing>,
    /// How long the service must have sent nothing new for a step to be over (`QUIET`).
    quiet: Duration,
}

/// Whether one of the framework's own consumers is waiting for messages, with nothing in progress.
pub type Consumer = Box<dyn Fn() -> bool + Send + Sync>;

struct Host {
    shared: Arc<Shared>,
    addr: SocketAddr,
    /// Where each of its entry points listens, by the resource and who connects to it (ADR 0048).
    entries: BTreeMap<(String, Client), SocketAddr>,
    stop: Arc<AtomicBool>,
}

/// The functions imitations invoke through their platform (ADR 0048), by service name, and whether the
/// next invocation starts in a new execution environment, as the step drew.
#[derive(Default)]
struct Invoker {
    functions: Mutex<BTreeMap<String, Arc<pbt_lambda::Function>>>,
    new_environment: AtomicBool,
}

impl Invoker {
    /// Invokes `function` with `payload`, and gives how it ended as an imitation reads it.
    fn invoke(&self, function: &str, payload: &[u8]) -> Invoked {
        let Some(f) = self
            .functions
            .lock()
            .expect("functions")
            .get(function)
            .cloned()
        else {
            return Invoked::Error(
                serde_json::json!({"errorMessage": format!("`{function}` is not running")})
                    .to_string()
                    .into_bytes(),
            );
        };
        if self.new_environment.swap(false, Ordering::SeqCst) {
            f.new_environment();
        }
        match f.invoke(payload) {
            pbt_lambda::Outcome::Response(body) => Invoked::Response(body),
            pbt_lambda::Outcome::Error(body) => Invoked::Error(body),
            pbt_lambda::Outcome::TimedOut(t) => Invoked::Error(
                serde_json::json!({"errorMessage": format!("Task timed out after {:.2} seconds", t.as_secs_f64())})
                    .to_string()
                    .into_bytes(),
            ),
            pbt_lambda::Outcome::Failed(why) => Invoked::Error(
                serde_json::json!({"errorType": "Runtime.ExitError", "errorMessage": why})
                    .to_string()
                    .into_bytes(),
            ),
        }
    }
}

struct Shared {
    inner: Mutex<Inner>,
    changed: Condvar,
}

struct Inner {
    instance: Box<dyn Instance>,
    now: i64,
    next_id: u64,
    /// Where to send the answer to each held request.
    held: BTreeMap<u64, Sender<Answer>>,
    /// Requests being handled.
    busy: usize,
    /// When the service last sent a request that was not only a poll.
    last_activity: Instant,
    /// Requests outside what the imitation implements, for the report (ADR 0037).
    unsupported: Vec<String>,
    /// Why each TLS handshake that failed did, for an imitation served over TLS (ADR 0049).
    handshakes: Vec<String>,
    /// Where to send what the imitation sends on each session it holds (ADR 0048).
    sessions: BTreeMap<SessionId, Sender<Outgoing>>,
    /// How many of its sessions have ended.
    ended: u64,
    /// Values drawn for the step at the imitation's choice points, which its next choices there take, in
    /// order, and 0 once they run out (ADR 0048).
    preset: BTreeMap<&'static str, VecDeque<u64>>,
}

impl Inner {
    /// Sends what the imitation has sent on its sessions since the last call to each session's connection.
    fn send(&mut self) {
        for (session, out) in self.instance.outgoing() {
            if let Some(tx) = self.sessions.get(&session) {
                let _ = tx.send(out);
            }
        }
    }

    /// The imitation and a chooser that takes the values drawn for the step first.
    fn parts(&mut self) -> (&mut dyn Instance, Preset<'_>) {
        (&mut *self.instance, Preset(&mut self.preset))
    }
}

/// A chooser that takes the values drawn for the step at each point, and 0 once they run out.
struct Preset<'a>(&'a mut BTreeMap<&'static str, VecDeque<u64>>);

impl Chooser for Preset<'_> {
    fn choose(&mut self, point: &'static str, max: u64) -> u64 {
        self.0
            .get_mut(point)
            .and_then(VecDeque::pop_front)
            .unwrap_or(0)
            .min(max)
    }
}

impl Infra {
    /// Starts each dependency's imitation, listening on a free port of 127.0.0.1, with the asynchronous
    /// invocation queues of the functions targets name (ADR 0047). `tls` has, by the dependency's index,
    /// the server of each one at an `https://` address (ADR 0049).
    pub fn start(
        dependencies: &[DependencyDef],
        routing: Routing,
        tls: &[Option<pbt_tls::Server>],
    ) -> io::Result<Infra> {
        let mut hosts = Vec::new();
        let invoker = Arc::new(Invoker::default());
        let peers: Peers = Arc::new(OnceLock::new());
        for (i, d) in dependencies.iter().enumerate() {
            let instance = create(d).map_err(io::Error::other)?;
            let bind = || -> io::Result<(TcpListener, SocketAddr)> {
                let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
                listener.set_nonblocking(true)?;
                let addr = listener.local_addr()?;
                Ok((listener, addr))
            };
            let (listener, addr) = bind()?;
            let shared = Arc::new(Shared {
                inner: Mutex::new(Inner {
                    instance,
                    now: crate::interpret::START,
                    next_id: 0,
                    held: BTreeMap::new(),
                    busy: 0,
                    last_activity: Instant::now(),
                    unsupported: Vec::new(),
                    handshakes: Vec::new(),
                    sessions: BTreeMap::new(),
                    ended: 0,
                    preset: BTreeMap::new(),
                }),
                changed: Condvar::new(),
            });
            let stop = Arc::new(AtomicBool::new(false));
            let tls = tls.get(i).cloned().flatten();
            // The specification's own request lines are plain HTTP, whatever the address (ADR 0048).
            let serving = |listener, entry: Option<String>, client| Serving {
                listener,
                entry,
                client,
                tls: tls.clone().filter(|_| client == Client::Service),
                shared: Arc::clone(&shared),
                invoker: Arc::clone(&invoker),
                peers: Arc::clone(&peers),
                stop: Arc::clone(&stop),
            };
            let own = serving(listener, None, Client::Service);
            thread::spawn(move || accept(own));
            // Each entry point listens for the services and, apart, for the specification's request lines.
            let mut entries = BTreeMap::new();
            for r in entry_points(d) {
                for client in [Client::Service, Client::Specification] {
                    let (listener, at) = bind()?;
                    entries.insert((r.clone(), client), at);
                    let s = serving(listener, Some(r.clone()), client);
                    thread::spawn(move || accept(s));
                }
            }
            hosts.push(Host {
                shared,
                addr,
                entries,
                stop,
            });
        }
        let _ = peers.set(
            dependencies
                .iter()
                .zip(&hosts)
                .map(|(d, h)| (d.name.clone(), Arc::clone(&h.shared)))
                .collect(),
        );
        Ok(Infra {
            hosts,
            invoker,
            consumers: Mutex::new(Vec::new()),
            dependencies: dependencies.to_vec(),
            routing: Mutex::new(routing),
            quiet: QUIET,
        })
    }

    /// Sets how long the service must have sent nothing new for a step to be over, in place of `QUIET`: for
    /// in-memory fakes, which answer at once, so that measuring the shrinker over many seeds does not wait
    /// on a margin meant for real services.
    pub fn set_quiet(&mut self, quiet: Duration) {
        self.quiet = quiet;
    }

    /// Adds one of the framework's own consumers of dependency `i`, such as a Lambda event source's poller
    /// (ADR 0043). A step is then over for the dependency once each of its consumers waits for messages
    /// again, in a receive the imitation holds, even with messages still in flight: the framework knows that
    /// no one will act on them.
    pub fn add_consumer(&self, i: usize, waiting: Consumer) {
        self.consumers.lock().expect("consumers").push((i, waiting));
    }

    /// Whether dependency `i`, holding `held` requests, has consumers of the framework's own, all of them
    /// waiting for messages.
    fn consumed(&self, i: usize, held: usize) -> bool {
        let consumers = self.consumers.lock().expect("consumers");
        let mine: Vec<&Consumer> = consumers
            .iter()
            .filter(|(d, _)| *d == i)
            .map(|(_, c)| c)
            .collect();
        !mine.is_empty() && held >= mine.len() && mine.iter().all(|waiting| waiting())
    }

    /// Where each dependency listens on the host, by its index: `127.0.0.1:<port>`.
    pub fn addr(&self, i: usize) -> SocketAddr {
        self.hosts[i].addr
    }

    /// Where entry point `resource` of dependency `i` listens on the host for `client` (ADR 0048).
    pub fn entry_addr(&self, i: usize, resource: &str, client: Client) -> SocketAddr {
        self.hosts[i].entries[&(resource.to_string(), client)]
    }

    /// Adds a function the imitations may invoke through its platform (ADR 0048).
    pub fn add_function(&self, name: &str, function: Arc<pbt_lambda::Function>) {
        self.invoker
            .functions
            .lock()
            .expect("functions")
            .insert(name.to_string(), function);
    }

    /// Starts the next invocation an imitation asks for in a new execution environment, as the step drew
    /// (ADR 0043, 0048).
    pub fn new_environment_next(&self) {
        self.invoker.new_environment.store(true, Ordering::SeqCst);
    }

    /// Sets the time on the service's clock, and gives what is due by then to the requests held.
    pub fn advance(&self, now: i64) {
        for h in &self.hosts {
            let mut inner = h.shared.inner.lock().expect("imitation");
            inner.now = inner.now.max(now);
            let now = inner.now;
            let answers = inner.instance.advance(now, &mut pbt_imitation::WellBehaved);
            route(&mut inner, answers);
            inner.send();
            h.shared.changed.notify_all();
        }
    }

    /// Runs `f` on every imitation's state at once, with the routing state and the latest time on the
    /// service's clock, and answers the held requests it makes due.
    fn with_all<T>(
        &self,
        f: impl FnOnce(
            &mut [&mut (dyn Instance + 'static)],
            &mut Routing,
            &[DependencyDef],
            i64,
            &mut Due,
        ) -> T,
    ) -> T {
        let mut guards: Vec<_> = self
            .hosts
            .iter()
            .map(|h| h.shared.inner.lock().expect("imitation"))
            .collect();
        let now = guards.iter().map(|g| g.now).max().unwrap_or(0);
        let mut routing = self.routing.lock().expect("routing");
        let mut due = Vec::new();
        let out = {
            let mut instances: Vec<&mut (dyn Instance + 'static)> =
                guards.iter_mut().map(|g| &mut *g.instance).collect();
            f(
                &mut instances,
                &mut routing,
                &self.dependencies,
                now,
                &mut due,
            )
        };
        for (t, answers) in due {
            if !answers.is_empty() {
                guards[t].last_activity = Instant::now();
            }
            route(&mut guards[t], answers);
        }
        for g in &mut guards {
            g.send();
        }
        drop(guards);
        for h in &self.hosts {
            h.shared.changed.notify_all();
        }
        out
    }

    /// Routes what each imitation holds for others (ADR 0047), at the start of a step, with the choices
    /// drawn when the step was.
    pub fn route(&self, c: &mut dyn Chooser) -> Result<(), String> {
        self.with_all(|instances, routing, dependencies, now, due| {
            due.extend(route_all(instances, routing, dependencies, now, c)?);
            Ok(())
        })
    }

    /// Picks the event an invocation of `function` carries from its asynchronous invocation queue (ADR 0047):
    /// its index there, its handle and its payload.
    pub fn take_invocation(
        &self,
        function: &str,
        c: &mut dyn Chooser,
    ) -> (usize, (usize, u64), String) {
        self.with_all(|_, routing, _, now, _| {
            let q = routing
                .queues
                .get_mut(function)
                .expect("a function's queue");
            let (i, _) = q.deliver(now, c);
            let (origin, payload) = q.event(i);
            (i, origin, payload.to_string())
        })
    }

    /// Records how the invocation of `function` with event `i` ended, and sends an event that failed for
    /// good to the function's on-failure destination.
    pub fn complete_invocation(
        &self,
        function: &str,
        i: usize,
        ok: bool,
        response: &str,
    ) -> Result<(), String> {
        self.with_all(|instances, routing, dependencies, now, due| {
            let q = routing
                .queues
                .get_mut(function)
                .expect("a function's queue");
            if let Some(record) = q.complete(i, ok, response, now) {
                let (origin, _) = q.event(i);
                send_record(
                    instances,
                    routing,
                    dependencies,
                    function,
                    origin,
                    record,
                    now,
                    &mut pbt_imitation::WellBehaved,
                    due,
                )?;
            }
            Ok(())
        })
    }

    /// The routing state: what each forward was made into, and the functions' queues.
    pub fn routing(&self) -> Routing {
        self.routing.lock().expect("routing").clone()
    }

    /// Performs one of dependency `i`'s operations, and answers the held requests it makes due.
    pub fn perform(
        &self,
        i: usize,
        operation: &str,
        resource: &str,
        args: &[(String, Val)],
        c: &mut dyn Chooser,
    ) -> Result<Performed, Refusal> {
        let h = &self.hosts[i];
        let mut inner = h.shared.inner.lock().expect("imitation");
        let now = inner.now;
        let mut performed = inner.instance.perform(now, operation, resource, args, c)?;
        // The service has something new only when a request of its own is answered.
        if !performed.answers.is_empty() {
            inner.last_activity = Instant::now();
        }
        route(&mut inner, std::mem::take(&mut performed.answers));
        inner.send();
        h.shared.changed.notify_all();
        Ok(performed)
    }

    /// Makes `value` the next choice dependency `i` makes at `point`, as the step drew it (ADR 0048).
    pub fn preset(&self, i: usize, point: &'static str, value: u64) {
        let mut inner = self.hosts[i].shared.inner.lock().expect("imitation");
        inner.preset.entry(point).or_default().push_back(value);
    }

    /// Forgets the choices drawn for dependency `i` that it has not made.
    pub fn clear_preset(&self, i: usize) {
        self.hosts[i]
            .shared
            .inner
            .lock()
            .expect("imitation")
            .preset
            .clear();
    }

    /// How many of dependency `i`'s sessions have ended.
    pub fn sessions_ended(&self, i: usize) -> u64 {
        self.hosts[i].shared.inner.lock().expect("imitation").ended
    }

    /// Waits until more than `before` of dependency `i`'s sessions have ended, or `deadline` passes, as
    /// once a client has closed one: the imitation then has its end to deal with. Whether they had.
    pub fn await_ended(&self, i: usize, before: u64, deadline: Instant) -> bool {
        let shared = &self.hosts[i].shared;
        let mut inner = shared.inner.lock().expect("imitation");
        while inner.ended <= before {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            inner = shared
                .changed
                .wait_timeout(inner, left)
                .expect("imitation")
                .0;
        }
        true
    }

    /// Waits until the service is done with the step, or `deadline` passes: every imitation is idle, no
    /// request is being handled, and the service has sent nothing new for a moment (ADR 0037). Whether it
    /// was done.
    pub fn settle(&self, deadline: Instant) -> bool {
        let _timer = pbt_runtime::timing::start("wait.imitations");
        loop {
            let now = Instant::now();
            let mut wait = None;
            // Why it waits, for `PBT_TIMINGS`.
            let mut why = "wait.imitations: quiet";
            for (i, h) in self.hosts.iter().enumerate() {
                let inner = h.shared.inner.lock().expect("imitation");
                if inner.busy > 0 || !(inner.instance.idle() || self.consumed(i, inner.held.len()))
                {
                    why = if inner.busy > 0 {
                        "wait.imitations: busy"
                    } else {
                        "wait.imitations: not idle"
                    };
                    wait = Some(Duration::from_millis(2));
                    break;
                }
                let quiet = inner.last_activity + self.quiet;
                if quiet > now {
                    wait = Some(wait.map_or(quiet - now, |w: Duration| w.max(quiet - now)));
                }
            }
            let Some(wait) = wait else {
                return true;
            };
            if now >= deadline {
                return false;
            }
            pbt_runtime::timing::time(why, || {
                thread::sleep(wait.min(deadline - now).max(Duration::from_millis(1)))
            });
        }
    }

    /// A copy of each imitation's state.
    pub fn snapshot(&self) -> Vec<Box<dyn Instance>> {
        self.hosts
            .iter()
            .map(|h| {
                h.shared
                    .inner
                    .lock()
                    .expect("imitation")
                    .instance
                    .clone_box()
            })
            .collect()
    }

    /// What the service did to each imitation since the last call, by the imitation's index.
    pub fn observations(&self) -> Vec<(usize, Observed)> {
        let mut out = Vec::new();
        for (i, h) in self.hosts.iter().enumerate() {
            let mut inner = h.shared.inner.lock().expect("imitation");
            out.extend(inner.instance.observations().into_iter().map(|o| (i, o)));
        }
        out
    }

    /// Why each TLS handshake that failed since the last call did, by the imitation's index.
    pub fn handshakes(&self) -> Vec<(usize, String)> {
        let mut out = Vec::new();
        for (i, h) in self.hosts.iter().enumerate() {
            let mut inner = h.shared.inner.lock().expect("imitation");
            out.extend(inner.handshakes.drain(..).map(|u| (i, u)));
        }
        out
    }

    /// The requests outside what the imitations implement since the last call, by the imitation's index.
    pub fn unsupported(&self) -> Vec<(usize, String)> {
        let mut out = Vec::new();
        for (i, h) in self.hosts.iter().enumerate() {
            let mut inner = h.shared.inner.lock().expect("imitation");
            out.extend(inner.unsupported.drain(..).map(|u| (i, u)));
        }
        out
    }
}

impl Drop for Infra {
    fn drop(&mut self) {
        for h in &self.hosts {
            h.stop.store(true, Ordering::SeqCst);
            // Held connections close when their answer can no longer come, and sessions when nothing more
            // can be sent on them.
            let mut inner = h.shared.inner.lock().expect("imitation");
            inner.held.clear();
            inner.sessions.clear();
        }
    }
}

/// A dependency's imitation at the start of a test case.
pub fn create(d: &DependencyDef) -> Result<Box<dyn Instance>, String> {
    // A dependency imitated from its specification (ADR 0031).
    if let Some(spec) = &d.spec {
        return Ok(Box::new(crate::interpret::SpecImitation::new(Arc::clone(
            spec,
        ))?));
    }
    crate::imitation::imitation(&d.imitation)
        .expect("checked: a known imitation")
        .create(&d.at(), &d.settings, &d.resources)
}

fn route(inner: &mut Inner, answers: Vec<(u64, Answer)>) {
    for (id, answer) in answers {
        if let Some(tx) = inner.held.remove(&id) {
            let _ = tx.send(answer);
        }
    }
}

/// The resources of a dependency that are entry points (ADR 0048).
pub fn entry_points(d: &DependencyDef) -> Vec<String> {
    // A dependency imitated from its specification is reached at its port, by the services and by the
    // specification's request lines (ADR 0031).
    if let Some(spec) = &d.spec {
        return spec.ports.iter().map(|(e, _)| e.clone()).collect();
    }
    let decl = crate::imitation::imitation(&d.imitation)
        .expect("checked: a known imitation")
        .declaration();
    d.resources
        .iter()
        .filter(|r| decl.resource(&r.kind).is_some_and(|k| k.entry))
        .map(|r| r.name.clone())
        .collect()
}

/// Every imitation's state, by its dependency's name, for the calls between them (ADR 0048), once all
/// have started.
type Peers = Arc<OnceLock<Vec<(String, Arc<Shared>)>>>;

/// One listener of an imitation: its own address, or one of its entry points for one kind of client.
struct Serving {
    listener: TcpListener,
    entry: Option<String>,
    client: Client,
    tls: Option<pbt_tls::Server>,
    shared: Arc<Shared>,
    invoker: Arc<Invoker>,
    peers: Peers,
    stop: Arc<AtomicBool>,
}

/// What a connection was made to.
#[derive(Clone)]
struct Reached {
    entry: Option<String>,
    client: Client,
    shared: Arc<Shared>,
    invoker: Arc<Invoker>,
    peers: Peers,
    stop: Arc<AtomicBool>,
}

fn accept(serving: Serving) {
    let Serving {
        listener,
        entry,
        client,
        tls,
        shared,
        invoker,
        peers,
        stop,
    } = serving;
    let reached = Reached {
        entry,
        client,
        shared: Arc::clone(&shared),
        invoker,
        peers,
        stop: Arc::clone(&stop),
    };
    while !stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, _)) => {
                let shared = Arc::clone(&shared);
                let reached = reached.clone();
                let tls = tls.clone();
                thread::spawn(move || {
                    if stream.set_nonblocking(false).is_err() {
                        return;
                    }
                    let Some(tls) = tls else {
                        let _ = serve(stream, false, &reached);
                        return;
                    };
                    match tls.accept(stream) {
                        Ok(stream) => {
                            let _ = serve(stream, true, &reached);
                        }
                        // Closed before it began, as a client that only checks it can connect does.
                        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {}
                        Err(e) => {
                            let mut inner = shared.inner.lock().expect("imitation");
                            inner.last_activity = Instant::now();
                            inner.handshakes.push(e.to_string());
                        }
                    }
                });
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(2));
            }
            Err(_) => return,
        }
    }
}

/// A connection to an imitation: plain, or TLS once the handshake is done (ADR 0049).
trait Connection: Read + Write {
    /// Closes the writing side once the answer is written.
    fn close(&mut self) -> io::Result<()>;

    /// How long a read waits.
    fn set_timeout(&mut self, timeout: Option<Duration>) -> io::Result<()>;
}

impl Connection for TcpStream {
    fn close(&mut self) -> io::Result<()> {
        self.shutdown(std::net::Shutdown::Write)
    }

    fn set_timeout(&mut self, timeout: Option<Duration>) -> io::Result<()> {
        self.set_read_timeout(timeout)
    }
}

impl Connection for pbt_tls::TlsStream {
    fn close(&mut self) -> io::Result<()> {
        pbt_tls::TlsStream::close(self)
    }

    fn set_timeout(&mut self, timeout: Option<Duration>) -> io::Result<()> {
        self.set_read_timeout(timeout)
    }
}

/// Runs the invocations `handled` asks for, one after another, while the request `id` is held, and gives
/// what the imitation does in the end. An invocation counts as work until the function is done, even past
/// the imitation's wait (ADR 0048).
fn invocations<'a>(
    reached: &'a Reached,
    mut inner: MutexGuard<'a, Inner>,
    id: u64,
    mut handled: Handled,
) -> (MutexGuard<'a, Inner>, Handled) {
    let shared = &*reached.shared;
    loop {
        match handled {
            Handled::Invoke {
                function,
                payload,
                wait,
            } => {
                inner.busy += 1;
                drop(inner);
                let (tx, rx) = mpsc::channel();
                {
                    let (reached, function) = (reached.clone(), function.clone());
                    thread::spawn(move || {
                        let invoked = reached.invoker.invoke(&function, &payload);
                        let _ = tx.send(invoked);
                        let mut inner = reached.shared.inner.lock().expect("imitation");
                        inner.busy -= 1;
                        inner.last_activity = Instant::now();
                        reached.shared.changed.notify_all();
                    });
                }
                let invoked = rx
                    .recv_timeout(Duration::from_millis(wait.max(0) as u64))
                    .unwrap_or(Invoked::Late);
                inner = shared.inner.lock().expect("imitation");
                let now = inner.now;
                let (instance, mut c) = inner.parts();
                handled = instance.resume(now, id, invoked, &mut c);
            }
            Handled::Call {
                dependency,
                resource,
                operation,
                fields,
            } => {
                // The imitation's own state is let go of first, so that two imitations may call each other.
                inner.busy += 1;
                drop(inner);
                let result = call(reached, &dependency, &resource, &operation, &fields);
                inner = shared.inner.lock().expect("imitation");
                inner.busy -= 1;
                let now = inner.now;
                let (instance, mut c) = inner.parts();
                handled = instance.called(now, id, result, &mut c);
            }
            other => {
                handled = other;
                break;
            }
        }
        inner.send();
        shared.changed.notify_all();
    }
    (inner, handled)
}

/// Reads one request on a connection and answers it. Every answer closes its connection
/// (`Connection: close`), as the framework's own requests do.
fn serve(mut stream: impl Connection, secure: bool, reached: &Reached) -> io::Result<()> {
    let shared = &*reached.shared;
    let mut buf = Vec::new();
    {
        let end = loop {
            if let Some(end) = pbt_http::request_end(&buf, false) {
                break end;
            }
            let mut chunk = [0; 8192];
            let n = stream.read(&mut chunk)?;
            if n == 0 {
                return Ok(());
            }
            buf.extend_from_slice(&chunk[..n]);
        };
        let raw: Vec<u8> = buf.drain(..end).collect();
        let parsed = pbt_http::parse_request(&raw)?;
        let request = Request {
            method: parsed.method,
            path: parsed.path,
            headers: parsed.headers,
            body: parsed.body,
            secure,
            entry: reached.entry.clone(),
            client: reached.client,
        };
        let host = request.header("Host").unwrap_or_default().to_string();
        let held: Receiver<Answer>;
        {
            let mut inner = shared.inner.lock().expect("imitation");
            inner.busy += 1;
            let id = inner.next_id;
            inner.next_id += 1;
            let now = inner.now;
            let (instance, mut c) = inner.parts();
            let handled = instance.handle(now, id, &host, &request, &mut c);
            inner.send();
            inner.busy -= 1;
            shared.changed.notify_all();
            let (mut inner, handled) = invocations(reached, inner, id, handled);
            // Once the test case is over, nothing will answer a held request or send on a session: its
            // imitation has let go of those it held. Under the lock, so that one held just before is among
            // them (`Drop for Infra`).
            if matches!(handled, Handled::Held | Handled::Upgrade { .. })
                && reached.stop.load(Ordering::SeqCst)
            {
                return Ok(());
            }
            match handled {
                Handled::Answer { answer, poll } => {
                    if !poll {
                        inner.last_activity = Instant::now();
                    }
                    drop(inner);
                    return write(&mut stream, &answer);
                }
                Handled::Unsupported(what) => {
                    inner.last_activity = Instant::now();
                    inner.unsupported.push(what.clone());
                    drop(inner);
                    return write(&mut stream, &not_imitated(&what));
                }
                Handled::Held => {
                    let (tx, rx) = mpsc::channel();
                    inner.held.insert(id, tx);
                    inner.last_activity = Instant::now();
                    held = rx;
                }
                Handled::Upgrade { headers } => {
                    let (tx, rx) = mpsc::channel();
                    inner.sessions.insert(id, tx);
                    inner.last_activity = Instant::now();
                    drop(inner);
                    let key = request.header("Sec-WebSocket-Key").unwrap_or_default();
                    stream.write_all(&websocket::accept(key, &headers))?;
                    stream.flush()?;
                    hold(stream, id, rx, reached);
                    return Ok(());
                }
                Handled::Done => {
                    let what = format!(
                        "{} {}, which the imitation left unanswered",
                        request.method, request.path
                    );
                    inner.unsupported.push(what.clone());
                    drop(inner);
                    return write(&mut stream, &not_imitated(&what));
                }
                Handled::Invoke { .. } | Handled::Call { .. } => unreachable!("done above"),
            }
        }
        match held.recv() {
            Ok(answer) => write(&mut stream, &answer),
            // The test case is over.
            Err(_) => Ok(()),
        }
    }
}

/// Performs an operation of another imitation for one that asked for it while handling a request
/// (ADR 0048): its result fields, or why it was refused.
fn call(
    reached: &Reached,
    dependency: &str,
    resource: &str,
    operation: &str,
    fields: &[(String, Val)],
) -> Result<Vec<(String, Val)>, String> {
    let target = reached
        .peers
        .get()
        .and_then(|peers| peers.iter().find(|(name, _)| name == dependency))
        .map(|(_, shared)| Arc::clone(shared))
        .ok_or_else(|| format!("`{dependency}` is not a dependency"))?;
    let mut inner = target.inner.lock().expect("imitation");
    let now = inner.now;
    let (instance, mut c) = inner.parts();
    let performed = instance.perform(now, operation, resource, fields, &mut c);
    let result = match performed {
        Ok(mut performed) => {
            route(&mut inner, std::mem::take(&mut performed.answers));
            Ok(performed.results)
        }
        Err(Refusal::Mistake(why) | Refusal::Refused(why)) => Err(why),
    };
    inner.send();
    target.changed.notify_all();
    result
}

/// The answer to a request outside what the imitation implements (ADR 0037).
fn not_imitated(what: &str) -> Answer {
    Answer {
        status: 501,
        headers: vec![("Content-Type".into(), "text/plain".into())],
        body: format!("not imitated: {what}").into_bytes(),
    }
}

/// How long a read of a session waits before it looks for something to send.
const POLL: Duration = Duration::from_millis(5);

/// Holds session `session` on `stream` until it ends or the test case does (ADR 0048): passes each message
/// the client sends to the imitation, sends what the imitation sends, and tells the imitation of the end.
fn hold(
    mut stream: impl Connection,
    session: SessionId,
    rx: Receiver<Outgoing>,
    reached: &Reached,
) {
    let mut socket = WebSocket::accepted();
    if stream.set_timeout(Some(POLL)).is_err() {
        end(reached, session, Ending::Client { code: None });
        return;
    }
    let mut buf = [0; 8192];
    while !reached.stop.load(Ordering::SeqCst) {
        loop {
            let bytes = match rx.try_recv() {
                Ok(Outgoing::Text(t)) => socket.text(&t),
                Ok(Outgoing::Binary(b)) => socket.binary(&b),
                Ok(Outgoing::Close { code, reason }) => {
                    let _ = stream.write_all(&socket.close(code, &reason));
                    let _ = stream.close();
                    end(reached, session, Ending::Imitation);
                    return;
                }
                Err(mpsc::TryRecvError::Empty) => break,
                // The test case is over.
                Err(mpsc::TryRecvError::Disconnected) => return,
            };
            if stream.write_all(&bytes).is_err() {
                end(reached, session, Ending::Client { code: None });
                return;
            }
        }
        let frames = match stream.read(&mut buf) {
            Ok(0) => {
                end(reached, session, Ending::Client { code: None });
                return;
            }
            Ok(n) => socket.read(&buf[..n]),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                continue;
            }
            Err(_) => {
                end(reached, session, Ending::Client { code: None });
                return;
            }
        };
        for frame in frames {
            match frame {
                Frame::Text(t) => message(reached, session, Incoming::Text(t)),
                Frame::Binary(b) => message(reached, session, Incoming::Binary(b)),
                Frame::Send(bytes) => {
                    let _ = stream.write_all(&bytes);
                }
                Frame::Close { code, .. } => {
                    let _ = stream.write_all(&socket.close(code.unwrap_or(1000), ""));
                    let _ = stream.close();
                    end(reached, session, Ending::Client { code });
                    return;
                }
                Frame::Broken(_) | Frame::Upgraded | Frame::Refused { .. } => {
                    end(reached, session, Ending::Client { code: None });
                    return;
                }
            }
        }
    }
}

/// Passes a message on a session to the imitation, apart from the connection, so that what the imitation
/// sends meanwhile, such as what a function it invoked posts, is sent at once.
fn message(reached: &Reached, session: SessionId, m: Incoming) {
    on_session(reached, false, move |instance, now, id, c| {
        instance.message(now, id, session, m, c)
    });
}

/// Tells the imitation that a session has ended. It no longer hears what is sent on it.
fn end(reached: &Reached, session: SessionId, ending: Ending) {
    on_session(reached, true, move |instance, now, id, c| {
        instance.ended(now, id, session, ending, c)
    });
}

/// Makes a call about a session on the imitation, with a new request id, and runs the invocations it asks
/// for. It counts as work from now until it is done; an end counts as one at once.
fn on_session(
    reached: &Reached,
    ends: bool,
    call: impl FnOnce(&mut dyn Instance, i64, u64, &mut dyn Chooser) -> Handled + Send + 'static,
) {
    let id = {
        let mut inner = reached.shared.inner.lock().expect("imitation");
        inner.busy += 1;
        inner.last_activity = Instant::now();
        if ends {
            inner.ended += 1;
        }
        let id = inner.next_id;
        inner.next_id += 1;
        reached.shared.changed.notify_all();
        id
    };
    let reached = reached.clone();
    thread::spawn(move || {
        let shared = &*reached.shared;
        let mut inner = shared.inner.lock().expect("imitation");
        let now = inner.now;
        let (instance, mut c) = inner.parts();
        let handled = call(instance, now, id, &mut c);
        inner.send();
        let (mut inner, handled) = invocations(&reached, inner, id, handled);
        match handled {
            Handled::Done | Handled::Answer { .. } => {}
            Handled::Unsupported(what) => inner.unsupported.push(what),
            other => inner.unsupported.push(format!(
                "a session's message or end, answered with {other:?}"
            )),
        }
        inner.busy -= 1;
        inner.last_activity = Instant::now();
        shared.changed.notify_all();
    });
}

fn write(stream: &mut impl Connection, answer: &Answer) -> io::Result<()> {
    let bytes = pbt_http::encode_response(
        answer.status,
        reason(answer.status),
        &answer.headers,
        &answer.body,
    );
    stream.write_all(&bytes)?;
    stream.flush()?;
    let _ = stream.close();
    Ok(())
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        201 => "Created",
        204 => "No Content",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "",
    }
}

/// The address the service is given for each dependency, by name: where it listens on the host.
pub fn addresses(infra: &Infra, dependencies: &[DependencyDef]) -> BTreeMap<String, String> {
    dependencies
        .iter()
        .enumerate()
        .map(|(i, d)| (d.name.clone(), infra.addr(i).to_string()))
        .collect()
}
