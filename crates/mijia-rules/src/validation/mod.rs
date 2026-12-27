//! Ordered diagnostics. A completed validation can legitimately be invalid.
mod capability;
mod geek;
mod structure;
mod variables;

use serde::Serialize;
use serde_json::{Value, json};

pub use capability::{
    Definitions, Index as CapabilityIndex, accepts_literal, capabilities, capabilities_with_models,
    supported_format, valid as valid_property_value, validate_property, validate_property_write,
};
pub use geek::{CardOptions, EditorModel, editor_reason, hub_flag};
pub use structure::{edited_fields, structure, structure_for_edit};
pub use variables::{Reference, Variables, mentions_variable, references, variable_issues};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Issue {
    pub node_id: String,
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub message: String,
    #[serde(skip)]
    pub warning: bool,
}

fn id(node: &Value) -> String {
    match &node["id"] {
        Value::String(s) if s.is_empty() => "(empty)".into(),
        Value::String(s) => s.clone(),
        Value::Null => "(empty)".into(),
        v => v.to_string(),
    }
}

fn error(node: &Value, kind: &'static str, message: impl Into<String>) -> Issue {
    Issue {
        node_id: id(node),
        kind,
        message: message.into(),
        warning: false,
    }
}

fn warn(node: &Value, kind: &'static str, message: impl Into<String>) -> Issue {
    Issue {
        warning: true,
        ..error(node, kind, message)
    }
}

pub fn report(issues: &[Issue]) -> Value {
    let (warnings, errors): (Vec<_>, Vec<_>) = issues.iter().partition(|i| i.warning);
    json!({"valid":errors.is_empty(),"errorCount":errors.len(),"warningCount":warnings.len(),"errors":errors,"warnings":warnings})
}
