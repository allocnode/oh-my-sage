//! Pure transforms on Mijia records. Callers supply all external facts.

pub mod conflict;
pub mod diff;
mod ids;
pub mod language;
pub mod layout;
pub mod model;
pub mod nodes;
pub mod notes;
pub mod revision;
pub mod simulation;
pub mod text;
pub mod validation;
pub use ids::{
    ContentRevision, Did, GraphId, InvalidId, LayoutRevision, NodeId, Scope, VariableId,
};

use serde_json::Value;

/// JSON equality with JavaScript number semantics. `arbitrary_precision`
/// keeps the literal text, so `2` and `2.0` would otherwise differ.
pub fn same_value(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => match (x.as_f64(), y.as_f64()) {
            (Some(x), Some(y)) => x == y,
            _ => x == y,
        },
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(a, b)| same_value(a, b))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(key, a)| y.get(key).is_some_and(|b| same_value(a, b)))
        }
        _ => a == b,
    }
}
