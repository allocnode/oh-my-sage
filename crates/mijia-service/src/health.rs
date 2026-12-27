//! 只读健康检查。缺少读取证据与已确认的故障分开报告，返回引用位置，不复制规则正文或变量值。
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use futures_util::{StreamExt, stream};
use mijia_rules::validation::{self, Variables};
use serde_json::{Map, Value, json};

use crate::{
    Error, Result, compute,
    inventory::{Inventory, READ_TIMEOUT, ScannedGraph},
    ports::{HubReader, ReadMethod},
    query,
};

fn backup(summary: &Value) -> bool {
    let name = summary["userData"]["name"]
        .as_str()
        .unwrap_or("")
        .trim_end();
    name.ends_with("备份") || name.to_ascii_uppercase().ends_with("BAK")
}

fn role(node: &Value) -> Option<&'static str> {
    match node["type"].as_str()? {
        "deviceInput" | "deviceInputSetVar" => Some("trigger"),
        "deviceGet" | "deviceGetSetVar" => Some("read"),
        "deviceOutput" => Some("write"),
        _ => None,
    }
}

async fn devices(inventory: &Inventory, refresh: bool) -> Result<Map<String, Value>> {
    let listed = if refresh {
        inventory.refresh_devices().await?
    } else {
        inventory.devices(&[]).await?
    };
    let ids: Vec<_> = listed.keys().cloned().collect();
    let details = inventory.detail(&ids).await?;
    // 并行刷新使清单与详情不一致时，避免把两次读取拼成错误的缺失清单。
    if ids.len() != details.len()
        || ids
            .iter()
            .zip(&details)
            .any(|(id, d)| d["did"] != id.as_str() || d["found"] != true)
    {
        return Err(Error::Protocol("inventory changed during scan"));
    }
    Ok(ids.into_iter().zip(details).collect())
}

async fn variable_types(reader: &dyn HubReader, rows: &[ScannedGraph]) -> (Variables, usize) {
    let scopes: BTreeSet<String> = rows
        .iter()
        .filter_map(|row| row.nodes.as_ref())
        .flat_map(|nodes| validation::references(nodes))
        .filter(|r| !r.scope.trim().is_empty())
        .map(|r| r.scope.to_owned())
        .collect();
    let reads = stream::iter(scopes)
        .map(|scope| async move {
            let variables = query::variable_list(reader, &scope).await;
            (scope, variables)
        })
        .buffered(8);
    tokio::pin!(reads);
    let mut tables = Variables::new();
    let mut failures = 0;
    while let Some((scope, result)) = reads.next().await {
        match result {
            Ok(rows) => {
                let table = rows
                    .into_iter()
                    .map(|row| {
                        // 不保留当前值。异常记录使整个作用域不可用，不能借空表推断变量不存在。
                        Some((
                            row["id"].as_str()?.to_owned(),
                            row["type"].as_str()?.to_owned(),
                        ))
                    })
                    .collect::<Option<_>>();
                if let Some(table) = table {
                    tables.insert(scope, table);
                } else {
                    failures += 1;
                }
            }
            Err(_) => failures += 1,
        }
    }
    (tables, failures)
}

// 仅判断窗口内是否出现过卡片输入或连线记录。日志载荷可能含用户信息，不能返回。
// 成功回执和连线也能证明有活动，不能直接使用 get_log 的输入计数。
async fn activity(
    reader: &dyn HubReader,
    minutes: Option<u64>,
    now: u64,
) -> Result<Option<HashSet<String>>> {
    let Some(minutes) = minutes else {
        return Ok(None);
    };
    let raw = reader
        .read(ReadMethod::GetLog, json!({"num":0}), READ_TIMEOUT)
        .await?;
    let log = raw.as_str().ok_or(Error::Protocol("gateway log"))?;
    let since = now.saturating_sub(minutes * 60_000);
    let mut active = HashSet::new();
    let mut recognized = false;
    for line in log.lines().filter(|line| !line.trim().is_empty()) {
        let mut fields = line.splitn(6, '|');
        let (_, timestamp, kind, graph, source, data) = (
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
        );
        if !matches!(kind, Some("i" | "l")) {
            continue;
        }
        let Some(time) = timestamp.and_then(|s| s.parse::<u64>().ok()) else {
            return Err(Error::Protocol("invalid log timestamp"));
        };
        let Some(id) = graph.filter(|g| !g.is_empty()) else {
            return Err(Error::Protocol("missing log graph"));
        };
        if source.is_none_or(str::is_empty) || data.is_none() {
            return Err(Error::Protocol("incomplete log"));
        }
        recognized = true;
        if (since..=now).contains(&time) {
            active.insert(id.to_owned());
        }
    }
    if !recognized && !log.trim().is_empty() {
        return Err(Error::Protocol("unrecognized log"));
    }
    Ok(Some(active))
}

#[derive(Default)]
struct Impact {
    issues: BTreeSet<&'static str>,
    graphs: Vec<Value>,
}

#[derive(Default)]
struct Report {
    inventory: Map<String, Value>,
    // Only exact matches currently reported offline by this hub.
    exceptions: BTreeMap<String, String>,
    impacts: BTreeMap<String, Impact>,
    variables: Variables,
    active: Option<HashSet<String>>,
    warnings: Vec<String>,
    complete: bool,
    inventory_available: bool,
    unreadable: usize,
    quiet: usize,
    missing_variable_refs: usize,
    mismatched_urns: usize,
    structure_errors: usize,
}

impl Report {
    fn graph(&mut self, row: &ScannedGraph) -> Option<Value> {
        let summary = &row.summary;
        let id = summary["id"].as_str()?;
        let name = summary["userData"]["name"].as_str().unwrap_or(id);
        let enabled = summary["enable"].as_bool();
        let mut issues = vec![];
        if enabled.is_none() {
            issues.push(json!({"type":"enable_unreported","warning":true}));
        }
        if enabled == Some(true)
            && self
                .active
                .as_ref()
                .is_some_and(|active| !active.contains(id))
        {
            self.quiet += 1;
            issues.push(json!({"type":"no_recent_activity","warning":true}));
        }
        if let Some(nodes) = &row.nodes {
            for issue in validation::structure_for_edit(nodes, nodes) {
                self.structure_errors += usize::from(!issue.warning);
                issues.push(
                    json!({"type":issue.kind,"nodeId":issue.node_id,"warning":issue.warning}),
                );
            }
            for issue in validation::variable_issues(nodes, &self.variables) {
                self.missing_variable_refs += usize::from(issue.kind == "unknown_variable");
                // 变量校验的诊断只含作用域和 ID，不输出变量当前值。
                issues.push(
                    json!({"type":issue.kind,"nodeId":issue.node_id,"message":issue.message}),
                );
            }
            let mut affected = BTreeMap::<&str, Vec<Value>>::new();
            let mut by_node = HashMap::<String, Vec<&str>>::new();
            if self.inventory_available {
                for issue in validation::capabilities(nodes, &self.inventory) {
                    // 设备缺失和规格不可用在下方逐节点关联，避免丢失同一设备的多个引用。
                    if !matches!(issue.kind, "unknown_device" | "spec_unavailable") {
                        by_node.entry(issue.node_id).or_default().push(issue.kind);
                    }
                }
            }
            for node in nodes.iter() {
                let Some(node_id) = node["id"].as_str() else {
                    self.complete = false;
                    issues.push(json!({"type":"missing_node_id"}));
                    continue;
                };
                let role = role(node);
                let Some(did) = node["props"]["did"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                else {
                    if let Some(role) = role {
                        issues
                            .push(json!({"type":"missing_device_id","nodeId":node_id,"role":role}));
                    }
                    continue;
                };
                let role = role.unwrap_or("reference");
                let mut kinds = by_node.remove(node_id).unwrap_or_default();
                match self.inventory.get(did) {
                    None => kinds.push(if self.inventory_available {
                        "unknown_device"
                    } else {
                        "inventory_unavailable"
                    }),
                    Some(device) => {
                        if device["online"] == false && !self.exceptions.contains_key(did) {
                            kinds.push("offline");
                        } else if !device["online"].is_boolean() {
                            kinds.push("online_unreported");
                        }
                        if device.get("specError").is_some() {
                            kinds.push("spec_unavailable");
                            if let (Some(saved), Some(current)) =
                                (node["cfg"]["urn"].as_str(), device["urn"].as_str())
                                && !current.is_empty()
                                && current != saved
                            {
                                kinds.push("urn_mismatch");
                            }
                        }
                    }
                }
                if kinds.is_empty() {
                    continue;
                }
                let impact = self.impacts.entry(did.to_owned()).or_default();
                for kind in kinds {
                    self.mismatched_urns += usize::from(kind == "urn_mismatch");
                    impact.issues.insert(kind);
                    issues.push(json!({"type":kind,"did":did,"nodeId":node_id,"role":role}));
                }
                affected
                    .entry(did)
                    .or_default()
                    .push(json!({"nodeId":node_id,"role":role}));
            }
            for (did, nodes) in affected {
                let mut graph = json!({"graphId":id,"name":name,"nodes":nodes});
                if let Some(flag) = enabled {
                    graph["enable"] = json!(flag);
                }
                self.impacts
                    .entry(did.to_owned())
                    .or_default()
                    .graphs
                    .push(graph);
            }
        } else {
            self.unreadable += 1;
            self.complete = false;
            issues.push(json!({"type":"unreadable_graph"}));
        }
        if issues.is_empty() {
            return None;
        }
        let mut graph = json!({"id":id,"name":name,"issues":issues});
        if let Some(flag) = enabled {
            graph["enable"] = json!(flag);
        }
        Some(graph)
    }

    fn finish(mut self, rows: Vec<ScannedGraph>, minutes: Option<u64>, failures: usize) -> Value {
        let graphs: Vec<_> = rows.iter().filter_map(|row| self.graph(row)).collect();
        let mut devices = vec![];
        let mut exceptions = vec![];
        let mut offline = 0usize;
        let mut unreported = 0;
        let mut missing = 0;
        let mut no_spec = 0;
        for did in self.inventory.keys() {
            self.impacts.entry(did.to_owned()).or_default();
        }
        for (did, mut impact) in self.impacts {
            let device = self.inventory.get(&did);
            let status = match device {
                None if !self.inventory_available => "unverified",
                None => {
                    missing += 1;
                    "missing"
                }
                Some(device) => {
                    if device.get("specError").is_some() {
                        self.complete = false;
                        no_spec += 1;
                        impact.issues.insert("spec_unavailable");
                    }
                    if device["properties"]
                        .as_array()
                        .is_some_and(|p| p.iter().any(|p| p.get("typeError").is_some()))
                    {
                        impact.issues.insert("unknown_property_type");
                    }
                    match device["online"].as_bool() {
                        Some(true) => "online",
                        Some(false) => {
                            if let Some(kind) = self.exceptions.get(&did) {
                                exceptions.push(json!({
                                    "did":did,"name":device["name"].as_str().unwrap_or(&did),
                                    "model":device["model"],"kind":kind
                                }));
                                "hub_offline_exception"
                            } else {
                                offline += 1;
                                impact.issues.insert("offline");
                                "offline"
                            }
                        }
                        None => {
                            unreported += 1;
                            impact.issues.insert("online_unreported");
                            "unreported"
                        }
                    }
                }
            };
            if impact.issues.is_empty() {
                continue;
            }
            let mut item =
                json!({"did":did,"status":status,"issues":impact.issues,"graphs":impact.graphs});
            if let Some(device) = device {
                for key in ["name", "roomName", "specError"] {
                    if let Some(s) = device[key].as_str() {
                        item[key] = json!(s);
                    }
                }
            }
            devices.push(item);
        }
        json!({
            "summary":{
                "deviceCount":self.inventory.len(),"graphCount":rows.len(),
                "affectedDevices":devices.len(),"affectedGraphs":graphs.len(),
                "offlineDevices":offline,"hubOfflineDevices":offline+exceptions.len(),
                "unreportedDevices":unreported,"missingDevices":missing,
                "specUnavailable":no_spec,"unreadableGraphs":self.unreadable,
                "missingVariableRefs":self.missing_variable_refs,"urnMismatches":self.mismatched_urns,
                "structureErrors":self.structure_errors,
                "variableScopeFailures":failures,"quietGraphs":self.quiet,"minutes":minutes
            },
            "exceptions":exceptions,"devices":devices,"graphs":graphs,"warnings":self.warnings,"complete":self.complete
        })
    }
}

/// Only a stored exception for the current household and exact device model
/// can affect the offline count. The raw hub response remains unchanged.
pub fn exceptions(prefs: &Value) -> BTreeMap<String, (String, String)> {
    prefs["devices"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(did, p)| {
            Some((
                did.clone(),
                (
                    p["offlineModel"].as_str()?.to_owned(),
                    p["offlineReason"].as_str()?.to_owned(),
                ),
            ))
        })
        .collect()
}

/// The caller scopes policy to the authenticated hub. An exact match only
/// exempts the hub's offline flag, never an unrelated fault or missing evidence.
pub async fn check_with_policy(
    inventory: &Inventory,
    args: &Value,
    now: u64,
    policy: &BTreeMap<String, (String, String)>,
) -> Result<Value> {
    if !args.is_object()
        || ["refresh", "includeBackups", "enabledOnly"]
            .iter()
            .any(|k| args.get(*k).is_some_and(|flag| !flag.is_boolean()))
    {
        return Err(Error::Invalid("health options"));
    }
    let minutes = args
        .get("minutes")
        .map(|n| {
            n.as_u64()
                .filter(|n| (1..=10_080).contains(n))
                .ok_or(Error::Invalid("minutes"))
        })
        .transpose()?;
    let include_backups = args["includeBackups"] == true;
    let enabled_only = args["enabledOnly"] == true;
    let refresh = args["refresh"] == true;
    let keep = |summary: &Value| {
        (include_backups || !backup(summary)) && (!enabled_only || summary["enable"] == true)
    };
    let hub = inventory.lease().hub.as_ref();
    let (scan, detail, activity) = tokio::join!(
        inventory.scan_filtered(refresh, keep),
        devices(inventory, refresh),
        activity(hub, minutes, now)
    );
    let mut report = Report {
        complete: true,
        ..Report::default()
    };
    let rows = scan.unwrap_or_else(|_| {
        report.complete = false;
        report
            .warnings
            .push("规则列表读取失败，无法确认自动化影响。".into());
        vec![]
    });
    match detail {
        Ok(devices) => {
            for (did, (model, kind)) in policy {
                if matches!(
                    kind.as_str(),
                    "local_unreachable" | "removable" | "event_only"
                ) && !model.trim().is_empty()
                    && let Some(device) = devices.get(did)
                    && device["online"] == false
                    && device["model"] == model.as_str()
                {
                    report.exceptions.insert(did.clone(), kind.clone());
                }
            }
            report.inventory_available = true;
            report.inventory = devices;
        }
        Err(_) => {
            report.complete = false;
            report
                .warnings
                .push("设备清单读取失败，不能判断设备是否缺失。".into());
        }
    }
    match activity {
        Ok(Some(active)) => {
            report.active = Some(active);
            report.warnings.push("近期无记录仅表示可见日志中没有卡片活动。规则可能尚未触发或日志已轮转，不代表执行失败。".into());
        }
        Ok(None) => {}
        Err(_) => {
            report.complete = false;
            report
                .warnings
                .push("日志读取失败或格式不完整，未判断近期活动。".into());
        }
    }
    let (variables, failures) = variable_types(hub, &rows).await;
    report.variables = variables;
    if failures > 0 {
        report.complete = false;
        report.warnings.push(format!(
            "{failures} 个变量作用域读取失败，不能将其变量判为不存在。"
        ));
    }
    compute(move || Ok(report.finish(rows, minutes, failures))).await
}
