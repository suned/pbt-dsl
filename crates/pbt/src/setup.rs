//! Setting up the services a specification describes (ADR 0013, 0041): each in a VM of its own from its
//! image, or as host processes without isolation.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use pbt_dsl::{Names, Ports, ServiceConfig, Spec};
use pbt_runner::{Launch, Process};

use crate::RunOptions;
use crate::runs;

/// Makes a fresh, ready service for every test case.
pub type Factory<'a> = Box<dyn FnMut() -> Ports + 'a>;

/// What a run tested against, for the report.
#[derive(Debug, Clone)]
pub struct Setup {
    pub description: String,
}

#[derive(Debug, Clone)]
pub enum SetupError {
    /// The specification or the options do not allow the run (exit 2).
    Spec(String),
    /// The service could not be set up (exit 3).
    Setup(String),
}

/// A test case's service could not be set up during a run. The factory panics with this payload, which
/// `run` reports with exit code 3.
#[derive(Debug, Clone)]
pub struct SetupFailure(pub String);

static NEXT_SNAPSHOT: AtomicUsize = AtomicUsize::new(0);

/// Prepares the services and returns a factory that gives fresh, ready services for each test case.
pub fn sut_factory<'a>(
    spec: &'a Spec,
    dir: &Path,
    options: &RunOptions,
) -> Result<(Factory<'a>, Setup), SetupError> {
    let services = spec.services().to_vec();
    for service in &services {
        let invoked = service.lambda.as_ref().is_some_and(|l| {
            l.url.is_some() || !l.event_sources.is_empty() || spec.is_invoked_by(&service.name)
        });
        if service.entry_point().is_none() && !invoked {
            return Err(SetupError::Spec(match service.lambda {
                None => format!("`{}` declares no port", service.name),
                Some(_) => format!(
                    "`{}` has neither a `url` nor an `event_source`, and no target or route names it, so nothing invokes it",
                    service.name
                ),
            }));
        }
    }
    if options.free_ports && !options.no_isolation {
        return Err(SetupError::Spec(
            "--free-ports only applies with --no-isolation".into(),
        ));
    }
    let name = spec.name();
    if options.no_isolation && spec.uses_time() {
        return Err(SetupError::Spec(format!(
            "`{name}` uses time (`now`), which needs the service's clock; run it without --no-isolation"
        )));
    }
    if options.no_isolation
        && let Some(service) = services.iter().find(|s| s.memory_limit.is_some())
    {
        return Err(SetupError::Spec(format!(
            "`{}` sets a `memory_limit`, which needs a VM to enforce; run it without --no-isolation",
            service.name
        )));
    }
    if options.no_isolation && spec.uses_effects() {
        return Err(SetupError::Spec(format!(
            "`{name}` expects effects, which need a VM to observe; run it without --no-isolation"
        )));
    }
    if options.no_isolation
        && let Some(d) = spec.dependencies().iter().find(|d| d.tls)
    {
        return Err(SetupError::Spec(format!(
            "`{}` is at https://{}, which needs a VM: without one the name is the real host's, and the trust store the developer's; run it without --no-isolation (ADR 0049)",
            d.name, d.host
        )));
    }
    if options.no_isolation
        && let Some(run) = spec.runs().first()
    {
        return Err(SetupError::Spec(format!(
            "`{}` is run from its image, which needs a VM; run it without --no-isolation (ADR 0045)",
            run.config.name
        )));
    }
    if options.no_isolation {
        processes(spec, services, dir, options)
    } else {
        vms(spec, services, dir, options)
    }
}

/// Every service as a host process (ADR 0013), each reaching the others at `127.0.0.1` and the port they
/// listen on (ADR 0041).
fn processes<'a>(
    spec: &'a Spec,
    services: Vec<ServiceConfig>,
    dir: &Path,
    options: &RunOptions,
) -> Result<(Factory<'a>, Setup), SetupError> {
    let mut cwds = Vec::new();
    for service in &services {
        if service.command.is_none() {
            return Err(SetupError::Spec(format!(
                "`{}` has no `command`. Without a VM the service runs as a host process, and the image's own command is not available there",
                service.name
            )));
        }
        if options.free_ports && service.lambda.is_none() && !service.mentions_ports() {
            return Err(SetupError::Spec(format!(
                "--free-ports needs `{}`'s `command` or `env` to use its port by name, such as \"{{{}}}\"",
                service.name, service.ports[0].0
            )));
        }
        cwds.push(host_workdir(service, dir)?);
    }
    if !options.free_ports {
        let mut taken: BTreeMap<u16, &str> = BTreeMap::new();
        for service in &services {
            for (_, number) in &service.ports {
                if let Some(other) = taken.insert(*number, &service.name) {
                    return Err(SetupError::Spec(format!(
                        "`{other}` and `{}` both listen on port {number}, which they cannot on one host; run with --free-ports, which chooses a port for each",
                        service.name
                    )));
                }
            }
        }
    }
    let description = if services.len() > 1 {
        "no isolation: host processes, one for each service, without effects or clock control"
    } else {
        "no isolation: host processes, without effects or clock control"
    };
    let free_ports = options.free_ports;
    let extra = options.extra_args.clone();
    let factory = move || {
        // Each service's port numbers, by service.
        let numbers: Vec<BTreeMap<String, u16>> = services
            .iter()
            .map(|service| {
                if !free_ports {
                    return service.port_numbers();
                }
                service
                    .ports
                    .iter()
                    .map(|(name, _)| {
                        let p = pbt_runner::free_port().unwrap_or_else(|e| {
                            std::panic::panic_any(SetupFailure(format!("no free port: {e}")))
                        });
                        (name.clone(), p)
                    })
                    .collect()
            })
            .collect();
        // Each function URL listens on a port of its own from the start, so that the services that use it
        // know where it is (ADR 0043).
        let mut urls: BTreeMap<String, std::net::TcpListener> = BTreeMap::new();
        for service in &services {
            if let Some(url) = service.lambda.as_ref().and_then(|l| l.url.as_ref()) {
                let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap_or_else(|e| {
                    std::panic::panic_any(SetupFailure(format!(
                        "`{}`'s function URL: {e}",
                        service.name
                    )))
                });
                urls.insert(format!("{}.{url}", service.name), listener);
            }
        }
        let mut addresses: BTreeMap<String, String> = services
            .iter()
            .zip(&numbers)
            .flat_map(|(service, ports)| {
                ports
                    .iter()
                    .map(|(port, n)| (format!("{}.{port}", service.name), format!("127.0.0.1:{n}")))
            })
            .collect();
        for (name, listener) in &urls {
            let addr = listener.local_addr().expect("a bound listener");
            addresses.insert(name.clone(), addr.to_string());
        }
        // The imitated dependencies listen before the services start, which may use them at once
        // (ADR 0038).
        let infra = spec.start_infra().unwrap_or_else(|e| {
            std::panic::panic_any(SetupFailure(format!(
                "the imitated dependencies could not be started: {e}"
            )))
        });
        let dependencies = infra
            .as_ref()
            .map(|i| spec.dependency_addresses(i))
            .unwrap_or_default();
        // An imitation's entry points, such as a gateway's APIs, listen on host ports of their own
        // (ADR 0048).
        if let Some(i) = &infra {
            addresses.extend(spec.entry_addresses(i));
        }
        // A dependency that runs live is reached through the framework, which carries what is sent to it
        // (ADR 0063).
        let mut dependencies = dependencies;
        let observer = observer(spec, |port| {
            addresses.get(port).and_then(|a| a.parse().ok())
        });
        if let Some(o) = &observer {
            live_addresses(spec, o, &mut dependencies, &mut addresses);
        }
        // Started one after another, in no order the services may rely on (ADR 0041). Those started
        // before one that fails are stopped as the map is dropped.
        let mut suts: BTreeMap<String, Box<dyn pbt_runner::Sut>> = BTreeMap::new();
        let mut functions = Vec::new();
        for ((service, ports), cwd) in services.iter().zip(numbers).zip(&cwds) {
            let names = Names {
                dependencies: dependencies.clone(),
                addresses: addresses.clone(),
                ports,
                outputs: Default::default(),
            };
            let mut argv = service.command(&names).expect("checked above");
            argv.extend(extra.iter().cloned());
            let failed = |e: std::io::Error| -> ! {
                let e = if services.len() > 1 {
                    format!("`{}`: {e}", service.name)
                } else {
                    e.to_string()
                };
                std::panic::panic_any(SetupFailure(e))
            };
            if let Some(lambda) = &service.lambda {
                let launch = pbt_lambda::FunctionLaunch {
                    name: service.name.clone(),
                    argv,
                    cwd: cwd.clone(),
                    env: service.env(&names),
                    timeout: lambda.timeout,
                    handler: lambda.handler.clone(),
                    region: lambda.region.clone(),
                    memory_mib: service.memory_limit.map_or(128, |b| b.div_ceil(1 << 20)),
                    ready_timeout: service.ready_timeout,
                };
                let function = std::sync::Arc::new(
                    pbt_lambda::Function::start(launch).unwrap_or_else(|e| failed(e)),
                );
                if let Some(url) = &lambda.url {
                    let listener = urls
                        .remove(&format!("{}.{url}", service.name))
                        .expect("a listener for every URL");
                    let url = pbt_lambda::url::FunctionUrl::serve(
                        std::sync::Arc::clone(&function),
                        listener,
                        lambda.timeout,
                    );
                    suts.insert(service.name.clone(), Box::new(url));
                }
                functions.push((service, function));
                continue;
            }
            let launch = Launch {
                argv,
                cwd: cwd.clone(),
                env: service.env(&names),
                port: names.ports[&service.ports[0].0],
                ready_timeout: service.ready_timeout,
            };
            let process = Process::start(&launch).unwrap_or_else(|e| failed(e));
            suts.insert(service.name.clone(), Box::new(process));
        }
        let mut ports = spec.ports_of(suts, infra);
        if let Some(o) = observer {
            ports.observe(o);
        }
        // Each function is kept for the platform's choices and reports, and each event source polls its
        // queue once the function is ready (ADR 0043).
        for (service, function) in functions {
            let pollers = event_sources(spec, service, &function, &dependencies);
            spec.add_function(&mut ports, &service.name, function, pollers);
        }
        ports
    };
    Ok((
        Box::new(factory),
        Setup {
            description: description.into(),
        },
    ))
}

/// A poller for each of a function's event sources, reading its queue at the imitation's address on the
/// host, in `dependencies` (ADR 0043).
fn event_sources(
    spec: &Spec,
    service: &ServiceConfig,
    function: &std::sync::Arc<pbt_lambda::Function>,
    dependencies: &BTreeMap<String, String>,
) -> Vec<(String, pbt_lambda::event_source::EventSource)> {
    let lambda = service.lambda.as_ref().expect("a function");
    lambda
        .event_sources
        .iter()
        .map(|e| {
            let launch = pbt_lambda::event_source::EventSourceLaunch {
                sqs: dependencies[&e.dependency]
                    .parse()
                    .expect("an imitation listens on an address"),
                queue: queue_name(spec, &e.dependency, &e.queue),
                batch_size: e.batch_size,
                report_batch_item_failures: e.report_batch_item_failures,
                region: lambda.region.clone(),
            };
            let poller = pbt_lambda::event_source::EventSource::start(
                std::sync::Arc::clone(function),
                launch,
            );
            (e.dependency.clone(), poller)
        })
        .collect()
}

/// The name SQS knows queue `resource` of dependency `dependency` by: its `name` setting, or the resource's
/// name.
fn queue_name(spec: &Spec, dependency: &str, resource: &str) -> String {
    spec.dependencies()
        .iter()
        .find(|d| d.name == dependency)
        .and_then(|d| d.resources.iter().find(|r| r.name == resource))
        .and_then(|r| {
            r.settings.iter().find_map(|(n, v)| match v {
                pbt_imitation::Val::Text(t) if n == "name" => Some(t.clone()),
                _ => None,
            })
        })
        .unwrap_or_else(|| resource.to_string())
}

/// The working directory on the host. A `workdir` inside a layer's path is that place in the layer's
/// directory; a relative one is relative to the specification's directory.
pub(crate) fn host_workdir(service: &ServiceConfig, dir: &Path) -> Result<PathBuf, SetupError> {
    let Some(workdir) = &service.workdir else {
        return Ok(dir.to_path_buf());
    };
    if !workdir.starts_with('/') {
        return Ok(dir.join(workdir));
    }
    for (layer_dir, at) in &service.layers {
        let at = at.trim_end_matches('/');
        if let Some(rest) = workdir.strip_prefix(at)
            && (rest.is_empty() || rest.starts_with('/'))
        {
            return Ok(dir.join(layer_dir).join(rest.trim_start_matches('/')));
        }
    }
    Err(SetupError::Spec(format!(
        "`workdir` {workdir} is not inside a `layer`, so it does not exist on the host"
    )))
}

/// One service's saved VM, and how to restore it.
struct SavedVm {
    name: String,
    /// For a Lambda function, how it is run (ADR 0044).
    function: Option<pbt_lambda::FunctionLaunch>,
    /// Whether the function has a URL, whose gateway runs on the host.
    url: bool,
    config: pbt_vm::VmConfig,
    state: PathBuf,
    /// The port a request reaches: the service's entry point.
    entry: u16,
    /// Every port it listens on.
    ports: Vec<u16>,
    _files: Saved,
}

/// Every service in a VM of its own (ADR 0007, 0041): each is started and saved once, in parallel, and
/// every test case restores them all, with the host passing connections between them.
fn vms<'a>(
    spec: &'a Spec,
    services: Vec<ServiceConfig>,
    dir: &Path,
    options: &RunOptions,
) -> Result<(Factory<'a>, Setup), SetupError> {
    if !cfg!(any(target_os = "macos", target_os = "linux")) {
        return Err(SetupError::Setup(
            "there is no VM driver for this platform; use --no-isolation".into(),
        ));
    }
    let setup = |e: String| SetupError::Setup(e);
    let (vmm, guest) = vm_files().map_err(setup)?;
    stay_awake();
    let cache = cache_dir(options);
    let vms = cache.join("vm");
    std::fs::create_dir_all(&vms).map_err(|e| setup(format!("{}: {e}", vms.display())))?;
    let several = services.len() > 1;
    let whose = |service: &ServiceConfig, e: String| {
        if several {
            format!("`{}`: {e}", service.name)
        } else {
            e
        }
    };

    // In a VM, a service reaches every service, itself included, at its name (ADR 0041), and a dependency
    // where the specification says, which the VM's network forwards to its imitation on the host (ADR
    // 0038).
    let mut addresses: BTreeMap<String, String> = services
        .iter()
        .flat_map(|service| {
            service.ports.iter().map(|(port, n)| {
                (
                    format!("{}.{port}", service.name),
                    format!("{}:{n}", host_name(&service.name)),
                )
            })
        })
        .collect();
    // A function URL is reached at the function's name too, on port 80, and the host passes the
    // connection to its gateway (ADR 0044).
    for service in &services {
        if let Some(url) = service.lambda.as_ref().and_then(|l| l.url.as_ref()) {
            addresses.insert(
                format!("{}.{url}", service.name),
                format!("{}:{URL_PORT}", host_name(&service.name)),
            );
        }
    }
    let mut dependencies: BTreeMap<String, String> = spec
        .dependencies()
        .iter()
        .map(|d| (d.name.clone(), format!("{}:{}", d.host, d.port)))
        .collect();
    // An entry point of an imitation, such as a gateway's API, is reached at its name under the host after
    // `at`, which the VM's network passes to its listener on the host (ADR 0048).
    for d in spec.dependencies() {
        for r in pbt_dsl::entry_points(d) {
            addresses.insert(
                format!("{}.{r}", d.name),
                format!("{}.{}:{}", entry_label(&r), d.host, d.port),
            );
        }
    }
    // A dependency run from its image is reached where the specification says, which the VM's network
    // passes to its VM (ADR 0045).
    for run in spec.runs() {
        dependencies.insert(
            run.config.name.clone(),
            format!("{}:{}", run.host, run.port),
        );
    }
    let trust = spec
        .trusted_certificate()
        .map_err(|e| setup(format!("the run's certificate authority: {e}")))?;
    let place = VmPlace {
        vmm: &vmm,
        guest: &guest,
        vms: &vms,
        cache: &cache,
        dir,
        trust,
    };

    // The dependencies run from their images start first, then their setups run, and then the services
    // start, and reach them while they do (ADR 0045).
    let started = runs::start(spec, &place, &dependencies).map_err(setup)?;
    let outputs = runs::set_up(spec, &place, &started, &dependencies).map_err(setup)?;
    spec.set_outputs(&outputs);
    let outputs = runs::output_texts(&outputs);
    let run_endpoints = started.endpoints();

    let mut prepared = Vec::new();
    let mut images = Vec::new();
    for service in &services {
        let VmImage {
            pinned,
            image,
            config,
            state,
            files,
        } = vm_image(&place, &service.name, service).map_err(|e| setup(whose(service, e)))?;

        let names = Names {
            ports: service.port_numbers(),
            addresses: addresses.clone(),
            dependencies: dependencies.clone(),
            outputs: outputs.clone(),
        };
        let mut argv = service.command(&names).unwrap_or_else(|| image.cmd.clone());
        argv.extend(options.extra_args.iter().cloned());
        if argv.is_empty() {
            return Err(SetupError::Spec(format!(
                "the image {pinned} has no start command, so `{}` needs a `command`",
                service.name
            )));
        }
        let mut env = merged_env(&image.env, service.env(&names));
        trust_node(&mut env, &place, &service.env(&names));
        let cwd = service.workdir.clone().unwrap_or(image.working_dir.clone());
        // A function is started with Lambda's variables, and served the Runtime API by the guest agent
        // (ADR 0044).
        let function = service.lambda.as_ref().map(|lambda| {
            let launch = pbt_lambda::FunctionLaunch {
                name: service.name.clone(),
                argv: argv.clone(),
                cwd: PathBuf::from(&cwd),
                env: service.env(&names),
                timeout: lambda.timeout,
                handler: lambda.handler.clone(),
                region: lambda.region.clone(),
                memory_mib: service.memory_limit.map_or(128, |b| b.div_ceil(1 << 20)),
                ready_timeout: service.ready_timeout,
            };
            for (name, value) in launch.variables(pbt_agent_proto::RUNTIME_API) {
                env.retain(|e| e.split_once('=').map_or(e.as_str(), |(n, _)| n) != name);
                env.push(format!("{name}={value}"));
            }
            launch
        });

        let ports: Vec<u16> = service.ports.iter().map(|(_, n)| *n).collect();
        let start = pbt_vm::Start {
            argv,
            cwd: Some(cwd),
            env,
            ports: ports.clone(),
            ready_timeout: service.ready_timeout,
            memory_limit: service.memory_limit,
            function: function.as_ref().map(|f| f.arn()),
            trust: place.trust.clone(),
        };
        images.push(pinned);
        prepared.push((
            start,
            SavedVm {
                name: service.name.clone(),
                entry: ports.first().copied().unwrap_or(0),
                url: service.lambda.as_ref().is_some_and(|l| l.url.is_some()),
                function,
                ports,
                _files: files,
                config,
                state,
            },
        ));
    }

    // Started together, each ready once its own ports accept connections (ADR 0041), and then saved
    // together: the services first, which closes their connections to the dependencies, then the
    // dependencies (ADR 0045).
    for service in &services {
        eprintln!("{}: starting the service and saving the VM", service.name);
    }
    // The imitated dependencies do not run yet. A connection the service opens to one while it starts is
    // accepted and held without an answer, and answered by the test case's imitation once the VM is
    // restored, rather than refused, which would leave the service backing off in every test case
    // (ADR 0067).
    let mut saving_endpoints = run_endpoints.clone();
    for d in spec.dependencies().iter().filter(|d| d.live.is_none()) {
        let held = |host: String| pbt_vm::Endpoint {
            host,
            port: d.port,
            server: None,
            forward: None,
            service: false,
        };
        saving_endpoints.push(held(d.host.clone()));
        for r in pbt_dsl::entry_points(d) {
            saving_endpoints.push(held(format!("{}.{}", entry_label(&r), d.host)));
        }
    }
    let live: Vec<std::io::Result<pbt_vm::Vm>> = std::thread::scope(|scope| {
        let handles: Vec<_> = prepared
            .iter()
            .map(|(start, saved)| {
                let endpoints = saving_endpoints.clone();
                scope.spawn(move || pbt_vm::Vm::start(&saved.config, start, endpoints))
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().expect("the start thread"))
            .collect()
    });
    let mut running = Vec::new();
    for (service, vm) in services.iter().zip(live) {
        running.push(
            vm.map_err(|e| setup(whose(service, format!("the service did not start: {e}"))))?,
        );
    }
    let saving: Vec<std::io::Result<()>> = std::thread::scope(|scope| {
        let handles: Vec<_> = prepared
            .iter()
            .zip(running)
            .map(|((_, saved), vm)| scope.spawn(move || vm.save_to(&saved.config, &saved.state)))
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().expect("the save thread"))
            .collect()
    });
    for (service, result) in services.iter().zip(saving) {
        result.map_err(|e| setup(whose(service, format!("could not save the VM: {e}"))))?;
    }
    let saved_runs = started.save().map_err(setup)?;
    let run_images: Vec<String> = saved_runs.iter().map(|r| r.image.pinned.clone()).collect();
    let saved: Vec<SavedVm> = prepared.into_iter().map(|(_, saved)| saved).collect();

    let destinations: Vec<pbt_vm::Endpoint> = spec
        .destinations()
        .iter()
        .map(|d| pbt_vm::Endpoint {
            host: d.host.clone(),
            port: d.port,
            server: d
                .http
                .then(|| pbt_dsl::server("http").expect("http is built in")),
            forward: None,
            service: false,
        })
        .collect();
    let services_of = services.clone();
    // Every test case restores the same saved states, so the next one's VMs can be restored while this one
    // runs, and left paused until it starts: a restore takes 110 ms or more, mostly in the framework.
    let to_restore: std::sync::Arc<Vec<ToRestore>> = std::sync::Arc::new(
        saved
            .iter()
            .map(|vm| {
                (
                    vm.config.clone(),
                    vm.state.clone(),
                    vm.entry,
                    vm._files.clone(),
                )
            })
            .chain(saved_runs.iter().map(|r| {
                (
                    r.image.config.clone(),
                    r.image.state.clone(),
                    r.run.port,
                    r.image.files.clone(),
                )
            }))
            .collect(),
    );
    // How many test cases ahead are restored (ADR 0076): `PBT_RESTORE_AHEAD`, 0 to restore each when it
    // starts.
    let ahead: usize = std::env::var("PBT_RESTORE_AHEAD")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(RESTORE_AHEAD);
    type Spare = (
        std::thread::JoinHandle<Vec<std::io::Result<pbt_vm::Vm>>>,
        std::sync::Arc<std::sync::atomic::AtomicBool>,
    );
    let mut spare: std::collections::VecDeque<Spare> = std::collections::VecDeque::new();
    // Set once the test is over, so that a restore ahead that has not started does not.
    let over = Over(std::sync::Arc::new(std::sync::atomic::AtomicBool::new(
        false,
    )));
    let factory = move || {
        let fail = |name: &str, e: std::io::Error| -> ! {
            let e = format!("restore: {e}");
            std::panic::panic_any(SetupFailure(if saved.len() > 1 {
                format!("`{name}`: {e}")
            } else {
                e
            }))
        };
        // Each test case's imitated dependencies listen on ports of their own, which the VM's network
        // forwards to. The service, saved while it started, finds them when it next connects.
        let infra = spec.start_infra().unwrap_or_else(|e| {
            std::panic::panic_any(SetupFailure(format!(
                "the imitated dependencies could not be started: {e}"
            )))
        });
        let mut endpoints = destinations.clone();
        if let Some(infra) = &infra {
            // A dependency that runs live is reached through the framework, below (ADR 0063).
            for (i, d) in spec.dependencies().iter().enumerate() {
                if d.live.is_some() {
                    continue;
                }
                endpoints.push(pbt_vm::Endpoint {
                    host: d.host.clone(),
                    port: d.port,
                    server: None,
                    forward: Some(infra.addr(i)),
                    service: false,
                });
                for r in pbt_dsl::entry_points(d) {
                    endpoints.push(pbt_vm::Endpoint {
                        host: format!("{}.{}", entry_label(&r), d.host),
                        port: d.port,
                        server: None,
                        forward: Some(infra.entry_addr(i, &r, pbt_imitation::Client::Service)),
                        service: false,
                    });
                }
            }
        }
        // A relay into each port of each service, listening before any VM is restored, so that every
        // service is given every other's address (ADR 0041).
        let relays: Vec<Vec<pbt_vm::Relay>> = saved
            .iter()
            .map(|vm| {
                vm.ports
                    .iter()
                    .map(|_| pbt_vm::Relay::bind().unwrap_or_else(|e| fail(&vm.name, e)))
                    .collect()
            })
            .collect();
        for (vm, relays) in saved.iter().zip(&relays) {
            for (port, relay) in vm.ports.iter().zip(relays) {
                endpoints.push(pbt_vm::Endpoint {
                    host: host_name(&vm.name),
                    port: *port,
                    server: None,
                    forward: Some(relay.addr()),
                    service: true,
                });
            }
        }
        // A relay into each dependency run from its image, as into a service's port (ADR 0045).
        let run_relays: Vec<pbt_vm::Relay> = saved_runs
            .iter()
            .map(|r| pbt_vm::Relay::bind().unwrap_or_else(|e| fail(&r.run.config.name, e)))
            .collect();
        for (r, relay) in saved_runs.iter().zip(&run_relays) {
            endpoints.push(runs::run_endpoint(&r.run, relay));
        }
        // Each function URL's gateway listens on the host from the start, so that the other services are
        // given its address (ADR 0044).
        let mut gateways: BTreeMap<String, std::net::TcpListener> = BTreeMap::new();
        for vm in &saved {
            if vm.url {
                let listener = std::net::TcpListener::bind("127.0.0.1:0")
                    .unwrap_or_else(|e| fail(&vm.name, e));
                endpoints.push(pbt_vm::Endpoint {
                    host: host_name(&vm.name),
                    port: URL_PORT,
                    server: None,
                    forward: Some(listener.local_addr().expect("a bound listener")),
                    service: true,
                });
                gateways.insert(vm.name.clone(), listener);
            }
        }
        // A dependency that runs live is reached where its imitation would be, through the framework,
        // which carries what is sent to it into the live service's port (ADR 0063).
        let observer = observer(spec, |port| {
            let (service, name) = port.split_once('.')?;
            let config = services_of.iter().find(|s| s.name == service)?;
            if config.lambda.as_ref().and_then(|l| l.url.as_deref()) == Some(name) {
                return gateways.get(service)?.local_addr().ok();
            }
            let k = saved.iter().position(|v| v.name == service)?;
            let j = config.ports.iter().position(|(p, _)| p == name)?;
            Some(relays[k][j].addr())
        });
        if let Some(o) = &observer {
            for (i, entry, _) in spec.live_ports() {
                let d = &spec.dependencies()[i];
                let forward = o.addr(i, &entry);
                if d.live.as_ref().is_some_and(|ports| ports.len() == 1) {
                    endpoints.push(pbt_vm::Endpoint {
                        host: d.host.clone(),
                        port: d.port,
                        server: None,
                        forward,
                        service: false,
                    });
                }
                endpoints.push(pbt_vm::Endpoint {
                    host: format!("{}.{}", entry_label(&entry), d.host),
                    port: d.port,
                    server: None,
                    forward,
                    service: false,
                });
            }
        }
        type Restored = Vec<std::io::Result<pbt_vm::Vm>>;
        let paused: Restored = match spare.pop_front() {
            Some((restoring, needed)) => {
                // A restore still waiting for others to finish goes ahead now.
                needed.store(true, std::sync::atomic::Ordering::SeqCst);
                restoring.join().expect("the restore thread")
            }
            None => restore_paused(&to_restore, None),
        };
        let mut resumed: Restored = std::thread::scope(|scope| {
            let handles: Vec<_> = paused
                .into_iter()
                .zip(to_restore.iter())
                .map(|(vm, (_, state, _, _))| {
                    let endpoints = endpoints.clone();
                    scope.spawn(move || {
                        let mut vm = vm?;
                        vm.resume_with(state, endpoints)?;
                        Ok(vm)
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().expect("the resume thread"))
                .collect()
        });
        while spare.len() < ahead {
            let to_restore = std::sync::Arc::clone(&to_restore);
            let needed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let waits = std::sync::Arc::clone(&needed);
            let over = std::sync::Arc::clone(&over.0);
            spare.push_back((
                std::thread::spawn(move || restore_paused(&to_restore, Some((&waits, &over)))),
                needed,
            ));
        }
        let restored_runs: Restored = resumed.split_off(saved.len());
        let restored: Restored = resumed;
        let mut suts: BTreeMap<String, Box<dyn pbt_runner::Sut>> = BTreeMap::new();
        for ((r, restored), relay) in saved_runs.iter().zip(restored_runs).zip(run_relays) {
            let vm = restored.unwrap_or_else(|e| fail(&r.run.config.name, e));
            relay.attach(&vm, r.run.port);
            suts.insert(
                r.run.config.name.clone(),
                Box::new(RunVm { vm, _relay: relay }),
            );
        }
        let mut functions = Vec::new();
        for ((saved, restored), relays) in saved.iter().zip(restored).zip(relays) {
            let mut vm = restored.unwrap_or_else(|e| fail(&saved.name, e));
            for (port, relay) in saved.ports.iter().zip(&relays) {
                relay.attach(&vm, *port);
            }
            // What the service did while it started is not an effect of the first request (ADR 0021).
            pbt_runner::Sut::effects(&mut vm).unwrap_or_else(|e| fail(&saved.name, e));
            // A function is restored initialised, its program waiting for an invocation; a new environment
            // is the agent starting it again (ADR 0044).
            let function = saved.function.as_ref().map(|launch| {
                let first = pbt_vm::FunctionEnvironment::restored(&vm);
                let vsock = first.vsock().to_path_buf();
                let start: pbt_lambda::Start = Box::new(move |launch| {
                    let environment =
                        pbt_vm::FunctionEnvironment::start(&vsock, launch.ready_timeout)?;
                    Ok(Box::new(environment) as Box<dyn pbt_lambda::Environment>)
                });
                std::sync::Arc::new(pbt_lambda::Function::with_environment(
                    launch.clone(),
                    Box::new(first),
                    start,
                ))
            });
            let url = function.as_ref().and_then(|f| {
                let listener = gateways.remove(&saved.name)?;
                Some(pbt_lambda::url::FunctionUrl::serve(
                    std::sync::Arc::clone(f),
                    listener,
                    f.timeout(),
                ))
            });
            if let Some(f) = &function {
                functions.push((saved.name.clone(), std::sync::Arc::clone(f)));
            }
            suts.insert(
                saved.name.clone(),
                Box::new(ServiceVm {
                    seen_environments: 1,
                    vm,
                    url,
                    function,
                    _relays: relays,
                }),
            );
        }
        // The pollers run on the host, and read the imitations where they listen.
        let dependencies = infra
            .as_ref()
            .map(|i| spec.dependency_addresses(i))
            .unwrap_or_default();
        let mut ports = spec.ports_of(suts, infra);
        if let Some(o) = observer {
            ports.observe(o);
        }
        for (name, function) in functions {
            let service = services_of
                .iter()
                .find(|s| s.name == name)
                .expect("a service for every function");
            let pollers = event_sources(spec, service, &function, &dependencies);
            spec.add_function(&mut ports, &name, function, pollers);
        }
        ports
    };
    Ok((
        Box::new(factory),
        Setup {
            description: {
                let services = if several {
                    format!("one VM for each service: {}", images.join(", "))
                } else {
                    format!("image {}", images[0])
                };
                if run_images.is_empty() {
                    services
                } else {
                    format!(
                        "{services}; dependencies run from {}",
                        run_images.join(", ")
                    )
                }
            },
        },
    ))
}

/// Keeps the Mac awake, with its display on, for as long as this process runs. Once the display turns off,
/// and the screen locks, Virtualization.framework refuses to restore a VM ("permission denied"), so a run
/// left alone would fail minutes later. `caffeinate` holds the power assertions until this process exits.
/// Started once for each process. Only macOS needs it.
fn stay_awake() {
    if !cfg!(target_os = "macos") {
        return;
    }
    static AWAKE: std::sync::Once = std::sync::Once::new();
    AWAKE.call_once(|| {
        let pid = std::process::id().to_string();
        let mut caffeinate = std::process::Command::new("/usr/bin/caffeinate");
        caffeinate
            .args(["-d", "-i", "-w", &pid])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        if let Err(e) = pbt_runner::spawn(&mut caffeinate) {
            eprintln!(
                "caffeinate: {e}; the display may turn off during the run, which stops VMs from restoring"
            );
        }
    });
}

/// The listeners that carry what the live services send each other, one in front of each port of each
/// dependency that runs live (ADR 0063), where `target` finds the live service's port, `<service>.<port>`.
/// `None` when no dependency runs live.
fn observer(
    spec: &Spec,
    target: impl Fn(&str) -> Option<std::net::SocketAddr>,
) -> Option<pbt_dsl::Observer> {
    let live = spec.live_ports();
    if live.is_empty() {
        return None;
    }
    let targets: Vec<(usize, String, std::net::SocketAddr)> = live
        .into_iter()
        .map(|(i, entry, port)| {
            let addr = target(&port).unwrap_or_else(|| {
                std::panic::panic_any(SetupFailure(format!(
                    "`{port}`, which plays `{}`, is not listening",
                    spec.dependencies()[i].name
                )))
            });
            (i, entry, addr)
        })
        .collect();
    Some(pbt_dsl::Observer::start(&targets).unwrap_or_else(|e| {
        std::panic::panic_any(SetupFailure(format!(
            "the framework could not listen for the live services: {e}"
        )))
    }))
}

/// Each dependency that runs live, and each of its ports, at the observer's listener for it (ADR 0063).
fn live_addresses(
    spec: &Spec,
    observer: &pbt_dsl::Observer,
    dependencies: &mut BTreeMap<String, String>,
    addresses: &mut BTreeMap<String, String>,
) {
    for (i, entry, _) in spec.live_ports() {
        let d = &spec.dependencies()[i];
        let Some(addr) = observer.addr(i, &entry) else {
            continue;
        };
        if d.live.as_ref().is_some_and(|ports| ports.len() == 1) {
            dependencies.insert(d.name.clone(), addr.to_string());
        }
        addresses.insert(format!("{}.{entry}", d.name), addr.to_string());
    }
}

/// The name a service is reached at in a VM: its own, with each `_` written `-` (ADR 0041).
fn host_name(service: &str) -> String {
    service.replace('_', "-")
}

/// The port a function URL is reached at in a VM, at the function's name (ADR 0044).
const URL_PORT: u16 = 80;

/// A service's VM, with the relays that pass other services' connections into it, and, for a Lambda
/// function, the function and its URL's gateway (ADR 0044).
struct ServiceVm {
    vm: pbt_vm::Vm,
    url: Option<pbt_lambda::url::FunctionUrl>,
    function: Option<std::sync::Arc<pbt_lambda::Function>>,
    /// The function's environments started when its effects were last taken.
    seen_environments: u64,
    _relays: Vec<pbt_vm::Relay>,
}

impl ServiceVm {
    /// `effects` without what a new environment did to `/tmp`, which it empties (ADR 0044): when one has
    /// started since `seen_environments`, files deleted from `/tmp` are not effects.
    fn without_emptied_tmp(
        &self,
        effects: Option<Vec<pbt_runner::Effect>>,
    ) -> Option<Vec<pbt_runner::Effect>> {
        let Some(function) = &self.function else {
            return effects;
        };
        if function.environments_started() == self.seen_environments {
            return effects;
        }
        effects.map(|effects| {
            effects
                .into_iter()
                .filter(|e| {
                    !matches!(e, pbt_runner::Effect::File { path, change: pbt_runner::FileChange::Deleted, .. } if path.starts_with("/tmp/"))
                })
                .collect()
        })
    }
}

impl pbt_runner::Sut for ServiceVm {
    fn connect(&self) -> std::io::Result<Box<dyn pbt_runner::Stream>> {
        match &self.url {
            Some(url) => url.connect(),
            None => self.vm.connect(),
        }
    }

    fn set_clock(&mut self, unix_ms: i64) -> std::io::Result<()> {
        self.vm.set_clock(unix_ms)
    }

    fn effects(&mut self) -> std::io::Result<Option<Vec<pbt_runner::Effect>>> {
        let effects = self.vm.effects()?;
        let effects = self.without_emptied_tmp(effects);
        if let Some(function) = &self.function {
            self.seen_environments = function.environments_started();
        }
        Ok(effects)
    }

    fn peek_effects(&mut self) -> std::io::Result<Option<Vec<pbt_runner::Effect>>> {
        let effects = self.vm.peek_effects()?;
        Ok(self.without_emptied_tmp(effects))
    }

    fn busy(&mut self) -> bool {
        self.vm.busy()
    }

    fn out_of_memory(&mut self) -> std::io::Result<bool> {
        self.vm.out_of_memory()
    }

    fn thrashed(&mut self) -> bool {
        self.vm.thrashed()
    }

    fn cpu_usage(&mut self) -> std::io::Result<Option<pbt_runner::CpuUsage>> {
        self.vm.cpu_usage()
    }

    fn output(&mut self) -> std::io::Result<pbt_runner::Output> {
        self.vm.output()
    }
}

/// Where VMs are made: the VM driver, the guest, the directory for saved VMs, the cache of images, and the
/// specification's directory, which layers are relative to.
pub(crate) struct VmPlace<'b> {
    pub vmm: &'b Path,
    pub guest: &'b Path,
    pub vms: &'b Path,
    pub cache: &'b Path,
    pub dir: &'b Path,
    /// The certificate of the run's authority, in PEM, for every VM's trust store, when an imitation is
    /// served over TLS (ADR 0049).
    pub trust: Option<String>,
}

/// Node reads a bundle of its own rather than the system's, and adds the certificates `NODE_EXTRA_CA_CERTS`
/// names: the authority's, wherever the agent wrote it, unless the specification sets the variable itself
/// (ADR 0049).
pub(crate) fn trust_node(env: &mut Vec<String>, place: &VmPlace, set: &[(String, String)]) {
    const NODE: &str = "NODE_EXTRA_CA_CERTS";
    if place.trust.is_none() || set.iter().any(|(n, _)| n == NODE) {
        return;
    }
    env.retain(|e| e.split_once('=').map_or(e.as_str(), |(n, _)| n) != NODE);
    env.push(format!("{NODE}={}", pbt_agent_proto::TRUSTED_CERTIFICATE));
}

/// An image prepared for a VM: what the image says about how to start, the VM's configuration with a fresh
/// writable disk, where it is saved, and the files that are removed when the run is over.
pub(crate) struct VmImage {
    pub pinned: String,
    pub image: pbt_image::Image,
    pub config: pbt_vm::VmConfig,
    pub state: PathBuf,
    pub files: Saved,
}

/// Resolves and prepares what `what` runs, a service's, a dependency's or a setup's image with its layers,
/// for a VM of its own; `name` names it in progress messages.
pub(crate) fn vm_image(
    place: &VmPlace,
    name: &str,
    what: &ServiceConfig,
) -> Result<VmImage, String> {
    eprintln!("{name}: resolving {}", what.image);
    let pinned =
        pbt_image::resolve(&what.image).map_err(|e| format!("image {}: {e}", what.image))?;
    let layers: Vec<pbt_image::Layer> = what
        .layers
        .iter()
        .map(|(d, at)| pbt_image::Layer {
            dir: place.dir.join(d),
            prefix: at.trim_start_matches('/').to_string(),
        })
        .collect();
    eprintln!("{name}: preparing {pinned}");
    let image = pbt_image::prepare(
        &pinned,
        IMAGE_PLATFORM,
        &layers,
        &place.cache.join("images"),
    )
    .map_err(|e| format!("image {pinned}: {e}"))?;
    let id = format!(
        "{}-{}",
        std::process::id(),
        NEXT_SNAPSHOT.fetch_add(1, Ordering::SeqCst)
    );
    let config = pbt_vm::VmConfig {
        vmm: place.vmm.to_path_buf(),
        kernel: place.guest.join("Image"),
        initrd: place.guest.join("initrd.cpio.gz"),
        cpus: 1,
        memory_mib: vm_memory_mib(what.memory_limit),
        machine_id: place.vms.join(format!("{id}.machine-id")),
        disks: image.layers.clone(),
        writable: Some(place.vms.join(format!("{id}.disk"))),
    };
    // A fresh disk for the files it writes, from the empty one built with the guest (ADR 0030).
    let disk = config.writable.clone().expect("a writable disk");
    // Copied so that it stays sparse: every restore clones it, and a plain copy writes out all 1 GiB.
    // The copy keeps the original's mode, which is read-only in an installed guest, such as nix's.
    pbt_vm::clone_file(&place.guest.join("upper.ext4"), &disk)
        .and_then(|()| {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&disk, std::fs::Permissions::from_mode(0o644))
        })
        .map_err(|e| format!("{}: {e}", disk.display()))?;
    let state = place.vms.join(format!("{id}.state"));
    // Firecracker saves the guest's memory beside the state (ADR 0073).
    let memory = place.vms.join(format!("{id}.state.mem"));
    Ok(VmImage {
        pinned,
        image,
        files: Saved {
            _files: std::sync::Arc::new(SavedFiles(vec![
                state.clone(),
                memory,
                config.machine_id.clone(),
                disk,
            ])),
        },
        config,
        state,
    })
}

/// The image's environment with the specification's variables set over it.
pub(crate) fn merged_env(image: &[String], set: Vec<(String, String)>) -> Vec<String> {
    let mut env: Vec<String> = image.to_vec();
    for (name, value) in set {
        env.retain(|e| e.split_once('=').map_or(e.as_str(), |(n, _)| n) != name);
        env.push(format!("{name}={value}"));
    }
    env
}

/// A dependency run from its image, restored for a test case (ADR 0045). A request reaches it at its port;
/// it has the test case's clock; what it does is not an effect, and its traffic is the services'.
struct RunVm {
    vm: pbt_vm::Vm,
    _relay: pbt_vm::Relay,
}

impl pbt_runner::Sut for RunVm {
    fn connect(&self) -> std::io::Result<Box<dyn pbt_runner::Stream>> {
        self.vm.connect()
    }

    fn set_clock(&mut self, unix_ms: i64) -> std::io::Result<()> {
        self.vm.set_clock(unix_ms)
    }

    fn out_of_memory(&mut self) -> std::io::Result<bool> {
        self.vm.out_of_memory()
    }

    fn thrashed(&mut self) -> bool {
        self.vm.thrashed()
    }

    fn cpu_usage(&mut self) -> std::io::Result<Option<pbt_runner::CpuUsage>> {
        self.vm.cpu_usage()
    }

    fn output(&mut self) -> std::io::Result<pbt_runner::Output> {
        self.vm.output()
    }
}

/// The memory a VM is given: 256 MiB, or the service's limit and 128 MiB for the guest besides, so that the
/// limit, not the VM, is what the service runs out of (ADR 0030).
fn vm_memory_mib(memory_limit: Option<u64>) -> u64 {
    let limit_mib = memory_limit.map_or(0, |b| b.div_ceil(1 << 20));
    256.max(limit_mib + 128)
}

/// The platform of the images VMs run: the host's architecture, which the guest is built for.
const IMAGE_PLATFORM: &str = if cfg!(target_arch = "x86_64") {
    "linux/amd64"
} else {
    "linux/arm64"
};

/// How many test cases ahead of the one running have their VMs restored, unless `PBT_RESTORE_AHEAD` says
/// otherwise (ADR 0076).
const RESTORE_AHEAD: usize = 3;

/// What a test case's VMs are restored from: each one's configuration, saved state, entry port, and the
/// saved files, held while it is restored.
type ToRestore = (pbt_vm::VmConfig, PathBuf, u16, Saved);

/// The VMs being restored in this process, by every test running in it, and a signal when that falls.
static RESTORING: (std::sync::Mutex<usize>, std::sync::Condvar) =
    (std::sync::Mutex::new(0), std::sync::Condvar::new());

/// How many VMs may be restored at once in this process before a restore ahead of its test case waits:
/// restores slow each other once they outnumber the free cores. `PBT_RESTORE_LIMIT`, or a quarter of the
/// cores.
fn restore_limit() -> usize {
    std::env::var("PBT_RESTORE_LIMIT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(|| std::thread::available_parallelism().map_or(2, |n| (n.get() / 4).max(1)))
}

/// Restores a VM paused from each saved state, in parallel (`pbt_vm::Vm::restore_paused`). A restore ahead
/// of its test case, with `ahead`, first waits until fewer VMs than the limit are being restored, or until
/// its test case needs it (`ahead` is set); one for a test case that is starting does not wait.
fn restore_paused(
    to_restore: &[ToRestore],
    ahead: Option<(
        &std::sync::atomic::AtomicBool,
        &std::sync::atomic::AtomicBool,
    )>,
) -> Vec<std::io::Result<pbt_vm::Vm>> {
    use std::sync::atomic::Ordering::SeqCst;
    let n = to_restore.len();
    {
        let (restoring, fell) = &RESTORING;
        let mut now = restoring.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((needed, over)) = ahead {
            let _timer = pbt_runtime::timing::start("vm.restore ahead: waiting");
            let limit = restore_limit();
            while *now > 0 && *now + n > limit && !needed.load(SeqCst) && !over.load(SeqCst) {
                now = fell
                    .wait_timeout(now, std::time::Duration::from_millis(5))
                    .unwrap_or_else(|e| e.into_inner())
                    .0;
            }
            if over.load(SeqCst) && !needed.load(SeqCst) {
                return to_restore
                    .iter()
                    .map(|_| Err(std::io::Error::other("the test is over")))
                    .collect();
            }
        }
        *now += n;
    }
    let _done = Restoring(n);
    let _timer = pbt_runtime::timing::start("vm.restore paused");
    std::thread::scope(|scope| {
        let handles: Vec<_> = to_restore
            .iter()
            .map(|(config, state, entry, _)| {
                scope.spawn(move || pbt_vm::Vm::restore_paused(config, state, Vec::new(), *entry))
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().expect("the restore thread"))
            .collect()
    })
}

/// Marks a test over when its factory is dropped, for the restores ahead it started.
struct Over(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl Drop for Over {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Counts `n` VMs out of `RESTORING` when their restore is over, however it ends.
struct Restoring(usize);

impl Drop for Restoring {
    fn drop(&mut self) {
        let (restoring, fell) = &RESTORING;
        *restoring.lock().unwrap_or_else(|e| e.into_inner()) -= self.0;
        fell.notify_all();
    }
}

/// A saved VM's files, removed when the run that made them is over.
#[derive(Clone)]
pub(crate) struct Saved {
    _files: std::sync::Arc<SavedFiles>,
}

/// The files of a saved VM, removed when the last `Saved` that holds them is dropped: a restore ahead of
/// its test case may still be reading them when the run that made them is over (ADR 0076).
struct SavedFiles(Vec<PathBuf>);

impl Drop for SavedFiles {
    fn drop(&mut self) {
        for f in &self.0 {
            let _ = std::fs::remove_file(f);
        }
    }
}

/// The VM driver and the directory with the guest kernel and initrd: from `PBT_VMM` and `PBT_GUEST`, or
/// the development locations (ADR 0014).
fn vm_files() -> Result<(PathBuf, PathBuf), String> {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let vmm = std::env::var_os("PBT_VMM")
        .map(PathBuf::from)
        .unwrap_or_else(|| repo.join("target/debug/pbt-vmm"));
    let guest = std::env::var_os("PBT_GUEST")
        .map(PathBuf::from)
        .unwrap_or_else(|| repo.join("guest/out"));
    if !vmm.exists() {
        return Err(format!(
            "the VM driver {} does not exist; build it with `devbox run build-vmm`, or set PBT_VMM",
            vmm.display()
        ));
    }
    if ["Image", "initrd.cpio.gz", "upper.ext4"]
        .iter()
        .any(|f| !guest.join(f).exists())
    {
        return Err(format!(
            "the guest kernel, initrd and disk are not in {}; build them with `devbox run build-guest`, or set PBT_GUEST",
            guest.display()
        ));
    }
    Ok((vmm, guest))
}

fn cache_dir(options: &RunOptions) -> PathBuf {
    options
        .cache
        .clone()
        .or_else(|| std::env::var_os("PBT_CACHE").map(PathBuf::from))
        .unwrap_or_else(|| {
            let home = std::env::var_os("HOME").map_or(PathBuf::from("."), PathBuf::from);
            home.join(".cache/pbt")
        })
}

/// An entry point's name as labels of a host name: a port of a dependency imitated from a specification may
/// be `<service>.<port>`, and a name may have a `_`, which a host name may not (ADR 0061).
fn entry_label(entry: &str) -> String {
    entry.replace('_', "-")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn service(workdir: Option<&str>) -> ServiceConfig {
        ServiceConfig {
            name: "s".into(),
            image: "i".into(),
            layers: vec![(".".into(), "/sut".into())],
            workdir: workdir.map(Into::into),
            command: None,
            env: Vec::new(),
            ports: vec![("api".into(), 1)],
            ready_timeout: std::time::Duration::from_secs(1),
            memory_limit: None,
            lambda: None,
        }
    }

    #[test]
    fn a_workdir_inside_a_layer_is_the_layer_directory_on_the_host() {
        let dir = Path::new("/spec");
        assert_eq!(host_workdir(&service(None), dir).unwrap(), dir);
        assert_eq!(
            host_workdir(&service(Some("/sut")), dir).unwrap(),
            Path::new("/spec/.")
        );
        assert_eq!(
            host_workdir(&service(Some("/sut/app")), dir).unwrap(),
            Path::new("/spec/./app")
        );
        assert_eq!(
            host_workdir(&service(Some("run")), dir).unwrap(),
            Path::new("/spec/run")
        );
        assert!(host_workdir(&service(Some("/sutx")), dir).is_err());
        assert!(host_workdir(&service(Some("/opt")), dir).is_err());
    }
}
