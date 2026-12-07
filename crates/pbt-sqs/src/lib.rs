//! Amazon SQS, imitated (ADR 0037, 0038), over the AWS JSON 1.0 protocol that current AWS SDKs speak. It is
//! written against `pbt-imitation` and nothing else, as a user's imitation would be.
//!
//! Messages reach the service only when the specification delivers them: a receive is held, as a long poll
//! is, until a `deliver` answers it. What the contract leaves open about a delivery is a choice: which
//! message comes first, whether one already deleted is delivered again, and how many come in one receive.
//! What it rules out never happens: a FIFO queue delivers each group in order, one batch in flight at a
//! time, and drops a message whose deduplication id it has seen within five minutes. Visibility timeouts,
//! delays and the end of a long poll follow the service's clock.
//!
//! It accepts any credentials and does not check signatures. Message attributes are `String`s and `Number`s
//! that are 64-bit integers (ADR 0055). Faults, other attributes and dead-letter queues are not imitated yet
//! (ADR 0038).

use std::collections::BTreeMap;

use md5::{Digest, Md5};
use pbt_imitation::{
    Answer, ChoicePoint, Chooser, Declaration, Field, Handled, Imitation, Instance, Observation,
    Observed, Operation, Part, Performed, Refusal, Request, RequestId, Resource, ResourceKind,
    Setting, StateType, Type, Val,
};
use serde_json::{Value as Json, json};

/// How long a FIFO queue remembers a deduplication id.
const DEDUPLICATION_WINDOW: i64 = 5 * 60 * 1000;

/// The most entries in a batch, and the most messages in one receive.
const MAX_BATCH: usize = 10;

/// SQS, as the framework ships it.
pub struct Sqs {
    declaration: Declaration,
}

impl Default for Sqs {
    fn default() -> Self {
        Sqs::new()
    }
}

impl Sqs {
    pub fn new() -> Sqs {
        let setting = |name, ty, default: Option<Val>| Setting {
            name,
            ty,
            default,
            required: false,
        };
        let field = |name, ty, required| Field { name, ty, required };
        Sqs {
            declaration: Declaration {
                name: "sqs",
                adapter: "http",
                handle: "message",
                settings: vec![
                    setting(
                        "account",
                        Type::Text,
                        Some(Val::Text("000000000000".into())),
                    ),
                    setting("region", Type::Text, Some(Val::Text("eu-west-1".into()))),
                ],
                resources: vec![ResourceKind {
                    name: "queue",
                    settings: vec![
                        // By default, the resource's name.
                        setting("name", Type::Text, None),
                        setting("fifo", Type::Bool, Some(Val::Bool(false))),
                        setting(
                            "visibility_timeout",
                            Type::Duration,
                            Some(Val::Duration(30_000)),
                        ),
                        setting("delay", Type::Duration, Some(Val::Duration(0))),
                        setting("receive_wait", Type::Duration, Some(Val::Duration(0))),
                        setting(
                            "maximum_message_size",
                            Type::Integer,
                            Some(Val::Int(262_144)),
                        ),
                        setting(
                            "retention",
                            Type::Duration,
                            Some(Val::Duration(4 * 24 * 3_600_000)),
                        ),
                        setting(
                            "content_based_deduplication",
                            Type::Bool,
                            Some(Val::Bool(false)),
                        ),
                        setting(
                            "deduplication_scope",
                            Type::Text,
                            Some(Val::Text("queue".into())),
                        ),
                    ],
                    state: "the bodies of the messages in the queue, oldest first, those in flight included",
                    state_type: StateType::Bodies,
                    entry: false,
                }],
                operations: vec![
                    Operation {
                        name: "send",
                        head: vec![Part::Binds {
                            name: "message",
                            ty: Type::Handle,
                        }],
                        place: "to",
                        fields: vec![
                            field("body", Type::Body, true),
                            field("group", Type::Text, false),
                            field("deduplication", Type::Text, false),
                            field("attributes", Type::Json, false),
                        ],
                        delivers: false,
                        results: Vec::new(),
                    },
                    Operation {
                        name: "deliver",
                        head: vec![Part::Slot {
                            name: "message",
                            ty: Type::Handle,
                        }],
                        place: "from",
                        fields: Vec::new(),
                        delivers: true,
                        results: vec![field("deleted", Type::Bool, true)],
                    },
                ],
                observations: vec![Observation {
                    name: "send",
                    head: Vec::new(),
                    place: "to",
                    fields: vec![
                        field("body", Type::Body, true),
                        field("group", Type::Text, false),
                        field("deduplication", Type::Text, false),
                        field("attributes", Type::Json, false),
                    ],
                }],
                choice_points: vec![
                    ChoicePoint {
                        name: "redelivery",
                        description: "0: no message delivered again; 1: a message already deleted is delivered again, then which",
                    },
                    ChoicePoint {
                        name: "reordering",
                        description: "which visible message is delivered first: 0 is the oldest",
                    },
                    ChoicePoint {
                        name: "batching",
                        description: "how many more messages come in the same receive: 0 is none",
                    },
                ],
            },
        }
    }
}

impl Imitation for Sqs {
    fn declaration(&self) -> &Declaration {
        &self.declaration
    }

    fn create(
        &self,
        _at: &pbt_imitation::At,
        settings: &[(String, Val)],
        resources: &[Resource],
    ) -> Result<Box<dyn Instance>, String> {
        let text = |settings: &[(String, Val)], name: &str| {
            settings.iter().find_map(|(n, v)| match v {
                Val::Text(s) if n == name => Some(s.clone()),
                _ => None,
            })
        };
        let account = text(settings, "account").unwrap_or_else(|| "000000000000".into());
        let mut queues = BTreeMap::new();
        for r in resources {
            let get = |name: &str| r.settings.iter().find(|(n, _)| n == name).map(|(_, v)| v);
            let millis = |name: &str, default: i64| match get(name) {
                Some(Val::Duration(ms)) => *ms,
                _ => default,
            };
            let flag = |name: &str| matches!(get(name), Some(Val::Bool(true)));
            let name = text(&r.settings, "name").unwrap_or_else(|| r.name.clone());
            let fifo = flag("fifo");
            if fifo != name.ends_with(".fifo") {
                return Err(if fifo {
                    format!("the FIFO queue `{}`'s name must end with `.fifo`", r.name)
                } else {
                    format!(
                        "the queue `{}`'s name ends with `.fifo`, which only a FIFO queue's may; add `fifo = true`",
                        r.name
                    )
                });
            }
            let scope = text(&r.settings, "deduplication_scope").unwrap_or_else(|| "queue".into());
            if !["queue", "message_group"].contains(&scope.as_str()) {
                return Err(format!(
                    "`deduplication_scope` is `queue` or `message_group`, not `{scope}`"
                ));
            }
            queues.insert(
                r.name.clone(),
                Queue {
                    name,
                    fifo,
                    visibility_timeout: millis("visibility_timeout", 30_000),
                    delay: millis("delay", 0),
                    receive_wait: millis("receive_wait", 0),
                    maximum_message_size: match get("maximum_message_size") {
                        Some(Val::Int(n)) => *n as usize,
                        _ => 262_144,
                    },
                    content_based_deduplication: flag("content_based_deduplication"),
                    group_scope: scope == "message_group",
                    deduplication: BTreeMap::new(),
                    pending: Vec::new(),
                },
            );
        }
        Ok(Box::new(State {
            account,
            now: 0,
            queues,
            messages: Vec::new(),
            held: Vec::new(),
            observations: Vec::new(),
            sequence: 0,
        }))
    }
}

#[derive(Debug, Clone)]
struct Queue {
    /// Its name in SQS, which its URL ends with.
    name: String,
    fifo: bool,
    visibility_timeout: i64,
    delay: i64,
    receive_wait: i64,
    maximum_message_size: usize,
    content_based_deduplication: bool,
    group_scope: bool,
    /// Deduplication ids seen, with the message they were first seen on and when they are forgotten.
    deduplication: BTreeMap<(Option<String>, String), (usize, i64)>,
    /// Messages a delivery chose, waiting for the service's next receives, which get them in order, as
    /// many as each asks for.
    pending: Vec<usize>,
}

#[derive(Debug, Clone)]
struct Message {
    /// The queue, by the specification's name for it.
    queue: String,
    body: String,
    attributes: Attributes,
    group: Option<String>,
    deduplication: Option<String>,
    sequence: u64,
    sent: i64,
    /// When it is visible: after its delay, or after its visibility timeout once received.
    visible: i64,
    received: u32,
    first_received: Option<i64>,
    /// Receipt handles, one per receive; a delete with any of them deletes the message.
    receipts: Vec<String>,
    deleted: bool,
}

impl Message {
    fn message_id(&self, index: usize) -> String {
        format!("00000000-0000-4000-8000-{index:012}")
    }
}

#[derive(Debug, Clone)]
struct Held {
    id: RequestId,
    queue: String,
    max: usize,
    /// When the long poll ends with nothing.
    until: i64,
    visibility: Option<i64>,
    attributes: Vec<String>,
    /// The message attributes the receive asked for: names, `All`, `.*`, or prefixes ending in `.*`.
    message_attributes: Vec<String>,
}

#[derive(Debug, Clone)]
struct State {
    account: String,
    now: i64,
    /// By the specification's name for each.
    queues: BTreeMap<String, Queue>,
    messages: Vec<Message>,
    held: Vec<Held>,
    observations: Vec<Observed>,
    sequence: u64,
}

/// A message's attributes, by name: each a data type, `String` or `Number`, and its value as text.
type Attributes = BTreeMap<String, (String, String)>;

/// The operation by which a consumer the framework imitates takes a message from a queue and deletes it at
/// once (ADR 0061). It is not one a specification writes.
pub const TAKE: &str = "take";

/// The most attributes on one message.
const MAX_ATTRIBUTES: usize = 10;

/// A message to send: its body, attributes, group, deduplication id and delay.
type Entry = (
    String,
    Attributes,
    Option<String>,
    Option<String>,
    Option<i64>,
);

/// A request's failure, as SQS answers it.
struct Failure {
    status: u16,
    code: &'static str,
    query: &'static str,
    message: String,
}

fn invalid(message: impl Into<String>) -> Failure {
    Failure {
        status: 400,
        code: "InvalidParameterValue",
        query: "InvalidParameterValue",
        message: message.into(),
    }
}

fn md5_hex(body: &str) -> String {
    Md5::digest(body.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// SQS's digest of message attributes, which the AWS SDKs check: for each attribute in order of its name,
/// its name, its data type and its value, each as a 4-byte big-endian length and its bytes, with a byte
/// for how the value is carried, 1 for text, between the type and the value.
fn attributes_md5(attributes: &Attributes) -> String {
    fn put(bytes: &mut Vec<u8>, b: &[u8]) {
        bytes.extend_from_slice(&(b.len() as u32).to_be_bytes());
        bytes.extend_from_slice(b);
    }
    let mut bytes = Vec::new();
    for (name, (data_type, value)) in attributes {
        put(&mut bytes, name.as_bytes());
        put(&mut bytes, data_type.as_bytes());
        bytes.push(1);
        put(&mut bytes, value.as_bytes());
    }
    Md5::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Attributes as SQS writes them in a receive's answer.
fn attributes_json(attributes: &Attributes) -> Json {
    Json::Object(
        attributes
            .iter()
            .map(|(name, (data_type, value))| {
                (
                    name.clone(),
                    json!({"DataType": data_type, "StringValue": value}),
                )
            })
            .collect(),
    )
}

/// Attributes as an effect line sees them: a `String` as text, a `Number` as an integer.
fn attributes_val(attributes: &Attributes) -> Val {
    Val::Object(
        attributes
            .iter()
            .map(|(name, (data_type, value))| {
                let v = match data_type.as_str() {
                    "Number" => Val::Int(value.parse().expect("checked when sent")),
                    _ => Val::Text(value.clone()),
                };
                (name.clone(), v)
            })
            .collect(),
    )
}

/// A send's attributes as SQS's JSON protocol carries them. A `Binary` or custom type, a `Number` that is
/// not a 64-bit integer, and more than ten attributes are not imitated.
fn attributes_of(params: &Json) -> Result<Attributes, Failure> {
    let unsupported = |what: String| Failure {
        status: 0,
        code: "",
        query: "",
        message: what,
    };
    let mut out = Attributes::new();
    let Some(given) = params.get("MessageAttributes") else {
        return Ok(out);
    };
    let Some(given) = given.as_object() else {
        return Err(invalid("MessageAttributes must be a map"));
    };
    if given.len() > MAX_ATTRIBUTES {
        return Err(unsupported(format!(
            "{} message attributes, more than ten",
            given.len()
        )));
    }
    for (name, attribute) in given {
        let data_type = text_of(attribute, "DataType").unwrap_or_default();
        let value = text_of(attribute, "StringValue");
        match data_type {
            "String" | "Number" => {}
            "" => {
                return Err(invalid(format!(
                    "The message attribute '{name}' must contain non-empty message attribute type."
                )));
            }
            other => {
                return Err(unsupported(format!(
                    "the message attribute `{name}` of type `{other}`"
                )));
            }
        }
        let Some(value) = value.filter(|v| !v.is_empty()) else {
            return Err(invalid(format!(
                "The message attribute '{name}' must contain non-empty message attribute value for message attribute type '{data_type}'."
            )));
        };
        if data_type == "Number" && value.parse::<i64>().is_err() {
            return Err(unsupported(format!(
                "the `Number` attribute `{name}` of {value}, which is not a 64-bit integer"
            )));
        }
        out.insert(name.clone(), (data_type.to_string(), value.to_string()));
    }
    Ok(out)
}

/// The attributes of `attributes` a receive asked for by `names`.
fn asked_for(attributes: &Attributes, names: &[String]) -> Attributes {
    attributes
        .iter()
        .filter(|(name, _)| {
            names.iter().any(|n| {
                n == "All"
                    || n == ".*"
                    || n == *name
                    || n.strip_suffix(".*")
                        .is_some_and(|prefix| name.starts_with(&format!("{prefix}.")))
            })
        })
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

/// How much of a message's size its attributes take: their names, types and values.
fn attributes_size(attributes: &Attributes) -> usize {
    attributes
        .iter()
        .map(|(name, (data_type, value))| name.len() + data_type.len() + value.len())
        .sum()
}

fn answer(status: u16, body: &Json) -> Answer {
    Answer {
        status,
        headers: vec![
            ("Content-Type".into(), "application/x-amz-json-1.0".into()),
            (
                "x-amzn-RequestId".into(),
                "00000000-0000-4000-8000-000000000000".into(),
            ),
        ],
        body: body.to_string().into_bytes(),
    }
}

fn failure_answer(f: &Failure) -> Answer {
    let mut a = answer(
        f.status,
        &json!({"__type": format!("com.amazonaws.sqs#{}", f.code), "message": f.message}),
    );
    a.headers
        .push(("x-amzn-query-error".into(), format!("{};Sender", f.query)));
    a
}

fn text_of<'a>(params: &'a Json, name: &str) -> Option<&'a str> {
    params.get(name).and_then(Json::as_str)
}

fn integer_of(params: &Json, name: &str) -> Result<Option<i64>, Failure> {
    match params.get(name) {
        None | Some(Json::Null) => Ok(None),
        Some(v) => v
            .as_i64()
            .map(Some)
            .ok_or_else(|| invalid(format!("{name} must be an integer"))),
    }
}

impl State {
    /// The queue a request names by its URL, by the specification's name for it.
    fn queue_of(&self, params: &Json) -> Result<String, Failure> {
        let url = text_of(params, "QueueUrl").ok_or_else(|| Failure {
            status: 400,
            code: "MissingParameter",
            query: "MissingParameter",
            message: "the request must contain the parameter QueueUrl".into(),
        })?;
        let name = url.trim_end_matches('/').rsplit('/').next().unwrap_or("");
        self.queues
            .iter()
            .find(|(_, q)| q.name == name)
            .map(|(k, _)| k.clone())
            .ok_or_else(|| Failure {
                status: 400,
                code: "QueueDoesNotExist",
                query: "AWS.SimpleQueueService.NonExistentQueue",
                message: "The specified queue does not exist.".into(),
            })
    }

    /// Messages that can be delivered now, in the order SQS would prefer them: for a standard queue,
    /// every visible message, oldest first; for a FIFO queue, the oldest visible message of each group
    /// without a message in flight.
    fn visible(&self, queue: &str) -> Vec<usize> {
        let q = &self.queues[queue];
        let pending = &q.pending;
        let mut out = Vec::new();
        let mut groups_seen: Vec<&Option<String>> = Vec::new();
        for (i, m) in self.messages.iter().enumerate() {
            if m.queue != queue || m.deleted || pending.contains(&i) {
                continue;
            }
            if q.fifo {
                if groups_seen.contains(&&m.group) {
                    continue;
                }
                groups_seen.push(&m.group);
            }
            if m.visible <= self.now {
                out.push(i);
            }
        }
        out
    }

    /// Messages already deleted, which a standard queue may deliver again.
    fn deleted(&self, queue: &str) -> Vec<usize> {
        if self.queues[queue].fifo {
            return Vec::new();
        }
        (0..self.messages.len())
            .filter(|&i| self.messages[i].queue == queue && self.messages[i].deleted)
            .collect()
    }

    /// Accepts a message sent to `queue`, unless a FIFO queue has seen its deduplication id; either way,
    /// the index of the message it stands for.
    fn accept(
        &mut self,
        queue: &str,
        body: String,
        attributes: Attributes,
        group: Option<String>,
        deduplication: Option<String>,
        delay: Option<i64>,
    ) -> Result<usize, Failure> {
        let q = &self.queues[queue];
        if body.len() + attributes_size(&attributes) > q.maximum_message_size {
            return Err(invalid(format!(
                "One or more parameters are invalid. Reason: Message must be shorter than {} bytes.",
                q.maximum_message_size
            )));
        }
        if body.is_empty() {
            return Err(invalid(
                "The request must contain a non-empty message body.",
            ));
        }
        let mut key = None;
        if q.fifo {
            let Some(g) = &group else {
                return Err(Failure {
                    status: 400,
                    code: "MissingParameter",
                    query: "MissingParameter",
                    message: "The request must contain the parameter MessageGroupId.".into(),
                });
            };
            let id = match (&deduplication, q.content_based_deduplication) {
                (Some(d), _) => d.clone(),
                (None, true) => md5_hex(&body),
                (None, false) => {
                    return Err(invalid(
                        "The queue should either have ContentBasedDeduplication enabled or MessageDeduplicationId provided explicitly",
                    ));
                }
            };
            let k = (q.group_scope.then(|| g.clone()), id);
            if let Some(&(original, until)) = q.deduplication.get(&k)
                && self.now < until
            {
                return Ok(original);
            }
            key = Some(k);
            if delay.is_some_and(|d| d > 0) {
                return Err(invalid(
                    "The request include parameter that is not valid for this queue type: DelaySeconds",
                ));
            }
        }
        let index = self.messages.len();
        self.sequence += 1;
        let visible = self.now + delay.unwrap_or(q.delay);
        self.messages.push(Message {
            queue: queue.to_string(),
            body,
            attributes,
            group,
            deduplication,
            sequence: self.sequence,
            sent: self.now,
            visible,
            received: 0,
            first_received: None,
            receipts: Vec::new(),
            deleted: false,
        });
        if let Some(k) = key {
            let now = self.now;
            self.queues
                .get_mut(queue)
                .expect("a queue")
                .deduplication
                .insert(k, (index, now + DEDUPLICATION_WINDOW));
        }
        Ok(index)
    }

    /// The answer to a send of `body` with `attributes`, which message `index` holds, or which it
    /// duplicates. The checksums are of what was sent, which the sender checks.
    fn sent(&self, index: usize, body: &str, attributes: &Attributes) -> Json {
        let m = &self.messages[index];
        let mut out = json!({
            "MessageId": m.message_id(index),
            "MD5OfMessageBody": md5_hex(body),
        });
        if !attributes.is_empty() {
            out["MD5OfMessageAttributes"] = json!(attributes_md5(attributes));
        }
        if self.queues[&m.queue].fifo {
            out["SequenceNumber"] = json!(format!("{:020}", m.sequence));
        }
        out
    }

    fn observe(
        &mut self,
        queue: &str,
        body: &str,
        attributes: &Attributes,
        group: Option<&str>,
        dedup: Option<&str>,
    ) {
        let mut fields = vec![
            ("body".to_string(), Val::from_body(body)),
            ("attributes".to_string(), attributes_val(attributes)),
        ];
        if let Some(g) = group {
            fields.push(("group".into(), Val::Text(g.into())));
        }
        if let Some(d) = dedup {
            fields.push(("deduplication".into(), Val::Text(d.into())));
        }
        self.observations.push(Observed {
            name: "send",
            resource: queue.to_string(),
            fields,
        });
    }

    /// One entry of a send: its body, attributes, group, deduplication id and delay.
    fn entry(params: &Json) -> Result<Entry, Failure> {
        if params.get("MessageSystemAttributes").is_some() {
            return Err(Failure {
                status: 0,
                code: "",
                query: "",
                message: "message system attributes".into(),
            });
        }
        let attributes = attributes_of(params)?;
        let body = text_of(params, "MessageBody")
            .ok_or_else(|| Failure {
                status: 400,
                code: "MissingParameter",
                query: "MissingParameter",
                message: "The request must contain the parameter MessageBody.".into(),
            })?
            .to_string();
        let delay = integer_of(params, "DelaySeconds")?;
        if delay.is_some_and(|d| !(0..=900).contains(&d)) {
            return Err(invalid("DelaySeconds must be between 0 and 900"));
        }
        Ok((
            body,
            attributes,
            text_of(params, "MessageGroupId").map(String::from),
            text_of(params, "MessageDeduplicationId").map(String::from),
            delay.map(|d| d * 1000),
        ))
    }

    fn receipt_owner(&self, queue: &str, receipt: &str) -> Option<usize> {
        self.messages
            .iter()
            .position(|m| m.queue == queue && m.receipts.iter().any(|r| r == receipt))
    }

    /// Hands `indices` to the service as one receive, and returns its answer.
    fn give(&mut self, held: &Held, indices: &[usize]) -> Answer {
        let q = &self.queues[&held.queue];
        let timeout = held.visibility.unwrap_or(q.visibility_timeout);
        let fifo = q.fifo;
        let mut out = Vec::new();
        for &i in indices {
            let now = self.now;
            let id = self.messages[i].message_id(i);
            let m = &mut self.messages[i];
            m.received += 1;
            m.first_received.get_or_insert(now);
            m.visible = now + timeout;
            m.deleted = false;
            let receipt = format!("{id}#{}", m.received);
            m.receipts.push(receipt.clone());
            let mut message = json!({
                "MessageId": id,
                "ReceiptHandle": receipt,
                "MD5OfBody": md5_hex(&m.body),
                "Body": m.body,
            });
            let all = held.attributes.iter().any(|a| a == "All");
            let mut attributes = serde_json::Map::new();
            let mut attribute = |name: &str, value: String| {
                if all || held.attributes.iter().any(|a| a == name) {
                    attributes.insert(name.into(), Json::String(value));
                }
            };
            attribute("SentTimestamp", m.sent.to_string());
            attribute("ApproximateReceiveCount", m.received.to_string());
            attribute(
                "ApproximateFirstReceiveTimestamp",
                m.first_received.unwrap_or(now).to_string(),
            );
            attribute("SenderId", "AIDAPBTIMITATION".into());
            if fifo {
                if let Some(g) = &m.group {
                    attribute("MessageGroupId", g.clone());
                }
                if let Some(d) = &m.deduplication {
                    attribute("MessageDeduplicationId", d.clone());
                }
                attribute("SequenceNumber", format!("{:020}", m.sequence));
            }
            if !attributes.is_empty() {
                message["Attributes"] = Json::Object(attributes);
            }
            let asked = asked_for(&m.attributes, &held.message_attributes);
            if !asked.is_empty() {
                message["MD5OfMessageAttributes"] = json!(attributes_md5(&asked));
                message["MessageAttributes"] = attributes_json(&asked);
            }
            out.push(message);
        }
        if out.is_empty() {
            answer(200, &json!({}))
        } else {
            answer(200, &json!({ "Messages": out }))
        }
    }

    fn receive(&mut self, id: RequestId, params: &Json) -> Result<Handled, Failure> {
        let queue = self.queue_of(params)?;
        let max = integer_of(params, "MaxNumberOfMessages")?.unwrap_or(1);
        if !(1..=MAX_BATCH as i64).contains(&max) {
            return Err(invalid(format!(
                "Value {max} for parameter MaxNumberOfMessages is invalid. Reason: Must be between 1 and 10, if provided."
            )));
        }
        let wait = integer_of(params, "WaitTimeSeconds")?;
        if wait.is_some_and(|w| !(0..=20).contains(&w)) {
            return Err(invalid(
                "Value for parameter WaitTimeSeconds is invalid. Reason: Must be >= 0 and <= 20, if provided.",
            ));
        }
        let visibility = integer_of(params, "VisibilityTimeout")?.map(|v| v * 1000);
        let mut attributes: Vec<String> = Vec::new();
        for key in ["AttributeNames", "MessageSystemAttributeNames"] {
            if let Some(Json::Array(names)) = params.get(key) {
                attributes.extend(names.iter().filter_map(|n| n.as_str().map(String::from)));
            }
        }
        let message_attributes: Vec<String> = match params.get("MessageAttributeNames") {
            Some(Json::Array(names)) => names
                .iter()
                .filter_map(|n| n.as_str().map(String::from))
                .collect(),
            _ => Vec::new(),
        };
        let q = self.queues.get_mut(&queue).expect("a queue");
        let held = Held {
            id,
            queue: queue.clone(),
            max: max as usize,
            until: self.now + wait.map_or(q.receive_wait, |w| w * 1000),
            visibility,
            attributes,
            message_attributes,
        };
        if !q.pending.is_empty() {
            let given: Vec<usize> = q.pending.drain(..held.max.min(q.pending.len())).collect();
            return Ok(Handled::Answer {
                answer: self.give(&held, &given),
                poll: false,
            });
        }
        if held.until <= self.now {
            return Ok(Handled::Answer {
                answer: answer(200, &json!({})),
                poll: true,
            });
        }
        self.held.push(held);
        Ok(Handled::Held)
    }

    fn delete(&mut self, queue: &str, receipt: Option<&str>) -> Result<(), Failure> {
        let receipt = receipt.ok_or_else(|| Failure {
            status: 400,
            code: "MissingParameter",
            query: "MissingParameter",
            message: "The request must contain the parameter ReceiptHandle.".into(),
        })?;
        let Some(i) = self.receipt_owner(queue, receipt) else {
            return Err(Failure {
                status: 400,
                code: "ReceiptHandleIsInvalid",
                query: "ReceiptHandleIsInvalid",
                message: format!(
                    "The input receipt handle \"{receipt}\" is not a valid receipt handle."
                ),
            });
        };
        self.messages[i].deleted = true;
        Ok(())
    }

    fn change_visibility(
        &mut self,
        queue: &str,
        receipt: Option<&str>,
        timeout: Option<i64>,
    ) -> Result<(), Failure> {
        let receipt = receipt.unwrap_or_default();
        let Some(i) = self.receipt_owner(queue, receipt) else {
            return Err(Failure {
                status: 400,
                code: "ReceiptHandleIsInvalid",
                query: "ReceiptHandleIsInvalid",
                message: format!(
                    "The input receipt handle \"{receipt}\" is not a valid receipt handle."
                ),
            });
        };
        let timeout = timeout.ok_or_else(|| invalid("VisibilityTimeout is required"))?;
        if !(0..=43_200).contains(&timeout) {
            return Err(invalid("VisibilityTimeout must be between 0 and 43200"));
        }
        let now = self.now;
        let m = &mut self.messages[i];
        if m.deleted || m.visible <= now {
            return Err(Failure {
                status: 400,
                code: "MessageNotInflight",
                query: "AWS.SimpleQueueService.MessageNotInflight",
                message: "The message referred to isn't in flight.".into(),
            });
        }
        m.visible = now + timeout * 1000;
        Ok(())
    }

    /// Answers a batch request: each entry by `f`, as `Successful` or `Failed`.
    fn batch(
        &mut self,
        params: &Json,
        mut f: impl FnMut(&mut State, &Json) -> Result<Json, Failure>,
    ) -> Result<Json, Failure> {
        let entries = match params.get("Entries") {
            Some(Json::Array(e)) => e.clone(),
            _ => Vec::new(),
        };
        if entries.is_empty() {
            return Err(Failure {
                status: 400,
                code: "EmptyBatchRequest",
                query: "AWS.SimpleQueueService.EmptyBatchRequest",
                message: "There should be at least one entry in the request.".into(),
            });
        }
        if entries.len() > MAX_BATCH {
            return Err(Failure {
                status: 400,
                code: "TooManyEntriesInBatchRequest",
                query: "AWS.SimpleQueueService.TooManyEntriesInBatchRequest",
                message: format!(
                    "Maximum number of entries per request are 10. You have sent {}.",
                    entries.len()
                ),
            });
        }
        let ids: Vec<&str> = entries.iter().filter_map(|e| text_of(e, "Id")).collect();
        if ids.len() != entries.len() || (1..ids.len()).any(|i| ids[..i].contains(&ids[i])) {
            return Err(Failure {
                status: 400,
                code: "BatchEntryIdsNotDistinct",
                query: "AWS.SimpleQueueService.BatchEntryIdsNotDistinct",
                message: "Id of a batch entry in a batch request isn't unique.".into(),
            });
        }
        let mut successful = Vec::new();
        let mut failed = Vec::new();
        for entry in &entries {
            let id = text_of(entry, "Id").expect("checked above");
            match f(self, entry) {
                Ok(mut ok) => {
                    ok["Id"] = json!(id);
                    successful.push(ok);
                }
                Err(e) if e.status == 0 => return Err(e),
                Err(e) => failed.push(json!({
                    "Id": id,
                    "SenderFault": true,
                    "Code": e.code,
                    "Message": e.message,
                })),
            }
        }
        Ok(json!({"Successful": successful, "Failed": failed}))
    }

    /// `origin` is where the service reached the imitation, `<scheme>://<host>`.
    fn call(
        &mut self,
        id: RequestId,
        origin: &str,
        operation: &str,
        params: &Json,
    ) -> Result<Handled, Failure> {
        let ok = |body: Json| {
            Ok(Handled::Answer {
                answer: answer(200, &body),
                poll: false,
            })
        };
        match operation {
            "GetQueueUrl" => {
                let name = text_of(params, "QueueName").unwrap_or_default();
                if !self.queues.values().any(|q| q.name == name) {
                    return Err(Failure {
                        status: 400,
                        code: "QueueDoesNotExist",
                        query: "AWS.SimpleQueueService.NonExistentQueue",
                        message: "The specified queue does not exist.".into(),
                    });
                }
                ok(json!({"QueueUrl": format!("{origin}/{}/{name}", self.account)}))
            }
            "SendMessage" => {
                let queue = self.queue_of(params)?;
                let (body, attributes, group, dedup, delay) = State::entry(params)?;
                self.observe(
                    &queue,
                    &body,
                    &attributes,
                    group.as_deref(),
                    dedup.as_deref(),
                );
                let i = self.accept(
                    &queue,
                    body.clone(),
                    attributes.clone(),
                    group,
                    dedup,
                    delay,
                )?;
                ok(self.sent(i, &body, &attributes))
            }
            "SendMessageBatch" => {
                let queue = self.queue_of(params)?;
                let out = self.batch(params, |s, entry| {
                    let (body, attributes, group, dedup, delay) = State::entry(entry)?;
                    s.observe(
                        &queue,
                        &body,
                        &attributes,
                        group.as_deref(),
                        dedup.as_deref(),
                    );
                    let i = s.accept(
                        &queue,
                        body.clone(),
                        attributes.clone(),
                        group,
                        dedup,
                        delay,
                    )?;
                    Ok(s.sent(i, &body, &attributes))
                })?;
                ok(out)
            }
            "ReceiveMessage" => self.receive(id, params),
            "DeleteMessage" => {
                let queue = self.queue_of(params)?;
                self.delete(&queue, text_of(params, "ReceiptHandle"))?;
                ok(json!({}))
            }
            "DeleteMessageBatch" => {
                let queue = self.queue_of(params)?;
                let out = self.batch(params, |s, entry| {
                    s.delete(&queue, text_of(entry, "ReceiptHandle"))?;
                    Ok(json!({}))
                })?;
                ok(out)
            }
            "ChangeMessageVisibility" => {
                let queue = self.queue_of(params)?;
                let timeout = integer_of(params, "VisibilityTimeout")?;
                self.change_visibility(&queue, text_of(params, "ReceiptHandle"), timeout)?;
                ok(json!({}))
            }
            "ChangeMessageVisibilityBatch" => {
                let queue = self.queue_of(params)?;
                let out = self.batch(params, |s, entry| {
                    let timeout = integer_of(entry, "VisibilityTimeout")?;
                    s.change_visibility(&queue, text_of(entry, "ReceiptHandle"), timeout)?;
                    Ok(json!({}))
                })?;
                ok(out)
            }
            "GetQueueAttributes" => {
                let queue = self.queue_of(params)?;
                let q = &self.queues[&queue];
                let now = self.now;
                let count = |f: &dyn Fn(&Message) -> bool| {
                    self.messages
                        .iter()
                        .filter(|m| m.queue == queue && !m.deleted && f(m))
                        .count()
                        .to_string()
                };
                let mut all = vec![
                    (
                        "QueueArn",
                        format!("arn:aws:sqs:eu-west-1:{}:{}", self.account, q.name),
                    ),
                    (
                        "VisibilityTimeout",
                        (q.visibility_timeout / 1000).to_string(),
                    ),
                    ("DelaySeconds", (q.delay / 1000).to_string()),
                    (
                        "ReceiveMessageWaitTimeSeconds",
                        (q.receive_wait / 1000).to_string(),
                    ),
                    ("MaximumMessageSize", q.maximum_message_size.to_string()),
                    ("ApproximateNumberOfMessages", count(&|m| m.visible <= now)),
                    (
                        "ApproximateNumberOfMessagesNotVisible",
                        count(&|m| m.visible > now && m.received > 0),
                    ),
                    (
                        "ApproximateNumberOfMessagesDelayed",
                        count(&|m| m.visible > now && m.received == 0),
                    ),
                ];
                if q.fifo {
                    all.push(("FifoQueue", "true".into()));
                    all.push((
                        "ContentBasedDeduplication",
                        q.content_based_deduplication.to_string(),
                    ));
                }
                let names: Vec<String> = match params.get("AttributeNames") {
                    Some(Json::Array(n)) => n
                        .iter()
                        .filter_map(|n| n.as_str().map(String::from))
                        .collect(),
                    _ => Vec::new(),
                };
                let attributes: serde_json::Map<String, Json> = all
                    .into_iter()
                    .filter(|(n, _)| names.iter().any(|a| a == "All" || a == n))
                    .map(|(n, v)| (n.to_string(), Json::String(v)))
                    .collect();
                ok(json!({"Attributes": attributes}))
            }
            other => Err(Failure {
                status: 0,
                code: "",
                query: "",
                message: format!("`{other}`"),
            }),
        }
    }
}

impl Instance for State {
    fn clone_box(&self) -> Box<dyn Instance> {
        Box::new(self.clone())
    }

    fn handle(
        &mut self,
        now: i64,
        id: RequestId,
        host: &str,
        request: &Request,
        _c: &mut dyn Chooser,
    ) -> Handled {
        self.now = self.now.max(now);
        let Some(operation) = request
            .header("X-Amz-Target")
            .and_then(|t| t.strip_prefix("AmazonSQS."))
        else {
            return Handled::Unsupported(format!(
                "a request that is not SQS's AWS JSON 1.0 protocol ({} {}, without `X-Amz-Target: AmazonSQS.<operation>`); the older query protocol is not imitated",
                request.method, request.path
            ));
        };
        let params: Json = if request.body.is_empty() {
            json!({})
        } else {
            match serde_json::from_slice(&request.body) {
                Ok(p) => p,
                Err(_) => {
                    return Handled::Answer {
                        answer: failure_answer(&Failure {
                            status: 400,
                            code: "SerializationException",
                            query: "SerializationException",
                            message: "the request body is not JSON".into(),
                        }),
                        poll: false,
                    };
                }
            }
        };
        let scheme = if request.secure { "https" } else { "http" };
        match self.call(id, &format!("{scheme}://{host}"), operation, &params) {
            Ok(h) => h,
            Err(f) if f.status == 0 => {
                Handled::Unsupported(format!("{operation} with {}", f.message))
            }
            Err(f) => Handled::Answer {
                answer: failure_answer(&f),
                poll: false,
            },
        }
    }

    fn abandon(&mut self, id: RequestId) {
        self.held.retain(|h| h.id != id);
    }

    fn ready(&self, operation: &str, resource: &str) -> bool {
        let Some(q) = self.queues.get(resource) else {
            return false;
        };
        // Whether the service is waiting for messages does not matter: what is delivered waits for its
        // next receive, so that what may happen next does not depend on when that arrives.
        let something = !self.visible(resource).is_empty() || !self.deleted(resource).is_empty();
        match operation {
            "deliver" => q.pending.is_empty() && something,
            // Only while something new waits, so that what was taken is taken again only beside it, and a
            // step boundary has something to take only finitely often.
            TAKE => !self.visible(resource).is_empty(),
            _ => false,
        }
    }

    fn perform(
        &mut self,
        now: i64,
        operation: &str,
        resource: &str,
        args: &[(String, Val)],
        c: &mut dyn Chooser,
    ) -> Result<Performed, Refusal> {
        self.now = self.now.max(now);
        if !self.queues.contains_key(resource) {
            return Err(Refusal::Mistake(format!("`{resource}` is not a queue")));
        }
        let arg = |name: &str| args.iter().find(|(n, _)| n == name).map(|(_, v)| v);
        match operation {
            "send" => {
                let body = arg("body")
                    .ok_or_else(|| Refusal::Mistake("a send needs a `body`".into()))?
                    .to_body();
                let text = |name: &str| match arg(name) {
                    None => Ok(None),
                    Some(Val::Text(s)) => Ok(Some(s.clone())),
                    Some(other) => Err(Refusal::Mistake(format!(
                        "`{name}` is text, but this is {other:?}"
                    ))),
                };
                let group = text("group")?;
                let dedup = text("deduplication")?;
                let attributes = match arg("attributes") {
                    None => Attributes::new(),
                    Some(Val::Object(fields)) => fields
                        .iter()
                        .map(|(name, v)| match v {
                            Val::Text(t) if t.is_empty() => Err(Refusal::Mistake(format!(
                                "SQS refuses the attribute `{name}`: its value is empty"
                            ))),
                            Val::Text(t) => Ok((name.clone(), ("String".to_string(), t.clone()))),
                            Val::Int(n) => Ok((name.clone(), ("Number".to_string(), n.to_string()))),
                            other => Err(Refusal::Mistake(format!(
                                "the attribute `{name}` is text or an integer, but this is {other:?}"
                            ))),
                        })
                        .collect::<Result<_, _>>()?,
                    Some(other) => {
                        return Err(Refusal::Mistake(format!(
                            "`attributes` is an object of text and integers, but this is {other:?}"
                        )));
                    }
                };
                if attributes.len() > MAX_ATTRIBUTES {
                    return Err(Refusal::Mistake(format!(
                        "SQS takes at most ten attributes on a message, not {}",
                        attributes.len()
                    )));
                }
                let index = self
                    .accept(resource, body, attributes, group, dedup, None)
                    .map_err(|f| {
                        // A body SQS cannot carry is refused whoever sends it; anything else is about how
                        // the queue is used.
                        let message = format!("SQS refuses the message: {}", f.message);
                        if f.code == "InvalidParameterValue" && f.message.contains("body")
                            || f.message.contains("shorter than")
                        {
                            Refusal::Refused(message)
                        } else {
                            Refusal::Mistake(message)
                        }
                    })?;
                Ok(Performed {
                    binds: vec![Val::Handle(index as u64)],
                    ..Performed::default()
                })
            }
            // A consumer the framework imitates takes one message, and is done with it at once (ADR 0061).
            TAKE => {
                if !self.ready(TAKE, resource) {
                    return Err(Refusal::Mistake(format!(
                        "nothing can be taken from `{resource}` now"
                    )));
                }
                let visible = self.visible(resource);
                let deleted = self.deleted(resource);
                let again = c.choose("redelivery", u64::from(!deleted.is_empty())) == 1;
                let pool = if again { &deleted } else { &visible };
                let point = if again { "redelivery" } else { "reordering" };
                let i = pool[c.choose(point, pool.len() as u64 - 1) as usize];
                let m = &mut self.messages[i];
                m.received += 1;
                m.first_received.get_or_insert(self.now);
                m.deleted = true;
                Ok(Performed {
                    delivered: vec![Val::Handle(i as u64)],
                    departures: if again {
                        vec!["redelivery"]
                    } else {
                        Vec::new()
                    },
                    ..Performed::default()
                })
            }
            "deliver" => {
                if !self.ready("deliver", resource) {
                    return Err(Refusal::Mistake(format!(
                        "nothing can be delivered from `{resource}` now"
                    )));
                }
                let visible = self.visible(resource);
                let deleted = self.deleted(resource);
                // Always three choices, whatever the queue holds, so that a choice means the same when an
                // earlier step is shrunk away.
                let chosen = c.choose("redelivery", u64::from(!deleted.is_empty())) == 1;
                let again = chosen || visible.is_empty();
                let pool = if again { &deleted } else { &visible };
                let point = if again { "redelivery" } else { "reordering" };
                let i = c.choose(point, pool.len() as u64 - 1) as usize;
                let first = pool[i];
                let rest: Vec<usize> = visible.iter().copied().filter(|&m| m != first).collect();
                // How many come together does not depend on what the service's receive asked for, which
                // may not have arrived: those that do not fit come with its next receive.
                let more = rest.len().min(MAX_BATCH - 1);
                let n = c.choose("batching", more as u64) as usize;
                let mut delivered = vec![first];
                delivered.extend(rest.into_iter().take(n));
                let mut answers = Vec::new();
                let mut pending = delivered.clone();
                if let Some(at) = self.held.iter().position(|h| h.queue == resource) {
                    let held = self.held.remove(at);
                    let given: Vec<usize> = pending.drain(..held.max.min(pending.len())).collect();
                    answers.push((held.id, self.give(&held, &given)));
                }
                self.queues.get_mut(resource).expect("a queue").pending = pending;
                Ok(Performed {
                    binds: Vec::new(),
                    delivered: delivered.iter().map(|&i| Val::Handle(i as u64)).collect(),
                    answers,
                    departures: if again && !chosen {
                        vec!["redelivery"]
                    } else {
                        Vec::new()
                    },
                    results: Vec::new(),
                })
            }
            other => Err(Refusal::Mistake(format!("SQS has no operation `{other}`"))),
        }
    }

    // What the service sends is a send as a specification performs it. A send to a FIFO queue whose line
    // gives no deduplication id carried one, which the line does not know: its body stands for it, so that
    // the same message sent again is dropped, as with content-based deduplication.
    fn apply_observed(
        &mut self,
        now: i64,
        observation: &str,
        resource: &str,
        fields: &[(String, Val)],
        c: &mut dyn Chooser,
    ) -> Option<Performed> {
        if observation != "send" {
            return None;
        }
        let mut fields = fields.to_vec();
        let q = self.queues.get(resource)?;
        if q.fifo
            && !q.content_based_deduplication
            && !fields.iter().any(|(n, _)| n == "deduplication")
        {
            let body = fields.iter().find(|(n, _)| n == "body")?.1.to_body();
            fields.push(("deduplication".into(), Val::Text(body)));
        }
        self.perform(now, "send", resource, &fields, c).ok()
    }

    // A service done with a message it was delivered received it, and deleted it when its specification
    // says so; one that says nothing of it, deleted it.
    fn apply_handled(
        &mut self,
        now: i64,
        operation: &str,
        delivered: &Val,
        results: &[(String, Val)],
    ) -> Option<()> {
        let (Some("deliver"), Val::Handle(i)) = (Some(operation), delivered) else {
            return None;
        };
        let i = usize::try_from(*i).ok()?;
        self.now = self.now.max(now);
        let queue = self.messages.get(i)?.queue.clone();
        let q = self.queues.get_mut(&queue)?;
        q.pending.retain(|&m| m != i);
        let timeout = q.visibility_timeout;
        let deleted = !results
            .iter()
            .any(|(n, v)| n == "deleted" && *v == Val::Bool(false));
        let m = &mut self.messages[i];
        m.received += 1;
        m.first_received.get_or_insert(self.now);
        m.visible = self.now + timeout;
        m.deleted = deleted;
        Some(())
    }

    fn results(&self, operation: &str, delivered: &Val) -> Vec<(String, Val)> {
        match (operation, delivered) {
            ("deliver", Val::Handle(i)) => self
                .messages
                .get(*i as usize)
                .map(|m| vec![("deleted".to_string(), Val::Bool(m.deleted))])
                .unwrap_or_default(),
            _ => Vec::new(),
        }
    }

    fn advance(&mut self, now: i64, _c: &mut dyn Chooser) -> Vec<(RequestId, Answer)> {
        self.now = self.now.max(now);
        let mut answers = Vec::new();
        let (due, held): (Vec<Held>, Vec<Held>) = std::mem::take(&mut self.held)
            .into_iter()
            .partition(|h| h.until <= self.now);
        self.held = held;
        for h in due {
            answers.push((h.id, answer(200, &json!({}))));
        }
        for q in self.queues.values_mut() {
            q.deduplication.retain(|_, (_, until)| *until > now);
        }
        answers
    }

    fn next_deadline(&self) -> Option<i64> {
        let held = self.held.iter().map(|h| h.until);
        let messages = self
            .messages
            .iter()
            .filter(|m| !m.deleted && m.visible > self.now)
            .map(|m| m.visible);
        held.chain(messages).min()
    }

    fn idle(&self) -> bool {
        let in_flight = self
            .messages
            .iter()
            .any(|m| m.received > 0 && !m.deleted && m.visible > self.now);
        let pending = self.queues.values().any(|q| !q.pending.is_empty());
        !in_flight && !pending
    }

    fn read(&self, resource: &str) -> Val {
        Val::List(
            self.messages
                .iter()
                .filter(|m| m.queue == resource && !m.deleted)
                .map(|m| Val::from_body(&m.body))
                .collect(),
        )
    }

    fn observations(&mut self) -> Vec<Observed> {
        std::mem::take(&mut self.observations)
    }

    fn put(&self, handle: u64) -> Option<Vec<(String, Val)>> {
        let m = self.messages.get(usize::try_from(handle).ok()?)?;
        let mut fields = vec![("body".to_string(), Val::from_body(&m.body))];
        if let Some(g) = &m.group {
            fields.push(("group".to_string(), Val::Text(g.clone())));
        }
        if let Some(d) = &m.deduplication {
            fields.push(("deduplication".to_string(), Val::Text(d.clone())));
        }
        fields.push(("attributes".to_string(), attributes_val(&m.attributes)));
        Some(fields)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pbt_imitation::WellBehaved;

    fn queues() -> Box<dyn Instance> {
        let resource = |name: &str, settings: Vec<(&str, Val)>| Resource {
            kind: "queue".into(),
            name: name.into(),
            settings: settings
                .into_iter()
                .map(|(n, v)| (n.to_string(), v))
                .collect(),
        };
        Sqs::new()
            .create(
                &pbt_imitation::At {
                    host: "sqs.test".into(),
                    port: 80,
                    secure: false,
                },
                &[],
                &[
                    resource("orders", vec![]),
                    resource(
                        "shipments",
                        vec![
                            ("name", Val::Text("shipments.fifo".into())),
                            ("fifo", Val::Bool(true)),
                        ],
                    ),
                ],
            )
            .unwrap()
    }

    fn call(s: &mut Box<dyn Instance>, id: RequestId, op: &str, params: Json) -> Handled {
        let request = Request {
            method: "POST".into(),
            path: "/".into(),
            headers: vec![("X-Amz-Target".into(), format!("AmazonSQS.{op}"))],
            body: params.to_string().into_bytes(),
            secure: false,
            entry: None,
            client: pbt_imitation::Client::Service,
        };
        s.handle(0, id, "sqs.test:80", &request, &mut WellBehaved)
    }

    fn body(h: &Handled) -> Json {
        match h {
            Handled::Answer { answer, .. } => serde_json::from_slice(&answer.body).unwrap(),
            other => panic!("not answered: {other:?}"),
        }
    }

    const ORDERS: &str = "http://sqs.test/000000000000/orders";
    const SHIPMENTS: &str = "http://sqs.test/000000000000/shipments.fifo";

    /// Chooses the values given, in order, and 0 after them.
    struct Script(Vec<u64>);

    impl Chooser for Script {
        fn choose(&mut self, _: &'static str, max: u64) -> u64 {
            if self.0.is_empty() {
                0
            } else {
                self.0.remove(0).min(max)
            }
        }
    }

    #[test]
    fn a_search_of_the_model_applies_what_the_service_did() {
        let mut s = queues();
        let text = |t: &str| Val::Text(t.into());
        // What the service sends; to a FIFO queue without a deduplication id, its body stands for one.
        let sent = s
            .apply_observed(
                0,
                "send",
                "orders",
                &[("body".into(), text("a"))],
                &mut WellBehaved,
            )
            .unwrap();
        assert_eq!(sent.binds, [Val::Handle(0)]);
        let shipment = [("body".into(), text("s")), ("group".into(), text("g"))];
        s.apply_observed(0, "send", "shipments", &shipment, &mut WellBehaved)
            .unwrap();
        s.apply_observed(0, "send", "shipments", &shipment, &mut WellBehaved)
            .unwrap();
        assert_eq!(s.read("shipments"), Val::List(vec![text("s")]));
        assert_eq!(
            s.apply_observed(0, "receive", "orders", &[], &mut WellBehaved),
            None
        );
        // What it was done with: kept when its specification says so, deleted otherwise.
        let delivered = s
            .perform(0, "deliver", "orders", &[], &mut WellBehaved)
            .unwrap()
            .delivered;
        assert_eq!(delivered, [Val::Handle(0)]);
        let kept = [("deleted".to_string(), Val::Bool(false))];
        s.apply_handled(0, "deliver", &Val::Handle(0), &kept)
            .unwrap();
        assert_eq!(s.results("deliver", &Val::Handle(0)), kept);
        assert!(
            !s.ready("deliver", "orders"),
            "in flight until its visibility timeout"
        );
        assert_eq!(s.next_deadline(), Some(30_000));
        s.perform(30_000, "deliver", "orders", &[], &mut WellBehaved)
            .unwrap();
        s.apply_handled(30_000, "deliver", &Val::Handle(0), &[])
            .unwrap();
        assert_eq!(s.read("orders"), Val::List(Vec::new()));
    }

    #[test]
    fn a_long_poll_is_held_until_a_delivery_answers_it() {
        let mut s = queues();
        let m = s
            .perform(
                0,
                "send",
                "orders",
                &[("body".into(), Val::Text("a".into()))],
                &mut WellBehaved,
            )
            .unwrap()
            .binds;
        assert_eq!(m, [Val::Handle(0)]);
        let held = call(
            &mut s,
            1,
            "ReceiveMessage",
            json!({"QueueUrl": ORDERS, "MaxNumberOfMessages": 10, "WaitTimeSeconds": 20}),
        );
        assert_eq!(held, Handled::Held);
        assert!(s.ready("deliver", "orders"));
        assert!(s.idle());
        let done = s
            .perform(0, "deliver", "orders", &[], &mut WellBehaved)
            .unwrap();
        assert_eq!(done.delivered, [Val::Handle(0)]);
        let (id, answer) = &done.answers[0];
        assert_eq!(*id, 1);
        let got: Json = serde_json::from_slice(&answer.body).unwrap();
        assert_eq!(got["Messages"][0]["Body"], "a");
        assert_eq!(got["Messages"][0]["MD5OfBody"], md5_hex("a"));
        assert!(!s.idle(), "the message is in flight");
        assert_eq!(
            s.results("deliver", &Val::Handle(0)),
            [("deleted".to_string(), Val::Bool(false))]
        );
        let receipt = got["Messages"][0]["ReceiptHandle"].as_str().unwrap();
        call(
            &mut s,
            2,
            "DeleteMessageBatch",
            json!({"QueueUrl": ORDERS, "Entries": [{"Id": "0", "ReceiptHandle": receipt}]}),
        );
        assert!(s.idle());
        assert_eq!(
            s.results("deliver", &Val::Handle(0)),
            [("deleted".to_string(), Val::Bool(true))]
        );
        assert_eq!(s.read("orders"), Val::List(vec![]));
    }

    #[test]
    fn a_deleted_message_can_be_delivered_again_and_several_in_one_receive() {
        let mut s = queues();
        for b in ["a", "b", "c"] {
            s.perform(
                0,
                "send",
                "orders",
                &[("body".into(), Val::Text(b.into()))],
                &mut WellBehaved,
            )
            .unwrap();
        }
        call(
            &mut s,
            1,
            "ReceiveMessage",
            json!({"QueueUrl": ORDERS, "MaxNumberOfMessages": 10, "WaitTimeSeconds": 20}),
        );
        // Nothing deleted to deliver again; the second message first, with one more.
        let done = s
            .perform(0, "deliver", "orders", &[], &mut Script(vec![0, 1, 1]))
            .unwrap();
        assert_eq!(done.delivered, [Val::Handle(1), Val::Handle(0)]);
        let got: Json = serde_json::from_slice(&done.answers[0].1.body).unwrap();
        let receipts: Vec<Json> = got["Messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| json!({"Id": m["MessageId"], "ReceiptHandle": m["ReceiptHandle"]}))
            .collect();
        call(
            &mut s,
            2,
            "DeleteMessageBatch",
            json!({"QueueUrl": ORDERS, "Entries": receipts}),
        );
        call(
            &mut s,
            3,
            "ReceiveMessage",
            json!({"QueueUrl": ORDERS, "MaxNumberOfMessages": 10, "WaitTimeSeconds": 20}),
        );
        // Message 1 again, though it was deleted.
        let again = s
            .perform(0, "deliver", "orders", &[], &mut Script(vec![1, 1, 0]))
            .unwrap();
        assert_eq!(again.delivered, [Val::Handle(1)]);
        assert_eq!(
            s.results("deliver", &Val::Handle(1)),
            [("deleted".to_string(), Val::Bool(false))]
        );
    }

    #[test]
    fn a_fifo_queue_drops_a_duplicate_within_five_minutes() {
        let mut s = queues();
        let entries = json!([
            {"Id": "0", "MessageBody": "{\"sku\":\"A\"}", "MessageGroupId": "o1", "MessageDeduplicationId": "A:1"},
            {"Id": "1", "MessageBody": "{\"sku\":\"A\",\"order\":2}", "MessageGroupId": "o2", "MessageDeduplicationId": "A:1"},
        ]);
        let got = body(&call(
            &mut s,
            1,
            "SendMessageBatch",
            json!({"QueueUrl": SHIPMENTS, "Entries": entries}),
        ));
        assert_eq!(got["Successful"].as_array().unwrap().len(), 2);
        assert_eq!(
            got["Successful"][0]["MessageId"],
            got["Successful"][1]["MessageId"]
        );
        // The checksum is of the body each entry sent.
        assert_eq!(
            got["Successful"][1]["MD5OfMessageBody"],
            md5_hex("{\"sku\":\"A\",\"order\":2}")
        );
        let mut sku = BTreeMap::new();
        sku.insert("sku".to_string(), Val::Text("A".into()));
        assert_eq!(s.read("shipments"), Val::List(vec![Val::Object(sku)]));
        assert_eq!(s.observations().len(), 2, "both sends are observed");
    }

    #[test]
    fn a_fifo_send_without_a_group_is_refused() {
        let mut s = queues();
        let got = call(
            &mut s,
            1,
            "SendMessage",
            json!({"QueueUrl": SHIPMENTS, "MessageBody": "x", "MessageDeduplicationId": "d"}),
        );
        let Handled::Answer { answer, .. } = got else {
            panic!()
        };
        assert_eq!(answer.status, 400);
    }

    #[test]
    fn an_unknown_queue_and_an_unknown_operation() {
        let mut s = queues();
        let got = call(
            &mut s,
            1,
            "SendMessage",
            json!({"QueueUrl": "http://sqs.test/000000000000/nope", "MessageBody": "x"}),
        );
        assert_eq!(body(&got)["__type"], "com.amazonaws.sqs#QueueDoesNotExist");
        assert!(matches!(
            call(&mut s, 2, "PurgeQueue", json!({"QueueUrl": ORDERS})),
            Handled::Unsupported(_)
        ));
    }

    #[test]
    fn a_delivery_waits_for_the_next_receive_and_spreads_over_receives_that_ask_for_fewer() {
        let mut s = queues();
        for b in ["a", "b", "c"] {
            s.perform(
                0,
                "send",
                "orders",
                &[("body".into(), Val::Text(b.into()))],
                &mut WellBehaved,
            )
            .unwrap();
        }
        assert!(s.ready("deliver", "orders"), "nothing has asked yet");
        // The oldest first, with two more.
        let done = s
            .perform(0, "deliver", "orders", &[], &mut Script(vec![0, 0, 2]))
            .unwrap();
        assert_eq!(
            done.delivered,
            [Val::Handle(0), Val::Handle(1), Val::Handle(2)]
        );
        assert!(done.answers.is_empty());
        assert!(!s.idle(), "the delivery is waiting for a receive");
        let receive = json!({"QueueUrl": ORDERS, "MaxNumberOfMessages": 2, "WaitTimeSeconds": 20});
        let first = body(&call(&mut s, 1, "ReceiveMessage", receive.clone()));
        assert_eq!(first["Messages"].as_array().unwrap().len(), 2);
        let second = body(&call(&mut s, 2, "ReceiveMessage", receive));
        assert_eq!(second["Messages"][0]["Body"], "c");
    }

    #[test]
    fn a_long_poll_ends_empty_when_its_wait_has_passed() {
        let mut s = queues();
        call(
            &mut s,
            1,
            "ReceiveMessage",
            json!({"QueueUrl": ORDERS, "WaitTimeSeconds": 20}),
        );
        assert_eq!(s.next_deadline(), Some(20_000));
        assert!(s.advance(19_999, &mut WellBehaved).is_empty());
        let due = s.advance(20_000, &mut WellBehaved);
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].1.body, b"{}");
    }

    #[test]
    fn the_digest_of_attributes_is_sqs_s() {
        // As moto's tests have it from SQS.
        let attributes = Attributes::from([(
            "timestamp".to_string(),
            ("Number".to_string(), "1493147359900".to_string()),
        )]);
        assert_eq!(
            attributes_md5(&attributes),
            "235c5c510d26fb653d073faed50ae77c"
        );
    }

    #[test]
    fn attributes_are_kept_observed_and_given_to_a_receive_that_asks_for_them() {
        let mut s = queues();
        let sent = body(&call(
            &mut s,
            1,
            "SendMessage",
            json!({
                "QueueUrl": ORDERS,
                "MessageBody": "a",
                "MessageAttributes": {
                    "taskName": {"DataType": "String", "StringValue": "Approve"},
                    "attempt": {"DataType": "Number", "StringValue": "2"},
                },
            }),
        ));
        let attributes = Attributes::from([
            (
                "attempt".to_string(),
                ("Number".to_string(), "2".to_string()),
            ),
            (
                "taskName".to_string(),
                ("String".to_string(), "Approve".to_string()),
            ),
        ]);
        assert_eq!(sent["MD5OfMessageAttributes"], attributes_md5(&attributes));
        let observed = s.observations();
        assert_eq!(
            observed[0].fields[1],
            (
                "attributes".to_string(),
                Val::Object(BTreeMap::from([
                    ("attempt".to_string(), Val::Int(2)),
                    ("taskName".to_string(), Val::Text("Approve".into())),
                ]))
            )
        );
        for (names, expected) in [
            (json!(["All"]), vec!["attempt", "taskName"]),
            (json!(["taskName"]), vec!["taskName"]),
            (json!([]), vec![]),
        ] {
            let mut s = s.clone_box();
            call(
                &mut s,
                2,
                "ReceiveMessage",
                json!({"QueueUrl": ORDERS, "WaitTimeSeconds": 20, "MessageAttributeNames": names}),
            );
            let done = s
                .perform(0, "deliver", "orders", &[], &mut WellBehaved)
                .unwrap();
            let got: Json = serde_json::from_slice(&done.answers[0].1.body).unwrap();
            let message = &got["Messages"][0];
            let keys: Vec<&str> = message["MessageAttributes"]
                .as_object()
                .map(|o| o.keys().map(String::as_str).collect())
                .unwrap_or_default();
            assert_eq!(keys, expected, "{names}");
            if expected.is_empty() {
                assert!(message.get("MD5OfMessageAttributes").is_none());
            } else {
                assert_eq!(
                    message["MessageAttributes"]["taskName"]["DataType"],
                    "String"
                );
                assert_eq!(
                    message["MD5OfMessageAttributes"],
                    attributes_md5(&asked_for(
                        &attributes,
                        &[names[0].as_str().unwrap().into()]
                    ))
                );
            }
        }
    }

    #[test]
    fn attributes_beyond_strings_and_integers_are_not_imitated() {
        let mut s = queues();
        for attribute in [
            json!({"DataType": "Binary", "BinaryValue": "AA=="}),
            json!({"DataType": "String.json", "StringValue": "{}"}),
            json!({"DataType": "Number", "StringValue": "1.5"}),
        ] {
            let got = call(
                &mut s,
                1,
                "SendMessage",
                json!({"QueueUrl": ORDERS, "MessageBody": "a", "MessageAttributes": {"x": attribute}}),
            );
            assert!(
                matches!(got, Handled::Unsupported(_)),
                "{attribute}: {got:?}"
            );
        }
        let empty = body(&call(
            &mut s,
            1,
            "SendMessage",
            json!({
                "QueueUrl": ORDERS,
                "MessageBody": "a",
                "MessageAttributes": {"x": {"DataType": "String", "StringValue": ""}},
            }),
        ));
        assert_eq!(empty["__type"], "com.amazonaws.sqs#InvalidParameterValue");
    }

    #[test]
    fn a_send_by_the_specification_gives_text_and_integers_as_attributes() {
        let mut s = queues();
        let attributes = Val::Object(BTreeMap::from([
            ("taskName".to_string(), Val::Text("Approve".into())),
            ("attempt".to_string(), Val::Int(2)),
        ]));
        s.perform(
            0,
            "send",
            "orders",
            &[
                ("body".into(), Val::Text("a".into())),
                ("attributes".into(), attributes),
            ],
            &mut WellBehaved,
        )
        .unwrap();
        call(
            &mut s,
            1,
            "ReceiveMessage",
            json!({"QueueUrl": ORDERS, "WaitTimeSeconds": 20, "MessageAttributeNames": [".*"]}),
        );
        let done = s
            .perform(0, "deliver", "orders", &[], &mut WellBehaved)
            .unwrap();
        let got: Json = serde_json::from_slice(&done.answers[0].1.body).unwrap();
        assert_eq!(
            got["Messages"][0]["MessageAttributes"],
            json!({
                "attempt": {"DataType": "Number", "StringValue": "2"},
                "taskName": {"DataType": "String", "StringValue": "Approve"},
            })
        );
        let bad = s.perform(
            0,
            "send",
            "orders",
            &[
                ("body".into(), Val::Text("a".into())),
                (
                    "attributes".into(),
                    Val::Object(BTreeMap::from([("x".to_string(), Val::Bool(true))])),
                ),
            ],
            &mut WellBehaved,
        );
        assert!(matches!(bad, Err(Refusal::Mistake(_))), "{bad:?}");
    }
}
