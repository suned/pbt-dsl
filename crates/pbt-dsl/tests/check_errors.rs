//! The checker's messages for common mistakes, each made in an otherwise correct copy of a corpus
//! specification. A change to a message is a change to what agents and reviewers see, so it shows up here.

use pbt_dsl::Spec;

const KV_STORE: &str = include_str!("../../../corpus/kv-store/kv-store.pbt");
const ACCOUNTS: &str = include_str!("../../../corpus/accounts/accounts.pbt");
const ATTACHMENTS: &str = include_str!("../../../corpus/attachments/attachments.pbt");
const ORDERS: &str = include_str!("../../../corpus/orders/orders.pbt");
const CANVASES: &str = include_str!("../../../corpus/canvases/canvases.pbt");
const SHOP: &str = include_str!("../../../corpus/shop/shop.pbt");
const REFERRALS: &str = include_str!("../../../corpus/referrals/referrals.pbt");
const NOTES: &str = include_str!("../../../corpus/notes/notes.pbt");

/// The rendered errors after replacing `from` with `to` in the specification `src`, named `name`.
fn errors_in(name: &str, src: &str, from: &str, to: &str) -> String {
    assert!(src.contains(from), "{from:?} is not in {name}");
    let src = src.replacen(from, to, 1);
    Spec::parse(name, &src).expect_err("the specification has a mistake")
}

fn errors(from: &str, to: &str) -> String {
    errors_in("kv-store.pbt", KV_STORE, from, to)
}

fn accounts_errors(from: &str, to: &str) -> String {
    errors_in("accounts.pbt", ACCOUNTS, from, to)
}

#[test]
fn corpus_specifications_are_correct() {
    Spec::parse("kv-store.pbt", KV_STORE).unwrap();
    Spec::parse("accounts.pbt", ACCOUNTS).unwrap();
    Spec::parse("attachments.pbt", ATTACHMENTS).unwrap();
    Spec::parse("orders.pbt", ORDERS).unwrap();
    Spec::parse("canvases.pbt", CANVASES).unwrap();
    Spec::parse("shop.pbt", SHOP).unwrap();
    Spec::parse("referrals.pbt", REFERRALS).unwrap();
    Spec::parse("notes.pbt", NOTES).unwrap();
}

/// The first line of the error after replacing `from` with `to` in shop.pbt, which has three services
/// (ADR 0041).
fn shop_error(from: &str, to: &str) -> String {
    errors_in("shop.pbt", SHOP, from, to)
        .lines()
        .next()
        .expect("an error")
        .to_string()
}

#[test]
fn several_services_errors() {
    assert_eq!(
        shop_error("to inventory.api", "to inventry.api"),
        "shop.pbt:53:33: error: `inventry` is not a service; a request goes to a port of one of `checkout`, `inventory` and `payments`"
    );
    assert_eq!(
        shop_error("to inventory.api", "to inventory.apii"),
        "shop.pbt:53:43: error: `apii` is not a port of `inventory`; its ports are `api`"
    );
    assert_eq!(
        shop_error("\"http://{inventory.api}\"", "\"http://{inventry.api}\""),
        "shop.pbt:7:78: error: `inventry` is not a service; the services are `checkout`, `inventory` and `payments`"
    );
    assert_eq!(
        shop_error("\"http://{inventory.api}\"", "\"http://{inventory.apii}\""),
        "shop.pbt:7:88: error: `apii` is not a port of `inventory`; its ports are `api`"
    );
    assert_eq!(
        shop_error("\"http://{inventory.api}\"", "\"http://{inventory}\""),
        "shop.pbt:7:78: error: `inventory` is a service; name one of its ports, as in `{inventory.api}`, for the address it is reached at"
    );
    let duplicate = errors_in(
        "shop.pbt",
        SHOP,
        "service payments {",
        "service inventory {",
    );
    assert!(
        duplicate.contains("error: there is already a service `inventory`"),
        "{duplicate}"
    );
    assert_eq!(
        shop_error(
            "    port api = 8080\n  }\n}\n\nservice inventory",
            "    port api = 8080\n    port api = 8081\n  }\n}\n\nservice inventory"
        ),
        "shop.pbt:11:10: error: `checkout` already has a port `api`"
    );
}

/// The first line of each error after replacing `from` with `to` in orders.pbt.
fn orders_first_lines(from: &str, to: &str) -> Vec<String> {
    errors_in("orders.pbt", ORDERS, from, to)
        .lines()
        .filter(|l| l.starts_with("orders.pbt:"))
        .map(String::from)
        .collect()
}

#[test]
fn generator_errors() {
    for (from, to, first_lines) in [
        (
            "random skus = text matching",
            "random skus = absent or text matching",
            &[
                "orders.pbt:17:15: error: `absent` leaves a field out, so it can only be a field's value, as in `\"note\": absent or text`",
            ][..],
        ),
        (
            "random skus = text matching",
            "random skus = earlier skus or text matching",
            &[
                "orders.pbt:44:44: error: `invalid` needs a definition whose values do not depend on the test case, but `orders` uses `earlier`",
                "orders.pbt:46:21: error: `in` needs a definition whose values do not depend on the test case, but `orders` uses `earlier`",
            ],
        ),
        (
            "unique by \"sku\"",
            "unique by \"code\"",
            &[
                "orders.pbt:34:12: error: `unique by \"code\"` needs elements that are objects with the field \"code\"",
            ],
        ),
        (
            "\"sku\": skus,",
            "\"sku\": items,",
            &[
                "orders.pbt:18:8: error: `items` refers to itself; a `random` definition cannot be recursive",
            ],
        ),
        (
            "{...basics, \"shipping\": \"pickup\"}",
            "{...skus, \"shipping\": \"pickup\"}",
            &[
                "orders.pbt:39:21: error: `...skus` copies the fields of one object, but `skus` does not draw exactly one object",
            ],
        ),
        (
            "list of items unique",
            "list of absent unique",
            &["orders.pbt:34:20: error: a list's elements cannot be `absent`"],
        ),
    ] {
        assert_eq!(orders_first_lines(from, to), first_lines, "{to}");
    }
}

fn attachments_errors(from: &str, to: &str) -> String {
    errors_in("attachments.pbt", ATTACHMENTS, from, to)
}

#[test]
fn effect_errors() {
    for (from, to, first_line) in [
        (
            r#"to "hooks.test:80" with body {"event": "created""#,
            r#"to "hooks.test" with body {"event": "created""#,
            r#"attachments.pbt:31:35: error: a destination is a host name or an IPv4 address and a port, written out, such as "hooks.test:80""#,
        ),
        (
            r#"expect file created at "/data/{any name}""#,
            r#"expect file created at "data/{any name}""#,
            "attachments.pbt:30:28: error: a path starts with `/`",
        ),
        (
            r#"expect file deleted at "/data/{files[key]}""#,
            r#"expect connection to "hooks.test:80""#,
            r#"attachments.pbt:59:26: error: "hooks.test:80" is expected with both `expect http` and `expect connection`; a destination is HTTP or not, in the whole specification"#,
        ),
        (
            "otherwise         -> expect response with status 404, body \"\"\n  afterwards key not in store",
            "otherwise         -> expect response with status 404, body \"\"\n  expect file created at \"/x/{any n}\"\n  afterwards key not in store",
            "attachments.pbt:63:3: error: an effect line outside the `when` rules applies to every rule, so it cannot bind a value with `any`; move it into the rules that use the value",
        ),
        (
            "when store[key] == value -> expect response with status 200, body \"\"",
            "when store[key] == value -> expect file changed at \"/a\"",
            "attachments.pbt:34:38: error: a rule written on one line expects only the response; put effects in a block, `-> { … }`",
        ),
    ] {
        let errors = attachments_errors(from, to);
        assert_eq!(errors.lines().next(), Some(first_line), "{errors}");
    }
}

#[test]
fn misspelled_field() {
    assert_eq!(
        errors(
            "otherwise         -> expect response with status 404\n}\n\naction delete",
            "otherwise         -> expect response with stauts 404\n}\n\naction delete"
        ),
        "kv-store.pbt:29:45: error: `stauts` is not a field of the `http` response; its fields are `status`, `headers` and `body`\n   |\n29 |   otherwise         -> expect response with stauts 404\n   |                                             ^^^^^^\n"
    );
}

#[test]
fn wrongly_typed_field() {
    assert_eq!(
        errors(
            "expect response with status 204, body \"\"",
            "expect response with status \"204\", body \"\""
        ),
        "kv-store.pbt:34:52: error: `status` is an integer, but this is text\n   |\n34 |   when key in store -> expect response with status \"204\", body \"\"\n   |                                                    ^^^^^\n"
    );
}

#[test]
fn postcondition_without_a_value() {
    assert_eq!(
        errors("afterwards key not in store", "afterwards key in store"),
        "kv-store.pbt:36:14: error: `key in store` does not say which value `key` should have; write `store[key] becomes …`\n   |\n36 |   afterwards key in store\n   |              ^^^^^^^^^^^^\n"
    );
}

#[test]
fn postcondition_that_determines_no_state() {
    assert_eq!(
        errors(
            "afterwards store[key] becomes value",
            "afterwards count(store) == 3"
        ),
        "kv-store.pbt:23:14: error: this does not determine a single next state; an `afterwards` line is `x becomes …`, `x[k] becomes …`, `k in s` or `k not in x`, where `x` and `s` are states\n   |\n23 |   afterwards count(store) == 3\n   |              ^^^^^^^^^^^^^^^^^\n"
    );
}

#[test]
fn contradicting_postconditions() {
    assert_eq!(
        errors(
            "afterwards store[key] becomes value",
            "afterwards store[key] becomes value\n  afterwards key not in store"
        ),
        "kv-store.pbt:24:3: error: this contradicts an earlier `afterwards` line about `store`: each part of the state can be stated once\n   |\n24 |   afterwards key not in store\n   |   ^^^^^^^^^^^^^^^^^^^^^^^^^^^\n"
    );
}

#[test]
fn unknown_port() {
    assert_eq!(
        errors("\"/size\" to kv_store.api", "\"/size\" to kv_store.apii"),
        "kv-store.pbt:40:35: error: `apii` is not a port of the service; the service's ports are `api`\n   |\n40 |   do http GET \"/size\" to kv_store.apii\n   |                                   ^^^^\n"
    );
}

#[test]
fn rules_without_otherwise() {
    assert_eq!(
        errors(
            "  otherwise         -> expect response with status 201, body \"\"\n",
            ""
        ),
        "kv-store.pbt:21:3: error: the `when` rules need an `otherwise` rule at the end, for the cases no `when` covers\n   |\n21 |   when key in store -> expect response with status 200, body \"\"\n   |   ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^\n"
    );
}

#[test]
fn argument_from_a_state() {
    assert_eq!(
        errors("key from keys, value", "key from store, value"),
        "kv-store.pbt:19:21: error: `store` is a state; arguments are drawn from `random` definitions, and `one of store` draws from a state\n   |\n19 | action put(key from store, value from values) {\n   |                     ^^^^^\n"
    );
}

#[test]
fn random_with_only_earlier() {
    assert_eq!(
        errors("random values = text", "random values = earlier values"),
        "kv-store.pbt:17:8: error: `values` only draws earlier values, so it has nothing to draw first; add an alternative such as `or text`\n   |\n17 | random values = earlier values\n   |        ^^^^^^\n"
    );
}

#[test]
fn backwards_repetition() {
    assert_eq!(
        errors("{1,64}", "{64,1}"),
        "kv-store.pbt:16:59: error: `{64,1}` allows no repetitions: 1 is less than 64\n   |\n16 | random keys = earlier keys or text matching /[A-Za-z0-9_-]{64,1}/\n   |                                                           ^\n"
    );
}

#[test]
fn state_in_a_request() {
    assert_eq!(
        errors(
            "do http GET \"/kv/{key}\" to kv_store.api",
            "do http GET \"/kv/{count(store)}\" to kv_store.api"
        ),
        "kv-store.pbt:27:27: error: `store` cannot be used in a request, which is built from the action's arguments\n   |\n27 |   do http GET \"/kv/{count(store)}\" to kv_store.api\n   |                           ^^^^^\n"
    );
}

#[test]
fn syntax_error() {
    assert_eq!(
        errors("action get(key from keys)", "action get(key keys)"),
        "kv-store.pbt:26:16: error: expected `from`, found `keys`\n   |\n26 | action get(key keys) {\n   |                ^^^^\n"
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
        "kv-store.pbt:10:16: error: a port number is between 1 and 65535\n   |\n10 |     port api = 80800\n   |                ^^^^^\n"
    );
}

#[test]
fn duplicate_command() {
    assert_eq!(
        errors(
            "  ready_timeout = 10s\n",
            "  ready_timeout = 10s\n  command = [\"python3\"]\n"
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
        errors("ready_timeout = 10s", "ready_timeout = 10d"),
        "kv-store.pbt:7:19: error: unknown unit `d`; durations use `ms`, `s`, `m` or `h`, such as `10s`, and sizes `B`, `KiB`, `MiB` or `GiB`, such as `40MiB`\n  |\n7 |   ready_timeout = 10d\n  |                   ^^^\n"
    );
}

#[test]
fn equality_in_a_postcondition() {
    assert_eq!(
        accounts_errors(
            "afterwards balances[id] becomes 0",
            "afterwards balances[id] = 0"
        ),
        "accounts.pbt:30:14: error: `=` gives a value, and an `afterwards` line says what a state becomes; write `balances[id] becomes 0`\n   |\n30 |   afterwards balances[id] = 0\n   |              ^^^^^^^^^^^^^^^^\n"
    );
}

#[test]
fn binding_never_used() {
    assert_eq!(
        accounts_errors(
            "{\"id\": id, \"balance\": balances[id]}",
            "{\"id\": any other, \"balance\": balances[id]}"
        ),
        "accounts.pbt:36:75: error: `other` is bound but never used; use it in `where` or an `afterwards` line, or write the value it must have\n   |\n36 |   when id in balances -> expect response with status 200, body {\"id\": any other, \"balance\": balances[id]}\n   |                                                                           ^^^^^\n"
    );
}

#[test]
fn binding_twice() {
    assert_eq!(
        accounts_errors("\"balance\": 0}", "\"balance\": any id}"),
        "accounts.pbt:29:74: error: `id` is bound twice in this pattern\n   |\n29 |     body {\"id\": any id where id > 0 and id not in issued, \"balance\": any id}\n   |                                                                          ^^\n"
    );
}

#[test]
fn any_in_a_request() {
    assert_eq!(
        accounts_errors(
            "with body {\"amount\": amount}",
            "with body {\"amount\": any amount}"
        ),
        "accounts.pbt:41:78: error: `any` can only be used in a response's `body` pattern, such as `body {\"id\": any id}`\n   |\n41 |   do http POST \"/accounts/{id}/deposit\" to accounts.api with body {\"amount\": any amount}\n   |                                                                              ^^^^^^^^^^\n"
    );
}

#[test]
fn object_as_a_status() {
    assert_eq!(
        accounts_errors(
            "    expect response with status 204\n",
            "    expect response with status {\"a\": 1}\n"
        ),
        "accounts.pbt:97:33: error: `status` is an integer, but this is an object\n   |\n97 |     expect response with status {\"a\": 1}\n   |                                 ^^^^^^^^\n"
    );
}

#[test]
fn random_of_mixed_kinds() {
    assert_eq!(
        accounts_errors(
            "random amounts = earlier amounts or integer between 1 and 2000",
            "random amounts = earlier amounts or integer between 1 and 2000 or text"
        ),
        "accounts.pbt:22:67: error: `amounts` draws an integer, but this alternative draws text\n   |\n22 | random amounts = earlier amounts or integer between 1 and 2000 or text\n   |                                                                   ^^^^\n"
    );
}

#[test]
fn arithmetic_on_text() {
    assert_eq!(
        accounts_errors(
            "body {\"balance\": balances[id] + amount}",
            "body {\"balance\": balances[id] + \"1\"}"
        ),
        "accounts.pbt:44:70: error: `+` needs integers, durations or times, but this is text\n   |\n44 |     expect response with status 200, body {\"balance\": balances[id] + \"1\"}\n   |                                                                      ^^^\n"
    );
}

#[test]
fn one_of_a_random() {
    assert_eq!(
        accounts_errors("random ids = one of issued", "random ids = one of amounts"),
        "accounts.pbt:21:21: error: `amounts` is a `random` definition; `one of` draws from a state, and `earlier amounts` reuses drawn values\n   |\n21 | random ids = one of amounts or integer between 1 and 1000\n   |                     ^^^^^^^\n"
    );
}

#[test]
fn rule_block_without_expect() {
    assert_eq!(
        accounts_errors("    expect response with status 204\n", ""),
        "accounts.pbt:96:3: error: this rule's block needs an `expect response` line\n   |\n96 |   otherwise               -> {\n   |   ^^^^^^^^^^^^^^^^^^^^^^^^^^^^\n"
    );
}

#[test]
fn duplicate_json_field() {
    assert_eq!(
        accounts_errors(
            "{\"error\": \"balance_not_zero\"}",
            "{\"error\": \"balance_not_zero\", \"error\": \"x\"}"
        ),
        "accounts.pbt:95:98: error: the field \"error\" appears twice\n   |\n95 |   when balances[id] != 0  -> expect response with status 409, body {\"error\": \"balance_not_zero\", \"error\": \"x\"}\n   |                                                                                                  ^^^^^^^\n"
    );
}

#[test]
fn nothing_to_choose_at_the_start() {
    assert_eq!(
        Spec::parse("spec.pbt", "service s {\n  image = \"i\"\n\n  platform server {\n    port api = 1\n  }\n}\n\nstate seen = empty set\n\nrandom known = one of seen\n\naction check(x from known) {\n  do http GET \"/{x}\" to s.api\n  expect response with status 200\n}\n").expect_err("the specification has a mistake"),
        "spec.pbt:13:8: error: no action can be chosen at the start of a test case: every action draws an argument from `earlier` or `one of`, which have nothing to draw yet; give one of them an alternative such as `or text`, or add an action without such arguments\n   |\n13 | action check(x from known) {\n   |        ^^^^^\n"
    );
}

#[test]
fn request_in_an_invariant() {
    assert_eq!(
        accounts_errors(
            "  all(balances[id] >= 0 for each id in balances)\n",
            "  do http GET \"/accounts\" to accounts.api\n"
        ),
        "accounts.pbt:103:3: error: an invariant is checked after every action without disturbing the service, so it cannot send a request; to check the service, write an action: `action no_negative_balance() { … }`\n    |\n103 |   do http GET \"/accounts\" to accounts.api\n    |   ^^\n"
    );
}

#[test]
fn invariant_line_that_is_not_a_condition() {
    assert_eq!(
        accounts_errors(
            "  all(balances[id] >= 0 for each id in balances)\n",
            "  count(balances)\n"
        ),
        "accounts.pbt:103:3: error: each line of an invariant needs a condition, but this is an integer\n    |\n103 |   count(balances)\n    |   ^^^^^^^^^^^^^^^\n"
    );
}

#[test]
fn for_each_over_an_integer() {
    assert_eq!(
        accounts_errors(
            "for each id in balances) == net",
            "for each id in net) == net"
        ),
        "accounts.pbt:107:35: error: `for each` needs a map, a set or a list after `in`, but this is an integer\n    |\n107 |   sum(balances[id] for each id in net) == net\n    |                                   ^^^\n"
    );
}

#[test]
fn for_each_name_already_defined() {
    assert_eq!(
        accounts_errors(
            "all(balances[id] >= 0 for each id in balances)",
            "all(balances[issued] >= 0 for each issued in balances)"
        ),
        "accounts.pbt:103:38: error: `issued` is already defined; choose another name for each element\n    |\n103 |   all(balances[issued] >= 0 for each issued in balances)\n    |                                      ^^^^^^\n"
    );
}

#[test]
fn sum_of_a_condition() {
    assert_eq!(
        accounts_errors("sum(balances[id] for each", "sum(balances[id] > 0 for each"),
        "accounts.pbt:107:7: error: `sum` needs integers, but this is a condition\n    |\n107 |   sum(balances[id] > 0 for each id in balances) == net\n    |       ^^^^^^^^^^^^^^^^\n"
    );
}

#[test]
fn invariant_false_at_the_start() {
    assert_eq!(
        accounts_errors("state net = 0", "state net = 1"),
        "accounts.pbt:107:3: error: `balances_add_up` does not hold at the start of a test case, where balances is {}, net is 1\n    |\n107 |   sum(balances[id] for each id in balances) == net\n    |   ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^\n"
    );
}

const SESSIONS: &str = include_str!("../../../corpus/sessions/sessions.pbt");

fn sessions_errors(from: &str, to: &str) -> String {
    errors_in("sessions.pbt", SESSIONS, from, to)
}

#[test]
fn sessions_specification_is_correct() {
    Spec::parse("sessions.pbt", SESSIONS).unwrap();
}

#[test]
fn a_time_converted_as_a_duration() {
    assert_eq!(
        sessions_errors("unix_seconds(now + ttl)}", "seconds(now + ttl)}"),
        "sessions.pbt:41:71: error: `seconds` converts a duration, but this is a time; a time is converted with `unix_seconds(now + ttl)`\n   |\n41 |     body {\"token\": any token where token not in issued, \"expires_at\": seconds(now + ttl)}\n   |                                                                       ^^^^^^^^^^^^^^^^^^\n"
    );
}

#[test]
fn a_time_on_the_wire_without_a_conversion() {
    assert_eq!(
        sessions_errors(
            "{\"expires_at\": unix_seconds(expiry[token])}",
            "{\"expires_at\": expiry[token]}"
        ),
        "sessions.pbt:58:58: error: this is a time, which has no form on the wire of its own; write the form the service uses, such as `unix_seconds(expiry[token])`\n   |\n58 |     expect response with status 200, body {\"expires_at\": expiry[token]}\n   |                                                          ^^^^^^^^^^^^^\n"
    );
}

#[test]
fn a_duration_on_the_wire_without_a_conversion() {
    assert_eq!(
        sessions_errors("{\"ttl\": seconds(ttl)}", "{\"ttl\": ttl}"),
        "sessions.pbt:38:62: error: this is a duration, which has no form on the wire of its own; write the form the service uses, such as `seconds(ttl)`\n   |\n38 |   do http POST \"/sessions\" to sessions.api with body {\"ttl\": ttl}\n   |                                                              ^^^\n"
    );
}

#[test]
fn the_wrong_conversion() {
    assert_eq!(
        sessions_errors("{\"ttl\": seconds(ttl)}", "{\"ttl\": unix_seconds(ttl)}"),
        "sessions.pbt:38:62: error: `unix_seconds` converts a time, but this is a duration; a duration is converted with `seconds(ttl)`\n   |\n38 |   do http POST \"/sessions\" to sessions.api with body {\"ttl\": unix_seconds(ttl)}\n   |                                                              ^^^^^^^^^^^^^^^^^\n"
    );
}

#[test]
fn time_advanced_by_an_integer() {
    assert_eq!(
        sessions_errors("do clock advance delay", "do clock advance 5"),
        "sessions.pbt:29:20: error: `do clock advance` moves time by a duration, but this is an integer\n   |\n29 |   do clock advance 5\n   |                    ^\n"
    );
}

#[test]
fn a_time_step_that_changes_the_model() {
    assert_eq!(
        sessions_errors(
            "  do clock advance delay\n",
            "  do clock advance delay\n  afterwards lifetime becomes empty map\n"
        ),
        "sessions.pbt:30:3: error: `timestep` moves time, which the service does not answer and the model does not change by; its only line is `do clock advance`\n   |\n30 |   afterwards lifetime becomes empty map\n   |   ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^\n"
    );
}

#[test]
fn time_set_by_an_afterwards_line() {
    assert_eq!(
        first_lines(&sessions_errors(
            "  do clock advance delay\n",
            "  afterwards now becomes now + delay\n"
        )),
        [
            "sessions.pbt:28:8: error: `timestep` has no `do` line; an action starts with the one thing it does, such as `do http GET \"/\" to sessions.api` or `do clock advance delay`",
            "sessions.pbt:28:8: error: `timestep` has no expectation; add an `expect response` line",
            "sessions.pbt:29:14: error: time is moved by an action of its own, `do clock advance <duration>`, not by an `afterwards` line (ADR 0039)",
        ]
    );
}

#[test]
fn a_request_line_written_before_do() {
    assert_eq!(
        first_lines(&sessions_errors("  do http POST", "  request http POST")),
        [
            "sessions.pbt:38:3: error: an action's request starts with `do`, as in `do http GET \"/\" to sessions.api` (ADR 0039)"
        ]
    );
}

#[test]
fn now_is_reserved() {
    assert_eq!(
        sessions_errors(
            "action timestep(delay from delays)",
            "action timestep(now from delays)"
        ),
        "sessions.pbt:28:17: error: `now` is a keyword and cannot be used as an argument name\n   |\n28 | action timestep(now from delays) {\n   |                 ^^^\n"
    );
}

fn canvases_errors(from: &str, to: &str) -> String {
    errors_in("canvases.pbt", CANVASES, from, to)
}

/// The first line of each error message, without the source excerpt.
fn first_lines(errors: &str) -> Vec<&str> {
    errors.lines().filter(|l| l.contains(": error: ")).collect()
}

#[test]
fn resource_errors() {
    for (from, to, first_line) in [
        (
            "expect response within 150ms with status 204",
            "expect response within 150 with status 204",
            "canvases.pbt:91:28: error: `within` needs a duration, but this is an integer; write its unit, such as `50ms`",
        ),
        (
            "expect response within 150ms with status 204",
            "expect response within 150ms * 2ms with status 204",
            "canvases.pbt:91:28: error: cannot multiply a duration by a duration; a duration multiplies an integer, such as `1ms * n`",
        ),
        (
            "expect response within 150ms with status 204",
            "expect response with status 204, within 150ms",
            "canvases.pbt:91:38: error: `within` comes after the line's head, before `with`, as in `expect response within 50ms with status 200` (ADR 0040)",
        ),
        (
            "memory_limit = 32MiB",
            "memory_limit = 40MB",
            "canvases.pbt:10:18: error: `MB` means 1000 or 1024 to different readers; sizes use binary units, such as `40MiB`",
        ),
        (
            "memory_limit = 32MiB",
            "memory_limit = 40",
            "canvases.pbt:10:18: error: `memory_limit` is a size, such as `40MiB`",
        ),
        (
            "memory_limit = 32MiB",
            "memory_limit = 0MiB",
            "canvases.pbt:10:18: error: a `memory_limit` of nothing leaves no room for the service",
        ),
        (
            "+ w * h > 4194304",
            "+ w * h > 4MiB",
            "canvases.pbt:36:64: error: a size can only be used in the `service` block, as in `memory_limit = 40MiB`",
        ),
    ] {
        let errors = canvases_errors(from, to);
        assert_eq!(first_lines(&errors), [first_line], "{to}:\n{errors}");
    }
}

#[test]
fn an_effect_bound_cannot_read_its_own_line() {
    let errors = attachments_errors(
        r#"expect file created at "/data/{any name}" within 100ms with contents value"#,
        r#"expect file created at "/data/{any name}" within 1ms * count(name) with contents value"#,
    );
    assert!(errors.contains("error: `name` is not defined"), "{errors}");
}

#[test]
fn a_bound_may_read_the_response() {
    let src = CANVASES.replacen(
        "expect response within 150ms with status 200, body {\"colour\": colour[name]}",
        "expect response within 150ms with status 200, body {\"colour\": any c where c == colour[name]}",
        1,
    );
    assert_ne!(src, CANVASES);
    Spec::parse("canvases.pbt", &src).unwrap();
}

const PROJECTS: &str = include_str!("../../../corpus/projects/projects.pbt");

/// The first line of each error after replacing `from` with `to` in projects.pbt, whose schema is read
/// from its directory (ADR 0033).
fn projects_first_lines(from: &str, to: &str) -> Vec<String> {
    assert!(PROJECTS.contains(from), "{from:?} is not in projects.pbt");
    let src = PROJECTS.replacen(from, to, 1);
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus/projects");
    Spec::parse_in("projects.pbt", &src, &dir)
        .expect_err("the specification has a mistake")
        .lines()
        .filter(|l| l.starts_with("projects.pbt:"))
        .map(String::from)
        .collect()
}

#[test]
fn projects_specification_is_correct() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus/projects");
    Spec::parse_in("projects.pbt", PROJECTS, &dir).unwrap();
}

#[test]
fn graphql_mistakes_are_placed_in_the_document_and_the_patterns() {
    for (from, to, first_line) in [
        (
            "setEmail(email: $email) { name email }",
            "setEmail(email: $email) { name emial }",
            "projects.pbt:65:38: error: type `User` does not have a field `emial`",
        ),
        (
            r#"with variables {"name": name}, headers"#,
            r#"with varibles {"name": name}, headers"#,
            "projects.pbt:89:28: error: `varibles` is not a field of the `graphql` request; its fields are `variables`, `headers` and `init`",
        ),
        (
            r#"expect response with status 200, data {"deleteProject": project}"#,
            r#"expect response with status 200, data {"deleteProject": project, "deleted": true}"#,
            "projects.pbt:305:70: error: the document selects no `deleted` in `data`; it selects `deleteProject`",
        ),
        (
            r#"expect response with status 200, data {"me": {"name": viewer, "email": emails[viewer]}}"#,
            r#"expect response with status 200, data {"me": null}"#,
            "projects.pbt:49:50: error: `data.me` is never `null`: the schema makes it non-null",
        ),
        (
            r#"""query { me { name } }""" to projects.api"#,
            r#"""subscription { me { name } }""" to projects.api"#,
            "projects.pbt:58:17: error: `subscription` root operation type is not defined",
        ),
        (
            "  schema = \"schema.graphql\"",
            "  schema = \"schema.graphql\"\n  endpont = \"/gql\"",
            "projects.pbt:16:3: error: `endpont` is not a setting of `graphql`; its settings are `endpoint`, `schema`, `subscriptions` and `subscription_endpoint`",
        ),
        (
            "do graphql",
            "do grpc",
            "projects.pbt:46:6: error: unknown protocol `grpc`; the protocols are `do http <METHOD> <path> to <service>.<port> [with headers …, body …]`, `do graphql <document> to <service>.<port> [with variables …, headers …, init …]`",
        ),
    ] {
        let lines = projects_first_lines(from, to);
        assert_eq!(
            lines.first().map(String::as_str),
            Some(first_line),
            "{lines:#?}"
        );
    }
}

#[test]
fn a_list_ending_in_dots_is_only_a_pattern() {
    let lines = projects_first_lines(
        r#"with variables {"name": name}, headers"#,
        r#"with variables {"name": [name, ...]}, headers"#,
    );
    assert!(
        lines[0].ends_with(
            "`...` in a list is for patterns; a value sent has all its elements written out"
        ),
        "{lines:#?}"
    );
}

const ROOMS: &str = include_str!("../../../corpus/rooms/rooms.pbt");

/// The first line of each error after replacing `from` with `to` in rooms.pbt (ADR 0034).
fn rooms_first_lines(from: &str, to: &str) -> Vec<String> {
    assert!(ROOMS.contains(from), "{from:?} is not in rooms.pbt");
    let src = ROOMS.replacen(from, to, 1);
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus/rooms");
    Spec::parse_in("rooms.pbt", &src, &dir)
        .expect_err("the specification has a mistake")
        .lines()
        .filter(|l| l.starts_with("rooms.pbt:"))
        .map(String::from)
        .collect()
}

#[test]
fn rooms_specification_is_correct() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus/rooms");
    Spec::parse_in("rooms.pbt", ROOMS, &dir).unwrap();
}

#[test]
fn subscription_mistakes() {
    for (from, to, first_line) in [
        (
            "expect response within 100ms with subscription new s",
            "expect response with subscription new s",
            "rooms.pbt:69:26: error: nothing acknowledges a subscription, so this line says how long it may take to come into effect, such as `expect response within 100ms with subscription new s`",
        ),
        (
            "expect response within 100ms with subscription new s",
            "expect response within 100ms with subscription any s",
            "rooms.pbt:69:52: error: a subscription is opened by the response, so it is named with `new`, such as `expect response with subscription new s` (ADR 0040)",
        ),
        (
            "  do graphql close s\n",
            "  do graphql close s\n  expect response with data null\n",
            "rooms.pbt:147:3: error: `do graphql close` gets no response to expect; an action that closes a subscription has only effect lines and `afterwards` lines",
        ),
        (
            "action unsubscribe(s from subscriptions) {\n  do graphql close s",
            "action unsubscribe(s from room_ids) {\n  do graphql close s",
            "rooms.pbt:146:20: error: `do graphql close` ends a subscription, but this is text",
        ),
        (
            "  do graphql close s\n",
            "  do graphql disconnect s\n  expect response with data null\n",
            "rooms.pbt:147:3: error: `do graphql disconnect` gets no response to expect; an action that closes a subscription has only effect lines and `afterwards` lines",
        ),
        (
            "action unsubscribe(s from subscriptions) {\n  do graphql close s",
            "action unsubscribe(s from room_ids) {\n  do graphql disconnect s",
            "rooms.pbt:146:25: error: `do graphql disconnect` ends a subscription, but this is text",
        ),
        (
            r#"expect event on s within 100ms with data {"messageChanged": {"id": id, "text": body}}"#,
            r#"expect event on s within 100ms with dta {"messageChanged": {"id": id, "text": body}}"#,
            "rooms.pbt:95:43: error: `dta` is not a field of an event; its fields are `data` and `errors`",
        ),
        (
            r#"expect event on s within 100ms with data {"messageChanged": {"id": id, "text": body}}"#,
            r#"expect event on s within 100ms with data {"messageChanged": {"id": id, "txt": body}}"#,
            "rooms.pbt:95:67: error: the document also selects `text` in `data.messageChanged`, so this object never matches; add it, or end it with `...`",
        ),
        (
            r#"expect event on s within 100ms with data {"messageChanged": {"id": id, "text": body}}"#,
            r#"expect event on s within 100ms with data {"messageChanged": {"id": any other, "text": body}}"#,
            "rooms.pbt:95:78: error: a line in a `for each` block stands for several lines, so it cannot bind `other`; write the value each must have",
        ),
        (
            "expect end on s within 100ms",
            "expect end on room within 100ms",
            "rooms.pbt:138:21: error: an event is on a subscription, but this is text",
        ),
        (
            r#"""" to rooms.api with variables {"room": room}, headers {"Authorization": "Bearer {viewer}"}
  let visible = room in owner and owner[room] == viewer"#,
            r#"""" to rooms.api with variables {"room": room}, init {"authorization": "Bearer {viewer}"}
  let visible = room in owner and owner[room] == viewer"#,
            "rooms.pbt:50:51: error: `init` is sent when a subscription opens; this document is not a subscription",
        ),
    ] {
        let lines = rooms_first_lines(from, to);
        assert_eq!(
            lines.first().map(String::as_str),
            Some(first_line),
            "{lines:#?}"
        );
    }
}

#[test]
fn events_need_a_subscription() {
    let lines = rooms_first_lines(
        "subscription($room: ID!) {\n      messageChanged(room: $room) { id text }\n    }",
        "query($room: ID!) {\n      room(id: $room) { id }\n    }",
    );
    assert!(
        lines.iter().any(
            |l| l.ends_with("no action opens a subscription, so there are no events to expect")
        ),
        "{lines:#?}"
    );
}

const FULFILMENT: &str = include_str!("../../../corpus/fulfilment/fulfilment.pbt");

/// The first line of each error after replacing `from` with `to` in fulfilment.pbt (ADR 0038).
fn fulfilment_first_lines(from: &str, to: &str) -> Vec<String> {
    errors_in("fulfilment.pbt", FULFILMENT, from, to)
        .lines()
        .filter(|l| l.starts_with("fulfilment.pbt:"))
        .map(String::from)
        .collect()
}

/// An imitation at an `https://` address is served over TLS, on port 443 unless the address gives one
/// (ADR 0049).
#[test]
fn an_imitation_may_be_at_an_https_address() {
    for (at, port) in [
        ("https://sqs.eu-west-1.amazonaws.com", 443),
        ("https://sqs.eu-west-1.amazonaws.com/", 443),
        ("https://sqs.test:8443", 8443),
    ] {
        let src = FULFILMENT.replacen("\"sqs.test:80\"", &format!("\"{at}\""), 1);
        let spec = Spec::parse("fulfilment.pbt", &src).unwrap();
        let d = &spec.dependencies()[0];
        assert!(d.tls, "{at}");
        assert_eq!(d.port, port, "{at}");
        assert!(spec.uses_tls());
    }
    let spec = Spec::parse("fulfilment.pbt", FULFILMENT).unwrap();
    assert!(!spec.dependencies()[0].tls);
    assert!(!spec.uses_tls());
}

#[test]
fn dependency_mistakes() {
    Spec::parse("fulfilment.pbt", FULFILMENT).unwrap();
    let mut wrong = Vec::new();
    for (from, to, first_line) in [
        (
            "imitate sqs at",
            "imitate sns at",
            "fulfilment.pbt:23:11: error: unknown imitation `sns`; the imitations are `sqs`, `eventbridge`, `cognito`, `api_gateway`",
        ),
        (
            "imitate sqs at \"sqs.test:80\"",
            "imitate sqs at \"sqs.test\"",
            "fulfilment.pbt:23:18: error: the service reaches a dependency at `\"<host>:<port>\"` or `\"https://<host>\"`, served over TLS, such as `\"sqs.test:80\"`",
        ),
        (
            "imitate sqs at \"sqs.test:80\"",
            "imitate sqs at \"http://sqs.test:80\"",
            "fulfilment.pbt:23:18: error: the service reaches a dependency at `\"<host>:<port>\"` or `\"https://<host>\"`, served over TLS, such as `\"sqs.test:80\"`",
        ),
        (
            "imitate sqs at \"sqs.test:80\"",
            "imitate sqs at \"https://sqs.test/queues\"",
            "fulfilment.pbt:23:18: error: the service reaches a dependency at `\"<host>:<port>\"` or `\"https://<host>\"`, served over TLS, such as `\"sqs.test:80\"`",
        ),
        (
            "    visibility_timeout = 30s",
            "    visibility_timeout = 30",
            "fulfilment.pbt:26:26: error: `visibility_timeout` is a duration, such as `30s`",
        ),
        (
            "    visibility_timeout = 30s",
            "    visibilty_timeout = 30s",
            "fulfilment.pbt:26:5: error: `visibilty_timeout` is not a setting of the queue `orders`; its settings are `name`, `fifo`, `visibility_timeout`, `delay`, `receive_wait`, `maximum_message_size`, `retention`, `content_based_deduplication` and `deduplication_scope`",
        ),
        (
            "  queue shipments {\n    name = \"shipments.fifo\"\n    fifo = true",
            "  queue shipments {\n    name = \"shipments.fifo\"",
            "fulfilment.pbt:22:12: error: the queue `shipments`'s name ends with `.fifo`, which only a FIFO queue's may; add `fifo = true`",
        ),
        (
            "  queue orders {",
            "  topic orders {",
            "fulfilment.pbt:25:3: error: `topic` is neither a setting nor a kind of resource of `sqs`; its settings are `account` and `region`, and its resources `queue`",
        ),
        (
            "do sqs send new m to sqs.orders with body placement",
            "do sqs send new m from sqs.orders with body placement",
            "fulfilment.pbt:98:21: error: `sqs send` is written `do sqs send new <message> to sqs.<resource> [with body …, group …, deduplication …, attributes …]`",
        ),
        (
            "do sqs send new m to sqs.orders with body placement",
            "do sqs send any m to sqs.orders with body placement",
            "fulfilment.pbt:98:15: error: the message is created by the step, so it is named with `new`, such as `new m` (ADR 0040)",
        ),
        (
            "do sqs send new m to sqs.orders with body placement",
            "do sqs send new m to sqss.orders with body placement",
            "fulfilment.pbt:98:24: error: `sqss` is not a dependency",
        ),
        (
            "\"http://{sqs}/000000000000/orders\"",
            "\"http://{sqss}/000000000000/orders\"",
            "fulfilment.pbt:12:35: error: `sqss` is neither a port of the service nor a dependency; the service's ports are `api`, and its dependencies `sqs`",
        ),
        (
            "do sqs send new m to sqs.orders with body placement",
            "do sqs sned new m to sqs.orders with body placement",
            "fulfilment.pbt:98:10: error: `sned` is not an operation of `sqs`; its operations are `send` and `deliver`",
        ),
        (
            "do sqs send new m to sqs.orders with body placement",
            "do sqs send new m to sqs.order with body placement",
            "fulfilment.pbt:98:28: error: `order` is not a resource of `sqs`; its resources are `orders` and `shipments`",
        ),
        (
            "do sqs send new m to sqs.orders with body placement",
            "do sqs send new m with body placement",
            "fulfilment.pbt:98:10: error: `sqs send` acts on one of the dependency's resources, such as `to sqs.orders`",
        ),
        (
            "do sqs send new m to sqs.orders with body placement",
            "do sqs send new m to sqs.orders",
            "fulfilment.pbt:98:10: error: `sqs send` needs `with body …`",
        ),
        (
            "do sqs send new m to sqs.orders with body placement",
            "do sqs send m to sqs.orders with body placement",
            "fulfilment.pbt:98:15: error: the message is created by the step, so it is named with `new`, such as `new m` (ADR 0040)",
        ),
        (
            "do sqs send new m to sqs.orders with body placement",
            "do sqs send new m to sqs.orders with body placement, groop \"g\"",
            "fulfilment.pbt:98:56: error: `groop` is not a field of `sqs send`; its fields are `body`, `group`, `deduplication` and `attributes`",
        ),
        (
            "action placement(m from one of placed_order)",
            "action placement(m from one of placed_order, n from skus)",
            "fulfilment.pbt:130:10: error: an action that `sqs` delivers to has one argument: what is delivered",
        ),
        (
            "action invalid_message(m from one of others)",
            "action invalid_message(m from skus)",
            "fulfilment.pbt:189:18: error: the message `sqs` delivers is its pick; write an argument drawn with `one of <state>`, such as `m` in `action handle(m from one of sent)`, `any m` with patterns after `with` on what put it, or leave it out (ADR 0062)",
        ),
        (
            "action invalid_message(m from one of others) {\n  do sqs deliver m from sqs.orders",
            "action invalid_message() {\n  do sqs deliver from sqs.orders",
            "fulfilment.pbt:189:10: error: this action would take everything `sqs` delivers on `orders`; say what it takes with patterns after `with`, on the fields of what put it, or draw it with `one of <state>` (ADR 0062)",
        ),
        (
            "action invalid_message(m from one of others) {\n  do sqs deliver m from sqs.orders",
            "action invalid_message(n from skus) {\n  do sqs deliver any m from sqs.orders with body any b",
            "fulfilment.pbt:188:24: error: an action that reads what `sqs` delivers with patterns has no arguments: what it reads is bound by the patterns' `any`s (ADR 0062)",
        ),
        (
            "action invalid_message(m from one of others) {\n  do sqs deliver m from sqs.orders",
            "action invalid_message() {\n  do sqs deliver from sqs.orders with body any b, source \"s\"",
            "fulfilment.pbt:189:39: error: a delivery line reads the fields of the operation that put what it delivers, all of one: `body`, `group`, `deduplication` and `attributes` for what `sqs` put; `source`, `detail_type`, `detail` and `resources` for what `eventbridge` put",
        ),
        (
            "expect response within 3s with deleted true",
            "expect response within 3s with delted true",
            "fulfilment.pbt:190:34: error: `delted` is not a field of the `sqs deliver` response; its fields are `deleted`",
        ),
        (
            "for each s in shipments {\n      expect sqs send to",
            "for each s in shipments {\n      expect sqs sent to",
            "fulfilment.pbt:152:18: error: `sent` is not something `sqs` observes the service doing; it observes `send`",
        ),
        (
            "deleted all(s in sqs.shipments for each s in shipments)",
            "deleted all(s in sqs.shipment for each s in shipments)",
            "fulfilment.pbt:150:47: error: `shipment` is not a resource of `sqs`; its resources are `orders` and `shipments`",
        ),
    ] {
        let lines = fulfilment_first_lines(from, to);
        if lines.first().map(String::as_str) != Some(first_line) {
            wrong.push(format!("{to:?}:\n  {}", lines.join("\n  ")));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn platform_mistakes() {
    let first_line = |from: &str, to: &str| errors(from, to).lines().next().unwrap().to_string();
    for (from, to, want) in [
        (
            "\n  platform server {\n    port api = 8080\n  }\n",
            "\n",
            "kv-store.pbt:2:9: error: `kv_store` needs a `platform`, such as `platform server { port api = 8080 }` for a service that listens on a port (ADR 0043)",
        ),
        (
            "\n  platform server {\n    port api = 8080\n  }\n",
            "  port api = 8080\n",
            "kv-store.pbt:8:3: error: a port is a resource of the service's platform, as in `platform server { port api = 8080 }` (ADR 0043)",
        ),
        (
            "  }\n}\n",
            "  }\n\n  platform server {\n    port api = 8080\n  }\n}\n",
            "kv-store.pbt:13:3: error: there is already a `platform` in this service",
        ),
        (
            "platform server",
            "platform servr",
            "kv-store.pbt:9:12: error: `servr` is not a platform; the platforms are `server` and `lambda`",
        ),
        (
            "platform server {\n    port api = 8080",
            "platform lambda {\n    port api = 8080",
            "kv-store.pbt:10:5: error: a function has no ports: it asks Lambda for work, and is reached through a `url`, such as `url public`",
        ),
        (
            "    port api = 8080\n",
            "    port api = 8080\n    timeout = 2s\n",
            "kv-store.pbt:11:5: error: `server` has no settings; `timeout` is not one",
        ),
        (
            "    port api = 8080\n",
            "    port api = 8080\n    url public\n",
            "kv-store.pbt:11:5: error: `url` is not a kind of resource of `server`; its resources are `port`",
        ),
        (
            "port api = 8080",
            "port api",
            "kv-store.pbt:10:10: error: `port api` needs a number, such as `port api = 8080`",
        ),
    ] {
        assert_eq!(first_line(from, to), want, "{to}");
    }
}

#[test]
fn lambda_mistakes() {
    let first_line = |from: &str, to: &str| {
        errors_in("referrals.pbt", REFERRALS, from, to)
            .lines()
            .next()
            .unwrap()
            .to_string()
    };
    for (from, to, want) in [
        (
            "    url public\n",
            "    url public\n    timeout = 3\n",
            "referrals.pbt:13:15: error: `timeout` is a duration, such as `3s`",
        ),
        (
            "    url public\n",
            "    url public\n    timeout = 16m\n",
            "referrals.pbt:13:15: error: a function's `timeout` is at most 15 minutes, as Lambda's is",
        ),
        (
            "    url public\n",
            "    memory = 128\n    url public\n",
            "referrals.pbt:12:5: error: `memory` is neither a setting nor a kind of resource of `lambda`; its settings are `timeout`, `handler`, `region`, `maximum_retry_attempts`, `maximum_event_age` and `on_failure`, and its resources `url` and `event_source`",
        ),
        (
            "url public",
            "url public = 1",
            "referrals.pbt:12:18: error: a function URL is written `url public`",
        ),
        (
            "    url public\n",
            "    url public\n    url private\n",
            "referrals.pbt:13:9: error: a function has at most one URL, as on Lambda",
        ),
        (
            "queue = sqs.events",
            "queue = sqs.event",
            "referrals.pbt:28:19: error: `event` is not a queue of `sqs`; its queues are `events`",
        ),
        (
            "queue = sqs.events",
            "queue = sqss.events",
            "referrals.pbt:28:15: error: `sqss` is not a dependency; the dependencies are `sqs`",
        ),
        (
            "queue = sqs.events",
            "queue = \"events\"",
            "referrals.pbt:28:15: error: `queue` names a queue of a dependency, such as `sqs.events`",
        ),
        (
            "      queue = sqs.events\n",
            "",
            "referrals.pbt:27:18: error: the event source `events` needs a `queue`, such as `queue = sqs.events`",
        ),
        (
            "batch_size = 10",
            "batch_size = 11",
            "referrals.pbt:29:20: error: `batch_size` is a number of messages from 1 to 10",
        ),
        (
            "report_batch_item_failures = true",
            "report_batch_item_failures = \"yes\"",
            "referrals.pbt:30:36: error: `report_batch_item_failures` is `true` or `false`",
        ),
        (
            "batch_size = 10",
            "batch_window = 10",
            "referrals.pbt:29:7: error: `batch_window` is not a setting of an event source; its settings are `queue`, `batch_size` and `report_batch_item_failures`",
        ),
        (
            "  env STORE_URL",
            "  env AWS_REGION = \"eu-north-1\"\n  env STORE_URL",
            "referrals.pbt:9:7: error: Lambda sets `AWS_REGION` for a function, and does not let it be set",
        ),
        (
            "to api.public",
            "to api.publik",
            "referrals.pbt:102:42: error: `publik` is not a URL of `api`; its URLs are `public`",
        ),
    ] {
        assert_eq!(first_line(from, to), want, "{to}");
    }
}

/// Mistakes in a dependency run from its own image, its setup and its outputs (ADR 0045).
#[test]
fn run_dependency_mistakes() {
    let mut wrong = Vec::new();
    for (from, to, first_line) in [
        (
            "\"{dynamodb.table}\"",
            "\"{dynamodb.tables}\"",
            "notes.pbt:12:32: error: `tables` is not an output of `dynamodb`'s setup; its outputs are `table`",
        ),
        (
            "    output table\n",
            "",
            "notes.pbt:12:32: error: `dynamodb`'s setup declares no outputs; one it writes is declared with `output table`",
        ),
        (
            "\"TableName\": dynamodb.table",
            "\"TableName\": dynamodb.tabel",
            "notes.pbt:110:29: error: `tabel` is not an output of `dynamodb`'s setup; its outputs are `table`",
        ),
        (
            "\"http://{dynamodb}\"]\n\n    output",
            "\"http://{dynamodb}\", \"{dynamodb.table}\"]\n\n    output",
            "notes.pbt:32:65: error: a dependency and a setup start before any output is written; only a service's `command` and `env` can use one",
        ),
        (
            "\"-port\", \"8000\"]",
            "\"-port\", \"{notes.api}\"]",
            "notes.pbt:25:96: error: the dependencies start before the services, and cannot be given a service's address",
        ),
        (
            "do http POST \"/\" to dynamodb with",
            "do http POST \"/\" to dynamodb.api with",
            "notes.pbt:103:32: error: `dynamodb` is run from its image and reached at its one address: `to dynamodb`, without a port",
        ),
        (
            "do http POST \"/\" to dynamodb with",
            "do dynamodb put to dynamodb.notes with",
            "notes.pbt:103:6: error: `dynamodb` is run from its image, not imitated; send it a request with a protocol, as in `do http POST \"/\" to dynamodb` (ADR 0045)",
        ),
        (
            "    image = \"amazon/aws-cli",
            "    platform server {}\n    image = \"amazon/aws-cli",
            "notes.pbt:30:5: error: a setup is a program run once, and has no platform (ADR 0045)",
        ),
        (
            "  ready_timeout = 30s\n",
            "  ready_timeout = 30s\n  platform server {}\n",
            "notes.pbt:27:3: error: a dependency run from an image has no platform: it is reached at the address after `at` (ADR 0045)",
        ),
        (
            "    image = \"amazon/aws-cli@sha256:f0dcd994da5c36ab09becf4259bba4c45ed4ecfd03d51c701912f4d8425b2d49\"\n    layer \"setup\" at \"/setup\"\n    command = [\"sh\", \"/setup/create.sh\", \"http://{dynamodb}\"]\n",
            "",
            "notes.pbt:29:3: error: a setup without an `image` runs `command` on the host, and needs one, such as `command = [\"./setup.sh\", \"http://{dynamodb}\"]`",
        ),
        (
            "    output table\n",
            "    output table\n    output table\n",
            "notes.pbt:35:12: error: there is already an output `table`",
        ),
        (
            "at \"dynamodb.test:8000\"",
            "at \"dynamodb.test\"",
            "notes.pbt:24:106: error: the service reaches a dependency at `\"<host>:<port>\"`, such as `\"dynamodb.test:8000\"`",
        ),
        (
            "at \"dynamodb.test:8000\"",
            "at \"https://dynamodb.test\"",
            "notes.pbt:24:106: error: a dependency run from its image is reached at `\"<host>:<port>\"`, such as `\"dynamodb.test:8000\"`; only an imitation is served at an `https://` address (ADR 0049)",
        ),
        (
            "  command = [\"java\"",
            "  command = [\"java\"]\n  command = [\"java\"",
            "notes.pbt:26:3: error: there is already a `command` in this dependency",
        ),
    ] {
        let got = errors_in("notes.pbt", NOTES, from, to);
        let got = got.lines().next().expect("an error").to_string();
        if got != first_line {
            wrong.push(format!("{to:?}:\n  {got}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

const LOYALTY: &str = include_str!("../../../corpus/loyalty/loyalty.pbt");

/// Rules, targets and asynchronous invocation (ADR 0047): the first error after replacing `from` with `to` in
/// loyalty.pbt ends with the message given.
#[test]
fn eventbridge_mistakes() {
    Spec::parse("loyalty.pbt", LOYALTY).unwrap();
    let mut wrong = Vec::new();
    for (from, to, message) in [
        (
            "    bus = shop\n    pattern = {\"source\"",
            "    bus = shopp\n    pattern = {\"source\"",
            "error: `shopp` is not a bus of `eventbridge`; its buses are `shop`",
        ),
        (
            "{\"prefix\": \"carrier.\"}",
            "{\"prefx\": \"carrier.\"}",
            "error: the rule `parcels`: the pattern at `source`: `prefx` is not an operator of EventBridge's patterns; they are `prefix`, `suffix`, `equals-ignore-case`, `wildcard`, `anything-but`, `numeric`, `exists` and `cidr`",
        ),
        (
            "[\">=\", 100]",
            "[\">=\", 100, \"<\"]",
            "error: the rule `outcomes`: the pattern at `detail` at `total`: `numeric` takes one or two comparisons, such as `[\">=\", 100]` or `[\">\", 0, \"<=\", 5]`",
        ),
        (
            "queue = sqs.inbox",
            "queue = sqs.inboxx",
            "error: `inboxx` is not a queue of `sqs`; its queues are `inbox` and `loyalty_failed`",
        ),
        (
            "queue = sqs.inbox",
            "queue = eventbridge.shop",
            "error: this names a queue of a dependency imitated by `sqs`, but `eventbridge` is imitated by `eventbridge`",
        ),
        (
            "function = loyalty",
            "function = ledger",
            "error: `ledger` runs on `server`; only a function, a service on `lambda`, is invoked by a target",
        ),
        (
            "    queue = sqs.inbox\n",
            "    queue = sqs.inbox\n    function = loyalty\n",
            "error: the target `inbox` sends to exactly one of a `queue`, such as `queue = sqs.inbox`, or a `function`, such as `function = loyalty`",
        ),
        (
            "    input_template = \"\"\"{\"order\": <order>, \"parcel\": <parcel>}\"\"\"\n",
            "",
            "error: the target `inbox`: `input_paths` needs an `input_template`",
        ),
        (
            "maximum_retry_attempts = 2",
            "maximum_retry_attempts = 3",
            "error: `maximum_retry_attempts` is 0, 1 or 2, as Lambda's is",
        ),
        (
            "on_failure = sqs.loyalty_failed",
            "on_failure = sqs.failed",
            "error: `failed` is not a queue of `sqs`; its queues are `inbox` and `loyalty_failed`",
        ),
        (
            "expect eventbridge put new r to",
            "expect eventbridge put r to",
            "error: the event is created by the call, so it is named with `new`, such as `new e` (ADR 0047)",
        ),
    ] {
        assert!(LOYALTY.contains(from), "{from:?} is not in loyalty.pbt");
        let lines: Vec<String> = errors_in("loyalty.pbt", LOYALTY, from, to)
            .lines()
            .filter(|l| l.starts_with("loyalty.pbt:"))
            .map(String::from)
            .collect();
        if !lines.first().is_some_and(|l| l.ends_with(message)) {
            wrong.push(format!("{to:?}:\n  {}", lines.join("\n  ")));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

const DEPOSITS: &str = include_str!("../../../corpus/deposits/deposits.pbt");
const PROVIDER: &str = include_str!("../../../corpus/deposits/provider.pbt");

/// The first line of the error after replacing `from` with `to` in deposits.pbt, which imitates its
/// provider from provider.pbt (ADR 0031).
fn deposits_error(from: &str, to: &str) -> String {
    assert!(DEPOSITS.contains(from), "{from:?} is not in deposits.pbt");
    let src = DEPOSITS.replacen(from, to, 1);
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus/deposits");
    Spec::parse_in("deposits.pbt", &src, &dir)
        .expect_err("the specification has a mistake")
        .lines()
        .next()
        .expect("an error")
        .to_string()
}

#[test]
fn imitated_dependency_errors() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus/deposits");
    Spec::parse_in("deposits.pbt", DEPOSITS, &dir).unwrap();
    Spec::parse_in("provider.pbt", PROVIDER, &dir).unwrap();
    assert_eq!(
        deposits_error(
            "  secret = \"whsec_test\"\n",
            "  secret = \"whsec_test\"\n  colour = \"red\"\n"
        ),
        "deposits.pbt:19:3: error: `colour` is not a setting of `provider.pbt`; its settings are `webhook_url` and `secret`"
    );
    assert_eq!(
        deposits_error("  secret = \"whsec_test\"\n", ""),
        "deposits.pbt:15:12: error: `provider.pbt` needs a value for its setting `secret`, as in `secret = \"…\"`"
    );
    assert_eq!(
        deposits_error(
            "  specification \"provider.pbt\"\n",
            "  specification \"provider.pbt\" at \"provider.test:80\"\n"
        ),
        "deposits.pbt:16:35: error: the framework places a dependency described by a specification; leave out `at`, and reach it at `{provider}` or one of its ports (ADR 0062)"
    );
    assert_eq!(
        deposits_error(
            "  specification \"provider.pbt\"\n",
            "  imitate \"provider.pbt\"\n"
        ),
        "deposits.pbt:16:11: error: a dependency described by a specification starts with `specification \"<file>\"`; whether it is imitated or run live is the run's choice (ADR 0064)"
    );
    assert_eq!(
        deposits_error("to provider.api with", "to provider.apii with"),
        "deposits.pbt:50:54: error: `apii` is not a port of `provider`; its port is `api`"
    );
    assert_eq!(
        deposits_error(
            "expect http POST \"/capture\" to \"analytics.test:80\" with\n      body {\"event\": \"deposit_created\", \"properties\": {\"amount\": amount, \"status\": \"failed\"}}",
            "expect http POST \"/capture\" to \"analytics.test:80\" with\n      body {\"event\": \"deposit_created\", \"properties\": {\"amount\": amount, \"status\": \"failed\"}}\n    answered with status 204"
        ),
        "deposits.pbt:58:19: error: `answered with` checks the answer of a dependency imitated from its specification, whose port the line goes `to`; the framework answers a written-out destination `204` (ADR 0031)"
    );
    assert_eq!(
        deposits_error(
            "eventually expect http POST \"/webhooks/provider\" to deposits.api from provider",
            "eventually expect http POST \"/webhooks/provider\" to deposits.api"
        ),
        "deposits.pbt:70:57: error: a request to `deposits.api` comes from a dependency, named with `from`, on an `eventually` line (ADR 0052)"
    );
    assert_eq!(
        deposits_error(
            "afterwards deposits[id] becomes {\"amount\": amount, \"status\": \"failed\"}",
            "afterwards deposits[any other] becomes {\"amount\": amount, \"status\": \"failed\"}"
        ),
        "deposits.pbt:58:25: error: `any` in an `afterwards` line's target is a value a dependency picks, in the specification it is imitated from (ADR 0031)"
    );
}

/// The first line of the error after replacing `from` with `to` in accounts.pbt.
fn accounts_error(from: &str, to: &str) -> String {
    accounts_errors(from, to)
        .lines()
        .next()
        .expect("an error")
        .to_string()
}

const WITHDRAW: &str =
    "do http POST \"/accounts/{id}/withdraw\" to accounts.api with body {\"amount\": amount}\n";

#[test]
fn comparisons_are_written_with_two_equals_signs() {
    assert_eq!(
        accounts_error("when source == target", "when source = target"),
        "accounts.pbt:78:15: error: `=` gives a value; to compare, write `==` (ADR 0054)"
    );
}

#[test]
fn names_errors() {
    // A name for an expression is used, and covers the lines after it (ADR 0054).
    assert_eq!(
        accounts_error(
            WITHDRAW,
            &format!("{WITHDRAW}  let balance = balances[id]\n")
        ),
        "accounts.pbt:58:7: error: `balance` is never used; remove the `let`, or use the name"
    );
    let src = ACCOUNTS
        .replacen(
            "  when amount > balances[id] -> {",
            "  when amount > balance -> {",
            1,
        )
        .replacen(
            "    afterwards net becomes net - amount\n  }\n",
            "    afterwards net becomes net - amount\n  }\n  let balance = balances[id]\n",
            1,
        );
    assert_eq!(
        Spec::parse("accounts.pbt", &src)
            .expect_err("a mistake")
            .lines()
            .next(),
        Some(
            "accounts.pbt:59:17: error: `balance` is used before its `let`; a name covers the lines after it"
        )
    );
    // An `afterwards` line names the state it changes.
    assert_eq!(
        accounts_error(
            "    afterwards balances[id] becomes balances[id] - amount",
            "    let balance = balances[id]\n    afterwards balance becomes balance - amount"
        ),
        "accounts.pbt:65:16: error: an `afterwards` line starts with the state it changes, and `balance` is a `let`; write the state, with the `let` in its keys if it helps"
    );
    // A name stands for a value, not a pattern.
    assert_eq!(
        accounts_error(
            "    expect response with status 200, body {\"balance\": balances[id] - amount}\n    afterwards balances[id] becomes balances[id] - amount",
            "    let after = {\"balance\": balances[id] - amount, ...}\n    expect response with status 200, body after\n    afterwards balances[id] becomes balances[id] - amount"
        ),
        "accounts.pbt:63:17: error: a `let` names a value, and `...` belongs in a pattern; write the pattern where it is expected"
    );
    // Names do not shadow each other, or anything else.
    assert_eq!(
        accounts_error("state net = 0", "state net = 0\n\nlet issued = 1"),
        "accounts.pbt:21:5: error: `issued` is already defined as a state"
    );
    assert_eq!(
        accounts_error("state net = 0", "state net = 0\n\nlet id = 1"),
        "accounts.pbt:31:21: error: `id` is already defined by a `let`; `any` needs a name of its own"
    );
    // A top-level name sees what every action sees, and an action's name what is defined before it.
    assert!(
        accounts_errors("state net = 0", "state net = 0\n\nlet half = amount").contains(
            "accounts.pbt:21:12: error: a `let` at the top level sees states, `random` definitions, `now` and other top-level names, and `amount` is none of them; to use an action's names, write the `let` in the action"
        )
    );
    assert_eq!(
        accounts_error("state net = 0", "state net = 0\n\nlet a = b + 1\nlet b = a"),
        "accounts.pbt:21:5: error: `a` refers to itself, through `a` → `b` → `a`"
    );
    assert_eq!(
        accounts_error(
            "  do http POST \"/accounts\" to accounts.api\n",
            "  do http POST \"/accounts\" to accounts.api\n  let fresh = id not in issued\n"
        ),
        "accounts.pbt:27:7: error: `fresh` is never used; remove the `let`, or use the name"
    );
    assert!(
        accounts_errors(
            "  do http POST \"/accounts\" to accounts.api\n",
            "  do http POST \"/accounts\" to accounts.api\n  let fresh = id not in issued\n"
        )
        .contains(
            "accounts.pbt:27:15: error: `id` is bound after this line; a `let` sees what is defined before it"
        )
    );
}

#[test]
fn a_name_stands_for_its_expression() {
    // Written with names, withdraw is the same specification: the run of the corpus checks the same.
    let src = ACCOUNTS.replacen(
        "  when id not in balances    -> expect response with status 404, body {\"error\": \"not_found\"}\n  when amount > balances[id] -> {",
        "  let balance = balances[id]\n  let after = balance - amount\n  when id not in balances    -> expect response with status 404, body {\"error\": \"not_found\"}\n  when amount > balance -> {",
        1,
    )
    .replacen(
        "    expect response with status 200, body {\"balance\": balances[id] - amount}\n    afterwards balances[id] becomes balances[id] - amount",
        "    expect response with status 200, body {\"balance\": after}\n    afterwards balances[id] becomes after",
        1,
    );
    assert!(src.contains("let after"));
    Spec::parse("accounts.pbt", &src).unwrap();
}
