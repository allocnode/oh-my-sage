//! The native editor owns the graphical metadata and Xiaomi backup task UI.
//! No model tools or generic write RPC are added to the catalog.
use super::{Operations, decode, string};
use mijia_rules::{GraphId, revision::Base, same_value, text::Context};
use mijia_service::{
    Error, Result,
    inventory::graph_list,
    plan::{Edit, Intent},
    ports::{EditorMethod, HubReader, ReadMethod},
    query,
};
use serde_json::{Value, json};

impl Operations {
    pub(crate) async fn editor(&self, method: &str, mut payload: Value) -> Result<Value> {
        if !payload.is_object() {
            return Err(Error::Invalid("editor parameters"));
        }
        let active = self.connected()?;
        let hub = active.inventory.lease().hub.as_ref();
        if method == "getGraph" {
            let id = string(&payload, "id")?.parse::<GraphId>()?;
            let graph = query::graph(hub, &id).await?;
            let rev = graph.revisions()?;
            let mut value = graph.into_raw();
            value["revision"] = json!({"baseHash":rev.hash,"baseLayoutHash":rev.layout_hash});
            return Ok(value);
        }
        if let Ok(read) = serde_json::from_value::<ReadMethod>(json!(method)) {
            if read == ReadMethod::GetApiList {
                return Err(Error::Invalid("editor method"));
            }
            let mut data = hub
                .read(read, payload, std::time::Duration::from_secs(30))
                .await?;
            if read == ReadMethod::GetDevList && data.is_object() {
                data.as_object_mut().unwrap().remove("automation");
                if self
                    .automation
                    .settings
                    .as_ref()
                    .is_some_and(|s| s.0.is_some())
                {
                    let info = self.automation_status().await?;
                    data["automation"] = json!({"mode":info["mode"],"rules":info["rules"],"presets":info["presets"]});
                }
            }
            return Ok(data);
        }
        if matches!(method, "createVar" | "deleteVar" | "setVarValue") {
            let tool = match method {
                "createVar" => {
                    if let Some(label) = payload["userData"]["name"].as_str().map(str::to_owned) {
                        payload["name"] = json!(label);
                    }
                    "mijia_create_variable"
                }
                "setVarValue" => "mijia_set_variable",
                _ => "mijia_delete_variable",
            };
            // Coordinator::delete already removes the whole local scope and
            // checks references under the same write lock as the graph.
            if method == "deleteVar" && payload["all"] == true {
                return Err(Error::Invalid("expected an individual variable"));
            }
            let request = super::write::variable(tool, payload)?;
            return active
                .writer
                .execute(&request, &Context::empty("global".parse()?), false)
                .await;
        }
        if let Ok(op) = serde_json::from_value::<EditorMethod>(json!(method)) {
            return active.writer.editor_operation(op, &payload).await;
        }
        if !matches!(method, "setGraph" | "changeGraphConfig" | "deleteGraph") {
            return Err(Error::Invalid("editor method"));
        }
        let id = string(&payload, "id")?.parse::<GraphId>()?;
        let base = if let Some(v) = payload.get("base").filter(|v| !v.is_null()) {
            let base: Base = decode(v.clone(), "graph revision")?;
            if base.base_layout_hash.is_none() {
                return Err(Error::Invalid("layout revision"));
            }
            Some(base)
        } else {
            None
        };
        let request = match method {
            "deleteGraph" => Intent::Existing {
                id: id.clone(),
                base: base.ok_or(Error::Invalid("graph revision"))?,
                edit: Edit::Delete,
            },
            "changeGraphConfig" => {
                if base.is_none() {
                    return Err(Error::Invalid("graph revision"));
                }
                Intent::Canvas {
                    id: id.clone(),
                    cfg: payload["cfg"].take(),
                    base,
                    nodes: None,
                    variables: vec![],
                }
            }
            "setGraph" => Intent::Canvas {
                id: id.clone(),
                cfg: payload["cfg"].take(),
                base,
                nodes: Some(decode(payload["nodes"].take(), "editor cards")?),
                variables: decode(
                    payload
                        .get("variables")
                        .cloned()
                        .unwrap_or_else(|| json!([])),
                    "editor variables",
                )?,
            },
            _ => unreachable!(),
        };
        let ctx = active.context(&id, "", &[]).await?;
        let result = active.writer.execute(&request, &ctx, false).await?;
        let cfg = match &request {
            Intent::Canvas { cfg, .. } => Some(cfg),
            _ => None, // deleteGraph
        };
        readback(hub, &id, cfg, &result)
            .await
            .map_err(|_| Error::Unknown(method.to_owned()))
    }
}

// An acknowledged write returns the planned revisions. Verify the actual
// graph before giving the canvas its next base. A failed read must not
// trigger a second write.
async fn readback(
    hub: &dyn HubReader,
    id: &GraphId,
    cfg: Option<&Value>,
    receipt: &Value,
) -> Result<Value> {
    let Some(cfg) = cfg else {
        if graph_list(hub)
            .await?
            .iter()
            .any(|row| row["id"] == id.as_str())
        {
            return Err(Error::Conflict("deleted graph still present"));
        }
        return Ok(json!({"deleted":true}));
    };
    let graph = query::graph(hub, id).await?;
    let revision = graph.revisions()?;
    let actual = &graph.raw()["cfg"];
    // Revisions cover cards and layout. Name, enablement and labels are
    // separate metadata. The coordinator stamps lastUpdateTime itself.
    if receipt["hash"] != revision.hash.as_str()
        || receipt["layoutHash"] != revision.layout_hash.as_str()
        || receipt["name"] != graph.name()
        || receipt["enable"] != graph.enabled()
        || cfg["uiType"]
            .as_str()
            .is_some_and(|v| actual["uiType"] != v)
        || cfg["userData"].as_object().is_some_and(|fields| {
            fields.iter().any(|(key, value)| {
                key != "lastUpdateTime" && !same_value(&actual["userData"][key], value)
            })
        })
    {
        return Err(Error::Conflict("saved graph differs from receipt"));
    }
    Ok(json!({"baseHash":revision.hash,"baseLayoutHash":revision.layout_hash}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mijia_service::ports::Operation;

    struct Snapshot(Value, Value);

    impl HubReader for Snapshot {
        fn read(
            &self,
            method: ReadMethod,
            _: Value,
            _: std::time::Duration,
        ) -> Operation<'_, Value> {
            Box::pin(async move {
                match method {
                    ReadMethod::GetGraphList => Ok(self.0.clone()),
                    ReadMethod::GetGraph => Ok(self.1.clone()),
                    _ => panic!("unexpected request"),
                }
            })
        }
    }

    #[tokio::test]
    async fn save_confirms_actual_cards_layout_and_metadata() {
        let id = "demo".parse::<GraphId>().unwrap();
        let cfg = json!({"id":id,"enable":true,"userData":{"name":"Rule","tags":["A"],"lastUpdateTime":1}});
        let mut hub = Snapshot(
            json!([cfg]),
            json!({"nodes":[{"id":"a","type":"timer","cfg":{"pos":{"x":1,"y":2}}}]}),
        );
        let rev = query::graph(&hub, &id).await.unwrap().revisions().unwrap();
        let receipt =
            json!({"hash":rev.hash,"layoutHash":rev.layout_hash,"name":"Rule","enable":true});
        hub.0[0]["userData"]["lastUpdateTime"] = json!(2);
        let read = async |hub: &Snapshot| readback(hub, &id, Some(&cfg), &receipt).await;
        assert_eq!(
            read(&hub).await.unwrap(),
            json!({"baseHash":rev.hash,"baseLayoutHash":rev.layout_hash})
        );
        for (path, value) in [
            ("/0/enable", json!(false)),
            ("/0/userData/name", json!("Old")),
            ("/0/userData/tags", json!([])),
        ] {
            let mut stale = Snapshot(hub.0.clone(), hub.1.clone());
            *stale.0.pointer_mut(path).unwrap() = value;
            assert!(read(&stale).await.is_err());
        }
        hub.1["nodes"][0]["cfg"]["pos"]["x"] = json!(99);
        assert!(read(&hub).await.is_err());
        hub.1["nodes"] = json!([]);
        assert!(read(&hub).await.is_err());
    }

    #[tokio::test]
    async fn delete_requires_a_valid_directory_without_that_rule() {
        let id = "demo".parse::<GraphId>().unwrap();
        for list in [json!([{"id":"demo"}]), json!([{}]), Value::Null] {
            let hub = Snapshot(list, Value::Null);
            assert!(readback(&hub, &id, None, &Value::Null).await.is_err());
        }
        let hub = Snapshot(json!([{"id":"other"}]), Value::Null);
        assert_eq!(
            readback(&hub, &id, None, &Value::Null).await.unwrap(),
            json!({"deleted":true})
        );
    }
}
