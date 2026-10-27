//! `pbt check <file>…` checks specifications without running anything. `pbt fmt [--check] <file>…`
//! rewrites them in canonical layout, or with `--check` only reports the ones that are not.

use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (command, rest) = match args.split_first() {
        Some((c, rest)) => (c.as_str(), rest),
        None => return usage(),
    };
    match command {
        "check" if !rest.is_empty() => check(rest),
        "fmt" => {
            let (only_check, files) = match rest.split_first() {
                Some((flag, files)) if flag == "--check" => (true, files),
                _ => (false, rest),
            };
            if files.is_empty() {
                return usage();
            }
            fmt(files, only_check)
        }
        _ => usage(),
    }
}

fn usage() -> ExitCode {
    eprintln!("usage: pbt check <file>…\n       pbt fmt [--check] <file>…");
    ExitCode::from(2)
}

fn read(file: &str) -> Option<String> {
    std::fs::read_to_string(file)
        .map_err(|e| eprintln!("{file}: {e}"))
        .ok()
}

fn check(files: &[String]) -> ExitCode {
    let mut ok = true;
    for file in files {
        match pbt_dsl::Spec::load(Path::new(file)) {
            Ok(_) => println!("{file}: ok"),
            Err(e) => {
                eprint!("{e}");
                ok = false;
            }
        }
    }
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn fmt(files: &[String], only_check: bool) -> ExitCode {
    let mut ok = true;
    for file in files {
        let Some(src) = read(file) else {
            ok = false;
            continue;
        };
        match pbt_dsl::format_source(file, &src) {
            Ok(formatted) if formatted == src => {}
            Ok(_) if only_check => {
                eprintln!("{file}: not in canonical layout; run `pbt fmt {file}`");
                ok = false;
            }
            Ok(formatted) => {
                if let Err(e) = std::fs::write(file, formatted) {
                    eprintln!("{file}: {e}");
                    ok = false;
                }
            }
            Err(e) => {
                eprint!("{e}");
                ok = false;
            }
        }
    }
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
