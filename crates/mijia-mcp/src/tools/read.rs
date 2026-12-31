use futures_util::{StreamExt, stream};
use mijia_rules::language::msg;
use mijia_rules::{
    GraphId,
    validation::{self, Variables},
};
use mijia_service::{
    Error, Result,
    inventory::READ_TIMEOUT,
    ports::{HubReader, ReadMethod},
    query,
};
use mijia_service::{directory, health};
use serde_json::{Value, json};
use std::sync::Arc;
use std::{collections::HashSet, time::Duration};

use super::{Connected, Operations, array, decode, string};

impl Operations {
    pub(super) async fn read(&self, name: &str, args: &Value) -> Result<Value> {
        if matches!(
            name,
            "mijia_validate_graph" | "mijia_validate_graph_capabilities"
        ) {
            if args.get("graph").is_some() == args.get("id").is_some() || args["id"] == "" {
                return Err(Error::Invalid(msg(
                    "必须提供 id 或 graph 之一",
                    "Provide either id or graph",
                )));
            }
            if let Some(graph) = args.get("graph") {
                let nodes = graph["nodes"].as_array().ok_or(Error::Invalid(msg(
                    "graph.nodes 必须是数组",
                    "graph.nodes must be an array",
                )))?;
                if name == "mijia_validate_graph" {
                    return Ok(validation::report(&validation::structure(nodes)));
                }
            }
        }
        let local = matches!(
            name,
            "mijia_get_rooms"
                | "mijia_get_properties"
                | "mijia_snapshot"
                | "mijia_get_data_sources"
                | "mijia_get_history"
                | "mijia_compare_snapshot"
        );
        let active = if local {
            self.device_session()?
        } else {
            self.connected()?
        };
        let inventory = &active.inventory;
        let hub = inventory.lease().hub.as_ref();
        if matches!(
            name,
            "mijia_get_properties"
                | "mijia_snapshot"
                | "mijia_get_data_sources"
                | "mijia_trace"
                | "mijia_get_history"
                | "mijia_compare_snapshot"
        ) {
            let prefs = active.preferences().await?;
            let telemetry = &active.telemetry;
            let result = match name {
                "mijia_get_data_sources" => {
                    if args["refresh"] == true {
                        inventory.refresh_devices().await?;
                    }
                    telemetry.sources(inventory, &prefs, args).await?
                }
                "mijia_compare_snapshot" => telemetry.compare(args)?,
                "mijia_get_history" => {
                    let mut selected = args.clone();
                    let target = string(args, "did")?.to_owned();
                    let did = directory::resolve_many(inventory, &prefs, &[target])
                        .await?
                        .remove(0);
                    selected["did"] = json!(did);
                    telemetry.history(&selected).await?
                }
                "mijia_trace" => {
                    let data = telemetry.snapshot(inventory, &prefs, args, false).await?;
                    mijia_service::trace::trace(inventory, args, self.clock.millis(), &data).await?
                }
                _ => {
                    telemetry
                        .snapshot(inventory, &prefs, args, name == "mijia_snapshot")
                        .await?
                }
            };
            if !Arc::ptr_eq(&active, &self.device_session()?) {
                return Err(Error::Replaced);
            }
            return Ok(result);
        }
        if name != "mijia_health_check" && args["refresh"] == true {
            inventory.refresh_devices().await?;
        }
        let scope = args["scope"].as_str().unwrap_or("global");
        match name {
            "mijia_health_check" => {
                let preferences = active.preferences().await?;
                let mut report = health::check_with_policy(
                    inventory,
                    args,
                    self.clock.millis(),
                    &health::exceptions(&preferences),
                )
                .await?;
                if args["withReadings"] == true {
                    let mut options = args.clone();
                    // The health pass already refreshed the roster. Also bypass the
                    // measurement cache when the caller asked for fresh readings.
                    if options["refresh"] == true {
                        options["maxAgeSeconds"] = json!(0);
                        options["refresh"] = json!(false);
                    }
                    let data = active
                        .telemetry
                        .snapshot(inventory, &preferences, &options, false)
                        .await?;
                    report["readings"] = json!({"complete":data["complete"],"diagnostics":data["diagnostics"],"summary":data["summary"]});
                    if data["complete"] != true {
                        report["complete"] = json!(false);
                    }
                }
                Ok(report)
            }
            "mijia_get_rooms" => Ok(directory::rooms(inventory.devices(&[]).await?.as_ref())),
            "mijia_get_graphs" => query::list(hub).await,
            "mijia_get_graph" | "mijia_check_layout" => {
                let id = string(args, "id")?.parse::<GraphId>()?;
                let graph = query::graph(hub, &id).await?;
                if name == "mijia_check_layout" {
                    return query::layout(graph, args.clone()).await;
                }
                let text = (args["format"] == "text"
                    || args["focus"].as_array().is_some_and(|ids| !ids.is_empty()))
                    && (args.get("ifNoneMatch").is_none()
                        || args["ifNoneMatch"] != graph.revisions()?.hash.as_str());
                let ctx = active
                    .context(&id, "", if text { graph.nodes() } else { &[] })
                    .await?;
                query::inspect(graph, args.clone(), ctx).await
            }
            "mijia_query_rules" => query::search(inventory, args).await,
            "mijia_get_devices" => query::devices(inventory).await,
            "mijia_get_device" => {
                if args["local"] == true {
                    return Err(Error::Unavailable("paired local reader required"));
                }
                let ids = query::strings(&args["dids"])?;
                let services: Vec<u64> = decode(Value::Array(array(args, "siids")), "siids")?;
                if args["evidence"] == true {
                    return query::device_evidence(
                        inventory,
                        &ids,
                        &services,
                        args["detail"] == "full",
                    )
                    .await;
                }
                let (devices, models) = inventory.catalog(&ids).await?;
                Ok(query::describe_devices(
                    devices,
                    &models,
                    &services,
                    args["detail"] == "full",
                ))
            }
            "mijia_find_device_usage" => {
                query::usage(
                    inventory,
                    &query::strings(&args["dids"])?,
                    args["query"].as_str().unwrap_or_default(),
                )
                .await
            }
            "mijia_get_log" => {
                let log = hub
                    .read(
                        ReadMethod::GetLog,
                        json!({"num":0}),
                        Duration::from_secs(15),
                    )
                    .await?;
                query::logs(
                    log.as_str().ok_or(Error::Protocol("gateway log"))?,
                    args,
                    self.clock.millis(),
                )
            }
            "mijia_get_variables" => {
                let values = query::variable_list(hub, scope).await?;
                Ok(json!({"count":values.len(),"variables":values,"scope":scope}))
            }
            "mijia_get_variable_config" | "mijia_get_variable_value" => {
                let id = string(args, "id")?;
                let config = name == "mijia_get_variable_config";
                let data = hub
                    .read(
                        if config {
                            ReadMethod::GetVarConfig
                        } else {
                            ReadMethod::GetVarValue
                        },
                        json!({"scope":scope,"id":id}),
                        READ_TIMEOUT,
                    )
                    .await?;
                variable_response(id, scope, config, data)
            }
            "mijia_call_api" => {
                query::diagnostic(
                    hub,
                    string(args, "method")?,
                    args["params"].clone(),
                    args["timeout"].as_u64().ok_or(Error::Invalid("timeout"))?,
                )
                .await
            }
            "mijia_validate_graph" | "mijia_validate_graph_capabilities" => {
                let nodes = if let Some(nodes) = args["graph"]["nodes"].as_array() {
                    nodes.clone()
                } else {
                    query::graph(hub, &string(args, "id")?.parse()?)
                        .await?
                        .nodes()
                        .to_vec()
                };
                if name == "mijia_validate_graph" {
                    Ok(validation::report(&validation::structure_for_edit(
                        &nodes, &nodes,
                    )))
                } else {
                    active.capabilities(&nodes, args).await
                }
            }
            _ => Err(Error::Invalid("unsupported read")),
        }
    }
}

fn variable_response(id: &str, scope: &str, config: bool, data: Value) -> Result<Value> {
    if !data.is_object()
        || data.get("id").is_some_and(|actual| actual != id)
        || data.get("scope").is_some_and(|actual| actual != scope)
    {
        return Err(Error::Protocol("variable record"));
    }
    if config {
        return Ok(json!({"id":id,"scope":scope,"config":data}));
    }
    if !data["value"].is_string() && !data["value"].is_number() {
        return Err(Error::Protocol("variable value"));
    }
    Ok(json!({"id":id,"scope":scope,"value":data["value"]}))
}

async fn variable_types(reader: &dyn HubReader, nodes: &[Value]) -> Result<Variables> {
    let scopes = validation::references(nodes)
        .into_iter()
        .filter(|r| r.scope != "rule")
        .map(|r| r.scope.to_owned())
        .collect::<HashSet<_>>();
    // 独立作用域并行读取，限制对网关队列的占用。读取失败和空表必须保留区别。
    let reads = stream::iter(scopes)
        .map(|scope| async move {
            let rows = query::variable_list(reader, &scope).await;
            (scope, rows)
        })
        .buffer_unordered(12);
    tokio::pin!(reads);
    let mut variables = Variables::new();
    while let Some((scope, rows)) = reads.next().await {
        if let Ok(rows) = rows {
            let table = variables.entry(scope).or_default();
            for row in rows {
                table.insert(string(&row, "id")?.into(), string(&row, "type")?.into());
            }
        }
    }
    Ok(variables)
}

impl Connected {
    async fn capabilities(&self, nodes: &[Value], args: &Value) -> Result<Value> {
        let mut seen = HashSet::new();
        let ids = nodes
            .iter()
            .filter_map(|n| n["props"]["did"].as_str())
            .filter(|id| seen.insert(*id))
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let mut devices = serde_json::Map::new();
        let mut urns = HashSet::new();
        let mut inspected = 0;
        let ((records, models), mut variables) = tokio::try_join!(
            self.inventory.catalog(&ids),
            variable_types(self.inventory.lease().hub.as_ref(), nodes)
        )?;
        for (id, record) in ids.into_iter().zip(records) {
            if record["found"] == true && record.get("specError").is_none() {
                inspected += 1;
                urns.insert(record["urn"].to_string());
            }
            devices.insert(id, record);
        }
        for declaration in array(args, "variables") {
            variables.entry("rule".to_owned()).or_default().insert(
                string(&declaration, "id")?.into(),
                string(&declaration, "type")?.into(),
            );
        }
        variables.entry("rule".into()).or_default();
        let mut issues = validation::capabilities_with_models(nodes, &devices, &models);
        issues.extend(validation::variable_issues(nodes, &variables));
        let mut result = validation::report(&issues);
        result["inspectedDeviceCount"] = json!(inspected);
        result["inspectedUrnCount"] = json!(urns.len());
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mijia_service::ports::Operation;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn variable_reads_do_not_relabel_a_different_record() {
        for config in [false, true] {
            for mismatch in [
                json!({"id":"other","value":1}),
                json!({"scope":"other","value":1}),
                Value::Null,
            ] {
                assert!(variable_response("x", "global", config, mismatch).is_err());
            }
        }
        assert!(variable_response("x", "global", false, json!({})).is_err());
        assert_eq!(
            variable_response("x", "global", false, json!({"value":0})).unwrap()["value"],
            0
        );
        assert!(variable_response("x", "global", true, json!({"type":"number"})).is_ok());
    }

    struct Delayed(AtomicUsize);

    impl HubReader for Delayed {
        fn read(&self, method: ReadMethod, params: Value, _: Duration) -> Operation<'_, Value> {
            assert_eq!(method, ReadMethod::GetVarList);
            self.0.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move {
                tokio::time::sleep(Duration::from_secs(1)).await;
                match params["scope"].as_str().unwrap() {
                    "rule" => panic!("local declarations must not trigger a read"),
                    "S0" => Err(Error::Disconnected),
                    "S1" => Ok(json!([])),
                    _ => Ok(json!([{"id":"x","type":"number"}])),
                }
            })
        }
    }

    #[tokio::test(start_paused = true)]
    async fn independent_scopes_are_bounded_and_unavailable_is_not_empty() {
        let hub = Delayed(AtomicUsize::new(0));
        let nodes = (0..13)
            .map(|n| format!("S{n}"))
            .chain(["rule".into(), "S0".into()])
            .map(|scope| json!({"type":"varGet","props":{"scope":scope,"id":"x"}}))
            .collect::<Vec<_>>();
        let before = tokio::time::Instant::now();
        let variables = variable_types(&hub, &nodes).await.unwrap();
        assert_eq!(hub.0.load(Ordering::SeqCst), 13);
        assert_eq!(before.elapsed().as_secs(), 2);
        assert!(!variables.contains_key("S0"));
        assert!(variables["S1"].is_empty());
        assert_eq!(variables["S2"]["x"], "number");
    }
}
