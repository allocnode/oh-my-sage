use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use mijia_rules::{GraphId, NodeId, VariableId, revision::canonical};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::{
    Error, Result,
    ports::{Clock, Document, HubIdentity, IdSource, Owner, State},
};

pub const TTL_MS: u64 = 30 * 60 * 1000;
const MAX_DRAFTS: usize = 20;
const MAX_BATCH: usize = 25;
const MAX_APPEND_BYTES: usize = 128 * 1024;
const MAX_NODES: usize = 500;
const MAX_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Building,
    Committing,
    Committed,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Draft {
    pub name: String,
    #[serde(default = "enabled")]
    pub enable: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variables: Vec<Value>,
    pub nodes: Vec<Value>,
    pub status: Status,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graph_id: Option<GraphId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hub: Option<HubIdentity>,
    pub updated_at: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub confirm_only: bool,
    #[serde(flatten)]
    extra: Map<String, Value>,
}

fn enabled() -> bool {
    true
}

fn stored(draft: &Draft) -> Result<Value> {
    serde_json::to_value(draft).map_err(|_| Error::Storage("invalid draft"))
}

fn node_id(node: &Value) -> Result<&str> {
    node["id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or(Error::Invalid("node ID"))
}

fn size(nodes: &[Value]) -> Result<usize> {
    serde_json::to_vec(nodes)
        .map(|bytes| bytes.len())
        .map_err(|_| Error::Invalid("node JSON"))
}

fn validate_batch(nodes: &[Value]) -> Result<()> {
    if nodes.len() > MAX_BATCH {
        return Err(Error::Invalid("batch exceeds 25 nodes"));
    }
    for node in nodes {
        NodeId::for_edit(node_id(node)?.to_owned())?;
        if node["type"].as_str().is_none_or(str::is_empty)
            || ["inputs", "props", "cfg", "outputs"]
                .iter()
                .any(|key| !node[key].is_object())
            || node["outputs"].as_object().is_some_and(|ports| {
                ports
                    .values()
                    .any(|v| v.as_array().is_none_or(|a| !a.iter().all(Value::is_string)))
            })
        {
            return Err(Error::Invalid("draft node shape"));
        }
    }
    Ok(())
}

impl Draft {
    fn check(&self) -> Result<()> {
        if self.name.trim().is_empty()
            || self.nodes.len() > MAX_NODES
            || size(&self.nodes)? > MAX_BYTES
        {
            return Err(Error::Invalid("draft name or size"));
        }
        if self.status != Status::Building
            && !self.graph_id.as_ref().is_some_and(GraphId::is_reservation)
        {
            return Err(Error::Storage("missing graph reservation"));
        }
        let mut seen = HashSet::new();
        for node in &self.nodes {
            if !node["type"].is_string() || !seen.insert(node_id(node)?) {
                return Err(Error::Invalid("invalid or duplicate draft node"));
            }
        }
        let mut variables = HashSet::new();
        for v in &self.variables {
            let id = v["id"]
                .as_str()
                .ok_or(Error::Invalid("variable ID"))?
                .parse::<VariableId>()?;
            let matched = match v["type"].as_str() {
                Some("number") => v["value"].is_number(),
                Some("string") => v["value"].is_string(),
                _ => false,
            };
            if !matched
                || !variables.insert(id)
                || v.get("name")
                    .is_some_and(|s| s.as_str().is_none_or(|s| s.trim().is_empty()))
            {
                return Err(Error::Invalid("invalid or duplicate variable declaration"));
            }
        }
        Ok(())
    }

    fn summary(&self, id: Uuid) -> Value {
        let mut value = json!({"draftId":id,"status":self.status,"name":self.name,"nodeCount":self.nodes.len(),
            "nodeIds":self.nodes.iter().map(|n| &n["id"]).collect::<Vec<_>>(),"updatedAt":self.updated_at,"expiresAt":self.updated_at.saturating_add(TTL_MS)});
        if let Some(graph) = &self.graph_id {
            value["graphId"] = json!(graph);
        }
        value
    }
}

pub(crate) fn expired(record: &Value, now: u64) -> bool {
    record["updatedAt"]
        .as_u64()
        .is_some_and(|at| at.saturating_add(TTL_MS) < now)
}

fn load(value: &Value, key: &str, now: u64) -> Result<Draft> {
    let raw = value
        .get(key)
        .ok_or(Error::Unavailable("draft missing or expired"))?;
    let draft: Draft =
        serde_json::from_value(raw.clone()).map_err(|_| Error::Storage("unreadable draft"))?;
    if draft.updated_at.saturating_add(TTL_MS) < now {
        return Err(Error::Unavailable("draft expired"));
    }
    draft.check()?;
    Ok(draft)
}

#[derive(Clone)]
pub struct Drafts {
    state: Arc<dyn State>,
    clock: Arc<dyn Clock>,
    ids: Arc<dyn IdSource>,
}

pub enum Reservation {
    Saved(GraphId),
    Active(Box<Commit>),
}

/// The guard spans the complete asynchronous submission. A dropped future
/// leaves a durable `committing` record, never an editable duplicate.
pub struct Commit {
    _owner: Box<dyn Owner>,
    id: Uuid,
    graph_id: GraphId,
    pub draft: Draft,
    pub recovering: bool,
}

impl Commit {
    pub fn graph_id(&self) -> &GraphId {
        &self.graph_id
    }
}

impl Drafts {
    pub fn new(state: Arc<dyn State>, clock: Arc<dyn Clock>, ids: Arc<dyn IdSource>) -> Self {
        Self { state, clock, ids }
    }

    pub async fn begin(&self, name: String, enable: bool, variables: Vec<Value>) -> Result<Uuid> {
        let id = self.ids.draft_id();
        let now = self.clock.millis();
        let mut draft = Draft {
            name,
            enable,
            variables: Vec::new(),
            nodes: Vec::new(),
            status: Status::Building,
            updated_at: now,
            graph_id: None,
            hub: None,
            confirm_only: false,
            extra: Map::new(),
        };
        for variable in variables {
            let mut allowed = Map::new();
            for key in ["id", "type", "value", "name"] {
                if let Some(v) = variable.get(key) {
                    allowed.insert(key.to_owned(), v.clone());
                }
            }
            draft.variables.push(Value::Object(allowed));
        }
        draft.check()?;
        self.state
            .update(
                Document::Drafts,
                Box::new(move |doc| {
                    let records = doc
                        .as_object_mut()
                        .ok_or(Error::Storage("invalid draft store"))?;
                    records.retain(|_, d| !expired(d, now));
                    if records.len() >= MAX_DRAFTS {
                        return Err(Error::Busy("draft limit reached"));
                    }
                    if records.contains_key(&id.to_string()) {
                        return Err(Error::Conflict("draft ID collision"));
                    }
                    records.insert(id.to_string(), stored(&draft)?);
                    Ok(Value::Null)
                }),
            )
            .await?;
        Ok(id)
    }

    pub async fn status(&self, id: Uuid) -> Result<Value> {
        let state = self.state.read(Document::Drafts).await?;
        Ok(load(&state, &id.to_string(), self.clock.millis())?.summary(id))
    }

    async fn modify(
        &self,
        id: Uuid,
        edit: impl FnOnce(&mut Draft) -> Result<Option<usize>> + Send + 'static,
    ) -> Result<Value> {
        let clock = self.clock.clone();
        self.state
            .update(
                Document::Drafts,
                Box::new(move |doc| {
                    let now = clock.millis();
                    let key = id.to_string();
                    let mut draft = load(doc, &key, now)?;
                    if draft.status != Status::Building {
                        return Err(Error::Conflict("draft is no longer editable"));
                    }
                    let appended = edit(&mut draft)?;
                    draft.updated_at = now;
                    draft.check()?;
                    doc[key] = stored(&draft)?;
                    Ok(match appended {
                        Some(n) => json!({"draftId":id,"nodeCount":draft.nodes.len(),"appended":n}),
                        None => draft.summary(id),
                    })
                }),
            )
            .await
    }

    pub async fn append(&self, id: Uuid, nodes: Vec<Value>) -> Result<Value> {
        validate_batch(&nodes)?;
        if nodes.is_empty() || size(&nodes)? > MAX_APPEND_BYTES {
            return Err(Error::Invalid("empty or oversized append"));
        }
        self.modify(id, move |draft| {
            let start = draft.nodes.len();
            let mut index = HashMap::new();
            for (i, node) in draft.nodes.iter().enumerate() {
                index.insert(node_id(node)?.to_owned(), i);
            }
            for item in nodes {
                let key = node_id(&item)?;
                if let Some(&i) = index.get(key) {
                    let old = canonical(&draft.nodes[i])
                        .map_err(|_| Error::Invalid("invalid draft node"))?;
                    if old != canonical(&item).map_err(|_| Error::Invalid("invalid draft node"))? {
                        return Err(Error::Conflict("duplicate node differs"));
                    }
                } else {
                    index.insert(key.to_owned(), draft.nodes.len());
                    draft.nodes.push(item);
                }
            }
            Ok(Some(draft.nodes.len() - start))
        })
        .await
    }

    pub async fn edit(
        &self,
        id: Uuid,
        upsert: Vec<Value>,
        remove_ids: Vec<String>,
    ) -> Result<Value> {
        validate_batch(&upsert)?;
        if remove_ids.len() > MAX_BATCH {
            return Err(Error::Invalid("removal batch exceeds 25 nodes"));
        }
        self.modify(id, move |draft| {
            draft
                .nodes
                .retain(|n| !remove_ids.iter().any(|id| &n["id"] == id));
            let mut seen = HashSet::new();
            for node in upsert {
                let key = node_id(&node)?;
                if !seen.insert(key.to_owned()) {
                    return Err(Error::Invalid("duplicate edit ID"));
                }
                if let Some(existing) = draft.nodes.iter_mut().find(|n| n["id"] == key) {
                    *existing = node;
                } else {
                    draft.nodes.push(node);
                }
            }
            Ok(None)
        })
        .await
    }

    pub async fn discard(&self, id: Uuid) -> Result<bool> {
        let result = self
            .state
            .update(
                Document::Drafts,
                Box::new(move |doc| {
                    let records = doc
                        .as_object_mut()
                        .ok_or(Error::Storage("invalid draft store"))?;
                    Ok(Value::Bool(records.shift_remove(&id.to_string()).is_some()))
                }),
            )
            .await?;
        Ok(result == true)
    }

    pub async fn reserve(&self, id: Uuid) -> Result<Reservation> {
        self.reserve_for(id, None).await
    }

    pub(crate) async fn reserve_for(
        &self,
        id: Uuid,
        hub: Option<HubIdentity>,
    ) -> Result<Reservation> {
        let owner = self.state.claim(id).await?;
        let clock = self.clock.clone();
        let ids = self.ids.clone();
        let result = self
            .state
            .update(
                Document::Drafts,
                Box::new(move |doc| {
                    let now = clock.millis();
                    let key = id.to_string();
                    let mut draft = load(doc, &key, now)?;
                    let recovering = draft.status == Status::Committing;
                    if draft.status != Status::Building && draft.hub != hub {
                        return Err(Error::Conflict(
                            "original hub identity is missing or differs",
                        ));
                    }
                    if draft.status == Status::Building {
                        if draft.nodes.is_empty() {
                            return Err(Error::Invalid("draft has no nodes"));
                        }
                        draft.graph_id = Some(ids.graph_id());
                        draft.hub = hub;
                        draft.status = Status::Committing;
                        draft.confirm_only = true;
                        draft.updated_at = now;
                        draft.check()?;
                        doc[&key] = stored(&draft)?;
                    }
                    Ok(json!({"recovering":recovering,"draft":doc[&key]}))
                }),
            )
            .await?;
        let draft: Draft = serde_json::from_value(result["draft"].clone())
            .map_err(|_| Error::Storage("invalid reservation"))?;
        let graph_id = draft
            .graph_id
            .clone()
            .ok_or(Error::Storage("lost graph ID"))?;
        if draft.status == Status::Committed {
            return Ok(Reservation::Saved(graph_id));
        }
        Ok(Reservation::Active(Box::new(Commit {
            _owner: owner,
            id,
            graph_id,
            draft,
            recovering: result["recovering"] == true,
        })))
    }

    /// Call only after confirmation or a definite rejection before any effect.
    /// Unknown outcomes leave the record reserved. A missing draft is not revived.
    pub async fn finish(&self, commit: Commit, saved: bool) -> Result<bool> {
        if commit.recovering && !saved {
            return Err(Error::Conflict("unresolved draft reservation"));
        }
        let clock = self.clock.clone();
        let key = commit.id.to_string();
        let owner = commit._owner;
        let result = self
            .state
            .update(
                Document::Drafts,
                Box::new(move |doc| {
                    let now = clock.millis();
                    let Some(record) = doc.get(&key) else {
                        return Ok(Value::Bool(false));
                    };
                    if expired(record, now) {
                        return Ok(Value::Bool(false));
                    }
                    let mut draft = load(doc, &key, now)?;
                    if draft.status != Status::Committing
                        || draft.graph_id.as_ref() != Some(&commit.graph_id)
                    {
                        return Err(Error::Conflict("draft owner changed"));
                    }
                    draft.status = if saved {
                        Status::Committed
                    } else {
                        Status::Building
                    };
                    if !saved {
                        draft.graph_id = None;
                        draft.hub = None;
                    }
                    draft.confirm_only = false;
                    draft.updated_at = now;
                    doc[key] = stored(&draft)?;
                    Ok(Value::Bool(true))
                }),
            )
            .await?;
        drop(owner);
        Ok(result == true)
    }
}
