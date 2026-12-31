use mijia_rules::language::msg;
use mijia_rules::{
    GraphId, Scope, VariableId,
    revision::Base,
    text::{self, Context},
};
use mijia_service::{
    Error, Result,
    plan::{Declaration, Edit, Intent, Patch, VariableEdit},
    query,
};
use serde_json::{Value, json};
use uuid::Uuid;

use super::{Operations, array, decode, string};

pub(super) fn variable(name: &str, mut args: Value) -> Result<Intent> {
    let scope = string(&args, "scope")?.parse::<Scope>()?;
    let id = string(&args, "id")?.parse::<VariableId>()?;
    let edit = match name {
        "mijia_create_variable" => {
            if args["type"] == "number"
                && let Some(text) = args["value"].as_str()
            {
                let number = text
                    .trim()
                    .parse::<f64>()
                    .ok()
                    .filter(|n| n.is_finite())
                    .ok_or(Error::Invalid("numeric variable value"))?;
                args["value"] = json!(number);
            }
            if scope.as_str() == "rule" {
                return Err(Error::Invalid("explicit local scope required"));
            }
            VariableEdit::Create(decode(args, "variable")?)
        }
        "mijia_set_variable" => VariableEdit::Set {
            scope,
            id,
            value: args["value"].take(),
        },
        "mijia_delete_variable" => VariableEdit::Delete { scope, id },
        _ => return Err(Error::Invalid("variable operation")),
    };
    Ok(Intent::Variable(edit))
}

fn existing(name: &str, id: GraphId, mut args: Value) -> Result<Intent> {
    let base: Base = decode(args.clone(), "baseHash or baseLayoutHash")?;
    let edit = match name {
        "mijia_patch_graph" => {
            let fields = args.as_object_mut().ok_or(Error::Invalid("patch"))?;
            for key in ["id", "baseHash", "baseLayoutHash", "verifyLayout", "dryRun"] {
                fields.shift_remove(key);
            }
            Edit::Patch(Box::new(decode::<Patch>(args, "patch")?))
        }
        "mijia_put_graph_text" => Edit::Text {
            text: string(&args, "text")?.to_owned(),
            layout: decode(
                args.get("layout").cloned().unwrap_or_else(|| json!({})),
                "layout",
            )?,
        },
        "mijia_update_graph" => Edit::Replace {
            nodes: args["nodes"].as_array().cloned(),
            name: args["name"].as_str().map(str::to_owned),
            enable: args["enable"].as_bool(),
        },
        "mijia_toggle_graph" => {
            Edit::Toggle(args["enable"].as_bool().ok_or(Error::Invalid("enable"))?)
        }
        "mijia_delete_graph" => Edit::Delete,
        _ => return Err(Error::Invalid("rule operation")),
    };
    Ok(Intent::Existing { id, base, edit })
}

impl Operations {
    pub(super) async fn draft(&self, name: &str, args: &Value) -> Result<Value> {
        if name == "mijia_graph_draft_begin" {
            let id = self
                .drafts
                .begin(
                    string(args, "name")?.to_owned(),
                    args["enable"].as_bool().unwrap_or(true),
                    array(args, "variables"),
                )
                .await?;
            return Ok(
                json!({"draftId":id,"nodeCount":0,"message":msg("草稿已创建，请分块追加节点", "Draft created. Append nodes in batches.")}),
            );
        }
        let id = string(args, "draftId")?
            .parse::<Uuid>()
            .map_err(|_| Error::Invalid("draft ID"))?;
        match name {
            "mijia_graph_draft_append" => self.drafts.append(id, array(args, "nodes")).await,
            "mijia_graph_draft_status" => self.drafts.status(id).await,
            "mijia_graph_draft_edit" => {
                self.drafts
                    .edit(
                        id,
                        array(args, "upsert"),
                        query::strings(&args["removeIds"])?,
                    )
                    .await
            }
            "mijia_graph_draft_discard" => {
                Ok(json!({"draftId":id,"discarded":self.drafts.discard(id).await?}))
            }
            "mijia_graph_draft_commit" => {
                self.connected()?
                    .writer
                    .draft(&self.drafts, id, Default::default())
                    .await
            }
            _ => Err(Error::Invalid("draft operation")),
        }
    }

    pub(super) async fn write(&self, name: &str, args: Value) -> Result<Value> {
        let active = self.connected()?;
        if matches!(
            name,
            "mijia_create_variable" | "mijia_set_variable" | "mijia_delete_variable"
        ) {
            let intent = variable(name, args)?;
            return active
                .writer
                .execute(&intent, &Context::empty("global".parse()?), false)
                .await;
        }
        let preview = args["dryRun"] == true;
        let verify = args["verifyLayout"] == true;
        let create = name == "mijia_create_graph";
        let id = if create {
            self.ids.graph_id()
        } else {
            string(&args, "id")?.parse::<GraphId>()?
        };
        let text = ["text", "add", "replace"]
            .iter()
            .filter_map(|key| args[key].as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let ctx = active.context(&id, &text, &[]).await?;
        let intent = if create {
            let mut vars = array(&args, "variables");
            let nodes = match (args["nodes"].as_array(), args["text"].as_str()) {
                (Some(nodes), None) => nodes.clone(),
                (None, Some(text)) => {
                    let parsed = text::parse(text, &ctx, &[])?;
                    vars.extend(parsed.variables);
                    parsed.nodes
                }
                _ => return Err(Error::Invalid("provide either text or nodes")),
            };
            Intent::Create {
                id: id.clone(),
                name: string(&args, "name")?.to_owned(),
                enable: args["enable"].as_bool().unwrap_or(true),
                nodes,
                variables: decode::<Vec<Declaration>>(Value::Array(vars), "variables")?,
            }
        } else {
            existing(name, id.clone(), args)?
        };
        let mut result = active.writer.execute(&intent, &ctx, preview).await?;
        if !preview && verify && result["layout"].is_object() {
            let saved = query::graph(active.inventory.lease().hub.as_ref(), &id).await;
            if let Some(rev) = saved.ok().and_then(|g| g.revisions().ok()) {
                result["layout"]["savedPositionsVerified"] =
                    json!(result["layoutHash"] == rev.layout_hash.as_str());
            }
        }
        let mut short = match name {
            "mijia_create_graph" => {
                json!({"graphId":id,"message":msg("规则已创建", "Rule created")})
            }
            "mijia_update_graph" => json!({"success":true}),
            "mijia_toggle_graph" => json!({"success":true,"id":id,"enable":result["enable"]}),
            _ => return Ok(result),
        };
        if let Some(warnings) = result.get("warnings") {
            short["warnings"] = warnings.clone();
        }
        Ok(short)
    }
}
