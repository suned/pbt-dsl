//! Lambda's asynchronous invocation (ADR 0047): the queue the platform keeps for a function that a rule's
//! target names. It holds each event forwarded to the function, invokes the function when a specification's
//! `do eventbridge deliver` is drawn, and after a failure makes the event ready again after a minute, and
//! then two, on the service's clock. Once its retries are spent, or the event is older than its maximum age,
//! it hands an invocation record to the function's on-failure destination, as Lambda does.
//!
//! Like an imitation's state, it is a value: the model keeps a copy after every step, and every choice it
//! makes, which event comes next and whether one already handled comes again, is the test case's.

use pbt_imitation::Chooser;
use serde_json::{Value as Json, json};

/// How long Lambda waits before the second attempt; it waits twice as long before the third.
const RETRY_DELAY: i64 = 60_000;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Status {
    /// Waiting for an attempt, from `ready_at`.
    Waiting,
    /// Invoked and not yet over.
    InFlight,
    /// Succeeded, or given up on.
    Done,
}

#[derive(Debug, Clone)]
struct Pending {
    /// The handle of what was forwarded: the dependency it was made by and its own handle there.
    origin: (usize, u64),
    payload: String,
    enqueued: i64,
    attempts: u32,
    ready_at: i64,
    status: Status,
    /// Whether the last invocation with it succeeded.
    succeeded: Option<bool>,
}

/// A function's asynchronous invocation queue.
#[derive(Debug, Clone)]
pub struct Queue {
    pub function: String,
    arn: String,
    retries: u32,
    max_age: i64,
    /// Where an event that failed for good goes: a dependency and its queue.
    pub on_failure: Option<(String, String)>,
    events: Vec<Pending>,
}

impl Queue {
    pub fn new(
        function: &str,
        region: &str,
        retries: u32,
        max_age: i64,
        on_failure: Option<(String, String)>,
    ) -> Queue {
        Queue {
            function: function.to_string(),
            arn: format!("arn:aws:lambda:{region}:000000000000:function:{function}"),
            retries,
            max_age,
            on_failure,
            events: Vec::new(),
        }
    }

    /// Takes an event forwarded to the function.
    pub fn enqueue(&mut self, origin: (usize, u64), payload: String, now: i64) {
        self.events.push(Pending {
            origin,
            payload,
            enqueued: now,
            attempts: 0,
            ready_at: now,
            status: Status::Waiting,
            succeeded: None,
        });
    }

    fn waiting(&self, now: i64) -> Vec<usize> {
        (0..self.events.len())
            .filter(|&i| {
                let e = &self.events[i];
                e.status == Status::Waiting && e.ready_at <= now
            })
            .collect()
    }

    fn handled(&self) -> Vec<usize> {
        (0..self.events.len())
            .filter(|&i| {
                self.events[i].status == Status::Done && self.events[i].succeeded == Some(true)
            })
            .collect()
    }

    /// Whether an invocation can happen now: an event is ready for an attempt, or one already handled may
    /// come again.
    pub fn ready(&self, now: i64) -> bool {
        !self.waiting(now).is_empty() || !self.handled().is_empty()
    }

    /// Picks the event the next invocation carries, and marks it in flight: which of those ready, or, as a
    /// departure, one already handled, as Lambda may invoke a function twice with one event. Returns its
    /// index, and whether it was delivered again only because nothing else was ready.
    pub fn deliver(&mut self, now: i64, c: &mut dyn Chooser) -> (usize, bool) {
        let waiting = self.waiting(now);
        let handled = self.handled();
        // Always the same choices, whatever is held, so that a choice means the same when an earlier step is
        // shrunk away.
        let chosen = c.choose("redelivery", u64::from(!handled.is_empty())) == 1;
        let again = chosen || waiting.is_empty();
        let pool = if again { &handled } else { &waiting };
        let point = if again { "redelivery" } else { "reordering" };
        let i = pool[c.choose(point, pool.len() as u64 - 1) as usize];
        let e = &mut self.events[i];
        if !again {
            e.attempts += 1;
        }
        e.status = Status::InFlight;
        (i, again && !chosen)
    }

    /// The handle and payload of event `i`.
    pub fn event(&self, i: usize) -> ((usize, u64), &str) {
        (self.events[i].origin, &self.events[i].payload)
    }

    /// Whether the last invocation with event `i` succeeded.
    pub fn succeeded(&self, i: usize) -> bool {
        self.events[i].succeeded == Some(true)
    }

    /// Records how the invocation with event `i` ended, at `now`. An event that failed for good returns the
    /// invocation record for the on-failure destination.
    pub fn complete(&mut self, i: usize, ok: bool, response: &str, now: i64) -> Option<String> {
        let (retries, max_age) = (self.retries, self.max_age);
        let e = &mut self.events[i];
        e.succeeded = Some(ok);
        if ok {
            e.status = Status::Done;
            return None;
        }
        if e.attempts > retries {
            e.status = Status::Done;
            return Some(self.record(i, "RetriesExhausted", response, now));
        }
        e.ready_at = now + RETRY_DELAY * i64::from(e.attempts);
        e.status = Status::Waiting;
        if e.ready_at - e.enqueued > max_age {
            e.status = Status::Done;
            return Some(self.record(i, "EventAgeExceeded", response, now));
        }
        None
    }

    /// Gives up on the events waiting longer than their maximum age at `now`, returning each one's handle
    /// and invocation record.
    pub fn expire(&mut self, now: i64) -> Vec<((usize, u64), String)> {
        let mut out = Vec::new();
        for i in 0..self.events.len() {
            let e = &self.events[i];
            if e.status == Status::Waiting && now - e.enqueued > self.max_age {
                self.events[i].status = Status::Done;
                let record = self.record(i, "EventAgeExceeded", "", now);
                out.push((self.events[i].origin, record));
            }
        }
        out
    }

    fn record(&self, i: usize, condition: &str, response: &str, now: i64) -> String {
        let e = &self.events[i];
        let payload =
            serde_json::from_str::<Json>(&e.payload).unwrap_or(Json::String(e.payload.clone()));
        let response = serde_json::from_str::<Json>(response).unwrap_or(Json::Null);
        json!({
            "version": "1.0",
            "timestamp": pbt_eventbridge::timestamp(now),
            "requestContext": {
                "requestId": format!("00000000-0000-4000-8000-{i:012}"),
                "functionArn": format!("{}:$LATEST", self.arn),
                "condition": condition,
                "approximateInvokeCount": e.attempts,
            },
            "requestPayload": payload,
            "responseContext": {
                "statusCode": 200,
                "executedVersion": "$LATEST",
                "functionError": "Unhandled",
            },
            "responsePayload": response,
        })
        .to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pbt_imitation::WellBehaved;

    #[test]
    fn retries_after_a_minute_then_two_then_gives_up() {
        let mut q = Queue::new("loyalty", "eu-west-1", 2, 6 * 3_600_000, None);
        q.enqueue((0, 7), "{}".into(), 0);
        assert!(q.ready(0));
        let (i, _) = q.deliver(0, &mut WellBehaved);
        assert_eq!(q.event(i).0, (0, 7));
        assert_eq!(q.complete(i, false, "", 0), None);
        assert!(!q.ready(59_999));
        assert!(q.ready(60_000));
        q.deliver(60_000, &mut WellBehaved);
        assert_eq!(q.complete(i, false, "", 60_000), None);
        assert!(!q.ready(179_999));
        q.deliver(180_000, &mut WellBehaved);
        let record = q
            .complete(i, false, "{\"errorMessage\":\"x\"}", 180_000)
            .expect("given up");
        assert!(record.contains("RetriesExhausted"));
        assert!(!q.ready(1_000_000));
    }

    #[test]
    fn a_handled_event_may_come_again() {
        let mut q = Queue::new("loyalty", "eu-west-1", 2, 6 * 3_600_000, None);
        q.enqueue((0, 1), "{}".into(), 0);
        let (i, _) = q.deliver(0, &mut WellBehaved);
        q.complete(i, true, "null", 0);
        assert!(q.ready(0));
        let (j, forced) = q.deliver(0, &mut WellBehaved);
        assert_eq!((i, forced), (j, true));
    }

    #[test]
    fn events_expire() {
        let mut q = Queue::new("loyalty", "eu-west-1", 2, 60_000, None);
        q.enqueue((0, 1), "{}".into(), 0);
        assert!(q.expire(60_000).is_empty());
        assert_eq!(q.expire(60_001).len(), 1);
        assert!(!q.ready(60_001));
    }
}
