//! The checker's messages for common mistakes, each made in an otherwise correct copy of the kv-store
//! specification. A change to a message is a change to what agents and reviewers see, so it shows up here.

use pbt_dsl::Spec;

const KV_STORE: &str = include_str!("../../../corpus/kv-store/kv-store.pbt");

/// The rendered errors after replacing `from` with `to` in the kv-store specification.
fn errors(from: &str, to: &str) -> String {
    assert!(KV_STORE.contains(from), "{from:?} is not in kv-store.pbt");
    let src = KV_STORE.replacen(from, to, 1);
    Spec::parse("kv-store.pbt", &src).expect_err("the specification has a mistake")
}

#[test]
fn kv_store_is_correct() {
    Spec::parse("kv-store.pbt", KV_STORE).unwrap();
}

#[test]
fn misspelled_field() {
    assert_eq!(
        errors(
            "otherwise         -> expect status 404\n}\n\naction delete",
            "otherwise         -> expect stauts 404\n}\n\naction delete"
        ),
        "kv-store.pbt:26:31: error: `stauts` is not a field of an http response; its fields are `status` and `body`\n   |\n26 |   otherwise         -> expect stauts 404\n   |                               ^^^^^^\n"
    );
}

#[test]
fn wrongly_typed_field() {
    assert_eq!(
        errors(
            "expect status 204, body \"\"",
            "expect status \"204\", body \"\""
        ),
        "kv-store.pbt:31:38: error: `status` is a number, but this is text\n   |\n31 |   when key in store -> expect status \"204\", body \"\"\n   |                                      ^^^^^\n"
    );
}

#[test]
fn postcondition_without_a_value() {
    assert_eq!(
        errors("afterwards key not in store", "afterwards key in store"),
        "kv-store.pbt:33:14: error: `key in store` does not say which value `key` should have; write `store[key] = …`\n   |\n33 |   afterwards key in store\n   |              ^^^^^^^^^^^^\n"
    );
}

#[test]
fn postcondition_that_determines_no_state() {
    assert_eq!(
        errors(
            "afterwards store[key] = value",
            "afterwards count(store) = 3"
        ),
        "kv-store.pbt:20:14: error: this does not determine a single next state; an `afterwards` line must be `x = …`, `x[k] = …` or `k not in x`, where `x` is a state\n   |\n20 |   afterwards count(store) = 3\n   |              ^^^^^^^^^^^^^^^^\n"
    );
}

#[test]
fn contradicting_postconditions() {
    assert_eq!(
        errors(
            "afterwards store[key] = value",
            "afterwards store[key] = value\n  afterwards key not in store"
        ),
        "kv-store.pbt:21:3: error: this contradicts an earlier `afterwards` line about `store`: each part of the state can be stated once\n   |\n21 |   afterwards key not in store\n   |   ^^^^^^^^^^^^^^^^^^^^^^^^^^^\n"
    );
}

#[test]
fn unknown_port() {
    assert_eq!(
        errors("\"/size\" on api", "\"/size\" on apii"),
        "kv-store.pbt:37:31: error: `apii` is not a port of the service; the service's ports are `api`\n   |\n37 |   request http GET \"/size\" on apii\n   |                               ^^^^\n"
    );
}

#[test]
fn rules_without_otherwise() {
    assert_eq!(
        errors("  otherwise         -> expect status 201, body \"\"\n", ""),
        "kv-store.pbt:18:3: error: the `when` rules need an `otherwise` rule at the end, for the cases no `when` covers\n   |\n18 |   when key in store -> expect status 200, body \"\"\n   |   ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^\n"
    );
}

#[test]
fn argument_from_a_state() {
    assert_eq!(
        errors("key from keys, value", "key from store, value"),
        "kv-store.pbt:16:21: error: `store` is a state; arguments are drawn from `random` definitions\n   |\n16 | action put(key from store, value from values) {\n   |                     ^^^^^\n"
    );
}

#[test]
fn random_with_only_earlier() {
    assert_eq!(
        errors("random values = text", "random values = earlier values"),
        "kv-store.pbt:14:8: error: `values` only draws earlier values, so it has nothing to draw first; add an alternative such as `or text`\n   |\n14 | random values = earlier values\n   |        ^^^^^^\n"
    );
}

#[test]
fn backwards_repetition() {
    assert_eq!(
        errors("{1,64}", "{64,1}"),
        "kv-store.pbt:13:59: error: `{64,1}` allows no repetitions: 1 is less than 64\n   |\n13 | random keys = earlier keys or text matching /[A-Za-z0-9_-]{64,1}/\n   |                                                           ^\n"
    );
}

#[test]
fn state_in_a_request() {
    assert_eq!(
        errors(
            "\"/kv/{key}\" on api with body value",
            "\"/kv/{key}\" on api with body store"
        ),
        "kv-store.pbt:17:49: error: `store` cannot be used in a request; version 1 builds requests from the action's arguments\n   |\n17 |   request http PUT \"/kv/{key}\" on api with body store\n   |                                                 ^^^^^\n"
    );
}

#[test]
fn syntax_error() {
    assert_eq!(
        errors("action get(key from keys)", "action get(key keys)"),
        "kv-store.pbt:23:16: error: expected `from`, found `keys`\n   |\n23 | action get(key keys) {\n   |                ^^^^\n"
    );
}

#[test]
fn missing_image() {
    assert_eq!(
        errors(
            "  image = \"python:3.12-alpine@sha256:5789aa194f757888f41fa3d48e14b6feaa1b57c0af0b56fcb1372d6474d3bff0\"\n",
            ""
        ),
        "kv-store.pbt:2:9: error: `kv_store` needs an `image`, such as `image = \"python:3.12-alpine\"`\n  |\n2 | service kv_store {\n  |         ^^^^^^^^\n"
    );
}

#[test]
fn unknown_port_in_command() {
    assert_eq!(
        errors("\"{api}\"", "\"{apii}\""),
        "kv-store.pbt:6:50: error: `apii` is not a port of the service; the service's ports are `api`\n  |\n6 |   command = [\"python3\", \"server.py\", \"--port\", \"{apii}\"]\n  |                                                  ^^^^\n"
    );
}

#[test]
fn port_out_of_range() {
    assert_eq!(
        errors("port api = 8080", "port api = 80800"),
        "kv-store.pbt:7:14: error: a port number is between 1 and 65535\n  |\n7 |   port api = 80800\n  |              ^^^^^\n"
    );
}

#[test]
fn duplicate_command() {
    assert_eq!(
        errors(
            "  port api = 8080\n",
            "  port api = 8080\n  command = [\"python3\"]\n"
        ),
        "kv-store.pbt:8:3: error: there is already a `command` in this service\n  |\n8 |   command = [\"python3\"]\n  |   ^^^^^^^^^^^^^^^^^^^^^\n"
    );
}

#[test]
fn workdir_not_a_string() {
    assert_eq!(
        errors("workdir = \"/sut\"", "workdir = 1"),
        "kv-store.pbt:5:13: error: `workdir` must be a string, such as \"/app\"\n  |\n5 |   workdir = 1\n  |             ^\n"
    );
}

#[test]
fn relative_layer_path() {
    assert_eq!(
        errors("layer \".\" at \"/sut\"", "layer \".\" at \"sut\""),
        "kv-store.pbt:4:16: error: where a layer appears must be an absolute path, such as \"/app\"\n  |\n4 |   layer \".\" at \"sut\"\n  |                ^^^^^\n"
    );
}

#[test]
fn unknown_duration_unit() {
    assert_eq!(
        errors("ready_timeout = 10s", "ready_timeout = 10h"),
        "kv-store.pbt:8:19: error: unknown unit `h`; durations use `ms`, `s` or `m`, such as `10s`\n  |\n8 |   ready_timeout = 10h\n  |                   ^^^\n"
    );
}
