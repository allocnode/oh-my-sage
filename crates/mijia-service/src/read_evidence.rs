//! Keep the same definition of a verified read on a pinned connection and
//! through an older MCP. Only stable result codes may reach a scan archive.
use mijia_rules::validation::{supported_format, valid_property_value};
use serde_json::Value;

#[derive(Clone, Copy)]
pub enum Source {
    /// The adapter holds the pinned MIPS connection, even when a row omits its transport.
    Direct,
    /// Older MCPs must explicitly report the transport and the observation source.
    Shared,
}

/// Includes the selector and telemetry error codes from the 1.1 reader.
/// Never turn a remote error message into a result key or a success marker.
pub fn error_code(error: &Value) -> &str {
    match error.as_str() {
        Some(
            code @ ("timeout"
            | "device_offline"
            | "no_local_route"
            | "unavailable"
            | "no_value"
            | "busy"
            | "not_mapped"
            | "not_readable"
            | "unverified_hub"
            | "unavailable_ha"
            | "unsupported_format"
            | "budget_exhausted"
            | "untrusted_source"
            | "invalid_value"
            | "missing_timestamp"
            | "reader_disabled"
            | "provider_unavailable"
            | "missing_reply"
            | "duplicate_reply"
            | "redacted"
            | "no_state_properties"
            | "value_type_mismatch"
            | "invalid_property_address"
            | "unknown_property"
            | "ambiguous_property"
            | "not_referenced_by_rule"
            | "outside_selection"
            | "unknown_device"
            | "roster_changed"
            | "rule_urn_mismatch"),
        ) => code,
        Some(
            "网关未提供设备规格 URN，无法校验属性"
            | "设备规格 URN 无效或不受支持"
            | "查询设备规格超时，请稍后重试"
            | "返回的规格与设备 URN 不匹配"
            | "设备规格不完整或格式错误，无法校验属性"
            | "规格库中找不到该设备 URN"
            | "暂时无法获取设备规格，请稍后重试",
        ) => "spec_unavailable",
        _ => "provider_error",
    }
}

/// The caller already checked that the response belongs to this address.
/// A fresh hub response validates its declared type, never a write or action.
pub fn outcome<'a>(source: Source, row: &'a Value, spec: &Value) -> &'a str {
    if let Some(error) = row.get("error") {
        return error_code(error);
    }
    if row.get("cached").is_some_and(|v| *v != false) {
        return "cached";
    }
    if row.get("stale").is_some_and(|v| *v != false) {
        return "stale";
    }
    let transport_ok = match row.get("transport") {
        Some(v) => *v == "native_mips",
        None => matches!(source, Source::Direct),
    };
    if !transport_ok || row["source"] != "hub" {
        return "other_source";
    }
    if row["value"].is_null() {
        return "missing";
    }
    match spec["format"].as_str() {
        Some(format) if valid_property_value(&row["value"], format) => "received",
        Some(format) if supported_format(format) => "value_type_mismatch",
        _ => "format_unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn both_paths_require_compatible_values_and_fresh_local_evidence() {
        let spec = json!({"format":"uint8"});
        let mut row = json!({"source":"hub","value":0});
        assert_eq!(outcome(Source::Direct, &row, &spec), "received");
        assert_eq!(outcome(Source::Shared, &row, &spec), "other_source");
        row["transport"] = json!("native_mips");
        for source in [Source::Direct, Source::Shared] {
            row["value"] = json!(0);
            assert_eq!(outcome(source, &row, &spec), "received");
            assert_eq!(outcome(source, &row, &json!({})), "format_unknown");
            for bad in [json!(256), json!(-1), json!(false), json!("0")] {
                row["value"] = bad;
                assert_eq!(outcome(source, &row, &spec), "value_type_mismatch");
            }
            row["value"] = Value::Null;
            assert_eq!(outcome(source, &row, &spec), "missing");
            for (field, status) in [("cached", "cached"), ("stale", "stale")] {
                row[field] = json!(true);
                assert_eq!(outcome(source, &row, &spec), status);
                row[field] = json!(false);
            }
        }
    }

    #[test]
    fn provider_errors_cannot_spoof_success_or_echo_arbitrary_text() {
        let spec = json!({"format":"bool"});
        for (error, expected) in [
            (json!("received"), "provider_error"),
            (json!("private fixture"), "provider_error"),
            (json!({"private":"fixture"}), "provider_error"),
            (json!("unavailable_ha"), "unavailable_ha"),
            (json!("redacted"), "redacted"),
            (json!("duplicate_reply"), "duplicate_reply"),
            (json!("返回的规格与设备 URN 不匹配"), "spec_unavailable"),
        ] {
            let row = json!({"transport":"native_mips","source":"hub","value":true,"error":error});
            assert_eq!(outcome(Source::Shared, &row, &spec), expected);
            assert_eq!(outcome(Source::Direct, &row, &spec), expected);
        }
    }
}
