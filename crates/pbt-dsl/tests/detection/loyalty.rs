//! In-memory fakes of the loyalty corpus entry's three services (corpus/loyalty/SPEC.md), with its planted
//! bugs, run against the framework's own imitations of EventBridge and SQS. They follow the Go services
//! branch for branch, so that a test case fails here where it fails against the real ones, and shrinking
//! can be measured over many seeds in minutes rather than in a VM.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use pbt_dsl::{Ports, Spec};
use pbt_lambda::{Environment, Function, FunctionLaunch, Outcome};
use pbt_runner::Sut;
use serde_json::{Value as Json, json};

use crate::common::{Fake, Handler};

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub enum Bug {
    #[default]
    None,
    ParcelsOverTen,
    CountNotSet,
    AwardPerDelivery,
    RefundBeforeAward,
    ErrorSwallowed,
    ExpiryFromNow,
}

/// The ports of one test case: the imitations started for it, `orders` and `ledger` at their ports, and
/// `loyalty` as the target of the bus's `outcomes` rule.
pub fn ports(spec: &Spec, bug: Bug) -> Ports {
    let mut infra = spec
        .start_infra()
        .expect("the imitations start")
        .expect("loyalty has imitated dependencies");
    // The fakes answer at once, and the consumer polls again within a millisecond.
    infra.set_quiet(Duration::from_millis(3));
    let addresses = spec.dependency_addresses(&infra);
    let ledger = Ledger::default();
    let clock = Arc::new(AtomicI64::new(0));
    let orders = Orders::start(bug, &addresses["eventbridge"], &addresses["sqs"]);
    let suts: BTreeMap<String, Box<dyn Sut>> = BTreeMap::from([
        ("orders".to_string(), Box::new(Fake(orders)) as Box<dyn Sut>),
        ("ledger".to_string(), Box::new(Fake(ledger.clone()))),
        (
            "loyalty".to_string(),
            Box::new(Fake(Clock(Arc::clone(&clock)))),
        ),
    ]);
    let mut ports = spec.ports_of(suts, Some(infra));
    let launch = FunctionLaunch {
        name: "loyalty".into(),
        argv: Vec::new(),
        cwd: ".".into(),
        env: Vec::new(),
        timeout: Duration::from_secs(2),
        handler: None,
        region: "eu-west-1".into(),
        memory_mib: 128,
        ready_timeout: Duration::from_secs(1),
    };
    let environment = {
        let (ledger, clock) = (ledger.clone(), Arc::clone(&clock));
        move || Loyalty {
            bug,
            ledger: ledger.clone(),
            clock: Arc::clone(&clock),
            seen: BTreeMap::new(),
        }
    };
    let first = Box::new(environment());
    let start: pbt_lambda::Start =
        Box::new(move |_| Ok(Box::new(environment()) as Box<dyn Environment>));
    let function = Arc::new(Function::with_environment(launch, first, start));
    spec.add_function(&mut ports, "loyalty", function, Vec::new());
    ports
}

/// `loyalty` has no port; it is given the test case's clock, which `expiry-from-now` reads.
#[derive(Clone)]
struct Clock(Arc<AtomicI64>);

impl Handler for Clock {
    fn respond(&self, _: &str, _: &str, _: &str) -> (u16, String) {
        (404, String::new())
    }

    fn set_clock(&self, unix_ms: i64) {
        self.0.store(unix_ms, Ordering::SeqCst);
    }
}

fn error(status: u16, code: &str) -> (u16, String) {
    (status, json!({ "error": code }).to_string())
}

/// An id of an order, a customer or a parcel: 1 to 32 of `A-Z a-z 0-9 _ -`.
fn is_id(s: &str, most: usize) -> bool {
    (1..=most).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

// --- ledger -------------------------------------------------------------------------------------------

#[derive(Clone, Default)]
struct Ledger(Arc<Mutex<LedgerState>>);

#[derive(Default)]
struct LedgerState {
    balances: BTreeMap<String, i64>,
    entries: BTreeMap<String, Json>,
}

impl Ledger {
    /// `POST /entries` with `entry`.
    fn record(&self, entry: Json) -> (u16, Json) {
        let mut s = self.0.lock().unwrap();
        let id = entry["id"].as_str().unwrap_or_default().to_string();
        let customer = entry["customer"].as_str().unwrap_or_default().to_string();
        if !is_id(&id, 64) || !is_id(&customer, 32) || !entry["points"].is_i64() {
            return (400, json!({"error": "invalid_entry"}));
        }
        if let Some(seen) = s.entries.get(&id) {
            return (200, seen.clone());
        }
        let Some(balance) = s.balances.get_mut(&customer) else {
            return (409, json!({"error": "not_enrolled"}));
        };
        *balance += entry["points"].as_i64().unwrap();
        s.entries.insert(id, entry.clone());
        (201, entry)
    }

    fn exists(&self, id: &str) -> bool {
        self.0.lock().unwrap().entries.contains_key(id)
    }
}

impl Handler for Ledger {
    fn respond(&self, method: &str, path: &str, body: &str) -> (u16, String) {
        let customer =
            |s: &LedgerState, c: &str| json!({"customer": c, "balance": s.balances[c]}).to_string();
        if let Some(c) = path.strip_prefix("/customers/") {
            let mut s = self.0.lock().unwrap();
            return match method {
                "PUT" if !is_id(c, 32) => error(400, "invalid_customer"),
                "PUT" => {
                    s.balances.entry(c.to_string()).or_insert(0);
                    (200, customer(&s, c))
                }
                "GET" if s.balances.contains_key(c) => (200, customer(&s, c)),
                "GET" => error(404, "not_found"),
                _ => error(405, "method_not_allowed"),
            };
        }
        if path == "/entries" && method == "POST" {
            let Ok(entry) = serde_json::from_str::<Json>(body) else {
                return error(400, "invalid_entry");
            };
            let (status, body) = self.record(entry);
            return (status, body.to_string());
        }
        if let Some(id) = path.strip_prefix("/entries/")
            && method == "GET"
        {
            let s = self.0.lock().unwrap();
            return match s.entries.get(id) {
                Some(e) => (200, e.to_string()),
                None => error(404, "not_found"),
            };
        }
        error(404, "not_found")
    }
}

// --- loyalty ------------------------------------------------------------------------------------------

/// How long an award lasts, in seconds.
const LIFETIME: i64 = 365 * 24 * 3600;

/// One execution environment of the function.
struct Loyalty {
    bug: Bug,
    ledger: Ledger,
    clock: Arc<AtomicI64>,
    /// How many times this environment has been invoked with each order delivered (`award-per-delivery`).
    seen: BTreeMap<String, u32>,
}

/// The invocation failed because the customer is not enrolled, so that Lambda retries it.
struct NotEnrolled;

impl Loyalty {
    fn record(&self, entry: Json) -> Result<(), NotEnrolled> {
        match self.ledger.record(entry).0 {
            409 if self.bug == Bug::ErrorSwallowed => Ok(()),
            409 => Err(NotEnrolled),
            _ => Ok(()),
        }
    }

    fn award(
        &mut self,
        order: &str,
        customer: &str,
        total: i64,
        at: i64,
    ) -> Result<(), NotEnrolled> {
        let mut id = format!("award-{order}");
        if self.bug == Bug::AwardPerDelivery {
            let n = self.seen.entry(order.to_string()).or_insert(0);
            *n += 1;
            if *n > 1 {
                id = format!("{id}-{n}");
            }
        }
        if self.ledger.exists(&id) || self.ledger.exists(&format!("revoke-{order}")) {
            return Ok(());
        }
        let at = if self.bug == Bug::ExpiryFromNow {
            self.clock.load(Ordering::SeqCst).div_euclid(1000)
        } else {
            at
        };
        self.record(json!({
            "id": id,
            "customer": customer,
            "points": total,
            "expires_at": at + LIFETIME,
        }))
    }

    fn revoke(&self, order: &str, customer: &str, total: i64) -> Result<(), NotEnrolled> {
        let id = format!("revoke-{order}");
        if self.ledger.exists(&id) {
            return Ok(());
        }
        let points = if self.ledger.exists(&format!("award-{order}")) {
            -total
        } else if self.bug == Bug::RefundBeforeAward {
            return Ok(());
        } else {
            0
        };
        self.record(json!({"id": id, "customer": customer, "points": points}))
    }
}

impl Environment for Loyalty {
    fn invoke(&mut self, _id: &str, payload: &[u8], _timeout: Duration) -> Outcome {
        let ok = Outcome::Response(b"null".to_vec());
        let Ok(event) = serde_json::from_slice::<Json>(payload) else {
            return ok;
        };
        let detail = &event["detail"];
        let order = detail["order"].as_str().unwrap_or_default();
        if order.is_empty() {
            return ok;
        }
        let customer = detail["customer"].as_str().unwrap_or_default();
        let total = detail["total"].as_i64().unwrap_or_default();
        let result = match event["detail-type"].as_str() {
            Some("OrderDelivered") => {
                let at = event["time"].as_str().and_then(unix_seconds).unwrap_or(0);
                self.award(order, customer, total, at)
            }
            Some("OrderRefunded") => self.revoke(order, customer, total),
            _ => Ok(()),
        };
        match result {
            Ok(()) => ok,
            Err(NotEnrolled) => Outcome::Error(
                br#"{"errorMessage":"the customer is not enrolled","errorType":"errorString"}"#
                    .to_vec(),
            ),
        }
    }
}

/// Seconds since the Unix epoch of a time as EventBridge writes it, such as `2030-01-01T00:00:00Z`.
fn unix_seconds(time: &str) -> Option<i64> {
    let (date, clock) = time.strip_suffix('Z')?.split_once('T')?;
    let mut d = date.split('-').map(|p| p.parse::<i64>());
    let (y, m, day) = (d.next()?.ok()?, d.next()?.ok()?, d.next()?.ok()?);
    let mut c = clock.split(':').map(|p| p.parse::<i64>());
    let (h, min, s) = (c.next()?.ok()?, c.next()?.ok()?, c.next()?.ok()?);
    // Days since the epoch of a date in the proleptic Gregorian calendar (Howard Hinnant's algorithm).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + h * 3600 + min * 60 + s)
}

// --- orders -------------------------------------------------------------------------------------------

/// At most this many entries in one `PutEvents`.
const MAX_PUT_ENTRIES: usize = 10;

#[derive(Clone)]
struct Orders {
    shared: Arc<OrdersShared>,
    /// Stops the inbox's consumer once the service is dropped.
    _stop: Arc<StopOnDrop>,
}

struct OrdersShared {
    bug: Bug,
    eventbridge: String,
    sqs: String,
    orders: Mutex<BTreeMap<String, Order>>,
}

struct Order {
    customer: String,
    total: i64,
    parcels: Vec<String>,
    status: &'static str,
    arrived: BTreeSet<String>,
    deliveries: usize,
}

struct StopOnDrop(Arc<AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

impl Orders {
    fn start(bug: Bug, eventbridge: &str, sqs: &str) -> Orders {
        let shared = Arc::new(OrdersShared {
            bug,
            eventbridge: eventbridge.to_string(),
            sqs: sqs.to_string(),
            orders: Mutex::new(BTreeMap::new()),
        });
        let stop = Arc::new(AtomicBool::new(false));
        {
            let (shared, stop) = (Arc::clone(&shared), Arc::clone(&stop));
            std::thread::spawn(move || consume(&shared, &stop));
        }
        Orders {
            shared,
            _stop: Arc::new(StopOnDrop(stop)),
        }
    }
}

impl OrdersShared {
    /// Puts `events` on the bus, ten at a time, each `(detail type, detail)`. Whether every entry was put.
    fn put(&self, events: &[(&str, Json)]) -> bool {
        let batch = if self.bug == Bug::ParcelsOverTen {
            events.len()
        } else {
            MAX_PUT_ENTRIES
        };
        for chunk in events.chunks(batch.max(1)) {
            let entries: Vec<Json> = chunk
                .iter()
                .map(|(detail_type, detail)| {
                    json!({
                        "EventBusName": "shop",
                        "Source": "shop.orders",
                        "DetailType": detail_type,
                        "Detail": detail.to_string(),
                    })
                })
                .collect();
            let answer = aws(
                &self.eventbridge,
                "AWSEvents.PutEvents",
                "application/x-amz-json-1.1",
                &json!({ "Entries": entries }),
                None,
            );
            if self.bug == Bug::ParcelsOverTen {
                continue;
            }
            match answer {
                Ok((200, body)) if body["FailedEntryCount"].as_i64().unwrap_or(0) == 0 => {}
                _ => return false,
            }
        }
        true
    }

    fn outcome(id: &str, o: &Order) -> Json {
        json!({"order": id, "customer": o.customer, "total": o.total})
    }

    /// A message from the inbox. Whether it is to be deleted: not when its order's event could not be put.
    fn arrival(&self, body: &str) -> bool {
        let Ok(m) = serde_json::from_str::<Json>(body) else {
            return true;
        };
        let (Some(id), Some(parcel)) = (m["order"].as_str(), m["parcel"].as_str()) else {
            return true;
        };
        let mut orders = self.orders.lock().unwrap();
        let Some(o) = orders.get_mut(id) else {
            return true;
        };
        if o.status != "dispatched" || !o.parcels.iter().any(|p| p == parcel) {
            return true;
        }
        if self.bug == Bug::CountNotSet {
            o.deliveries += 1;
            if o.deliveries < o.parcels.len() {
                return true;
            }
        } else {
            if o.arrived.contains(parcel) {
                return true;
            }
            if o.arrived.len() + 1 < o.parcels.len() {
                o.arrived.insert(parcel.to_string());
                return true;
            }
        }
        if !self.put(&[("OrderDelivered", Self::outcome(id, o))]) {
            if self.bug == Bug::CountNotSet {
                o.deliveries -= 1;
            }
            return false;
        }
        o.arrived.insert(parcel.to_string());
        o.status = "delivered";
        true
    }
}

/// Long-polls the inbox, applies each message, and deletes those it applied, until `stop`.
fn consume(s: &OrdersShared, stop: &AtomicBool) {
    let queue = format!("http://{}/000000000000/orders-inbox", s.sqs);
    while !stop.load(Ordering::SeqCst) {
        let received = aws(
            &s.sqs,
            "AmazonSQS.ReceiveMessage",
            "application/x-amz-json-1.0",
            &json!({"QueueUrl": queue, "MaxNumberOfMessages": 10, "WaitTimeSeconds": 20}),
            Some(Duration::from_millis(10)),
        );
        let messages = match received {
            Ok((200, body)) => body["Messages"].as_array().cloned().unwrap_or_default(),
            Err(e)
                if e.kind() == io::ErrorKind::WouldBlock || e.kind() == io::ErrorKind::TimedOut =>
            {
                // Still held: look at `stop` and wait on. The imitation answers the request it holds.
                continue;
            }
            _ => {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
        };
        for m in messages {
            if s.arrival(m["Body"].as_str().unwrap_or_default()) {
                let _ = aws(
                    &s.sqs,
                    "AmazonSQS.DeleteMessage",
                    "application/x-amz-json-1.0",
                    &json!({"QueueUrl": queue, "ReceiptHandle": m["ReceiptHandle"]}),
                    None,
                );
            }
        }
    }
}

impl Handler for Orders {
    fn respond(&self, method: &str, path: &str, body: &str) -> (u16, String) {
        let s = &self.shared;
        let Some(rest) = path.strip_prefix("/orders/") else {
            return error(404, "not_found");
        };
        if let Some(id) = rest.strip_suffix("/refund") {
            if method != "POST" {
                return error(405, "method_not_allowed");
            }
            let mut orders = s.orders.lock().unwrap();
            let Some(o) = orders.get_mut(id) else {
                return error(404, "not_found");
            };
            if o.status != "delivered" {
                return error(409, "not_delivered");
            }
            if !s.put(&[("OrderRefunded", OrdersShared::outcome(id, o))]) {
                return error(503, "unavailable");
            }
            o.status = "refunded";
            return (200, json!({"id": id, "status": o.status}).to_string());
        }
        let id = rest;
        match method {
            "GET" => match s.orders.lock().unwrap().get(id) {
                Some(o) => (200, json!({"id": id, "status": o.status}).to_string()),
                None => error(404, "not_found"),
            },
            "PUT" => {
                let Ok(o) = serde_json::from_str::<Json>(body) else {
                    return error(400, "invalid_order");
                };
                let customer = o["customer"].as_str().unwrap_or_default();
                let parcels: Vec<String> = o["parcels"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|p| p.as_str().map(String::from))
                            .collect()
                    })
                    .unwrap_or_default();
                let distinct = parcels.iter().collect::<BTreeSet<_>>().len() == parcels.len();
                let total = o["total"].as_i64().unwrap_or(0);
                if !is_id(id, 32)
                    || !is_id(customer, 32)
                    || total < 1
                    || !(1..=20).contains(&parcels.len())
                    || !distinct
                    || !parcels.iter().all(|p| is_id(p, 32))
                {
                    return error(400, "invalid_order");
                }
                let mut orders = s.orders.lock().unwrap();
                if orders.contains_key(id) {
                    return error(409, "exists");
                }
                let dispatched: Vec<(&str, Json)> = parcels
                    .iter()
                    .map(|p| ("ParcelDispatched", json!({"order": id, "parcel": p})))
                    .collect();
                if !s.put(&dispatched) {
                    return error(503, "unavailable");
                }
                orders.insert(
                    id.to_string(),
                    Order {
                        customer: customer.to_string(),
                        total,
                        parcels,
                        status: "dispatched",
                        arrived: BTreeSet::new(),
                        deliveries: 0,
                    },
                );
                (201, json!({"id": id, "status": "dispatched"}).to_string())
            }
            _ => error(405, "method_not_allowed"),
        }
    }
}

/// Calls an AWS JSON API at `addr`, as the SDK does: `target` names the operation. Its status and body.
/// With `timeout`, a read that waits that long fails with `WouldBlock` or `TimedOut`.
fn aws(
    addr: &str,
    target: &str,
    content_type: &str,
    body: &Json,
    timeout: Option<Duration>,
) -> io::Result<(u16, Json)> {
    thread_local! {
        /// The connection of a long poll still held, by address, so that a poll that timed out on the
        /// client's side goes on waiting for the same request's answer rather than sending a new one.
        static HELD: std::cell::RefCell<BTreeMap<String, TcpStream>> = const {
            std::cell::RefCell::new(BTreeMap::new())
        };
    }
    let held = HELD.with(|h| h.borrow_mut().remove(addr));
    let mut stream = match held {
        Some(stream) => stream,
        None => {
            let mut stream = TcpStream::connect(addr)?;
            let body = body.to_string();
            let request = format!(
                "POST / HTTP/1.1\r\nHost: {addr}\r\nX-Amz-Target: {target}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(request.as_bytes())?;
            stream
        }
    };
    stream.set_read_timeout(timeout)?;
    let mut raw = Vec::new();
    let mut buf = [0; 8192];
    loop {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => raw.extend_from_slice(&buf[..n]),
            Err(e)
                if raw.is_empty()
                    && matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
            {
                HELD.with(|h| h.borrow_mut().insert(addr.to_string(), stream));
                return Err(e);
            }
            Err(e) => return Err(e),
        }
        if let Some((head, rest)) = split_head(&raw)
            && let Some(length) = content_length(head)
            && rest.len() >= length
        {
            break;
        }
    }
    abort(&stream);
    let (head, rest) = split_head(&raw).ok_or_else(|| io::Error::other("no response head"))?;
    let status = head
        .split(' ')
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| io::Error::other("no status"))?;
    let body = serde_json::from_slice(rest).unwrap_or(Json::Null);
    Ok((status, body))
}

/// Closes `stream`, once its answer is read, with a reset rather than a FIN, so that neither side keeps the
/// connection in TIME_WAIT. The imitations close every connection after their answer, and many seeds in
/// parallel open thousands of connections a second, more than the ports TIME_WAIT leaves.
fn abort(stream: &TcpStream) {
    use std::os::fd::AsRawFd;
    let linger = libc::linger {
        l_onoff: 1,
        l_linger: 0,
    };
    // SAFETY: a valid socket, and a `linger` of the size given, alive for the call.
    unsafe {
        libc::setsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_LINGER,
            (&linger as *const libc::linger).cast(),
            std::mem::size_of::<libc::linger>() as libc::socklen_t,
        );
    }
}

fn split_head(raw: &[u8]) -> Option<(&str, &[u8])> {
    let at = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    Some((std::str::from_utf8(&raw[..at]).ok()?, &raw[at + 4..]))
}

fn content_length(head: &str) -> Option<usize> {
    head.lines().find_map(|l| {
        let (name, value) = l.split_once(':')?;
        name.eq_ignore_ascii_case("content-length")
            .then(|| value.trim().parse().ok())
            .flatten()
    })
}

#[cfg(test)]
mod tests {
    use super::unix_seconds;

    #[test]
    fn a_time_is_read_in_seconds_since_the_epoch() {
        assert_eq!(unix_seconds("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(unix_seconds("2030-01-01T00:00:00Z"), Some(1_893_456_000));
        assert_eq!(unix_seconds("2000-03-01T12:30:15Z"), Some(951_913_815));
    }
}
