//! Commands from a visible editor are independent of the assistant's read tools.
use super::{INVALID, OFFLINE, Services, Session};
use crate::{Reply, UNAVAILABLE, studio};
use mijia_mcp::client::Tools;
use mijia_service::ports::{EditorMethod, ReadMethod};
use serde_json::{Value, json};
use std::{sync::LazyLock, time::Duration};
use tauri::State;

#[path = "versions.rs"]
pub(crate) mod versions;
const UPDATE: &str = "editor_update";
const FAILED: &str = "editor_rejected";
const UNKNOWN: &str = "write_unknown";
const INCOMPLETE_LOG: &str = "editor_log_incomplete";

fn read(method: &str) -> bool {
    method != "getApiList" && serde_json::from_value::<ReadMethod>(json!(method)).is_ok()
}
fn known(method: &str) -> bool {
    read(method)
        || matches!(
            method,
            "setGraph"
                | "changeGraphConfig"
                | "deleteGraph"
                | "createVar"
                | "setVarValue"
                | "deleteVar"
        )
        || serde_json::from_value::<EditorMethod>(json!(method)).is_ok()
}

fn devices(mut raw: Value) -> Reply<Value> {
    let rows = raw["devList"].as_object_mut().ok_or(INVALID)?;
    for row in rows.values_mut() {
        let record = row.as_object_mut().ok_or(INVALID)?;
        record.retain(|k, _| {
            matches!(
                k.as_str(),
                "name"
                    | "modelName"
                    | "roomName"
                    | "roomId"
                    | "model"
                    | "urn"
                    | "online"
                    | "specV2Access"
                    | "specV3Access"
                    | "knownIssue"
                    | "pushAvailable"
                    | "icon"
            )
        });
        if let Some(url) = record
            .remove("icon")
            .and_then(|v| v.as_str().and_then(studio::product_url))
        {
            record.insert("icon".into(), Value::String(url));
        } else if let Some(key) = record
            .get("model")
            .and_then(Value::as_str)
            .filter(|key| studio::products::model_key(key))
        {
            record.insert("icon".into(), Value::String(format!("./catalog/{key}")));
        }
    }
    studio::products::observe(rows.values());
    let mut result = json!({"devList":raw["devList"].take()});
    if raw["automation"].is_object() {
        let mut cards = serde_json::Map::new();
        for key in ["mode", "rules", "presets"] {
            cards.insert(key.to_string(), raw["automation"][key].take());
        }
        result["automation"] = Value::Object(cards);
    }
    Ok(result)
}

async fn editor(session: &Session, method: &str, params: &Value) -> Reply<Value> {
    static CLIENT: LazyLock<Option<reqwest::Client>> = LazyLock::new(|| {
        reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(120))
            .build()
            .ok()
    });
    let mut endpoint = super::trusted_url(&session.endpoint)?;
    endpoint.set_path("/desktop/editor");
    let mut request = CLIENT
        .as_ref()
        .ok_or(UNAVAILABLE)?
        .post(endpoint)
        .json(&json!({"method":method,"params":params}));
    if let Some(token) = &session.token {
        request = request.bearer_auth(token.as_str());
    }
    let uncertain = if read(method) { UNAVAILABLE } else { UNKNOWN };
    let mut reply = request.send().await.map_err(|_| uncertain)?;
    match reply.status().as_u16() {
        404 | 405 if method == "getDevList" => return Err(UPDATE),
        401 | 403 => return Err("editor_expired"),
        200 => (),
        _ => return Err(uncertain),
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = reply.chunk().await.map_err(|_| uncertain)? {
        if bytes.len() + chunk.len() > mijia_mcp::http::MAX_BODY {
            return Err(uncertain);
        }
        bytes.extend_from_slice(&chunk);
    }
    let mut data: Value = serde_json::from_slice(&bytes).map_err(|_| uncertain)?;
    if let Some(error) = data.get("error") {
        return Err(match error.as_str() {
            Some("editor_conflict") => "editor_conflict",
            Some("write_unknown") => UNKNOWN,
            _ => FAILED,
        });
    }
    let value = data.get_mut("result").map(Value::take).ok_or(uncertain)?;
    if method == "getGraph" {
        return verified_graph(required(params, "id")?, value);
    }
    Ok(value)
}

fn required<'a>(value: &'a Value, key: &str) -> Reply<&'a str> {
    value[key].as_str().filter(|s| !s.is_empty()).ok_or(INVALID)
}

fn verified_graph(id: &str, graph: Value) -> Reply<Value> {
    if graph["id"] != id || graph["cfg"]["id"] != id || !graph["nodes"].is_array() {
        return Err(INVALID);
    }
    required(&graph["revision"], "baseHash")?;
    required(&graph["revision"], "baseLayoutHash")?;
    Ok(graph)
}

async fn graph(session: &Session, id: &str) -> Reply<Value> {
    let mut page = session.graph_page(id).await?;
    let mut g = page["graph"].take();
    g["revision"] =
        json!({"baseHash":required(&page,"hash")?,"baseLayoutHash":required(&page,"layoutHash")?});
    verified_graph(id, g)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Full,
    Legacy,
    Catalog,
}

fn merge_device_details(
    rows: &mut serde_json::Map<String, Value>,
    group: &[String],
    detail: &Value,
) {
    for item in detail["devices"].as_array().into_iter().flatten() {
        let Some(did) = item["did"].as_str() else {
            continue;
        };
        let Some(row) = rows.get_mut(did) else {
            continue;
        };
        if !group.iter().any(|id| id == did)
            || item["found"] == false
            || (item["model"].as_str().is_some_and(|s| !s.is_empty())
                && row["model"].as_str().is_some_and(|s| !s.is_empty())
                && row["model"] != item["model"])
        {
            continue;
        }
        for key in ["model", "urn", "icon", "modelName"] {
            if row[key].as_str().is_none_or(str::is_empty)
                && item[key].as_str().is_some_and(|s| !s.is_empty())
            {
                row[key] = item[key].clone();
            }
        }
    }
}

// Shared readers on older hubs expose the normal directory and per-device
// tools without the raw diagnostic API. Preserve the reported device facts.
// Missing card permissions are unknown, so the palette cannot claim them.
async fn catalog_devices(session: &Session) -> Reply<Value> {
    let list = session
        .read("mijia_get_devices", json!({"response_format":"json"}))
        .await?;
    let rows = list["devices"].as_array().ok_or(INVALID)?;
    let mut result = serde_json::Map::new();
    let mut missing = Vec::new();
    for row in rows {
        let did = required(row, "did")?.to_owned();
        if row["urn"].as_str().is_none_or(str::is_empty)
            || row["model"].as_str().is_none_or(str::is_empty)
        {
            missing.push(did.clone());
        }
        result.insert(did, row.clone());
    }
    // Firmware and component versions can differ even within a single model.
    for group in missing.chunks(6) {
        let Ok(detail) = session
            .read(
                "mijia_get_device",
                json!({"dids":group,"response_format":"json"}),
            )
            .await
        else {
            continue;
        };
        merge_device_details(&mut result, group, &detail);
    }
    Ok(json!({"devList":result}))
}

async fn catalog(session: &Session, method: &str, params: &Value) -> Reply<Value> {
    match method {
        "getDevList" => catalog_devices(session).await,
        "getGraph" => graph(session, required(params, "id")?).await,
        "getGraphList" => {
            let list = session
                .read("mijia_get_graphs", json!({"response_format":"json"}))
                .await?;
            let mut cfg = Vec::new();
            for row in list["graphs"].as_array().ok_or(INVALID)? {
                cfg.push(json!({"id":required(row,"id")?,"enable":row["enable"],"userData":{"name":row["name"]}}));
            }
            Ok(Value::Array(cfg))
        }
        "getVarList" => {
            let data = session
                .client
                .call(
                    "mijia_get_variables",
                    json!({"scope":required(params,"scope")?,"response_format":"json"}),
                )
                .await
                .map_err(|_| UNAVAILABLE)?;
            let mut rows = serde_json::Map::new();
            for var in data["variables"].as_array().ok_or(INVALID)? {
                rows.insert(required(var, "id")?.to_owned(), var.clone());
            }
            Ok(Value::Object(rows))
        }
        "getVarConfig" | "getVarValue" => {
            let config = method == "getVarConfig";
            let name = if config {
                "mijia_get_variable_config"
            } else {
                "mijia_get_variable_value"
            };
            let mut data = session
                .client
                .call(
                    name,
                    json!({"scope":required(params,"scope")?,"id":required(params,"id")?}),
                )
                .await
                .map_err(|_| UNAVAILABLE)?;
            if config {
                Ok(data["config"].take())
            } else {
                Ok(data)
            }
        }
        _ => Err(UPDATE),
    }
}

// The older create tool picks its own graph ID and binds the symbolic "rule"
// scope recursively in node properties. Leave labels, literals, and global
// references untouched, including text which happens to contain the draft ID.
fn draft_scope(value: &mut Value, local: &str) {
    match value {
        Value::Object(fields) => {
            for (key, value) in fields {
                if key == "scope" && *value == local {
                    *value = json!("rule");
                } else {
                    draft_scope(value, local);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|v| draft_scope(v, local)),
        _ => (),
    }
}

fn legacy_config(cfg: &Value, saved: &Value) -> Reply<()> {
    // Only the viewport transform is local. The server still receives each
    // card's cfg.pos and checks both content and layout revisions.
    if let Some(changes) = cfg["userData"].as_object() {
        for (key, value) in changes {
            if !matches!(
                key.as_str(),
                "lastUpdateTime" | "name" | "version" | "transform"
            ) && saved["userData"].get(key) != Some(value)
                && !(key == "tags"
                    && saved["userData"].get(key).is_none()
                    && value.as_array().is_some_and(Vec::is_empty))
            {
                return Err(UPDATE);
            }
        }
    }
    Ok(())
}

fn create_args(mut draft: Value) -> Reply<Value> {
    let id = required(&draft, "id")?;
    if draft["create"] != true
        || !draft["base"].is_null()
        || draft["cfg"]["id"] != id
        || id.len() != 13
        || !id.bytes().all(|b| b.is_ascii_digit())
        || draft["nodes"].as_array().is_none_or(Vec::is_empty)
    {
        return Err(FAILED);
    }
    legacy_config(&draft["cfg"], &Value::Null)?;
    let scope = format!("R{id}");
    let mut args = json!({
        "name": required(&draft["cfg"]["userData"], "name")?,
        "enable": draft["cfg"]["enable"].as_bool().ok_or(FAILED)?,
    });
    let mut nodes = draft["nodes"].take();
    for node in nodes.as_array_mut().ok_or(FAILED)? {
        if let Some(props) = node.get_mut("props") {
            draft_scope(props, &scope);
        }
    }
    args["nodes"] = nodes;
    if let Some(vars) = draft.get_mut("variables") {
        for v in vars.as_array_mut().ok_or(FAILED)? {
            if v["scope"] != scope && v["scope"] != "rule" {
                return Err(FAILED);
            }
            v.as_object_mut().ok_or(FAILED)?.remove("scope");
        }
        args["variables"] = vars.take();
    }
    Ok(args)
}

fn created(id: &str, fresh: Reply<Value>) -> Value {
    // The receipt proves creation. Even if a subsequent read fails, the
    // editor needs the assigned ID so it can reopen instead of creating again.
    let mut reply = match fresh {
        Ok(mut graph) => graph["revision"].take(),
        Err(_) => json!({"refreshRequired":true}),
    };
    reply["graphId"] = json!(id);
    reply
}

// Earlier services still provide normal rule, variable and diagnostic tools.
// Only getDevList negotiates protocol support, before any edits can be sent.
async fn legacy(session: &Session, method: &str, params: Value) -> Reply<Value> {
    if method == "getGraph" {
        return graph(session, required(&params, "id")?).await;
    }
    if read(method) {
        let request = json!({"method":method,"params":params,"timeout":30000,"max_bytes":40000});
        let mut value = session
            .client
            .call("mijia_call_api", request)
            .await
            .map_err(|_| {
                if method == "getDevList" && session.editor_mode.get().is_none() {
                    UPDATE
                } else {
                    UNAVAILABLE
                }
            })?;
        if value["method"] != method {
            return Err(INVALID);
        }
        return value.get_mut("result").map(Value::take).ok_or(INVALID);
    }
    if method == "setGraph" && params["create"] == true {
        let args = create_args(params)?;
        let receipt = session
            .client
            .call("mijia_create_graph", args)
            .await
            .map_err(write_error)?;
        let id = required(&receipt, "graphId").map_err(|_| UNKNOWN)?;
        return Ok(created(id, graph(session, id).await));
    }
    let id = required(&params, "id").map_err(|_| UPDATE)?;
    let (tool, args) = match method {
        "createVar" => {
            let mut args = json!({"scope":params["scope"],"id":id,"type":params["type"],"value":params["value"]});
            if let Some(name) = params["userData"]["name"].as_str() {
                args["name"] = json!(name);
            }
            ("mijia_create_variable", args)
        }
        "deleteVar" => (
            "mijia_delete_variable",
            json!({"scope":params["scope"],"id":id}),
        ),
        "setVarValue" => (
            "mijia_set_variable",
            json!({"scope":params["scope"],"id":id,"value":params["value"]}),
        ),
        "deleteGraph" | "changeGraphConfig" | "setGraph" => {
            let base = &params["base"];
            let mut args = json!({"id":id,"baseHash":required(base,"baseHash").map_err(|_|UPDATE)?,
               "baseLayoutHash":required(base,"baseLayoutHash").map_err(|_|UPDATE)?});
            if method == "deleteGraph" {
                ("mijia_delete_graph", args)
            } else {
                let saved = graph(session, id).await?;
                if saved["revision"] != *base {
                    return Err("editor_conflict");
                }
                let cfg = &params["cfg"];
                legacy_config(cfg, &saved["cfg"])?;
                if let Some(name) = cfg["userData"]["name"].as_str() {
                    args["name"] = json!(name);
                }
                if let Some(enable) = cfg["enable"].as_bool() {
                    args["enable"] = json!(enable);
                }
                if method == "setGraph" {
                    args["nodes"] = params["nodes"].clone();
                }
                ("mijia_update_graph", args)
            }
        }
        _ => return Err(UPDATE),
    };
    let result = session.client.call(tool, args).await.map_err(write_error)?;
    if result["success"] != true {
        return Err(UNKNOWN);
    }
    if tool == "mijia_update_graph" {
        return Ok(graph(session, id).await.map_err(|_| UNKNOWN)?["revision"].take());
    }
    Ok(result)
}

fn write_error(problem: mijia_service::Error) -> &'static str {
    match problem {
        // Local argument validation happens before an MCP request is sent.
        mijia_service::Error::Invalid(_) | mijia_service::Error::NotSent(_) => FAILED,
        _ => UNKNOWN,
    }
}

fn log_page(result: Reply<Value>) -> Reply<Value> {
    // The hub returns an empty string only at end of history. A refused or
    // oversized page is different from reaching that sentinel.
    match result {
        Ok(s @ Value::String(_)) => Ok(s),
        Err("editor_expired") => Err("editor_expired"),
        _ => Err(INCOMPLETE_LOG),
    }
}

// The device library and the original editor use the same negotiated
// directory. The compact assistant list may contain only a display name.
pub(super) async fn directory(live: &Session) -> Reply<Value> {
    dispatch(live, "getDevList", json!({})).await
}

async fn probe(live: &Session) -> Reply<(Mode, Value)> {
    match editor(live, "getDevList", &json!({})).await {
        Ok(reply) => Ok((Mode::Full, reply)),
        Err(UPDATE) => match legacy(live, "getDevList", json!({})).await {
            Ok(reply) if reply["devList"].is_object() => Ok((Mode::Legacy, reply)),
            Ok(_) | Err(UPDATE | INVALID) => Ok((Mode::Catalog, catalog_devices(live).await?)),
            Err(e) => Err(e),
        },
        Err(e) => Err(e),
    }
}

// A new transport can keep an open canvas. Negotiate with a read regardless
// of which command arrives first, and never replay the command itself.
async fn route<F: Future<Output = Reply<Value>>>(
    cell: &tokio::sync::OnceCell<Mode>,
    method: &str,
    probe: impl Future<Output = Reply<(Mode, Value)>>,
    send: impl FnOnce(Mode) -> F,
) -> Reply<Value> {
    let mut initial = None;
    let slot = &mut initial;
    let mode = cell
        .get_or_try_init(|| async move {
            let (mode, list) = probe.await?;
            if !list["devList"].is_object() {
                return Err(INVALID);
            }
            if method == "getDevList" {
                *slot = Some(list);
            }
            Ok(mode)
        })
        .await?;
    if let Some(list) = initial {
        return Ok(list);
    }
    send(*mode).await
}

async fn dispatch(live: &Session, method: &str, params: Value) -> Reply<Value> {
    let result = route(&live.editor_mode, method, probe(live), |mode| async move {
        match mode {
            Mode::Legacy => legacy(live, method, params).await,
            Mode::Full => editor(live, method, &params).await,
            Mode::Catalog => catalog(live, method, &params).await,
        }
    })
    .await;
    if method == "getLog" {
        return log_page(result);
    }
    let result = result?;
    if method == "getDevList" {
        let mut list = devices(result)?;
        list["legacyEditor"] = json!(live.editor_mode.get() != Some(&Mode::Full));
        list["catalogOnly"] = json!(live.editor_mode.get() == Some(&Mode::Catalog));
        return Ok(list);
    }
    Ok(result)
}

#[tauri::command]
pub async fn editor_call(
    app: tauri::AppHandle,
    services: State<'_, Services>,
    session: String,
    method: String,
    params: Value,
) -> Reply<Value> {
    let active = services.active.read().await;
    let live = active.as_ref().ok_or(OFFLINE)?;
    if session != live.id.to_string() {
        return Err("editor_expired");
    }
    if !params.is_object() || method.len() > 36 {
        return Err(INVALID);
    }
    if method == "help" {
        use tauri_plugin_opener::OpenerExt;
        let link = required(&params, "link")?;
        if !matches!(
            link,
            "https://www.xiaomi.cn/board/38676026"
                | "https://web.vip.miui.com/page/info/mio/mio/detail?postId=44320897"
                | "https://web.vip.miui.com/page/info/mio/mio/detail?postId=37422595"
                | "https://web.vip.miui.com/page/info/mio/mio/detail?postId=37417860"
                | "https://cnbj1.fds.api.xiaomi.com/mijia-tob/prod/ai-config/pos-v5/index.html"
        ) {
            return Err(INVALID);
        }
        app.opener()
            .open_url(link, None::<&str>)
            .map_err(|_| UNAVAILABLE)?;
        return Ok(Value::Null);
    }
    if method == "spec" {
        drop(active);
        return studio::spec(&app, &params).await;
    }
    if !known(&method) || params.to_string().len() > mijia_mcp::http::MAX_BODY {
        return Err(INVALID);
    }
    versions::save(&app, live, &method, params).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn open_canvas_negotiates_before_first_save_on_new_transport() {
        let mode = tokio::sync::OnceCell::new();
        let writes = std::cell::Cell::new(0);
        let save = |route| {
            assert!(route == Mode::Full);
            writes.set(writes.get() + 1);
            async { Err(UNKNOWN) }
        };
        let rejected = route(&mode, "setGraph", async { Err(UNAVAILABLE) }, save).await;
        assert_eq!(rejected, Err(UNAVAILABLE));
        assert!(mode.get().is_none());
        assert_eq!(writes.get(), 0);
        let reply = route(
            &mode,
            "setGraph",
            async { Ok((Mode::Full, json!({"devList":{}}))) },
            save,
        )
        .await;
        assert_eq!(reply, Err(UNKNOWN));
        assert_eq!(writes.get(), 1);
        let read = route(
            &mode,
            "getGraph",
            async { panic!("already negotiated") },
            |route| async move {
                assert!(route == Mode::Full);
                Ok(json!({"id":"draft"}))
            },
        )
        .await;
        assert_eq!(read, Ok(json!({"id":"draft"})));
    }

    #[tokio::test]
    async fn initial_directory_is_reused_and_invalid_probes_do_not_select_a_mode() {
        let mode = tokio::sync::OnceCell::new();
        let read = |reply| {
            route(
                &mode,
                "getDevList",
                async move { Ok((Mode::Legacy, reply)) },
                |_| async { panic!("duplicate directory request") },
            )
        };
        assert_eq!(read(json!({})).await, Err(INVALID));
        let list = json!({"devList":{"a":{}}});
        assert_eq!(read(list.clone()).await, Ok(list));
        assert!(mode.get() == Some(&Mode::Legacy));
    }

    #[test]
    fn legacy_creation_preserves_positions_and_rebinds_only_local_scopes() {
        let id = "1234567890123";
        let scope = format!("R{id}");
        let mut draft = json!({
            "create":true,"id":id,
            "cfg":{"id":id,"enable":false,"userData":{"name":"Copy","transform":{"scale":0.4}}},
            "nodes":[{"id":"sum","cfg":{"pos":{"x":40,"y":5}},"props":{
                "scope":scope,"elements":[{"scope":scope},{"scope":"global"},{"literal":scope}]
            }}],
            "variables":[{"id":"n","scope":scope,"type":"number","value":5,"name":"N"}]
        });
        let args = create_args(draft.clone()).unwrap();
        assert_eq!(
            args,
            json!({
                "name":"Copy","enable":false,
                "nodes":[{"id":"sum","cfg":{"pos":{"x":40,"y":5}},"props":{
                    "scope":"rule","elements":[{"scope":"rule"},{"scope":"global"},{"literal":scope}]
                }}],
                "variables":[{"id":"n","type":"number","value":5,"name":"N"}]
            })
        );
        draft["variables"][0]["scope"] = json!("global");
        assert_eq!(create_args(draft.clone()), Err(FAILED));
        draft["variables"] = json!([]);
        draft["create"] = json!(false);
        assert_eq!(create_args(draft.clone()), Err(FAILED));
        draft["create"] = json!(true);
        draft["base"] = json!({"baseHash":"old"});
        assert_eq!(create_args(draft), Err(FAILED));
    }

    #[test]
    fn legacy_viewport_is_local_but_tags_are_not_silently_dropped() {
        let cfg = json!({"userData":{"tags":["bedroom"],"transform":{"x":30}}});
        let mut draft = cfg.clone();
        draft["userData"]["transform"] = json!({"x":-250,"scale":0.21});
        assert_eq!(legacy_config(&draft, &cfg), Ok(()));
        assert_eq!(legacy_config(&draft, &Value::Null), Err(UPDATE));
        draft["userData"]["tags"] = json!([]);
        assert_eq!(legacy_config(&draft, &cfg), Err(UPDATE));
        assert_eq!(legacy_config(&draft, &Value::Null), Ok(()));
    }

    #[test]
    fn created_graph_id_survives_unavailable_or_incomplete_followup_read() {
        let id = "1234567890124";
        let mut g = json!({"id":id,"cfg":{"id":id},"nodes":[],
            "revision":{"baseHash":"aaaaaaaaaaaaaaaa","baseLayoutHash":"bbbbbbbbbbbbbbbb"}});
        let saved = created(id, verified_graph(id, g.clone()));
        assert_eq!(saved["graphId"], id);
        assert_eq!(saved["baseHash"], g["revision"]["baseHash"]);
        assert!(verified_graph("other", g.clone()).is_err());
        g["revision"]["baseLayoutHash"] = Value::Null;
        assert_eq!(verified_graph(id, g.clone()), Err(INVALID));
        for failure in [Err(UNAVAILABLE), verified_graph(id, g)] {
            assert_eq!(
                created(id, failure),
                json!({"graphId":id,"refreshRequired":true})
            );
        }
    }

    #[test]
    fn log_error_is_not_an_end_of_history_marker() {
        for page in ["", "entry\n"] {
            assert_eq!(log_page(Ok(json!(page))), Ok(json!(page)));
        }
        for failure in [
            Err(UPDATE),
            Err(UNAVAILABLE),
            Ok(Value::Null),
            Ok(json!({"truncated":true})),
        ] {
            assert_eq!(log_page(failure), Err(INCOMPLETE_LOG));
        }
        assert_eq!(log_page(Err("editor_expired")), Err("editor_expired"));
    }

    #[test]
    fn identical_models_do_not_share_firmware_or_card_access() {
        let mut rows =
            json!({"a":{},"b":{"model":"lamp"},"c":{"model":"lamp"},"d":{"model":"other"}});
        let reply = json!({"devices":[
            {"did":"b","model":"lamp","urn":"v2","specV2Access":true},
            {"did":"a","model":"lamp","urn":"v1"},
            {"did":"c","model":"lamp","urn":"v3"},
            {"did":"d","model":"lamp","urn":"wrong"},
            {"did":"unknown","model":"lamp","urn":"v3"}
        ]});
        merge_device_details(
            rows.as_object_mut().unwrap(),
            &["a".into(), "b".into(), "d".into()],
            &reply,
        );
        assert_eq!(rows["a"]["model"], "lamp");
        assert_eq!(rows["a"]["urn"], "v1");
        assert!(rows["d"]["urn"].is_null());
        assert_eq!(rows["b"]["urn"], "v2");
        assert!(rows["b"]["specV2Access"].is_null());
        assert!(rows["c"]["urn"].is_null());
    }

    #[test]
    fn bound_presets_survive_directory_filtering() {
        let input = json!({"devList":{},"automation":{"rules":[{"graph":"abc","variable":"run"}],"mode":"preview","presets":[{"id":"night"}],"ignored":true}});
        let value = super::super::library_rows(devices(input).unwrap()).unwrap();
        assert_eq!(value["automation"]["rules"][0]["variable"], "run");
        assert_eq!(value["automation"]["presets"][0]["id"], "night");
        assert!(value["automation"].get("ignored").is_none());
    }
    #[test]
    fn editor_does_not_expose_other_hub_or_agent_methods() {
        for method in [
            "setGraph",
            "getGraphList",
            "getDevList",
            "deleteGraph",
            "createVar",
            "getBackupConfig",
            "setVarConfig",
        ] {
            assert!(known(method), "{method}");
        }
        for method in [
            "getApiList",
            "getPasscode",
            "mijia_disconnect",
            "mijia_control",
            "setProperties",
            "agent_read",
        ] {
            assert!(!known(method), "{method}");
        }
        let data=devices(json!({"devList":{"d":{"name":"Switch","model":"sample","token":"unused","icon":"file:///other"}},"unrelated":1})).unwrap();
        assert_eq!(
            data,
            json!({"devList":{"d":{"name":"Switch","model":"sample"}}})
        );
    }
}
