//! A function's program run against the Runtime API: a small runtime client in Python, which answers each
//! invocation by what its payload asks.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::time::Duration;

use pbt_lambda::url::FunctionUrl;
use pbt_lambda::{Function, FunctionLaunch, Outcome};

const CLIENT: &str = r#"
import json, os, sys, time, urllib.request
api = "http://" + os.environ["AWS_LAMBDA_RUNTIME_API"] + "/2018-06-01/runtime"
started = time.time()
while True:
    with urllib.request.urlopen(api + "/invocation/next") as r:
        id = r.headers["Lambda-Runtime-Aws-Request-Id"]
        deadline = int(r.headers["Lambda-Runtime-Deadline-Ms"])
        event = json.loads(r.read())
    ask = event.get("ask") if isinstance(event, dict) else None
    if ask == "sleep":
        time.sleep(10)
    if ask == "exit":
        sys.exit(3)
    if ask == "error":
        kind, body = "error", {"errorMessage": "asked", "errorType": "Asked"}
    elif ask == "env":
        kind, body = "response", {k: os.environ.get(k) for k in ["AWS_LAMBDA_FUNCTION_NAME", "AWS_REGION", "TZ", "GREETING"]}
    elif ask == "started":
        kind, body = "response", started
    elif ask is None and "rawPath" in event:
        kind, body = "response", {"statusCode": 201, "headers": {"X-Path": event["rawPath"]}, "body": event["headers"].get("x-user", "")}
    else:
        kind, body = "response", {"echo": event, "deadline_in_future": deadline > time.time() * 1000}
    req = urllib.request.Request(api + "/invocation/" + id + "/" + kind, data=json.dumps(body).encode(), method="POST")
    urllib.request.urlopen(req).read()
"#;

fn launch() -> FunctionLaunch {
    FunctionLaunch {
        name: "echo".into(),
        argv: vec!["python3".into(), "-c".into(), CLIENT.into()],
        cwd: std::env::temp_dir(),
        env: vec![("GREETING".into(), "hi".into())],
        timeout: Duration::from_millis(1500),
        handler: None,
        region: "eu-west-1".into(),
        memory_mib: 128,
        ready_timeout: Duration::from_secs(10),
    }
}

fn json(outcome: Outcome) -> serde_json::Value {
    match outcome {
        Outcome::Response(body) => serde_json::from_slice(&body).unwrap(),
        other => panic!("not a response: {other:?}"),
    }
}

#[test]
fn invocations_are_answered_and_the_environment_lives_on() {
    let f = Function::start(launch()).unwrap();
    let r = json(f.invoke(br#"{"n": 1}"#));
    assert_eq!(
        r,
        serde_json::json!({"echo": {"n": 1}, "deadline_in_future": true})
    );
    let env = json(f.invoke(br#"{"ask": "env"}"#));
    assert_eq!(
        env,
        serde_json::json!({"AWS_LAMBDA_FUNCTION_NAME": "echo", "AWS_REGION": "eu-west-1", "TZ": ":UTC", "GREETING": "hi"})
    );
    let first = json(f.invoke(br#"{"ask": "started"}"#));
    assert_eq!(json(f.invoke(br#"{"ask": "started"}"#)), first);
    assert_eq!(f.environments_started(), 1);
    // A new environment runs the program's initialisation again.
    f.new_environment();
    assert_ne!(json(f.invoke(br#"{"ask": "started"}"#)), first);
    assert_eq!(f.environments_started(), 2);
}

#[test]
fn errors_timeouts_and_exits_are_function_errors() {
    let f = Function::start(launch()).unwrap();
    match f.invoke(br#"{"ask": "error"}"#) {
        Outcome::Error(body) => assert!(String::from_utf8_lossy(&body).contains("Asked")),
        other => panic!("{other:?}"),
    }
    // An error keeps the environment.
    assert_eq!(f.environments_started(), 1);
    assert_eq!(
        f.invoke(br#"{"ask": "sleep"}"#),
        Outcome::TimedOut(Duration::from_millis(1500))
    );
    // The next invocation starts a new environment.
    json(f.invoke(br#"{"n": 2}"#));
    assert_eq!(f.environments_started(), 2);
    match f.invoke(br#"{"ask": "exit"}"#) {
        Outcome::Failed(why) => assert!(why.contains("exited"), "{why}"),
        other => panic!("{other:?}"),
    }
    json(f.invoke(br#"{"n": 3}"#));
    assert_eq!(f.environments_started(), 3);
}

#[test]
fn a_program_that_exits_at_once_is_not_ready() {
    let mut l = launch();
    l.argv = vec![
        "python3".into(),
        "-c".into(),
        "print('broken'); raise SystemExit(1)".into(),
    ];
    let e = Function::start(l).err().expect("not ready");
    assert!(e.to_string().contains("broken"), "{e}");
}

#[test]
fn a_function_url_answers_http() {
    let f = Arc::new(Function::start(launch()).unwrap());
    let url = FunctionUrl::serve(
        f,
        TcpListener::bind("127.0.0.1:0").unwrap(),
        Duration::from_millis(1500),
    );
    let mut s = TcpStream::connect(url.addr()).unwrap();
    s.write_all(b"GET /referrals/a HTTP/1.1\r\nHost: x\r\nX-User: a\r\nConnection: close\r\n\r\n")
        .unwrap();
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).unwrap();
    let r = pbt_http::parse_response(&raw).unwrap();
    assert_eq!(r.status, 201);
    assert!(
        r.headers
            .contains(&("X-Path".into(), "/referrals/a".into()))
    );
    assert_eq!(r.body, "a");
}
