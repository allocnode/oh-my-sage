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
            format!("自动化规则列表（{} 条）", output["count"]),
        ),
        "mijia_get_devices" => ("devices", format!("设备列表（{} 台）", output["count"])),
        "mijia_get_device" => ("devices", "设备详情".into()),
        "mijia_find_device_usage" => (
            "devices",
            format!("设备引用扫描（扫描规则 {} 条）", output["scannedGraphs"]),
        ),
        "mijia_get_variables" => (
            "variables",
            format!(
                "变量列表（作用域 {}，{} 个）",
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
            .unwrap_or("未命名");
        match name {
            "mijia_get_graphs" => lines.push(format!(
                "- {label} ({}) {}",
                value(&row["id"]),
                if row["enable"] == true {
                    "[启用]"
                } else {
                    "[禁用]"
                }
            )),
            "mijia_get_variables" => lines.push(format!(
                "- {label} ({}) | {} | 值: {}",
                value(&row["id"]),
                value(&row["type"]),
                value(&row["value"])
            )),
            "mijia_find_device_usage" => {
                lines.push(format!(
                    "### {label} ({}) | {} 个节点",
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
                    lines.push(format!("- {} [未找到]", value(&row["did"])));
                    continue;
                }
                lines.push(format!(
                    "- {label} ({}) | {} | {} | {}",
                    value(&row["did"]),
                    row["roomName"]
                        .as_str()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or("未分组"),
                    row["modelName"]
                        .as_str()
                        .unwrap_or("网关未提供型号或设备类别"),
                    match row["online"].as_bool() {
                        Some(true) => "[在线]",
                        Some(false) => "[离线]",
                        None => "[未提供在线状态]",
                    },
                ));
                if let Some(reason) = row["specError"].as_str() {
                    lines.push(format!("  - 规格说明：{reason}"));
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
            lines.push(format!("[注意] {field}: {}", output[field]));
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
