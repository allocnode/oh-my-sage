use mijia_rules::language::msg;
use mijia_rules::localized_format;
use rmcp::model::{CallToolResult, ContentBlock};
use serde_json::{Value, json};

pub const DISPLAY_LIMIT: usize = 40_000;
pub const STRUCTURED_LIMIT: usize = 1_000_000;

pub fn cap(text: &str, requested: usize, hint: &str) -> String {
    let limit = requested.min(DISPLAY_LIMIT);
    if text.len() <= limit {
        return text.to_owned();
    }
    let suffix = |n| {
        localized_format!(
            "\n[已截断：原始 {} 字节，仅显示前 {n} 字节。{hint}]",
            "\n[Truncated: {} bytes total, showing the first {n} bytes. {hint}]",
            text.len()
        )
    };
    let Some(room) = limit.checked_sub(suffix(limit).len()) else {
        return String::new();
    };
    let mut cut = text.floor_char_boundary(room);
    if let Some(i) = text[..cut].rfind('\n')
        && i > 0
        && i >= cut / 2
    {
        cut = i;
    }
    format!("{}{}", &text[..cut], suffix(cut))
}

pub fn error(message: &str) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(cap(
        message,
        DISPLAY_LIMIT,
        msg("请缩小查询范围", "Narrow your query"),
    ))])
}

pub fn read(value: Value) -> CallToolResult {
    reply(value, false, None, DISPLAY_LIMIT)
}

fn receipt(value: &Value, hint: &str) -> Value {
    let mut receipt = json!({"truncated":true});
    for key in [
        "success",
        "connected",
        "id",
        "scope",
        "graphId",
        "draftId",
        "hash",
        "layoutHash",
        "nodeCount",
        "enable",
    ] {
        if let Some(field) = value.get(key)
            && (field.is_boolean()
                || field.is_number()
                || field.as_str().is_some_and(|s| s.len() <= 256))
        {
            receipt[key] = field.clone();
        }
    }
    if let Some(message) = value["message"].as_str() {
        receipt["message"] = json!(localized_format!(
            "{}。{hint}",
            "{}. {hint}",
            cap(message, 1024, hint)
        ));
    }
    receipt
}

pub(crate) fn confirmed_receipt(value: &Value) -> CallToolResult {
    let hint = msg(
        "回执不完整，请先核对状态，不要重复提交",
        "Incomplete receipt. Check status before proceeding and do not resubmit.",
    );
    let short = receipt(value, hint);
    let display = format!("{short}\n{hint}");
    reply(short, true, Some(&display), DISPLAY_LIMIT)
}

pub fn reply(mut value: Value, write: bool, display: Option<&str>, limit: usize) -> CallToolResult {
    let hint = if write {
        msg(
            "结果过大，请先查询状态，不要重复提交",
            "Response too large. Check status before proceeding and do not resubmit.",
        )
    } else {
        msg("请缩小查询范围后重试", "Narrow your query and try again")
    };
    let mut encoded = value.to_string();
    let oversized = encoded.len() > STRUCTURED_LIMIT;
    if oversized {
        if !write {
            return error(msg(
                "Error: 结构化结果超过 1000000 字节。请缩小查询范围后重试",
                "Error: structured response exceeds 1000000 bytes. Narrow your query and try again.",
            ));
        }
        value = receipt(&value, hint);
        encoded = value.to_string();
        if value.get("message").is_none() {
            encoded.push('\n');
            encoded.push_str(hint);
        }
    }
    let body = if oversized {
        &encoded
    } else {
        display.unwrap_or(&encoded)
    };
    let mut result = CallToolResult::success(vec![ContentBlock::text(cap(body, limit, hint))]);
    result.structured_content = Some(value);
    result.is_error = None;
    result
}
