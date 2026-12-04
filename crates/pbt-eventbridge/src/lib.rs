//! Amazon EventBridge, imitated (ADR 0047), over the AWS JSON 1.1 protocol that current AWS SDKs speak. It
//! is written against `pbt-imitation` and nothing else, as a user's imitation would be.
//!
//! A service puts events on a bus with `PutEvents`, and so may a specification. Rules match events against
//! EventBridge's patterns, and send each match to their targets: an SQS queue of another dependency, or a
//! Lambda function, which its platform invokes asynchronously. The imitation does not reach either itself:
//! it returns forwards, which the framework performs on the target at the start of the next step. What the
//! contract leaves open about routing is a choice: whether an event waits for a later step, in which order
//! the events of one step reach their targets, and whether a target gets an event twice.
//!
//! It accepts any credentials and does not check signatures. It implements `PutEvents` only; schedules,
//! archives, the management API and faults are not imitated (ADR 0047).

mod pattern;
mod transform;

use std::collections::BTreeMap;

use pbt_imitation::{
    Answer, ChoicePoint, Chooser, Declaration, Field, Forward, Handled, Imitation, Instance,
    Observation, Observed, Operation, Part, Performed, Refusal, Request, RequestId, Resource,
    ResourceKind, Setting, StateType, Target, Type, Val,
};
use serde_json::{Value as Json, json};

pub use pattern::{matches, validate};
pub use transform::Input;

/// The most entries in one `PutEvents`.
const MAX_ENTRIES: usize = 10;

/// The most bytes the entries of one `PutEvents` may hold together.
const MAX_SIZE: usize = 256 * 1024;

/// EventBridge, as the framework ships it.
pub struct EventBridge {
    declaration: Declaration,
}

impl Default for EventBridge {
    fn default() -> Self {
        EventBridge::new()
    }
}

impl EventBridge {
    pub fn new() -> EventBridge {
        let setting = |name, ty, default: Option<Val>| Setting {
            name,
            ty,
            default,
            required: false,
        };
        let required = |name, ty| Setting {
            name,
            ty,
            default: None,
            required: true,
        };
        let field = |name, ty, required| Field { name, ty, required };
        let event_fields = || {
            vec![
                field("source", Type::Text, true),
                field("detail_type", Type::Text, true),
                field("detail", Type::Body, true),
                field("resources", Type::Body, false),
            ]
        };
        const EVENTS: &str =
            "the events, oldest first, each as its `source`, `detail-type` and `detail`";
        EventBridge {
            declaration: Declaration {
                name: "eventbridge",
                adapter: "http",
                handle: "event",
                settings: vec![
                    setting(
                        "account",
                        Type::Text,
                        Some(Val::Text("000000000000".into())),
                    ),
                    setting("region", Type::Text, Some(Val::Text("eu-west-1".into()))),
                ],
                resources: vec![
                    ResourceKind {
                        name: "bus",
                        // By default, the resource's name.
                        settings: vec![setting("name", Type::Text, None)],
                        state: EVENTS,
                        state_type: StateType::Bodies,
                        entry: false,
                    },
                    ResourceKind {
                        name: "rule",
                        settings: vec![
                            required("bus", Type::Resource(&["bus"])),
                            required("pattern", Type::Json),
                        ],
                        state: EVENTS,
                        state_type: StateType::Bodies,
                        entry: false,
                    },
                    ResourceKind {
                        name: "target",
                        settings: vec![
                            required("rule", Type::Resource(&["rule"])),
                            setting(
                                "queue",
                                Type::Reference {
                                    imitation: "sqs",
                                    kind: "queue",
                                },
                                None,
                            ),
                            setting("function", Type::Function, None),
                            setting("group", Type::Text, None),
                            setting("input", Type::Json, None),
                            setting("input_path", Type::Text, None),
                            setting("input_paths", Type::Json, None),
                            setting("input_template", Type::Text, None),
                        ],
                        state: EVENTS,
                        state_type: StateType::Bodies,
                        entry: false,
                    },
                ],
                operations: vec![
                    Operation {
                        name: "put",
                        head: vec![Part::Binds {
                            name: "event",
                            ty: Type::Handle,
                        }],
                        place: "to",
                        fields: event_fields(),
                        delivers: false,
                        results: Vec::new(),
                    },
                    // Performed by the function's platform, which holds the events of a function target
                    // (ADR 0047).
                    Operation {
                        name: "deliver",
                        head: vec![Part::Slot {
                            name: "event",
                            ty: Type::Handle,
                        }],
                        place: "to",
                        fields: Vec::new(),
                        delivers: true,
                        results: vec![field("succeeded", Type::Bool, true)],
                    },
                ],
                observations: vec![Observation {
                    name: "put",
                    head: vec![Part::Binds {
                        name: "event",
                        ty: Type::Handle,
                    }],
                    place: "to",
                    fields: event_fields(),
                }],
                choice_points: vec![
                    ChoicePoint {
                        name: "routing_delay",
                        description: "0: an event is routed at the start of the next step; 1: it waits for a later one",
                    },
                    ChoicePoint {
                        name: "routing_order",
                        description: "which of the events routed together goes first: 0 is the one put first",
                    },
                    ChoicePoint {
                        name: "duplicate",
                        description: "0: a target gets an event once; 1: it gets it again",
                    },
                ],
            },
        }
    }
}

#[derive(Debug, Clone)]
struct Rule {
    name: String,
    /// The bus, by the specification's name for it.
    bus: String,
    pattern: Json,
}

#[derive(Debug, Clone)]
struct TargetDef {
    name: String,
    rule: String,
    to: Target,
    group: Option<String>,
    input: Input,
}

#[derive(Debug, Clone)]
struct Event {
    /// The bus, by the specification's name for it, if the event names one.
    bus: Option<String>,
    envelope: Json,
    /// Whether the bus took it; an entry that failed, or a call refused as a whole, still has an event, so
    /// that an effect line can name it, but it is never routed.
    accepted: bool,
}

#[derive(Debug, Clone)]
struct State {
    account: String,
    region: String,
    now: i64,
    /// Each bus's name in EventBridge, by the specification's name for it.
    buses: BTreeMap<String, String>,
    rules: Vec<Rule>,
    targets: Vec<TargetDef>,
    events: Vec<Event>,
    /// Events the bus took and has not routed yet.
    unrouted: Vec<usize>,
    /// The events each rule matched and each target was sent, by its name, in order.
    routed: BTreeMap<String, Vec<usize>>,
    observations: Vec<Observed>,
}

fn text(settings: &[(String, Val)], name: &str) -> Option<String> {
    settings.iter().find_map(|(n, v)| match v {
        Val::Text(s) if n == name => Some(s.clone()),
        _ => None,
    })
}

fn get<'a>(settings: &'a [(String, Val)], name: &str) -> Option<&'a Val> {
    settings.iter().find(|(n, _)| n == name).map(|(_, v)| v)
}

impl Imitation for EventBridge {
    fn declaration(&self) -> &Declaration {
        &self.declaration
    }

    fn create(
        &self,
        _at: &pbt_imitation::At,
        settings: &[(String, Val)],
        resources: &[Resource],
    ) -> Result<Box<dyn Instance>, String> {
        let account = text(settings, "account").unwrap_or_else(|| "000000000000".into());
        let region = text(settings, "region").unwrap_or_else(|| "eu-west-1".into());
        let of = |kind: &'static str| resources.iter().filter(move |r| r.kind == kind);
        let buses: BTreeMap<String, String> = of("bus")
            .map(|r| {
                let name = text(&r.settings, "name").unwrap_or_else(|| r.name.clone());
                (r.name.clone(), name)
            })
            .collect();
        let mut rules = Vec::new();
        for r in of("rule") {
            let bus = text(&r.settings, "bus").unwrap_or_default();
            if !buses.contains_key(&bus) {
                return Err(format!(
                    "the rule `{}` is on `{bus}`, which is not a bus of this dependency; declare it, such as `bus {bus}`",
                    r.name
                ));
            }
            let pattern = get(&r.settings, "pattern").map_or(Json::Null, Val::to_json);
            pattern::validate(&pattern).map_err(|e| format!("the rule `{}`: {e}", r.name))?;
            rules.push(Rule {
                name: r.name.clone(),
                bus,
                pattern,
            });
        }
        let mut targets = Vec::new();
        for r in of("target") {
            let what = format!("the target `{}`", r.name);
            let rule = text(&r.settings, "rule").unwrap_or_default();
            if !rules.iter().any(|x| x.name == rule) {
                return Err(format!(
                    "{what} belongs to `{rule}`, which is not a rule of this dependency"
                ));
            }
            let to = match (get(&r.settings, "queue"), get(&r.settings, "function")) {
                (Some(v), None) | (None, Some(v)) => {
                    Target::of(v).ok_or_else(|| format!("{what} names its target wrongly"))?
                }
                _ => {
                    return Err(format!(
                        "{what} sends to exactly one of a `queue`, such as `queue = sqs.inbox`, or a `function`, such as `function = loyalty`"
                    ));
                }
            };
            let input = match (
                get(&r.settings, "input"),
                text(&r.settings, "input_path"),
                get(&r.settings, "input_paths"),
                text(&r.settings, "input_template"),
            ) {
                (None, None, None, None) => Input::Event,
                (Some(v), None, None, None) => Input::Constant(v.to_json()),
                (None, Some(p), None, None) => {
                    transform::validate_path(&p).map_err(|e| format!("{what}: {e}"))?;
                    Input::Path(p)
                }
                (None, None, paths, Some(template)) => {
                    let paths = match paths.map(Val::to_json) {
                        None => BTreeMap::new(),
                        Some(Json::Object(m)) => {
                            let mut out = BTreeMap::new();
                            for (k, v) in m {
                                let Json::String(p) = v else {
                                    return Err(format!(
                                        "{what}: `input_paths` maps names to JSONPaths, such as `{{\"order\": \"$.detail.order\"}}`"
                                    ));
                                };
                                out.insert(k, p);
                            }
                            out
                        }
                        Some(_) => {
                            return Err(format!(
                                "{what}: `input_paths` is an object of names and JSONPaths"
                            ));
                        }
                    };
                    transform::validate_template(&paths, &template)
                        .map_err(|e| format!("{what}: {e}"))?;
                    Input::Template { paths, template }
                }
                (None, None, Some(_), None) => {
                    return Err(format!("{what}: `input_paths` needs an `input_template`"));
                }
                _ => {
                    return Err(format!(
                        "{what} takes one of `input`, `input_path`, or `input_paths` with `input_template`"
                    ));
                }
            };
            targets.push(TargetDef {
                name: r.name.clone(),
                rule,
                to,
                group: text(&r.settings, "group"),
                input,
            });
        }
        Ok(Box::new(State {
            account,
            region,
            now: 0,
            buses,
            rules,
            targets,
            events: Vec::new(),
            unrouted: Vec::new(),
            routed: BTreeMap::new(),
            observations: Vec::new(),
        }))
    }
}

/// The time `millis` since the Unix epoch, as EventBridge writes an event's `time`: `2030-01-01T00:00:00Z`.
pub fn timestamp(millis: i64) -> String {
    let secs = millis.div_euclid(1000);
    let (days, rest) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

fn answer(status: u16, body: &Json) -> Answer {
    Answer {
        status,
        headers: vec![
            ("Content-Type".into(), "application/x-amz-json-1.1".into()),
            (
                "x-amzn-RequestId".into(),
                "00000000-0000-4000-8000-000000000000".into(),
            ),
        ],
        body: body.to_string().into_bytes(),
    }
}

fn validation(message: String) -> Answer {
    answer(
        400,
        &json!({"__type": "ValidationException", "message": message}),
    )
}

/// An entry of `PutEvents`, as the service sent it.
struct Entry {
    source: Option<String>,
    detail_type: Option<String>,
    detail: Option<String>,
    resources: Option<Vec<String>>,
    bus: Option<String>,
    time: Option<i64>,
}

impl Entry {
    fn of(e: &Json) -> Entry {
        let text = |n: &str| e.get(n).and_then(Json::as_str).map(String::from);
        Entry {
            source: text("Source"),
            detail_type: text("DetailType"),
            detail: text("Detail"),
            resources: e.get("Resources").and_then(Json::as_array).map(|r| {
                r.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            }),
            bus: text("EventBusName"),
            // The SDKs send a timestamp as seconds since the epoch.
            time: e
                .get("Time")
                .and_then(Json::as_f64)
                .map(|s| (s * 1000.0) as i64),
        }
    }

    fn size(&self) -> usize {
        [&self.source, &self.detail_type, &self.detail]
            .iter()
            .map(|t| t.as_ref().map_or(0, String::len))
            .sum::<usize>()
            + self
                .resources
                .as_ref()
                .map_or(0, |r| r.iter().map(String::len).sum())
    }
}

impl State {
    fn event_id(index: usize) -> String {
        format!("00000000-0000-4000-8000-{index:012}")
    }

    /// The bus a name or ARN names, by the specification's name for it.
    fn bus_named(&self, name: &str) -> Option<String> {
        let name = name.rsplit_once("event-bus/").map_or(name, |(_, n)| n);
        self.buses
            .iter()
            .find(|(_, n)| *n == name)
            .map(|(k, _)| k.clone())
    }

    /// Takes an event, and returns its index, which is its handle.
    #[allow(clippy::too_many_arguments)]
    fn take(
        &mut self,
        bus: Option<String>,
        source: &str,
        detail_type: &str,
        detail: Json,
        resources: Vec<String>,
        time: i64,
        accepted: bool,
    ) -> usize {
        let index = self.events.len();
        let envelope = json!({
            "version": "0",
            "id": State::event_id(index),
            "detail-type": detail_type,
            "source": source,
            "account": self.account,
            "time": timestamp(time),
            "region": self.region,
            "resources": resources,
            "detail": detail,
        });
        self.events.push(Event {
            bus,
            envelope,
            accepted,
        });
        if accepted {
            self.unrouted.push(index);
        }
        index
    }

    fn put_events(&mut self, params: &Json) -> Handled {
        let entries: Vec<Entry> = match params.get("Entries") {
            Some(Json::Array(e)) => e.iter().map(Entry::of).collect(),
            _ => Vec::new(),
        };
        let observe = |s: &mut State, e: &Entry, index: usize| {
            let mut fields = vec![("event".to_string(), Val::Handle(index as u64))];
            if let Some(v) = &e.source {
                fields.push(("source".into(), Val::Text(v.clone())));
            }
            if let Some(v) = &e.detail_type {
                fields.push(("detail_type".into(), Val::Text(v.clone())));
            }
            if let Some(v) = &e.detail {
                fields.push(("detail".into(), Val::from_body(v)));
            }
            if let Some(r) = &e.resources {
                fields.push((
                    "resources".into(),
                    Val::List(r.iter().map(|x| Val::Text(x.clone())).collect()),
                ));
            }
            let bus = e.bus.as_deref().unwrap_or("default");
            let resource = s.bus_named(bus).unwrap_or_else(|| bus.to_string());
            s.observations.push(Observed {
                name: "put",
                resource,
                fields,
            });
        };
        let refused = if entries.is_empty() {
            Some("1 validation error detected: Value null at 'entries' failed to satisfy constraint: Member must not be null".to_string())
        } else if entries.len() > MAX_ENTRIES {
            Some(format!(
                "1 validation error detected: Value at 'entries' failed to satisfy constraint: Member must have length less than or equal to {MAX_ENTRIES}; it has {}",
                entries.len()
            ))
        } else if entries.iter().map(Entry::size).sum::<usize>() > MAX_SIZE {
            Some("Total size of the entries in the request is over the limit.".to_string())
        } else {
            None
        };
        if let Some(message) = refused {
            // Every entry is still a call the service made (ADR 0038), and has an event that is never
            // routed.
            for e in &entries {
                let index = self.take(
                    None,
                    e.source.as_deref().unwrap_or_default(),
                    e.detail_type.as_deref().unwrap_or_default(),
                    Json::Null,
                    Vec::new(),
                    self.now,
                    false,
                );
                observe(self, e, index);
            }
            return Handled::Answer {
                answer: validation(message),
                poll: false,
            };
        }
        let mut results = Vec::new();
        let mut failed = 0;
        for e in &entries {
            let bus_name = e.bus.clone().unwrap_or_else(|| "default".into());
            let bus = self.bus_named(&bus_name);
            let detail = e.detail.as_deref().map(serde_json::from_str::<Json>);
            let error = if e.source.as_deref().is_none_or(str::is_empty) {
                Some((
                    "InvalidArgument",
                    "Parameter Source is not valid. Reason: Source is a required argument."
                        .to_string(),
                ))
            } else if e.detail_type.as_deref().is_none_or(str::is_empty) {
                Some((
                    "InvalidArgument",
                    "Parameter DetailType is not valid. Reason: DetailType is a required argument."
                        .to_string(),
                ))
            } else if e.detail.is_none() {
                Some((
                    "InvalidArgument",
                    "Parameter Detail is not valid. Reason: Detail is a required argument."
                        .to_string(),
                ))
            } else if !matches!(detail, Some(Ok(Json::Object(_)))) {
                Some(("MalformedDetail", "Detail is malformed.".to_string()))
            } else if bus.is_none() {
                Some((
                    "ResourceNotFoundException",
                    format!("Event bus {bus_name} does not exist."),
                ))
            } else {
                None
            };
            let index = self.take(
                bus,
                e.source.as_deref().unwrap_or_default(),
                e.detail_type.as_deref().unwrap_or_default(),
                match detail {
                    Some(Ok(d)) => d,
                    _ => Json::Null,
                },
                e.resources.clone().unwrap_or_default(),
                e.time.unwrap_or(self.now),
                error.is_none(),
            );
            observe(self, e, index);
            results.push(match error {
                None => json!({"EventId": State::event_id(index)}),
                Some((code, message)) => {
                    failed += 1;
                    json!({"ErrorCode": code, "ErrorMessage": message})
                }
            });
        }
        Handled::Answer {
            answer: answer(
                200,
                &json!({"FailedEntryCount": failed, "Entries": results}),
            ),
            poll: false,
        }
    }

    /// What a specification reads of the events `indices`.
    fn shown(&self, indices: &[usize]) -> Val {
        Val::List(
            indices
                .iter()
                .map(|&i| {
                    let e = &self.events[i].envelope;
                    let mut fields = BTreeMap::new();
                    for k in ["source", "detail-type", "detail"] {
                        fields.insert(k.to_string(), Val::from_json(&e[k]));
                    }
                    Val::Object(fields)
                })
                .collect(),
        )
    }

    fn rule_arn(&self, rule: &Rule) -> String {
        let bus = &self.buses[&rule.bus];
        let path = if bus == "default" {
            rule.name.clone()
        } else {
            format!("{bus}/{}", rule.name)
        };
        format!(
            "arn:aws:events:{}:{}:rule/{path}",
            self.region, self.account
        )
    }
}

impl Instance for State {
    fn clone_box(&self) -> Box<dyn Instance> {
        Box::new(self.clone())
    }

    fn handle(
        &mut self,
        now: i64,
        _id: RequestId,
        _host: &str,
        request: &Request,
        _c: &mut dyn Chooser,
    ) -> Handled {
        self.now = self.now.max(now);
        let Some(operation) = request
            .header("X-Amz-Target")
            .and_then(|t| t.strip_prefix("AWSEvents."))
        else {
            return Handled::Unsupported(format!(
                "a request that is not EventBridge's AWS JSON 1.1 protocol ({} {}, without `X-Amz-Target: AWSEvents.<operation>`)",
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
                        answer: answer(
                            400,
                            &json!({"__type": "SerializationException", "message": "the request body is not JSON"}),
                        ),
                        poll: false,
                    };
                }
            }
        };
        match operation {
            "PutEvents" if params.get("EndpointId").is_some() => Handled::Unsupported(
                "PutEvents with `EndpointId`: global endpoints are not imitated".into(),
            ),
            "PutEvents" => self.put_events(&params),
            other => Handled::Unsupported(format!(
                "`{other}`: only `PutEvents` is imitated (ADR 0047)"
            )),
        }
    }

    fn abandon(&mut self, _id: RequestId) {}

    fn ready(&self, _operation: &str, _resource: &str) -> bool {
        // A function target's events are delivered by its platform, never by the bus itself.
        false
    }

    fn perform(
        &mut self,
        now: i64,
        operation: &str,
        resource: &str,
        args: &[(String, Val)],
        _c: &mut dyn Chooser,
    ) -> Result<Performed, Refusal> {
        self.now = self.now.max(now);
        match operation {
            "put" => {
                if !self.buses.contains_key(resource) {
                    return Err(Refusal::Mistake(format!(
                        "`{resource}` is not a bus; events are put on a bus"
                    )));
                }
                let arg = |name: &str| args.iter().find(|(n, _)| n == name).map(|(_, v)| v);
                let text = |name: &str| match arg(name) {
                    Some(Val::Text(s)) if !s.is_empty() => Ok(s.clone()),
                    _ => Err(Refusal::Refused(format!(
                        "EventBridge refuses the event: `{name}` is required, and not empty"
                    ))),
                };
                let source = text("source")?;
                let detail_type = text("detail_type")?;
                let detail = match arg("detail") {
                    Some(v @ Val::Object(_)) => v.to_json(),
                    _ => {
                        return Err(Refusal::Refused(
                            "EventBridge refuses the event: its `detail` is a JSON object".into(),
                        ));
                    }
                };
                let resources = match arg("resources") {
                    None => Vec::new(),
                    Some(Val::List(items)) => {
                        let texts: Option<Vec<String>> = items
                            .iter()
                            .map(|i| match i {
                                Val::Text(s) => Some(s.clone()),
                                _ => None,
                            })
                            .collect();
                        texts.ok_or_else(|| {
                            Refusal::Mistake("`resources` is a list of texts, such as ARNs".into())
                        })?
                    }
                    Some(_) => {
                        return Err(Refusal::Mistake(
                            "`resources` is a list of texts, such as ARNs".into(),
                        ));
                    }
                };
                let index = self.take(
                    Some(resource.to_string()),
                    &source,
                    &detail_type,
                    detail,
                    resources,
                    self.now,
                    true,
                );
                Ok(Performed {
                    binds: vec![Val::Handle(index as u64)],
                    ..Performed::default()
                })
            }
            "deliver" => Err(Refusal::Mistake(
                "an event is delivered to a function by its platform; `deliver` names a target with a `function`"
                    .into(),
            )),
            other => Err(Refusal::Mistake(format!(
                "EventBridge has no operation `{other}`"
            ))),
        }
    }

    // What the service puts is a put as a specification performs it.
    fn apply_observed(
        &mut self,
        now: i64,
        observation: &str,
        resource: &str,
        fields: &[(String, Val)],
        c: &mut dyn Chooser,
    ) -> Option<Performed> {
        match observation {
            "put" => self.perform(now, "put", resource, fields, c).ok(),
            _ => None,
        }
    }

    fn results(&self, _operation: &str, _delivered: &Val) -> Vec<(String, Val)> {
        Vec::new()
    }

    fn advance(&mut self, now: i64, _c: &mut dyn Chooser) -> Vec<(RequestId, Answer)> {
        self.now = self.now.max(now);
        Vec::new()
    }

    fn next_deadline(&self) -> Option<i64> {
        None
    }

    fn idle(&self) -> bool {
        // The bus holds no request; what it routes waits for the next step.
        true
    }

    fn read(&self, resource: &str) -> Val {
        if self.buses.contains_key(resource) {
            let on: Vec<usize> = (0..self.events.len())
                .filter(|&i| {
                    self.events[i].accepted && self.events[i].bus.as_deref() == Some(resource)
                })
                .collect();
            return self.shown(&on);
        }
        self.shown(self.routed.get(resource).map_or(&[][..], Vec::as_slice))
    }

    fn observations(&mut self) -> Vec<Observed> {
        std::mem::take(&mut self.observations)
    }

    fn put(&self, handle: u64) -> Option<Vec<(String, Val)>> {
        let e = &self.events.get(usize::try_from(handle).ok()?)?.envelope;
        let mut fields = vec![
            ("source".to_string(), Val::from_json(&e["source"])),
            ("detail_type".to_string(), Val::from_json(&e["detail-type"])),
            ("detail".to_string(), Val::from_json(&e["detail"])),
        ];
        if e.get("resources")
            .is_some_and(|r| r.as_array().is_some_and(|r| !r.is_empty()))
        {
            fields.push(("resources".to_string(), Val::from_json(&e["resources"])));
        }
        Some(fields)
    }

    fn route(&mut self, now: i64, c: &mut dyn Chooser) -> Vec<Forward> {
        self.now = self.now.max(now);
        if self.unrouted.is_empty() {
            return Vec::new();
        }
        let mut now_routed = Vec::new();
        for i in std::mem::take(&mut self.unrouted) {
            if c.choose("routing_delay", 1) == 1 {
                self.unrouted.push(i);
            } else {
                now_routed.push(i);
            }
        }
        let mut order = Vec::new();
        while !now_routed.is_empty() {
            let k = c.choose("routing_order", now_routed.len() as u64 - 1) as usize;
            order.push(now_routed.remove(k));
        }
        let mut forwards = Vec::new();
        for i in order {
            let event = self.events[i].envelope.clone();
            let bus = self.events[i].bus.clone();
            let rules: Vec<Rule> = self
                .rules
                .iter()
                .filter(|r| Some(&r.bus) == bus.as_ref() && pattern::matches(&r.pattern, &event))
                .cloned()
                .collect();
            for rule in rules {
                self.routed.entry(rule.name.clone()).or_default().push(i);
                let arn = self.rule_arn(&rule);
                let targets: Vec<TargetDef> = self
                    .targets
                    .iter()
                    .filter(|t| t.rule == rule.name)
                    .cloned()
                    .collect();
                for t in targets {
                    let payload = transform::apply(&t.input, &event, &rule.name, &arn);
                    let (operation, fields) = match &t.to {
                        Target::Resource { .. } => {
                            let mut fields = vec![("body".to_string(), Val::Text(payload))];
                            if let Some(g) = &t.group {
                                fields.push(("group".into(), Val::Text(g.clone())));
                            }
                            // The event's id deduplicates it on a FIFO queue, as AWS's does.
                            fields.push(("deduplication".into(), Val::Text(State::event_id(i))));
                            ("send", fields)
                        }
                        Target::Function(_) => {
                            ("invoke", vec![("event".to_string(), Val::Text(payload))])
                        }
                    };
                    let copies = 1 + c.choose("duplicate", 1);
                    for _ in 0..copies {
                        self.routed.entry(t.name.clone()).or_default().push(i);
                        forwards.push(Forward {
                            target: t.to.clone(),
                            operation,
                            fields: fields.clone(),
                            handle: i as u64,
                        });
                    }
                }
            }
        }
        forwards
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pbt_imitation::WellBehaved;

    fn resource(kind: &str, name: &str, settings: Vec<(&str, Val)>) -> Resource {
        Resource {
            kind: kind.into(),
            name: name.into(),
            settings: settings
                .into_iter()
                .map(|(n, v)| (n.to_string(), v))
                .collect(),
        }
    }

    fn shop() -> Box<dyn Instance> {
        EventBridge::new()
            .create(
                &pbt_imitation::At {
                    host: "events.test".into(),
                    port: 80,
                    secure: false,
                },
                &[],
                &[
                    resource("bus", "shop", vec![]),
                    resource(
                        "rule",
                        "parcels",
                        vec![
                            ("bus", Val::Text("shop".into())),
                            (
                                "pattern",
                                Val::from_json(&json!({"source": [{"prefix": "carrier."}]})),
                            ),
                        ],
                    ),
                    resource(
                        "target",
                        "inbox",
                        vec![
                            ("rule", Val::Text("parcels".into())),
                            ("queue", Val::Text("sqs.inbox".into())),
                            (
                                "input_paths",
                                Val::from_json(&json!({"order": "$.detail.order"})),
                            ),
                            ("input_template", Val::Text(r#"{"order": <order>}"#.into())),
                        ],
                    ),
                ],
            )
            .expect("valid")
    }

    fn put(state: &mut Box<dyn Instance>, body: Json) -> Handled {
        state.handle(
            1_893_456_000_000,
            0,
            "events.test:80",
            &Request {
                method: "POST".into(),
                path: "/".into(),
                headers: vec![("X-Amz-Target".into(), "AWSEvents.PutEvents".into())],
                body: body.to_string().into_bytes(),
                secure: false,
                entry: None,
                client: pbt_imitation::Client::Service,
            },
            &mut WellBehaved,
        )
    }

    #[test]
    fn routes_what_matches_through_its_target() {
        let mut s = shop();
        let h = put(
            &mut s,
            json!({"Entries": [
                {"Source": "carrier.parcels", "DetailType": "ParcelDelivered", "Detail": "{\"order\":\"o1\"}", "EventBusName": "shop"},
                {"Source": "shop.web", "DetailType": "Visit", "Detail": "{}", "EventBusName": "shop"},
                {"Source": "carrier.parcels", "DetailType": "ParcelDelivered", "Detail": "not json", "EventBusName": "shop"},
            ]}),
        );
        let Handled::Answer { answer, .. } = h else {
            panic!("answered")
        };
        let body: Json = serde_json::from_slice(&answer.body).unwrap();
        assert_eq!(body["FailedEntryCount"], 1);
        assert_eq!(body["Entries"][2]["ErrorCode"], "MalformedDetail");
        assert_eq!(s.observations().len(), 3);
        let forwards = s.route(0, &mut WellBehaved);
        assert_eq!(forwards.len(), 1);
        assert_eq!(forwards[0].handle, 0);
        assert_eq!(
            forwards[0].fields[0],
            ("body".to_string(), Val::Text(r#"{"order": "o1"}"#.into()))
        );
        assert_eq!(
            forwards[0].target,
            Target::Resource {
                dependency: "sqs".into(),
                resource: "inbox".into()
            }
        );
        let Val::List(on_bus) = s.read("shop") else {
            panic!("a list")
        };
        assert_eq!(on_bus.len(), 2);
        assert!(s.route(0, &mut WellBehaved).is_empty());
    }

    #[test]
    fn refuses_more_than_ten_entries_as_a_whole() {
        let mut s = shop();
        let entries: Vec<Json> = (0..11)
            .map(|i| json!({"Source": "carrier.parcels", "DetailType": "D", "Detail": format!("{{\"i\":{i}}}"), "EventBusName": "shop"}))
            .collect();
        let Handled::Answer { answer, .. } = put(&mut s, json!({ "Entries": entries })) else {
            panic!("answered")
        };
        assert_eq!(answer.status, 400);
        assert_eq!(s.observations().len(), 11);
        assert_eq!(s.read("shop"), Val::List(Vec::new()));
        assert!(s.route(0, &mut WellBehaved).is_empty());
    }

    #[test]
    fn timestamps() {
        assert_eq!(timestamp(1_893_456_000_000), "2030-01-01T00:00:00Z");
        assert_eq!(
            timestamp(951_782_400_000 + 3_723_000),
            "2000-02-29T01:02:03Z"
        );
    }
}
