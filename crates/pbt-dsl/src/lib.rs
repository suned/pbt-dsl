//! The specification language (ADR 0011), version 1 (ADR 0012): parser, checker, interpreter and
//! formatter. A checked specification is a `Spec`, which runs as a state machine for `pbt-runtime`.

mod asynchronous;
mod check;
pub mod diag;
pub mod format;
mod imitation;
mod infra;
mod interpret;
mod lexer;
mod names;
mod observe;
pub mod parser;
mod pattern;
mod protocol;
mod random;
mod sessions;
pub mod syntax;
mod together;
mod value;

pub use check::{
    EventSourceConfig, LambdaConfig, Names, RunDef, ServiceConfig, SetupDef, Template, TemplatePart,
};
pub use infra::{Infra, entry_points};
pub use interpret::{
    Call, Delivery, InfraStep, Model, ModelBreak, NEW_ENVIRONMENT, Ports, Response, START, Spec,
    SpecMistake,
};
pub use observe::{Exchange, Observer};
pub use protocol::server;
pub use value::Value;

/// Parses `src` and returns it in canonical layout, or the rendered parse error. Formatting does not need
/// a specification to pass the checker.
pub fn format_source(name: &str, src: &str) -> Result<String, String> {
    let file = parser::parse(src).map_err(|d| diag::render(name, src, &[d]))?;
    Ok(format::file(&file, src))
}
