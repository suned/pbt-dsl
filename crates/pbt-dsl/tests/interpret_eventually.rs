//! `eventually` lines (ADR 0052) against an in-memory fake of a shop that ships an order it places. A correct
//! shop ships it at once or at its next request; the planted bugs never ship it, ship it twice, or ship the
//! wrong order.

mod common;

use std::sync::{Arc, Mutex};

use common::{Fake, Handler};
use pbt_dsl::{Call, Spec};
use pbt_runner::{Effect, Received};
use pbt_runtime::stateful;
use pbt_runtime::{Config, Kind, RunResult};
use serde_json::json;

const SHOP: &str = r#"
service shop {
  image = "python:3.12-alpine"
  command = ["python3", "shop.py", "--port", "{api}"]

  platform server {
    port api = 8080
  }
}

state orders = empty set

random ids = text matching /[a-z]{1,3}/

action place(id from ids) {
  do http POST "/orders/{id}" to shop.api
  when id in orders -> expect response with status 409
  otherwise         -> {
    expect response with status 201
    eventually expect http POST "/shipments" to "ship.test:80" with body {"order": id}
    afterwards id in orders
  }
}

action ping() {
  do http GET "/ping" to shop.api
  expect response with status 200
}
"#;

#[derive(Clone, Copy, Default, PartialEq, Debug)]
enum Bug {
    #[default]
    None,
    /// Ships an order after its step, at the shop's next request or once the framework next looks: correct
    /// too.
    Later,
    NeverShips,
    ShipsTwice,
    /// Ships the order placed before this one.
    ShipsPrevious,
}

#[derive(Default)]
struct State {
    orders: Vec<String>,
    effects: Vec<Effect>,
    /// Later: the orders to ship at the next request, or after the framework has looked twice.
    held: Vec<(String, u32)>,
}

#[derive(Clone, Default)]
struct Shop {
    state: Arc<Mutex<State>>,
    bug: Bug,
}

fn shipment(order: &str) -> Effect {
    Effect::Connection {
        destination: "ship.test:80".into(),
        received: Received::Http {
            method: "POST".into(),
            path: "/shipments".into(),
            headers: Vec::new(),
            body: json!({"order": order}).to_string().into_bytes(),
        },
        at: None,
    }
}

impl Handler for Shop {
    fn respond(&self, method: &str, path: &str, _body: &str) -> (u16, String) {
        let mut st = self.state.lock().unwrap();
        for (order, _) in std::mem::take(&mut st.held) {
            st.effects.push(shipment(&order));
        }
        match (method, path.strip_prefix("/orders/")) {
            ("POST", Some(id)) => {
                if st.orders.iter().any(|o| o == id) {
                    return (409, String::new());
                }
                let previous = st.orders.last().cloned();
                st.orders.push(id.to_string());
                match self.bug {
                    Bug::None => st.effects.push(shipment(id)),
                    Bug::Later => st.held.push((id.to_string(), 2)),
                    Bug::NeverShips => {}
                    Bug::ShipsTwice => {
                        st.effects.push(shipment(id));
                        st.effects.push(shipment(id));
                    }
                    Bug::ShipsPrevious => {
                        st.effects.push(shipment(previous.as_deref().unwrap_or(id)))
                    }
                }
                (201, String::new())
            }
            ("GET", None) if path == "/ping" => (200, String::new()),
            _ => (404, String::new()),
        }
    }

    fn effects(&self) -> Option<Vec<Effect>> {
        let mut st = self.state.lock().unwrap();
        let held = std::mem::take(&mut st.held);
        for (order, looks) in held {
            if looks > 1 {
                st.held.push((order, looks - 1));
            } else {
                st.effects.push(shipment(&order));
            }
        }
        Some(std::mem::take(&mut st.effects))
    }

    fn peek_effects(&self) -> Option<Vec<Effect>> {
        Some(self.state.lock().unwrap().effects.clone())
    }
}

fn run(bug: Bug) -> stateful::Report<Call> {
    let spec = Spec::parse("shop.pbt", SHOP).unwrap_or_else(|e| panic!("{e}"));
    let config = Config {
        seed: 0,
        max_cases: 200,
        ..Config::default()
    };
    stateful::check(
        &spec,
        || {
            spec.ports(Box::new(Fake(Shop {
                bug,
                ..Shop::default()
            })))
        },
        &config,
        10,
    )
}

fn failure(bug: Bug) -> (pbt_runtime::Failure, usize) {
    let report = run(bug);
    let steps = report.steps.len();
    match report.result {
        RunResult::Failed(f) => (f, steps),
        other => panic!("{bug:?} not caught: {other:?}"),
    }
}

#[test]
fn a_shop_that_ships_at_once_or_later_passes() {
    for bug in [Bug::None, Bug::Later] {
        let report = run(bug);
        assert!(
            matches!(report.result, RunResult::Passed { cases: 200 }),
            "{bug:?}: {:?}",
            report.result
        );
    }
}

#[test]
fn an_order_never_shipped_is_reported_at_settling_at_the_step_that_owed_it() {
    let (f, steps) = failure(Bug::NeverShips);
    assert_eq!(f.violation.kind, Kind::Timeout, "{:?}", f.violation);
    assert_eq!(f.violation.check, "place");
    assert_eq!(steps, 1, "{:?}", f.violation);
    assert_eq!(
        f.violation.expected,
        r#"http POST "/shipments" on "ship.test:80" with body {"order": "a"} eventually, owed since step 1"#
    );
}

#[test]
fn a_second_shipment_is_an_effect_no_line_expects() {
    let (f, steps) = failure(Bug::ShipsTwice);
    assert_eq!(f.violation.kind, Kind::Effect, "{:?}", f.violation);
    assert_eq!(steps, 1, "{:?}", f.violation);
}

#[test]
fn a_shipment_for_another_order_is_caught() {
    let (f, steps) = failure(Bug::ShipsPrevious);
    assert!(
        matches!(f.violation.kind, Kind::Effect | Kind::Timeout),
        "{:?}",
        f.violation
    );
    assert_eq!(steps, 2, "{:?}", f.violation);
}

#[test]
fn an_eventually_line_has_no_within_and_binds_only_for_its_block() {
    let within = SHOP.replace(
        r#"eventually expect http POST "/shipments" to "ship.test:80" with"#,
        r#"eventually expect http POST "/shipments" to "ship.test:80" within 1s with"#,
    );
    let e = Spec::parse("shop.pbt", &within).unwrap_err();
    assert!(
        e.contains("an `eventually` line is owed after later steps, so it has no `within`"),
        "{e}"
    );
    let binds = SHOP.replace(r#"{"order": id}"#, r#"{"order": any other}"#);
    let e = Spec::parse("shop.pbt", &binds).unwrap_err();
    assert!(
        e.contains("`other` is bound on an `eventually` line"),
        "{e}"
    );
}

#[test]
fn an_eventually_line_formats_as_written() {
    let file = pbt_dsl::parser::parse(SHOP).unwrap();
    let formatted = pbt_dsl::format::file(&file, SHOP);
    assert!(
        formatted.contains(
            r#"    eventually expect http POST "/shipments" to "ship.test:80" with body {"order": id}"#
        ),
        "{formatted}"
    );
}
