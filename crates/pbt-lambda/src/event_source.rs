//! An SQS event source (ADR 0043): the platform's poller, which receives batches of messages from a queue,
//! invokes the function with each, and deletes the messages Lambda would delete.
//!
//! The poller is a client of the queue over SQS's AWS JSON 1.0 protocol, as Lambda's own poller is, so the
//! framework's imitation of SQS serves it as it serves any consumer: a receive is held until the
//! specification delivers, and what is delivered, and how many at once, are the imitation's choices.

use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

use crate::{Function, Outcome};

/// How an event source reads its queue and reads the function's responses.
#[derive(Debug, Clone)]
pub struct EventSourceLaunch {
    /// Where the queue's imitation listens: `<host>:<port>`.
    pub sqs: SocketAddr,
    /// The queue's name in SQS.
    pub queue: String,
    pub batch_size: u64,
    pub report_batch_item_failures: bool,
    pub region: String,
}

/// What the poller is doing.
const STARTING: u8 = 0;
/// Waiting in a receive for messages.
const RECEIVING: u8 = 1;
/// Invoking the function with a batch, or deleting what it applied.
const WORKING: u8 = 2;

/// A running event source, polling until it is dropped.
pub struct EventSource {
    phase: Arc<AtomicU8>,
    stopped: Arc<AtomicBool>,
}

impl EventSource {
    /// Starts polling the queue for `function`.
    pub fn start(function: Arc<Function>, launch: EventSourceLaunch) -> EventSource {
        let phase = Arc::new(AtomicU8::new(STARTING));
        let stopped = Arc::new(AtomicBool::new(false));
        let (p, s) = (Arc::clone(&phase), Arc::clone(&stopped));
        thread::spawn(move || poll(&function, &launch, &p, &s));
        EventSource { phase, stopped }
    }

    /// Whether the poller is waiting for messages, with no invocation in progress.
    pub fn waiting(&self) -> bool {
        self.phase.load(Ordering::SeqCst) == RECEIVING
    }

    /// `waiting`, as a function that outlives the borrow.
    pub fn waiting_flag(&self) -> Box<dyn Fn() -> bool + Send + Sync> {
        let phase = Arc::clone(&self.phase);
        Box::new(move || phase.load(Ordering::SeqCst) == RECEIVING)
    }
}

impl Drop for EventSource {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::SeqCst);
    }
}

fn poll(function: &Function, launch: &EventSourceLaunch, phase: &AtomicU8, stopped: &AtomicBool) {
    let Ok(url) = call(launch, "GetQueueUrl", &json!({"QueueName": launch.queue})).and_then(|r| {
        r["QueueUrl"]
            .as_str()
            .map(String::from)
            .ok_or_else(|| io::Error::other("no QueueUrl"))
    }) else {
        return;
    };
    let arn = format!(
        "arn:aws:sqs:{}:000000000000:{}",
        launch.region, launch.queue
    );
    while !stopped.load(Ordering::SeqCst) {
        phase.store(RECEIVING, Ordering::SeqCst);
        let received = call(
            launch,
            "ReceiveMessage",
            &json!({
                "QueueUrl": url,
                "MaxNumberOfMessages": launch.batch_size,
                "WaitTimeSeconds": 20,
                "AttributeNames": ["All"],
                "MessageSystemAttributeNames": ["All"],
                "MessageAttributeNames": ["All"],
            }),
        );
        let messages = match received {
            Ok(r) => r["Messages"].as_array().cloned().unwrap_or_default(),
            // The test case is over, and the imitation with it.
            Err(_) => {
                if stopped.load(Ordering::SeqCst) {
                    return;
                }
                thread::sleep(Duration::from_millis(10));
                continue;
            }
        };
        if messages.is_empty() {
            continue;
        }
        phase.store(WORKING, Ordering::SeqCst);
        let records: Vec<Value> = messages
            .iter()
            .map(|m| record(m, &arn, &launch.region))
            .collect();
        let event = json!({"Records": records});
        let outcome = function.invoke(event.to_string().as_bytes());
        for m in deleted(&messages, &outcome, launch.report_batch_item_failures) {
            let _ = call(
                launch,
                "DeleteMessage",
                &json!({"QueueUrl": url, "ReceiptHandle": m["ReceiptHandle"]}),
            );
        }
    }
}

/// An SQS record of a Lambda event, for a message as `ReceiveMessage` gives it.
pub fn record(message: &Value, arn: &str, region: &str) -> Value {
    let mut attributes = message["Attributes"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    for (name, default) in [
        ("ApproximateReceiveCount", "1"),
        ("SentTimestamp", "0"),
        ("SenderId", "AIDAIENQZJOLO23YVJ4VO"),
        ("ApproximateFirstReceiveTimestamp", "0"),
    ] {
        attributes
            .entry(name)
            .or_insert_with(|| Value::from(default));
    }
    // Each message attribute as Lambda writes it, in camel case and with the lists it always gives
    // (ADR 0055).
    let message_attributes: serde_json::Map<String, Value> = message["MessageAttributes"]
        .as_object()
        .map(|given| {
            given
                .iter()
                .map(|(name, a)| {
                    (
                        name.clone(),
                        json!({
                            "stringValue": a["StringValue"],
                            "stringListValues": [],
                            "binaryListValues": [],
                            "dataType": a["DataType"],
                        }),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    let mut record = json!({
        "messageId": message["MessageId"],
        "receiptHandle": message["ReceiptHandle"],
        "body": message["Body"],
        "attributes": attributes,
        "messageAttributes": message_attributes,
        "md5OfBody": message["MD5OfBody"],
        "eventSource": "aws:sqs",
        "eventSourceARN": arn,
        "awsRegion": region,
    });
    if let Some(md5) = message.get("MD5OfMessageAttributes") {
        record["md5OfMessageAttributes"] = md5.clone();
    }
    record
}

/// The messages of a batch Lambda deletes after an invocation: none after a function error; with
/// `ReportBatchItemFailures`, those the response does not list as failures, unless it names a failure by
/// anything but the message id of one of the batch's messages, or is not JSON, which fails the whole batch;
/// otherwise all.
pub fn deleted<'a>(messages: &'a [Value], outcome: &Outcome, report: bool) -> Vec<&'a Value> {
    let Outcome::Response(body) = outcome else {
        return Vec::new();
    };
    if !report {
        return messages.iter().collect();
    }
    let Ok(response) = serde_json::from_slice::<Value>(body) else {
        return Vec::new();
    };
    let failures = match response.get("batchItemFailures") {
        None | Some(Value::Null) => return messages.iter().collect(),
        Some(Value::Array(f)) => f,
        Some(_) => return Vec::new(),
    };
    let ids: Vec<&str> = messages
        .iter()
        .filter_map(|m| m["MessageId"].as_str())
        .collect();
    let mut failed = Vec::new();
    for f in failures {
        match f.get("itemIdentifier").and_then(Value::as_str) {
            Some(id) if !id.is_empty() && ids.contains(&id) => failed.push(id),
            _ => return Vec::new(),
        }
    }
    messages
        .iter()
        .filter(|m| {
            !m["MessageId"]
                .as_str()
                .is_some_and(|id| failed.contains(&id))
        })
        .collect()
}

/// Calls SQS action `action` and gives its answer, or fails if the connection does or the answer is not a
/// success.
fn call(launch: &EventSourceLaunch, action: &str, params: &Value) -> io::Result<Value> {
    let mut stream = TcpStream::connect(launch.sqs)?;
    let headers = vec![
        ("Host".to_string(), launch.sqs.to_string()),
        (
            "Content-Type".to_string(),
            "application/x-amz-json-1.0".to_string(),
        ),
        ("X-Amz-Target".to_string(), format!("AmazonSQS.{action}")),
    ];
    let body = params.to_string();
    stream.write_all(&request(&headers, &body))?;
    let mut raw = Vec::new();
    let mut buf = [0; 8192];
    loop {
        if let Some(end) = pbt_http::response_end(&raw) {
            raw.truncate(end);
            break;
        }
        match stream.read(&mut buf)? {
            0 => break,
            n => raw.extend_from_slice(&buf[..n]),
        }
    }
    let response = pbt_http::parse_response(&raw)?;
    if response.status != 200 {
        return Err(io::Error::other(format!(
            "{action}: {} {}",
            response.status, response.body
        )));
    }
    serde_json::from_str(&response.body).map_err(io::Error::other)
}

/// A request to SQS. `pbt_http::encode_request` names the host `sut`, and the imitation builds queue URLs
/// from the host the request names, so the request is written here.
fn request(headers: &[(String, String)], body: &str) -> Vec<u8> {
    let mut head = "POST / HTTP/1.1\r\nConnection: close\r\n".to_string();
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str(&format!("Content-Length: {}\r\n\r\n", body.len()));
    let mut out = head.into_bytes();
    out.extend_from_slice(body.as_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn batch() -> Vec<Value> {
        ["a", "b", "c"]
            .iter()
            .map(|id| json!({"MessageId": id, "ReceiptHandle": format!("rh-{id}")}))
            .collect()
    }

    fn ids(v: Vec<&Value>) -> Vec<&str> {
        v.iter().map(|m| m["MessageId"].as_str().unwrap()).collect()
    }

    #[test]
    fn what_lambda_deletes() {
        let m = batch();
        let r = |s: &str| Outcome::Response(s.as_bytes().to_vec());
        assert_eq!(ids(deleted(&m, &r("null"), false)), ["a", "b", "c"]);
        assert_eq!(
            ids(deleted(&m, &Outcome::Error(Vec::new()), false)),
            Vec::<&str>::new()
        );
        assert_eq!(
            ids(deleted(
                &m,
                &Outcome::TimedOut(Duration::from_secs(1)),
                true
            )),
            Vec::<&str>::new()
        );
        // Without `ReportBatchItemFailures`, a response that lists failures is a success.
        let partial = r#"{"batchItemFailures":[{"itemIdentifier":"b"}]}"#;
        assert_eq!(ids(deleted(&m, &r(partial), false)), ["a", "b", "c"]);
        assert_eq!(ids(deleted(&m, &r(partial), true)), ["a", "c"]);
        assert_eq!(
            ids(deleted(&m, &r(r#"{"batchItemFailures":[]}"#), true)),
            ["a", "b", "c"]
        );
        assert_eq!(ids(deleted(&m, &r("{}"), true)), ["a", "b", "c"]);
        // A failure named by anything but a message id of the batch fails the whole batch.
        for bad in [
            r#"{"batchItemFailures":[{"itemIdentifier":"rh-b"}]}"#,
            r#"{"batchItemFailures":[{"itemIdentifier":""}]}"#,
            r#"{"batchItemFailures":[{}]}"#,
            "not json",
        ] {
            assert_eq!(ids(deleted(&m, &r(bad), true)), Vec::<&str>::new(), "{bad}");
        }
    }

    #[test]
    fn a_record_carries_the_message_s_attributes_as_lambda_writes_them() {
        let message = json!({
            "MessageId": "a",
            "ReceiptHandle": "rh-a",
            "Body": "{}",
            "MD5OfBody": "x",
            "MD5OfMessageAttributes": "y",
            "MessageAttributes": {"taskName": {"DataType": "String", "StringValue": "Approve"}},
        });
        let r = record(&message, "arn", "eu-west-1");
        assert_eq!(
            r["messageAttributes"],
            json!({"taskName": {
                "stringValue": "Approve",
                "stringListValues": [],
                "binaryListValues": [],
                "dataType": "String",
            }})
        );
        assert_eq!(r["md5OfMessageAttributes"], "y");
        let bare = record(&json!({"MessageId": "b"}), "arn", "eu-west-1");
        assert_eq!(bare["messageAttributes"], json!({}));
        assert!(bare.get("md5OfMessageAttributes").is_none());
    }
}
