//! Loading several specifications to run together (ADR 0063): what has one name in production is one thing,
//! declared the same everywhere, and each specification keeps its own names.

use std::path::PathBuf;

use pbt_dsl::Spec;

/// Writes `files` into a directory of their own, and returns their paths.
fn files(test: &str, files: &[(&str, &str)]) -> Vec<PathBuf> {
    let dir = std::env::temp_dir().join(format!("pbt-together-{test}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a directory");
    files
        .iter()
        .map(|(name, src)| {
            let path = dir.join(name);
            std::fs::write(&path, src).expect("a file");
            path
        })
        .collect()
}

const SERVICE: &str = r#"
service NAME {
  image = "node:22-alpine@sha256:fe4f6d74e20370acb04ad889077d14d0f64a9c8ea6a42bc60cddf1e844699914"
  command = ["node", "NAME.js"]

  platform server {
    port api = PORT
  }
}
"#;

fn spec(name: &str, port: u16, rest: &str) -> String {
    format!(
        "{}\n{rest}",
        SERVICE
            .replace("NAME", name)
            .replace("PORT", &port.to_string())
    )
}

#[test]
fn a_queue_declared_differently_is_a_mistake() {
    let a = spec(
        "a",
        8081,
        r#"
dependency sqs {
  imitate sqs at "sqs.test:80"

  queue jobs {
    name = "jobs"
    visibility_timeout = 30s
  }
}
"#,
    );
    let b = spec(
        "b",
        8082,
        r#"
dependency sqs {
  imitate sqs at "sqs.test:80"

  queue work {
    name = "jobs"
    visibility_timeout = 70s
  }
}
"#,
    );
    let paths = files("queue", &[("a.pbt", &a), ("b.pbt", &b)]);
    let error = Spec::load_together(&paths).expect_err("a mistake");
    assert!(
        error.contains("declares the queue `jobs` as `sqs.jobs`")
            && error.contains("as `sqs.work`, with other settings"),
        "{error}"
    );
}

#[test]
fn one_queue_in_aws_is_one_queue_in_the_run() {
    let queue = r#"
dependency queues {
  imitate sqs at "sqs.test:80"

  queue NAME {
    name = "jobs"
  }
}
"#;
    let a = spec("a", 8081, &queue.replace("NAME", "jobs"));
    let b = spec("b", 8082, &queue.replace("NAME", "work"));
    let paths = files("joined", &[("a.pbt", &a), ("b.pbt", &b)]);
    let spec = Spec::load_together(&paths).unwrap_or_else(|e| panic!("{e}"));
    let dependencies = spec.dependencies();
    assert_eq!(dependencies.len(), 1);
    let names: Vec<&str> = dependencies[0]
        .resources
        .iter()
        .map(|r| r.name.as_str())
        .collect();
    assert_eq!(names, ["jobs"]);
}

#[test]
fn two_images_at_one_address_are_a_mistake() {
    let run = r#"
dependency db {
  run "IMAGE" at "db.test:8000"
}
"#;
    let a = spec("a", 8081, &run.replace("IMAGE", "amazon/dynamodb-local@sha256:7c1ce43fddc5d38ce68bbdab7e0ea9df6844a85a3df9b5c905da918c1c276625"));
    let b = spec(
        "b",
        8082,
        &run.replace(
            "IMAGE",
            "postgres@sha256:7c1ce43fddc5d38ce68bbdab7e0ea9df6844a85a3df9b5c905da918c1c276625",
        ),
    );
    let paths = files("images", &[("a.pbt", &a), ("b.pbt", &b)]);
    let error = Spec::load_together(&paths).expect_err("a mistake");
    assert!(
        error.contains(
            "both at \"db.test:8000\"; one address is one dependency, run from one image"
        ),
        "{error}"
    );
}

#[test]
fn one_image_at_one_address_runs_every_setup_in_order() {
    let run = r#"
dependency db {
  run "amazon/dynamodb-local@sha256:7c1ce43fddc5d38ce68bbdab7e0ea9df6844a85a3df9b5c905da918c1c276625" at "db.test:8000"

  setup {
    command = ["./NAME.sh", "http://{db}"]
  }
}
"#;
    let a = spec("a", 8081, &run.replace("NAME", "a"));
    let b = spec("b", 8082, &run.replace("NAME", "b"));
    let paths = files("setups", &[("a.pbt", &a), ("b.pbt", &b)]);
    let spec = Spec::load_together(&paths).unwrap_or_else(|e| panic!("{e}"));
    let runs = spec.runs();
    assert_eq!(runs.len(), 1);
    let commands: Vec<String> = runs[0]
        .setups
        .iter()
        .map(|s| {
            s.config
                .command(&pbt_dsl::Names {
                    dependencies: [("db".to_string(), "db.test:8000".to_string())].into(),
                    ..Default::default()
                })
                .expect("a command")[0]
                .clone()
        })
        .collect();
    assert_eq!(commands, ["./a.sh", "./b.sh"]);
}

#[test]
fn each_specification_keeps_its_own_names() {
    let both = r#"
state seen = empty set

random ids = "ada" or "bob"

action look(id from ids) {
  do http POST "/look" to NAME.api with body {"id": id}
  expect response with status 200
  afterwards id in seen
}
"#;
    let a = spec("a", 8081, &both.replace("NAME", "a"));
    let b = spec("b", 8082, &both.replace("NAME", "b"));
    let paths = files("names", &[("a.pbt", &a), ("b-c.pbt", &b)]);
    let spec = Spec::load_together(&paths).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(spec.actions(), ["a: look", "b-c: look"]);
    let services: Vec<&str> = spec.services().iter().map(|s| s.name.as_str()).collect();
    assert_eq!(services, ["a__a", "b_c__b"]);
}
