//! What `pbt run` does (ADR 0013, 0014): set up the service a specification describes, run the tests, and
//! report the result. The corpus acceptance tests use the same functions.

mod report;
mod runs;
mod setup;

use std::panic::{self, AssertUnwindSafe};
use std::path::Path;
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use pbt_dsl::{Spec, SpecMistake};
use pbt_runtime::{Config, Kind, RunResult, stateful};

pub use setup::{Factory, Setup, SetupError, SetupFailure, sut_factory};

/// The exit codes of ADR 0014.
pub mod exit {
    /// The specification holds, or `check`/`fmt` found nothing.
    pub const PASSED: u8 = 0;
    /// The service violated its specification.
    pub const VIOLATION: u8 = 1;
    /// The specification or the command line is wrong.
    pub const SPEC: u8 = 2;
    /// The service could not be tested.
    pub const SETUP: u8 = 3;
}

/// The options of a run (ADR 0013).
#[derive(Debug, Clone)]
pub struct RunOptions {
    pub cases: usize,
    pub max_steps: usize,
    /// Random when not given, and reported.
    pub seed: Option<u64>,
    /// Run the service as a host process instead of in a VM.
    pub no_isolation: bool,
    /// With `no_isolation`, choose free port numbers instead of the declared ones.
    pub free_ports: bool,
    /// Arguments appended to the service's command. Not on the command line: the corpus uses it to
    /// select a variant, standing in for a user who edits the command.
    pub extra_args: Vec<String>,
    /// Where prepared images and saved VMs go. Default: `$PBT_CACHE`, or `~/.cache/pbt`.
    pub cache: Option<std::path::PathBuf>,
}

impl Default for RunOptions {
    fn default() -> Self {
        RunOptions {
            cases: 100,
            max_steps: 20,
            seed: None,
            no_isolation: false,
            free_ports: false,
            extra_args: Vec::new(),
            cache: None,
        }
    }
}

/// Runs the specification at `path`: the verdict and report on standard output, progress and diagnostics
/// on standard error, and an exit code from `exit`.
pub fn run(path: &Path, options: &RunOptions) -> ExitCode {
    run_together(&[path.to_path_buf()], options)
}

/// Runs the specifications at `paths` together, each live (ADR 0063); one path runs that specification
/// alone, as `run` does.
pub fn run_together(paths: &[std::path::PathBuf], options: &RunOptions) -> ExitCode {
    ExitCode::from(run_code(paths, options))
}

fn run_code(paths: &[std::path::PathBuf], options: &RunOptions) -> u8 {
    let spec = match Spec::load_together(paths) {
        Ok(spec) => spec,
        Err(e) => {
            eprint!("{e}");
            return exit::SPEC;
        }
    };
    // Run together, every file the specifications name is named from where it is (ADR 0063).
    let dir = paths[0].parent().unwrap_or(Path::new("."));
    let name = spec.name();
    let what = if spec.services().len() > 1 {
        "services"
    } else {
        "service"
    };
    eprintln!("{name}: setting up the {what}");
    let (factory, setup) = match sut_factory(&spec, dir, options) {
        Ok(f) => f,
        Err(SetupError::Spec(e)) => {
            eprintln!("error: {e}");
            return exit::SPEC;
        }
        Err(SetupError::Setup(e)) => {
            eprintln!("error: {name} could not be tested: {e}");
            return exit::SETUP;
        }
    };
    let seed = options.seed.unwrap_or_else(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as u64)
    });
    let config = Config {
        seed,
        max_cases: options.cases,
        ..Config::default()
    };
    eprintln!(
        "{name}: running up to {} test cases (seed {seed})",
        options.cases
    );

    // Failures to set up a test case, and mistakes in the specification found while running, stop the run
    // as panics with typed payloads. Keep their default message off the terminal; they are reported below.
    let hook = panic::take_hook();
    panic::set_hook(Box::new(|_| {}));
    let result = panic::catch_unwind(AssertUnwindSafe(|| {
        stateful::check(&spec, factory, &config, options.max_steps)
    }));
    panic::set_hook(hook);
    if let Some(timings) = pbt_runtime::timing::report() {
        eprint!("{timings}");
    }

    match result {
        Ok(report) => {
            let start = spec
                .uses_time()
                .then(|| pbt_dsl::Value::Time(pbt_dsl::START).to_string());
            let output_dir = report::write_output(&name, seed, &report);
            print!(
                "{}",
                report::render(
                    &name,
                    &report,
                    seed,
                    start.as_deref(),
                    &setup,
                    &spec.reached(),
                    output_dir.as_deref(),
                )
            );
            match &report.result {
                RunResult::Passed { .. } => exit::PASSED,
                RunResult::Failed(f) | RunResult::Nondeterministic { failure: f, .. }
                    if f.violation.kind == Kind::Specification =>
                {
                    exit::SPEC
                }
                RunResult::Failed(f) | RunResult::Nondeterministic { failure: f, .. }
                    if f.violation.kind == Kind::Imitation =>
                {
                    exit::SETUP
                }
                _ => exit::VIOLATION,
            }
        }
        Err(payload) => {
            if let Some(SetupFailure(e)) = payload.downcast_ref::<SetupFailure>() {
                eprintln!("error: {name} could not be tested: {e}");
                exit::SETUP
            } else if let Some(SpecMistake(e)) = payload.downcast_ref::<SpecMistake>() {
                eprintln!("error: mistake in the specification {e}");
                exit::SPEC
            } else {
                panic::resume_unwind(payload)
            }
        }
    }
}
