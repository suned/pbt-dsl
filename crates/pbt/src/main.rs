//! The `pbt` command (ADR 0014).

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use clap::{Parser, Subcommand};
use pbt::{RunOptions, exit};

#[derive(Parser)]
#[command(
    name = "pbt",
    version,
    about = "Property-based testing of a service against its specification"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Parse and check specifications, without running anything.
    Check {
        #[arg(required = true)]
        specs: Vec<PathBuf>,
    },
    /// Search each specification's model, with no service running, for a sequence of actions after which
    /// an invariant does not hold (ADR 0078).
    ModelCheck {
        #[arg(required = true)]
        specs: Vec<PathBuf>,
        /// Sequences of actions to draw, at most.
        #[arg(long, default_value_t = 20_000)]
        sequences: usize,
        /// The seed of the search. Random when not given, and reported.
        #[arg(long)]
        seed: Option<u64>,
    },
    /// Rewrite specifications in canonical layout.
    Fmt {
        /// Only list the specifications that are not in canonical layout.
        #[arg(long)]
        check: bool,
        #[arg(required = true)]
        specs: Vec<PathBuf>,
    },
    /// Start the specification's service, run the tests, and report the result. Several specifications
    /// run together, each live (ADR 0063).
    Run {
        #[arg(required = true)]
        specs: Vec<PathBuf>,
        /// Test cases to run.
        #[arg(long, default_value_t = 100)]
        cases: usize,
        /// Actions per test case, at most.
        #[arg(long, default_value_t = 20)]
        max_steps: usize,
        /// The seed of the run. Random when not given, and reported.
        #[arg(long)]
        seed: Option<u64>,
        /// Run the service as a host process instead of in a VM: no effects or clock control.
        #[arg(long)]
        no_isolation: bool,
        /// With --no-isolation, choose free port numbers instead of the declared ones.
        #[arg(long)]
        free_ports: bool,
    },
}

fn main() -> ExitCode {
    match Cli::parse().command {
        Command::Check { specs } => check(&specs),
        Command::ModelCheck {
            specs,
            sequences,
            seed,
        } => model_check(&specs, sequences, seed),
        Command::Fmt { check, specs } => fmt(&specs, check),
        Command::Run {
            specs,
            cases,
            max_steps,
            seed,
            no_isolation,
            free_ports,
        } => pbt::run_together(
            &specs,
            &RunOptions {
                cases,
                max_steps,
                seed,
                no_isolation,
                free_ports,
                ..RunOptions::default()
            },
        ),
    }
}

fn check(specs: &[PathBuf]) -> ExitCode {
    let mut ok = true;
    for spec in specs {
        match pbt_dsl::Spec::load(spec) {
            Ok(_) => println!("{}: ok", spec.display()),
            Err(e) => {
                eprint!("{e}");
                ok = false;
            }
        }
    }
    code(ok)
}

fn model_check(specs: &[PathBuf], sequences: usize, seed: Option<u64>) -> ExitCode {
    let seed = seed.unwrap_or_else(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as u64)
    });
    let mut ok = true;
    for spec in specs {
        let name = spec.display();
        let loaded = match pbt_dsl::Spec::load(spec) {
            Ok(loaded) => loaded,
            Err(e) => {
                eprint!("{e}");
                ok = false;
                continue;
            }
        };
        let start = Instant::now();
        match loaded.check_model(seed, sequences) {
            None => println!(
                "{name}: no invariant broken in {sequences} sequences, {:.1?} (seed {seed})",
                start.elapsed()
            ),
            Some(broken) => {
                eprintln!("error: {name} (seed {seed}): {broken}");
                ok = false;
            }
        }
    }
    code(ok)
}

fn fmt(specs: &[PathBuf], only_check: bool) -> ExitCode {
    let mut ok = true;
    for spec in specs {
        ok &= fmt_one(spec, only_check);
    }
    code(ok)
}

fn fmt_one(spec: &Path, only_check: bool) -> bool {
    let name = spec.display().to_string();
    let src = match std::fs::read_to_string(spec) {
        Ok(src) => src,
        Err(e) => {
            eprintln!("{name}: {e}");
            return false;
        }
    };
    match pbt_dsl::format_source(&name, &src) {
        Ok(formatted) if formatted == src => true,
        Ok(_) if only_check => {
            println!("{name}");
            eprintln!("{name}: not in canonical layout; run `pbt fmt {name}`");
            false
        }
        Ok(formatted) => std::fs::write(spec, formatted)
            .map_err(|e| eprintln!("{name}: {e}"))
            .is_ok(),
        Err(e) => {
            eprint!("{e}");
            false
        }
    }
}

fn code(ok: bool) -> ExitCode {
    ExitCode::from(if ok { exit::PASSED } else { exit::SPEC })
}
