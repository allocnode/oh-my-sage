use mijia_rules::language::msg;
use mijia_rules::localized_format;
use serde_json::Value;

fn value(v: &Value) -> String {
    v.as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| v.to_string())
}

pub(super) fn markdown(name: &str, output: &Value) -> Option<String> {
    let (key, title) = match name {
        "mijia_get_graphs" => (
            "graphs",
            localized_format!("自动化规则列表（{} 条）", "Rules ({})", output["count"]),
        ),
        "mijia_get_devices" => (
            "devices",
            localized_format!("设备列表（{} 台）", "Devices ({})", output["count"]),
        ),
        "mijia_get_device" => ("devices", msg("设备详情", "Device details").into()),
        "mijia_find_device_usage" => (
            "devices",
            localized_format!(
                "设备引用扫描（扫描规则 {} 条）",
                "Device references ({} rules scanned)",
                output["scannedGraphs"]
            ),
        ),
        "mijia_get_variables" => (
            "variables",
            localized_format!(
                "变量列表（作用域 {}，{} 个）",
                "Variables (scope {}, count {})",
                value(&output["scope"]),
                output["count"]
            ),
        ),
        _ => return None,
    };
    let mut lines = vec![format!("## {title}")];
    for row in output[key].as_array()? {
        let label = row["name"]
            .as_str()
            .or_else(|| row["userData"]["name"].as_str())
            .unwrap_or(msg("未命名", "Unnamed"));
        match name {
            "mijia_get_graphs" => lines.push(format!(
                "- {label} ({}) {}",
                value(&row["id"]),
                if row["enable"] == true {
                    msg("[启用]", "[Enabled]")
                } else {
                    msg("[禁用]", "[Disabled]")
                }
            )),
            "mijia_get_variables" => lines.push(localized_format!(
                "- {label} ({}) | {} | 值: {}",
                "- {label} ({}) | {} | Value: {}",
                value(&row["id"]),
                value(&row["type"]),
                value(&row["value"])
            )),
            "mijia_find_device_usage" => {
                lines.push(localized_format!(
                    "### {label} ({}) | {} 个节点",
                    "### {label} ({}) | Nodes: {}",
                    value(&row["did"]),
                    row["nodeCount"]
                ));
                for graph in row["graphs"].as_array()? {
                    lines.push(format!(
                        "- {} ({}) {}",
                        value(&graph["name"]),
                        value(&graph["graphId"]),
                        graph["nodes"]
                    ));
                }
            }
            _ => {
                if row["found"] == false {
                    lines.push(localized_format!(
                        "- {} [未找到]",
                        "- {} [Not found]",
                        value(&row["did"])
                    ));
                    continue;
                }
                lines.push(format!(
                    "- {label} ({}) | {} | {} | {}",
                    value(&row["did"]),
                    row["roomName"]
                        .as_str()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or(msg("未分组", "Ungrouped")),
                    row["modelName"].as_str().unwrap_or(msg(
                        "网关未提供型号或设备类别",
                        "No model or category supplied by the hub"
                    )),
                    match row["online"].as_bool() {
                        Some(true) => msg("[在线]", "[Online]"),
                        Some(false) => msg("[离线]", "[Offline]"),
                        None => msg("[未提供在线状态]", "[Status unavailable]"),
                    },
                ));
                if let Some(reason) = row["specError"].as_str() {
                    lines.push(localized_format!(
                        "  - 规格说明：{reason}",
                        "  - Specification: {reason}"
                    ));
                }
                for field in [
                    "urn",
                    "properties",
                    "actions",
                    "events",
                    "triggers",
                    "readable",
                ] {
                    if let Some(value) = row.get(field) {
                        lines.push(format!("  - {field}: {value}"));
                    }
                }
            }
        }
    }
    for field in ["unreadableGraphs", "orphans"] {
        if output[field]
            .as_array()
            .is_some_and(|items| !items.is_empty())
        {
            lines.push(localized_format!(
                "[注意] {field}: {}",
                "[Warning] {field}: {}",
                output[field]
            ));
        }
    }
    Some(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::markdown;
    use serde_json::json;

    #[test]
    fn missing_labels_or_specs_do_not_imply_offline_or_missing_devices() {
        let output = json!({"devices":[
            {"did":"a","found":true,"specError":"规格库中找不到该设备 URN"},
            {"did":"b","found":true,"modelName":"型号 example.test","online":false},
            {"did":"c","found":false}
        ]});
        let text = markdown("mijia_get_device", &output).unwrap();
        assert!(text.contains("网关未提供型号或设备类别 | [未提供在线状态]"));
        assert!(text.contains("规格说明：规格库中找不到该设备 URN"));
        assert!(text.contains("型号 example.test | [离线]"));
        assert!(text.contains("c [未找到]"));
    }
}
