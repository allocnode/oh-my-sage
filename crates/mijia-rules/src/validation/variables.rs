use super::{Issue, error};
use crate::language::msg;
use crate::localized_format;
use serde_json::Value;
use std::collections::HashMap;

/// Missing scopes represent incomplete evidence. An explicit empty map is
/// the only representation of a scope known to contain no variables.
pub type Variables = HashMap<String, HashMap<String, String>>;

#[derive(Debug, Clone, Copy)]
pub struct Reference<'a> {
    pub node: &'a Value,
    pub id: &'a str,
    pub scope: &'a str,
    pub expected: Option<&'static str>,
}

fn kind(p: &Value) -> &'static str {
    if p["dtype"] == "string" || p["varType"] == "string" {
        "string"
    } else {
        "number"
    }
}

/// Search and destructive checks must also see references in extension fields.
/// Only the known card slots below have enough information to infer a type.
pub fn mentions_variable(value: &Value, scope: Option<&str>, id: Option<&str>) -> bool {
    match value {
        Value::Array(items) => items.iter().any(|v| mentions_variable(v, scope, id)),
        Value::Object(fields) => {
            (value["scope"]
                .as_str()
                .is_some_and(|s| scope.is_none_or(|wanted| s == wanted))
                && value["id"]
                    .as_str()
                    .is_some_and(|s| id.is_none_or(|wanted| s == wanted)))
                || fields.values().any(|v| mentions_variable(v, scope, id))
        }
        _ => false,
    }
}

pub fn references<'a>(nodes: &'a [Value]) -> Vec<Reference<'a>> {
    let mut refs = vec![];
    for node in nodes {
        let mut add = |p: &'a Value, expected| {
            if let (Some(id), Some(scope)) = (p["id"].as_str(), p["scope"].as_str()) {
                refs.push(Reference {
                    node,
                    id,
                    scope,
                    expected,
                });
            }
        };
        let p = &node["props"];
        match node["type"].as_str() {
            Some("varSetString") => add(p, Some("string")),
            Some(
                "varSetNumber" | "deviceInputSetVar" | "deviceGetSetVar" | "varGet" | "varChange",
            ) => add(p, Some(kind(p))),
            Some("deviceOutput") if !p["aiid"].is_number() => add(p, Some(kind(p))),
            _ => (),
        }
        for field in ["ins", "arguments"] {
            for part in p[field].as_array().into_iter().flatten() {
                add(part, Some(kind(part)));
            }
        }
        for element in p["elements"].as_array().into_iter().flatten() {
            if element["type"] == "var" {
                add(
                    element,
                    (node["type"] == "varSetNumber").then_some("number"),
                );
            }
        }
    }
    refs
}

pub fn variable_issues(nodes: &[Value], variables: &Variables) -> Vec<Issue> {
    let mut issues = vec![];
    let incomplete = |value: &Value| {
        ["id", "scope"]
            .iter()
            .any(|field| value[field].as_str().is_none_or(|s| s.trim().is_empty()))
    };
    for node in nodes {
        let p = &node["props"];
        // 只有设备事件赋值在 arguments 中指定目标，普通变量卡片不能由 eiid 跳过校验。
        let event = node["type"] == "deviceInputSetVar"
            && p["eiid"].is_number()
            && p["arguments"].is_array()
            && p.get("piid").is_none();
        let direct = matches!(
            node["type"].as_str(),
            Some(
                "varSetNumber"
                    | "varSetString"
                    | "varChange"
                    | "varGet"
                    | "deviceGetSetVar"
                    | "deviceInputSetVar"
            )
        ) && !event;
        let broken_expression =
            matches!(node["type"].as_str(), Some("varSetNumber" | "varSetString"))
                && p["elements"].as_array().is_some_and(|items| {
                    items
                        .iter()
                        .any(|item| item["type"] == "var" && incomplete(item))
                });
        if (direct && incomplete(p)) || broken_expression {
            issues.push(error(
                node,
                "incomplete_variable_reference",
                msg("缺少变量 ID 或作用域", "Missing variable ID or scope"),
            ));
        }
    }
    for r in references(nodes) {
        let message = localized_format!("变量 {}/{}", "Variable {}/{}", r.scope, r.id);
        let Some(scope) = variables.get(r.scope) else {
            issues.push(error(
                r.node,
                "variable_scope_unavailable",
                localized_format!(
                    "{message} 的作用域不可用",
                    "Scope unavailable for {message}"
                ),
            ));
            continue;
        };
        match scope.get(r.id) {
            None => issues.push(error(
                r.node,
                "unknown_variable",
                localized_format!("{message} 不存在", "{message} does not exist"),
            )),
            Some(kind) if r.expected.is_some_and(|t| t != kind) => issues.push(error(
                r.node,
                "variable_type_mismatch",
                localized_format!("{message} 类型不一致", "Type mismatch for {message}"),
            )),
            _ => (),
        }
    }
    issues
}
