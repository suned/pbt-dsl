//! The imitations of infrastructure the framework knows (ADR 0037, 0038), by name. They are written against
//! `pbt-imitation` only; SQS, EventBridge (ADR 0047), API Gateway (ADR 0048) and Cognito (ADR 0049) are the ones the framework
//! ships.

use std::sync::LazyLock;

use pbt_imitation::{Imitation, Type};

use crate::protocol::FieldType;

static IMITATIONS: LazyLock<Vec<Box<dyn Imitation>>> = LazyLock::new(|| {
    vec![
        Box::new(pbt_sqs::Sqs::new()),
        Box::new(pbt_eventbridge::EventBridge::new()),
        Box::new(pbt_cognito::Cognito::new()),
        Box::new(pbt_api_gateway::ApiGateway::new()),
    ]
});

/// The imitation called `name`.
pub fn imitation(name: &str) -> Option<&'static dyn Imitation> {
    IMITATIONS
        .iter()
        .find(|i| i.declaration().name == name)
        .map(|i| &**i)
}

/// The names of the imitations, for messages: "`sqs`".
pub fn known() -> String {
    IMITATIONS
        .iter()
        .map(|i| format!("`{}`", i.declaration().name))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The type of a field as the checker knows a protocol's.
pub fn field_type(ty: Type) -> FieldType {
    match ty {
        Type::Integer => FieldType::Integer,
        Type::Text => FieldType::Text,
        Type::Body => FieldType::Body,
        Type::Handle => FieldType::Handle,
        Type::Bool | Type::Duration | Type::Json => FieldType::Json,
        Type::Reference { .. } | Type::Function | Type::Resource(_) => FieldType::Text,
    }
}
