//! Durable evidence contains only stable identifiers, operation kinds and
//! digests. A record can be confirmed through reads; it cannot replay an RPC.
use std::{collections::HashSet, sync::Arc};

use mijia_rules::{
    GraphId, Scope, VariableId, model::Graph, revision::canonical, validation::references,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{
    Error, Result,
    inventory::{READ_TIMEOUT, graph_list},
    ports::{Document, Hub, HubIdentity, ReadMethod, State, WriteMethod},
    query,
};

type DigestBytes = [u8; 32];

fn digest(value: &Value) -> Result<DigestBytes> {
    Ok(Sha256::digest(canonical(value)?.as_bytes()).into())
}

pub(super) fn graph_digest(graph: &Graph) -> Result<DigestBytes> {
    let mut value = graph.raw().clone();
    value["cfg"]["userData"]
        .as_object_mut()
        .ok_or(Error::Protocol("graph metadata"))?
        .shift_remove("lastUpdateTime");
    digest(&value)
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum Resource {
    Rule(GraphId),
    Variable(Scope, VariableId),
    Scope(Scope),
    Creation(DigestBytes),
}

impl Resource {
    pub(super) fn variable(value: &Value) -> Result<Self> {
        Ok(Self::Variable(
            value["scope"]
                .as_str()
                .ok_or(Error::Invalid("variable scope"))?
                .parse()?,
            value["id"]
                .as_str()
                .ok_or(Error::Invalid("variable ID"))?
                .parse()?,
        ))
    }
    pub(super) fn overlaps(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Scope(a), Self::Variable(b, _)) | (Self::Variable(b, _), Self::Scope(a)) => {
                a == b
            }
            (Self::Rule(id), Self::Scope(scope)) | (Self::Scope(scope), Self::Rule(id)) => {
                id.scope() == *scope
            }
            (Self::Rule(id), Self::Variable(scope, _))
            | (Self::Variable(scope, _), Self::Rule(id)) => id.scope() == *scope,
            _ => self == other,
        }
    }
    pub(super) fn label(&self) -> String {
        match self {
            Self::Rule(id) => format!("rule {id}"),
            Self::Variable(scope, id) => format!("{scope}/{id}"),
            Self::Scope(scope) => scope.to_string(),
            Self::Creation(_) => "new rule".into(),
        }
    }
}

pub(super) fn resources(graph: &Graph) -> Result<Vec<Resource>> {
    // 与删除前的 mentions_variable 一致，扩展字段也可能引用变量。
    // 对未知结构仅保留可识别的依赖，不推断其类型或归属。
    fn collect(value: &Value, keys: &mut Vec<Resource>) {
        match value {
            Value::Object(fields) => {
                if let Ok(key) = Resource::variable(value) {
                    keys.push(key);
                }
                for item in fields.values() {
                    collect(item, keys);
                }
            }
            Value::Array(items) => {
                for item in items {
                    collect(item, keys);
                }
            }
            _ => {}
        }
    }
    let mut keys = vec![Resource::Rule(graph.id().parse()?)];
    for reference in references(graph.nodes()) {
        keys.push(Resource::Variable(
            reference.scope.parse()?,
            reference.id.parse()?,
        ));
    }
    for node in graph.nodes() {
        collect(&node["props"], &mut keys);
    }
    let mut seen = HashSet::new();
    keys.retain(|key| seen.insert(key.clone()));
    Ok(keys)
}

pub(super) fn create_key(graph: &Graph) -> Result<Resource> {
    // Generated IDs and clock values differ across attempts. A matching
    // submission must not allocate a second rule during reconciliation.
    let mut nodes = graph.nodes().to_vec();
    let local = format!("R{}", graph.id());
    fn rewrite(v: &mut Value, local: &str) {
        match v {
            Value::Object(m) => {
                for (key, value) in m {
                    if key == "scope" && value == local {
                        *value = json!("rule");
                    } else {
                        rewrite(value, local);
                    }
                }
            }
            Value::Array(a) => {
                for item in a {
                    rewrite(item, local);
                }
            }
            _ => (),
        }
    }
    for node in &mut nodes {
        rewrite(node, &local);
    }
    Ok(Resource::Creation(digest(&json!([
        graph.name(),
        graph.enabled(),
        nodes
    ]))?))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum Expected {
    Graph {
        id: GraphId,
        digest: DigestBytes,
        variables: Vec<(Scope, VariableId, String)>,
    },
    AbsentGraph(GraphId),
    Variable {
        scope: Scope,
        id: VariableId,
        digest: DigestBytes,
        value_only: bool,
    },
    AbsentVariable(Scope, VariableId),
    EmptyScope(Scope),
}

impl Expected {
    pub(super) fn graph(
        graph: &Graph,
        variables: Vec<(Scope, VariableId, String)>,
    ) -> Result<Self> {
        Ok(Self::Graph {
            id: graph.id().parse()?,
            digest: graph_digest(graph)?,
            variables,
        })
    }
    pub(super) fn variable(method: WriteMethod, body: &Value) -> Result<Self> {
        let Resource::Variable(scope, id) = Resource::variable(body)? else {
            unreachable!()
        };
        match method {
            WriteMethod::DeleteVariable => Ok(Self::AbsentVariable(scope, id)),
            WriteMethod::CreateVariable | WriteMethod::SetVariable => {
                let value_only = method == WriteMethod::SetVariable;
                Ok(Self::Variable {
                    scope,
                    id,
                    digest: variable_digest(body, value_only)?,
                    value_only,
                })
            }
            _ => Err(Error::Invalid("unexpected variable method")),
        }
    }
    fn target(&self) -> Resource {
        match self {
            Self::Graph { id, .. } | Self::AbsentGraph(id) => Resource::Rule(id.clone()),
            Self::Variable { scope, id, .. } | Self::AbsentVariable(scope, id) => {
                Resource::Variable(scope.clone(), id.clone())
            }
            Self::EmptyScope(scope) => Resource::Scope(scope.clone()),
        }
    }
    pub(super) fn is_save_of(&self, id: &GraphId, expected: DigestBytes) -> bool {
        matches!(self,Self::Graph{id:target,digest,..} if target==id && *digest==expected)
    }
    pub(super) async fn matches(&self, hub: &dyn Hub) -> Result<bool> {
        match self {
            Self::Graph {
                id,
                digest,
                variables,
            } => {
                let graph = query::graph(hub, id).await?;
                if graph_digest(&graph)? != *digest {
                    return Ok(false);
                }
                // Metadata-only edits need no model lookup. If their receipt
                // goes missing, still confirm every reference on the saved graph.
                let refs = references(graph.nodes());
                let scopes: HashSet<_> = variables
                    .iter()
                    .map(|(scope, _, _)| scope.as_str())
                    .chain(refs.iter().map(|r| r.scope))
                    .collect();
                for scope in scopes {
                    let table = query::variable_list(hub, scope).await?;
                    if variables
                        .iter()
                        .filter(|(s, _, _)| s.as_str() == scope)
                        .any(|(_, id, kind)| {
                            !table
                                .iter()
                                .any(|v| v["id"] == id.as_str() && v["type"] == *kind)
                        })
                    {
                        return Ok(false);
                    }
                    if refs.iter().filter(|r| r.scope == scope).any(|r| {
                        !table.iter().any(|v| {
                            v["id"] == r.id && r.expected.is_none_or(|kind| v["type"] == kind)
                        })
                    }) {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            Self::AbsentGraph(id) => Ok(!graph_list(hub)
                .await?
                .iter()
                .any(|g| g["id"] == id.as_str())),
            Self::Variable {
                scope,
                id,
                digest,
                value_only,
            } => {
                if *value_only {
                    let item = hub
                        .read(
                            ReadMethod::GetVarValue,
                            json!({"scope":scope,"id":id}),
                            READ_TIMEOUT,
                        )
                        .await?;
                    return matches_variable_value(&item, scope, id, digest);
                }
                let table = query::variable_list(hub, scope.as_str()).await?;
                let Some(item) = table.iter().find(|v| v["id"] == id.as_str()) else {
                    return Ok(false);
                };
                Ok(variable_digest(item, *value_only)? == *digest)
            }
            Self::AbsentVariable(scope, id) => Ok(!query::variable_list(hub, scope.as_str())
                .await?
                .iter()
                .any(|v| v["id"] == id.as_str())),
            Self::EmptyScope(scope) => Ok(!scope_list(hub).await?.contains(scope.as_str())
                || query::variable_list(hub, scope.as_str()).await?.is_empty()),
        }
    }
}

fn matches_variable_value(
    item: &Value,
    scope: &Scope,
    id: &VariableId,
    digest: &DigestBytes,
) -> Result<bool> {
    // 旧版只返回 value。若回执带有标识，必须与原写入目标一致。
    Ok(item.get("id").is_none_or(|key| key == id.as_str())
        && item.get("scope").is_none_or(|s| s == scope.as_str())
        && item.get("value").is_some()
        && variable_digest(item, true)? == *digest)
}

#[test]
fn value_recovery_rejects_a_matching_value_from_a_different_target() {
    let scope = "global".parse().unwrap();
    let id = "v".parse().unwrap();
    let digest = variable_digest(&json!({"value":1}), true).unwrap();
    let matches = |item: Value| matches_variable_value(&item, &scope, &id, &digest).unwrap();
    assert!(matches(json!({"value":1})));
    assert!(matches(json!({"scope":"global","id":"v","value":1})));
    assert!(!matches(json!({"scope":"Rdemo","id":"v","value":1})));
    assert!(!matches(json!({"scope":"global","id":"other","value":1})));
    assert!(!matches(json!({"scope":"global","id":"v"})));
}

fn variable_digest(value: &Value, value_only: bool) -> Result<DigestBytes> {
    if value_only {
        return digest(&value["value"]);
    }
    digest(&json!([
        value["type"],
        value["value"],
        value["userData"]["name"]
    ]))
}

pub(super) async fn scope_list(hub: &dyn Hub) -> Result<HashSet<String>> {
    let value = hub
        .read(ReadMethod::GetVarScopeList, json!({}), READ_TIMEOUT)
        .await?;
    let scopes = value.get("scopes").unwrap_or(&value);
    if !scopes.is_array() {
        return Err(Error::Protocol("missing variable scopes"));
    }
    let list = query::strings(scopes)?;
    if list.iter().any(|scope| scope.trim().is_empty()) {
        return Err(Error::Protocol("empty scope"));
    }
    Ok(list.into_iter().collect())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Record {
    pub operation: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft: Option<Uuid>,
    pub hub: HubIdentity,
    pub method: WriteMethod,
    pub resources: Vec<Resource>,
    pub expected: Expected,
    pub acknowledged: Vec<Resource>,
    pub terminal: bool,
    pub confirmed: bool,
}

impl Record {
    pub fn validate(&self) -> Result<()> {
        use WriteMethod::*;
        let valid = matches!(
            (self.method, &self.expected),
            (SaveGraph | ChangeGraphConfig, Expected::Graph { .. })
                | (DeleteGraph, Expected::AbsentGraph(_))
                | (
                    CreateVariable,
                    Expected::Variable {
                        value_only: false,
                        ..
                    }
                )
                | (
                    SetVariable,
                    Expected::Variable {
                        value_only: true,
                        ..
                    }
                )
                | (
                    DeleteVariable,
                    Expected::AbsentVariable(..) | Expected::EmptyScope(_)
                )
        );
        if !valid
            || !self.resources.contains(&self.expected.target())
            || self.acknowledged.iter().any(|key| {
                !matches!(key, Resource::Rule(_) | Resource::Variable(..))
                    || !self.resources.contains(key)
            })
        {
            return Err(Error::Storage("inconsistent recovery record"));
        }
        if let Expected::Graph { variables, .. } = &self.expected {
            for (scope, id, kind) in variables {
                if !matches!(kind.as_str(), "number" | "string")
                    || !self
                        .resources
                        .contains(&Resource::Variable(scope.clone(), id.clone()))
                {
                    return Err(Error::Storage("invalid recovery dependency"));
                }
            }
        }
        Ok(())
    }

    pub(super) fn checkpoint(mut self, acknowledged: bool) -> Self {
        let target = self.expected.target();
        match self.method {
            WriteMethod::CreateVariable | WriteMethod::SaveGraph
                if acknowledged && !self.terminal =>
            {
                self.acknowledged.push(target)
            }
            WriteMethod::DeleteVariable | WriteMethod::DeleteGraph => {
                self.acknowledged.retain(|key| key != &target)
            }
            _ => (),
        }
        self.confirmed = true;
        self
    }

    pub(super) fn deleted_rule(&self) -> Option<&GraphId> {
        let Expected::AbsentGraph(id) = &self.expected else {
            return None;
        };
        (!self.terminal
            && self.draft.is_none()
            && self.acknowledged.is_empty()
            && self.resources.contains(&Resource::Scope(id.scope()))
            && !self
                .resources
                .iter()
                .any(|r| matches!(r, Resource::Creation(_))))
        .then_some(id)
    }

    pub(super) fn review_key(&self, variables: &[String]) -> Result<String> {
        Ok(format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(&(self, variables))
                    .map_err(|_| Error::Protocol("checkpoint"))?
            )
        ))
    }

    pub fn description(&self) -> String {
        let draft = self
            .draft
            .map(|id| format!("draft {id}, "))
            .unwrap_or_default();
        let resources = self
            .resources
            .iter()
            .map(Resource::label)
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "{:?} {} ({}; {draft}{resources})",
            self.method,
            self.expected.target().label(),
            self.operation
        )
    }
    pub(super) fn overlaps(&self, keys: &[Resource]) -> bool {
        self.resources
            .iter()
            .any(|key| keys.iter().any(|other| key.overlaps(other)))
    }
}

#[derive(Clone)]
pub(super) struct Journal(pub Arc<dyn State>);

impl Journal {
    pub(super) async fn pending(&self, hub: HubIdentity) -> Result<Vec<Record>> {
        let doc = self.0.read(Document::Pending).await?;
        let entries = doc.as_object().ok_or(Error::Storage("malformed journal"))?;
        let mut records = vec![];
        for (key, value) in entries {
            let record: Record = serde_json::from_value(value.clone())
                .map_err(|_| Error::Storage("malformed pending operation"))?;
            record.validate()?;
            if record.operation.to_string() != *key {
                return Err(Error::Storage("invalid journal key"));
            }
            if record.hub == hub {
                records.push(record);
            }
        }
        Ok(records)
    }

    pub(super) async fn reserve(&self, record: &Record, previous: Option<&Record>) -> Result<()> {
        record.validate()?;
        let record = record.clone();
        let previous = previous.map(|prior| json!(prior));
        self.0
            .update(
                Document::Pending,
                Box::new(move |doc| {
                    let entries = doc
                        .as_object_mut()
                        .ok_or(Error::Storage("malformed journal"))?;
                    let key = record.operation.to_string();
                    if entries.get(&key) != previous.as_ref() {
                        return Err(Error::Conflict("operation owner changed"));
                    }
                    for (saved_key, value) in entries.iter() {
                        let prior: Record = serde_json::from_value(value.clone())
                            .map_err(|_| Error::Storage("corrupt record"))?;
                        prior.validate()?;
                        if prior.operation.to_string() != *saved_key {
                            return Err(Error::Storage("invalid journal key"));
                        }
                        if prior.operation == record.operation {
                            continue;
                        }
                        if prior.hub == record.hub && prior.overlaps(&record.resources) {
                            return Err(Error::Blocked(prior.description()));
                        }
                    }
                    entries.insert(key, json!(record));
                    Ok(Value::Null)
                }),
            )
            .await?;
        Ok(())
    }

    pub(super) async fn clear(&self, record: &Record) -> Result<()> {
        let key = record.operation.to_string();
        let expected = json!(record);
        self.0
            .update(
                Document::Pending,
                Box::new(move |doc| {
                    let entries = doc
                        .as_object_mut()
                        .ok_or(Error::Storage("malformed journal"))?;
                    if entries.get(&key) != Some(&expected) {
                        return Err(Error::Conflict("pending operation changed"));
                    }
                    entries.shift_remove(&key);
                    Ok(Value::Null)
                }),
            )
            .await?;
        Ok(())
    }
}
