//! Dependencies run from their own images, and their setups (ADR 0045). The dependencies start first, each
//! in a VM of its own; then each setup runs once, in a VM of its own or on the host, and writes its outputs;
//! then the services start, and reach the dependencies while they do.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use pbt_dsl::{Names, RunDef, SetupDef, Spec};
use serde_json::Value as Json;

use crate::setup::{SetupError, VmImage, VmPlace, host_workdir, merged_env, trust_node, vm_image};

/// Where a setup that runs in a VM writes its outputs.
const OUTPUTS_IN_VM: &str = "/pbt/outputs.json";

/// The run dependencies, started and ready, and not yet saved: each one's VM, and a relay into its port,
/// through which the setups and the services starting reach it.
pub(crate) struct Started {
    pub vms: Vec<(RunDef, pbt_vm::Vm, VmImage)>,
    relays: Vec<pbt_vm::Relay>,
}

impl Started {
    /// What a VM starting now is given, to reach every run dependency at its address.
    pub fn endpoints(&self) -> Vec<pbt_vm::Endpoint> {
        self.vms
            .iter()
            .zip(&self.relays)
            .map(|((run, _, _), relay)| run_endpoint(run, relay))
            .collect()
    }

    /// Each run dependency's address as a host program reaches it: the relay into its VM.
    fn host_addresses(&self) -> BTreeMap<String, String> {
        self.vms
            .iter()
            .zip(&self.relays)
            .map(|((run, _, _), relay)| (run.config.name.clone(), relay.addr().to_string()))
            .collect()
    }

    /// Saves every run dependency's VM, and stops it, now that the services are saved too.
    pub fn save(self) -> Result<Vec<SavedRun>, String> {
        drop(self.relays);
        let results: Vec<Result<SavedRun, String>> = std::thread::scope(|scope| {
            let handles: Vec<_> = self
                .vms
                .into_iter()
                .map(|(run, vm, image)| {
                    scope.spawn(move || {
                        vm.save_to(&image.config, &image.state).map_err(|e| {
                            format!("`{}`: could not save the VM: {e}", run.config.name)
                        })?;
                        Ok(SavedRun { run, image })
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().expect("the save thread"))
                .collect()
        });
        results.into_iter().collect()
    }
}

/// A run dependency's saved VM, and how to restore it.
pub(crate) struct SavedRun {
    pub run: RunDef,
    pub image: VmImage,
}

/// The endpoint at which the services reach a run dependency: its address, passed by the host to `relay`
/// (ADR 0041). Its traffic is waited for at the end of a step, as another service's is.
pub(crate) fn run_endpoint(run: &RunDef, relay: &pbt_vm::Relay) -> pbt_vm::Endpoint {
    pbt_vm::Endpoint {
        host: run.host.clone(),
        port: run.port,
        server: None,
        forward: Some(relay.addr()),
        service: true,
    }
}

/// Prepares and starts every run dependency, in parallel, and waits until each accepts connections at its
/// port. `dependencies` is every dependency's address as a VM reaches it.
pub(crate) fn start(
    spec: &Spec,
    place: &VmPlace,
    dependencies: &BTreeMap<String, String>,
) -> Result<Started, String> {
    let mut prepared = Vec::new();
    for run in spec.runs() {
        let name = &run.config.name;
        let image = vm_image(place, name, &run.config).map_err(|e| format!("`{name}`: {e}"))?;
        let names = Names {
            dependencies: dependencies.clone(),
            ..Names::default()
        };
        let argv = run
            .config
            .command(&names)
            .unwrap_or_else(|| image.image.cmd.clone());
        if argv.is_empty() {
            return Err(format!(
                "the image {} has no start command, so `{name}` needs a `command`",
                image.pinned
            ));
        }
        let start = pbt_vm::Start {
            argv,
            cwd: Some(
                run.config
                    .workdir
                    .clone()
                    .unwrap_or(image.image.working_dir.clone()),
            ),
            env: {
                let set = run.config.env(&names);
                let mut env = merged_env(&image.image.env, set.clone());
                trust_node(&mut env, place, &set);
                env
            },
            ports: vec![run.port],
            ready_timeout: run.config.ready_timeout,
            memory_limit: run.config.memory_limit,
            function: None,
            trust: place.trust.clone(),
        };
        eprintln!("{name}: starting the dependency");
        prepared.push((run.clone(), start, image));
    }
    let started: Vec<std::io::Result<pbt_vm::Vm>> = std::thread::scope(|scope| {
        let handles: Vec<_> = prepared
            .iter()
            .map(|(_, start, image)| {
                scope.spawn(move || pbt_vm::Vm::start(&image.config, start, Vec::new()))
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().expect("the start thread"))
            .collect()
    });
    let mut vms = Vec::new();
    let mut relays = Vec::new();
    for ((run, _, image), vm) in prepared.into_iter().zip(started) {
        let vm =
            vm.map_err(|e| format!("`{}`: the dependency did not start: {e}", run.config.name))?;
        let relay = pbt_vm::Relay::bind()
            .map_err(|e| format!("`{}`: a relay to it: {e}", run.config.name))?;
        relay.attach(&vm, run.port);
        relays.push(relay);
        vms.push((run, vm, image));
    }
    Ok(Started { vms, relays })
}

/// Runs every run dependency's setup, once, in the order of the dependencies, and returns their outputs,
/// by `<dependency>.<output>`. `dependencies` is every dependency's address as a VM reaches it.
pub(crate) fn set_up(
    spec: &Spec,
    place: &VmPlace,
    started: &Started,
    dependencies: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, Json>, String> {
    let mut outputs = BTreeMap::new();
    for (run, setup) in spec
        .runs()
        .iter()
        .flat_map(|run| run.setups.iter().map(move |s| (run, s)))
    {
        let name = &run.config.name;
        eprintln!("{name}: running its setup");
        let written = if setup.on_host() {
            let mut addresses = dependencies.clone();
            addresses.extend(started.host_addresses());
            on_host(setup, place.dir, &addresses)
        } else {
            in_vm(setup, place, &started.endpoints(), dependencies)
        }
        .map_err(|e| format!("`{name}`'s setup failed: {e}"))?;
        let Json::Object(written) = written else {
            return Err(format!(
                "`{name}`'s setup wrote outputs that are not a JSON object: {written}"
            ));
        };
        for output in &setup.outputs {
            let Some(value) = written.get(output) else {
                return Err(format!(
                    "`{name}`'s setup did not write its output `{output}`; it wrote {}",
                    written
                        .keys()
                        .map(|k| format!("`{k}`"))
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            };
            outputs.insert(format!("{name}.{output}"), value.clone());
        }
    }
    Ok(outputs)
}

/// Each output as it is written into a string: a text as it is, any other value as JSON.
pub(crate) fn output_texts(outputs: &BTreeMap<String, Json>) -> BTreeMap<String, String> {
    outputs
        .iter()
        .map(|(k, v)| {
            let text = match v {
                Json::String(s) => s.clone(),
                other => other.to_string(),
            };
            (k.clone(), text)
        })
        .collect()
}

/// Runs a setup in a VM of its own, from its image, which reaches the run dependencies through `endpoints`.
fn in_vm(
    setup: &SetupDef,
    place: &VmPlace,
    endpoints: &[pbt_vm::Endpoint],
    dependencies: &BTreeMap<String, String>,
) -> Result<Json, String> {
    let name = format!("{}'s setup", setup.config.name);
    let image = vm_image(place, &name, &setup.config)?;
    let names = Names {
        dependencies: dependencies.clone(),
        ..Names::default()
    };
    let argv = setup
        .config
        .command(&names)
        .unwrap_or_else(|| image.image.cmd.clone());
    if argv.is_empty() {
        return Err(format!(
            "the image {} has no start command, so the setup needs a `command`",
            image.pinned
        ));
    }
    let mut env = merged_env(&image.image.env, setup.config.env(&names));
    trust_node(&mut env, place, &setup.config.env(&names));
    env.push(format!("PBT_OUTPUTS={OUTPUTS_IN_VM}"));
    let run = pbt_vm::Start {
        argv,
        cwd: Some(
            setup
                .config
                .workdir
                .clone()
                .unwrap_or(image.image.working_dir.clone()),
        ),
        env,
        ports: Vec::new(),
        ready_timeout: setup.config.ready_timeout,
        memory_limit: setup.config.memory_limit,
        function: None,
        trust: place.trust.clone(),
    };
    let ran = pbt_vm::Vm::run_once(
        &image.config,
        endpoints.to_vec(),
        &run,
        OUTPUTS_IN_VM,
        setup.config.ready_timeout,
    )
    .map_err(|e| e.to_string())?;
    if ran.status != 0 {
        return Err(format!("it exited with {}:\n{}", ran.status, ran.output));
    }
    let Some(file) = ran.file else {
        return Err(format!(
            "it wrote no outputs to {OUTPUTS_IN_VM} (`PBT_OUTPUTS`):\n{}",
            ran.output
        ));
    };
    serde_json::from_slice(&file).map_err(|e| format!("its outputs are not JSON: {e}"))
}

/// Runs a setup on the host, from the specification's directory, in an environment cleaned of the host's
/// AWS credentials, so that a mistake in it cannot reach a real account (ADR 0045). `dependencies` is every
/// dependency's address as the host reaches it.
fn on_host(
    setup: &SetupDef,
    dir: &Path,
    dependencies: &BTreeMap<String, String>,
) -> Result<Json, String> {
    let names = Names {
        dependencies: dependencies.clone(),
        ..Names::default()
    };
    let argv = setup
        .config
        .command(&names)
        .expect("checked: a host setup has a command");
    let cwd = host_workdir(&setup.config, dir).map_err(|e| match e {
        SetupError::Spec(m) | SetupError::Setup(m) => m,
    })?;
    let scratch = scratch_dir()?;
    let outputs = scratch.join("outputs.json");
    let empty = scratch.join("empty");
    let log = scratch.join("output");
    std::fs::write(&empty, "").map_err(|e| e.to_string())?;
    let log_file = std::fs::File::create(&log).map_err(|e| e.to_string())?;

    let mut command = Command::new(&argv[0]);
    command.args(&argv[1..]).current_dir(&cwd).env_clear();
    for var in ["PATH", "HOME", "USER", "TMPDIR", "LANG"] {
        if let Some(v) = std::env::var_os(var) {
            command.env(var, v);
        }
    }
    command
        .env("AWS_ACCESS_KEY_ID", "test")
        .env("AWS_SECRET_ACCESS_KEY", "test")
        .env("AWS_CONFIG_FILE", &empty)
        .env("AWS_SHARED_CREDENTIALS_FILE", &empty)
        .env("AWS_EC2_METADATA_DISABLED", "true");
    for (name, value) in setup.config.env(&names) {
        command.env(name, value);
    }
    command
        .env("PBT_OUTPUTS", &outputs)
        .stdin(Stdio::null())
        .stdout(log_file.try_clone().map_err(|e| e.to_string())?)
        .stderr(log_file);
    let mut child = command.spawn().map_err(|e| format!("{}: {e}", argv[0]))?;
    let deadline = Instant::now() + setup.config.ready_timeout;
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "{argv:?} had not finished after {:?}:\n{}",
                setup.config.ready_timeout,
                read(&log)
            ));
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let output = read(&log);
    let result = if !status.success() {
        Err(format!("it exited with {status}:\n{output}"))
    } else {
        match std::fs::read(&outputs) {
            Ok(bytes) => {
                serde_json::from_slice(&bytes).map_err(|e| format!("its outputs are not JSON: {e}"))
            }
            Err(_) => Err(format!("it wrote no outputs to `PBT_OUTPUTS`:\n{output}")),
        }
    };
    let _ = std::fs::remove_dir_all(&scratch);
    result
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

/// A directory of its own for one setup on the host.
fn scratch_dir() -> Result<PathBuf, String> {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "pbt-setup-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pbt_dsl::{ServiceConfig, Template, TemplatePart};

    /// A setup on the host that runs `script` with `sh`, given the dependency's address as its argument.
    fn setup(script: &str, timeout: Duration) -> SetupDef {
        let mut config = ServiceConfig::new("dynamodb");
        let lit = |s: &str| Template(vec![TemplatePart::Lit(s.into())]);
        config.command = Some(vec![
            lit("sh"),
            lit("-c"),
            lit(script),
            lit("setup"),
            Template(vec![
                TemplatePart::Lit("http://".into()),
                TemplatePart::Dependency("dynamodb".into()),
            ]),
        ]);
        config.ready_timeout = timeout;
        SetupDef {
            config,
            outputs: vec!["table".into()],
        }
    }

    fn addresses() -> BTreeMap<String, String> {
        BTreeMap::from([("dynamodb".into(), "127.0.0.1:8000".into())])
    }

    #[test]
    fn a_setup_on_the_host_writes_its_outputs_without_the_hosts_credentials() {
        // SAFETY: only this test sets this variable, which it reads back through the setup.
        unsafe { std::env::set_var("AWS_PROFILE", "production") };
        let script = r#"printf '{"table": "notes-1", "endpoint": "%s", "profile": "%s", "key": "%s"}' "$1" "$AWS_PROFILE" "$AWS_ACCESS_KEY_ID" > "$PBT_OUTPUTS""#;
        let written = on_host(
            &setup(script, Duration::from_secs(10)),
            Path::new("."),
            &addresses(),
        )
        .unwrap();
        assert_eq!(
            written,
            serde_json::json!({
                "table": "notes-1",
                "endpoint": "http://127.0.0.1:8000",
                "profile": "",
                "key": "test",
            })
        );
    }

    #[test]
    fn a_setup_on_the_host_that_fails_is_reported_with_its_output() {
        let e = on_host(
            &setup("echo no table >&2; exit 3", Duration::from_secs(10)),
            Path::new("."),
            &addresses(),
        )
        .unwrap_err();
        assert!(e.contains("exited with exit status: 3"), "{e}");
        assert!(e.contains("no table"), "{e}");
        let e = on_host(
            &setup("echo done", Duration::from_secs(10)),
            Path::new("."),
            &addresses(),
        )
        .unwrap_err();
        assert!(e.contains("wrote no outputs"), "{e}");
    }

    #[test]
    fn a_setup_on_the_host_that_takes_too_long_is_stopped() {
        let e = on_host(
            &setup("sleep 10", Duration::from_millis(200)),
            Path::new("."),
            &addresses(),
        )
        .unwrap_err();
        assert!(e.contains("had not finished"), "{e}");
    }

    #[test]
    fn outputs_are_written_into_strings_as_text_or_json() {
        let outputs = BTreeMap::from([
            ("d.table".to_string(), Json::from("notes-1")),
            ("d.tables".to_string(), serde_json::json!(["a", "b"])),
        ]);
        assert_eq!(
            output_texts(&outputs),
            BTreeMap::from([
                ("d.table".to_string(), "notes-1".to_string()),
                ("d.tables".to_string(), r#"["a","b"]"#.to_string()),
            ])
        );
    }
}
