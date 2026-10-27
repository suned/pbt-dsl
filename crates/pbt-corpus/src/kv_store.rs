//! A stand-in specification for `corpus/kv-store`, written against the runtime's internal API until the
//! DSL exists (ADR 0004). It follows `corpus/kv-store/SPEC.md`.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use pbt_http::Client;
use pbt_runner::Process;
use pbt_runtime::generate::{pick, string};
use pbt_runtime::stateful::StateMachine;
use pbt_runtime::{Choices, Kind, Violation};

use crate::expected::Step;

/// Key characters, simplest first. Keys match `[A-Za-z0-9_-]{1,64}`.
const KEY_ALPHABET: &[char] = &[
    'a', 'b', 'c', 'd', 'e', 'f', 'g', 'h', 'i', 'j', 'k', 'l', 'm', 'n', 'o', 'p', 'q', 'r', 's',
    't', 'u', 'v', 'w', 'x', 'y', 'z', '0', '1', '2', '3', '4', '5', '6', '7', '8', '9', 'A', 'B',
    'C', 'D', 'E', 'F', 'G', 'H', 'I', 'J', 'K', 'L', 'M', 'N', 'O', 'P', 'Q', 'R', 'S', 'T', 'U',
    'V', 'W', 'X', 'Y', 'Z', '_', '-',
];

/// Value characters, simplest first. A few are enough to tell values apart, and `é` checks UTF-8 handling.
const VALUE_ALPHABET: &[char] = &['0', '1', 'a', 'b', 'Z', ' ', '-', 'é'];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Put { key: String, value: String },
    Get { key: String },
    Delete { key: String },
    Size,
}

impl Command {
    pub fn name(&self) -> &'static str {
        match self {
            Command::Put { .. } => "put",
            Command::Get { .. } => "get",
            Command::Delete { .. } => "delete",
            Command::Size => "size",
        }
    }

    /// The command in the form `expected.json` uses.
    pub fn to_step(&self) -> Step {
        let (key, value) = match self {
            Command::Put { key, value } => (Some(key.clone()), Some(value.clone())),
            Command::Get { key } | Command::Delete { key } => (Some(key.clone()), None),
            Command::Size => (None, None),
        };
        Step {
            op: self.name().into(),
            key,
            value,
        }
    }
}

#[derive(Debug, Default)]
pub struct Model {
    store: BTreeMap<String, String>,
    /// Every key put so far, in order. Generation reuses them so that commands hit the same keys, including
    /// keys that have since been deleted. This is generator state, not part of the specification.
    known: Vec<String>,
}

pub struct Sut {
    _process: Process,
    client: Client,
}

pub type Response = Result<pbt_http::Response, String>;

pub struct KvStore;

impl KvStore {
    /// A factory that starts a fresh SUT for every test case.
    pub fn new_sut(argv: Vec<String>, dir: PathBuf) -> impl FnMut() -> Sut {
        move || {
            let process = Process::start(&argv, &dir, Duration::from_secs(10))
                .unwrap_or_else(|e| panic!("start {argv:?}: {e}"));
            let client = Client::new(process.addr(), Duration::from_secs(5));
            Sut {
                _process: process,
                client,
            }
        }
    }
}

fn key(model: &Model, c: &mut Choices) -> String {
    if !model.known.is_empty() && c.draw(1) == 0 {
        pick(c, &model.known).clone()
    } else {
        string(c, KEY_ALPHABET, 1, 64, 1)
    }
}

impl StateMachine for KvStore {
    type Model = Model;
    type Command = Command;
    type Sut = Sut;
    type Response = Response;

    fn init_model(&self) -> Model {
        Model::default()
    }

    fn gen_command(&self, model: &Model, c: &mut Choices) -> Command {
        match c.draw(3) {
            0 => Command::Put {
                key: key(model, c),
                value: string(c, VALUE_ALPHABET, 0, 32, 3),
            },
            1 => Command::Get { key: key(model, c) },
            2 => Command::Delete { key: key(model, c) },
            _ => Command::Size,
        }
    }

    fn run(&self, sut: &mut Sut, command: &Command) -> Response {
        let (method, path, body) = match command {
            Command::Put { key, value } => ("PUT", format!("/kv/{key}"), Some(value.as_str())),
            Command::Get { key } => ("GET", format!("/kv/{key}"), None),
            Command::Delete { key } => ("DELETE", format!("/kv/{key}"), None),
            Command::Size => ("GET", "/size".to_string(), None),
        };
        sut.client
            .request(method, &path, body)
            .map_err(|e| e.to_string())
    }

    fn check(
        &self,
        model: &mut Model,
        command: &Command,
        response: &Response,
    ) -> Result<(), Violation> {
        let (kind, status, body) = match command {
            Command::Put { key, value } => {
                if !model.known.contains(key) {
                    model.known.push(key.clone());
                }
                let status = if model.store.insert(key.clone(), value.clone()).is_some() {
                    200
                } else {
                    201
                };
                (Kind::Response, status, String::new())
            }
            Command::Get { key } => match model.store.get(key) {
                Some(value) => (Kind::Response, 200, value.clone()),
                None => (Kind::Response, 404, String::new()),
            },
            Command::Delete { key } => match model.store.remove(key) {
                Some(_) => (Kind::Response, 204, String::new()),
                None => (Kind::Response, 404, String::new()),
            },
            // The size invariant: `/size` equals the number of stored keys.
            Command::Size => (Kind::Invariant, 200, model.store.len().to_string()),
        };
        let expected = format!("{status} {body:?}");
        let observed = match response {
            Ok(r) if r.status == status && r.body == body => return Ok(()),
            Ok(r) => format!("{} {:?}", r.status, r.body),
            Err(e) => format!("no response: {e}"),
        };
        Err(Violation {
            kind,
            check: command.name().into(),
            expected,
            observed,
        })
    }
}
