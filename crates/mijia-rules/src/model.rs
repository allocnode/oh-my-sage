use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::{
    GraphId, InvalidId, NodeId,
    nodes::lookup,
    revision::{RevisionError, Revisions},
    same_value,
};

#[derive(Debug, thiserror::Error)]
pub enum ModelError {
    #[error(transparent)]
    Identifier(#[from] InvalidId),
    #[error(transparent)]
    Revision(#[from] RevisionError),
    #[error("incomplete graph: {0}")]
    Incomplete(&'static str),
    #[error("inconsistent graph: {0}")]
    Conflict(&'static str),
    #[error("unsupported card: {0}")]
    Unsupported(String),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Edit<T> {
    #[default]
    Keep,
    Set(T),
    Remove,
}

impl<T: Into<Value>> Edit<T> {
    pub fn apply(self, fields: &mut Map<String, Value>, key: &str) {
        match self {
            Self::Keep => (),
            Self::Set(value) => {
                fields.insert(key.to_owned(), value.into());
            }
            Self::Remove => {
                fields.shift_remove(key);
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Section {
    Configuration,
    Properties,
    Inputs,
    Outputs,
}

impl Section {
    pub fn key(self) -> &'static str {
        match self {
            Self::Configuration => "cfg",
            Self::Properties => "props",
            Self::Inputs => "inputs",
            Self::Outputs => "outputs",
        }
    }
}

/// Keep the raw map intact. Typed views borrow from the same authoritative
/// record, so rendering a known field cannot discard an extension elsewhere.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(try_from = "Value")]
pub struct Graph(Value);

impl TryFrom<Value> for Graph {
    type Error = ModelError;
    fn try_from(raw: Value) -> Result<Self, Self::Error> {
        let id = raw["id"].as_str().ok_or(ModelError::Incomplete("id"))?;
        id.parse::<GraphId>()?;
        let nodes = raw["nodes"]
            .as_array()
            .ok_or(ModelError::Incomplete("nodes"))?;
        let cfg = &raw["cfg"];
        if cfg["id"] != id || !cfg["enable"].is_boolean() || !cfg["userData"]["name"].is_string() {
            return Err(ModelError::Incomplete("metadata"));
        }
        let mut ids = HashSet::new();
        for node in nodes {
            let id = node["id"]
                .as_str()
                .ok_or(ModelError::Incomplete("node ID"))?;
            id.parse::<NodeId>()?;
            if !ids.insert(id) {
                return Err(ModelError::Conflict("duplicate node ID"));
            }
            if node["type"].as_str().is_none_or(str::is_empty) {
                return Err(ModelError::Incomplete("node type"));
            }
        }
        Ok(Self(raw))
    }
}

impl Graph {
    pub fn from_split(id: &GraphId, mut detail: Value, list: &[Value]) -> Result<Self, ModelError> {
        let mut found = list.iter().filter(|r| r["id"] == id.as_str());
        let row = found.next().ok_or(ModelError::Incomplete("list entry"))?;
        if found.next().is_some()
            || !detail.is_object()
            || detail.get("id").is_some_and(|v| v != id.as_str())
        {
            return Err(ModelError::Conflict("detail ID"));
        }
        if detail.get("cfg").is_some_and(|c| !c.is_object()) {
            return Err(ModelError::Incomplete("cfg"));
        }
        detail["id"] = json!(id);
        let mut cfg = detail.get("cfg").cloned().unwrap_or_else(|| json!({}));
        if cfg.get("id").is_some_and(|v| v != id.as_str()) {
            return Err(ModelError::Conflict("cfg ID"));
        }
        cfg["id"] = json!(id);
        for key in ["enable", "uiType"] {
            if let Some(from_list) = row.get(key) {
                if cfg.get(key).is_some_and(|v| v != from_list) {
                    return Err(ModelError::Conflict("configuration"));
                }
                cfg[key] = from_list.clone();
            }
        }
        if cfg.get("uiType").is_none() {
            cfg["uiType"] = json!("graph");
        }
        let mut user = Map::new();
        for metadata in [row.get("userData"), cfg.get("userData")]
            .into_iter()
            .flatten()
        {
            let fields = metadata
                .as_object()
                .ok_or(ModelError::Incomplete("userData"))?;
            for (key, value) in fields {
                if user.get(key).is_some_and(|other| !same_value(other, value)) {
                    return Err(ModelError::Conflict("metadata changed during read"));
                }
                user.insert(key.clone(), value.clone());
            }
        }
        if user
            .get("name")
            .and_then(Value::as_str)
            .is_none_or(str::is_empty)
        {
            user.insert("name".into(), json!(id));
        }
        if user.get("lastUpdateTime").is_none_or(Value::is_null) {
            user.insert("lastUpdateTime".into(), json!(0));
        }
        cfg["userData"] = Value::Object(user);
        detail["cfg"] = cfg;
        detail.try_into()
    }

    pub fn id(&self) -> &str {
        self.0["id"].as_str().expect("checked ID")
    }
    pub fn name(&self) -> &str {
        self.0["cfg"]["userData"]["name"]
            .as_str()
            .expect("checked name")
    }
    pub fn enabled(&self) -> bool {
        self.0["cfg"]["enable"]
            .as_bool()
            .expect("checked enablement")
    }
    pub fn nodes(&self) -> &[Value] {
        self.0["nodes"].as_array().expect("checked nodes")
    }
    pub fn raw(&self) -> &Value {
        &self.0
    }
    pub fn into_raw(self) -> Value {
        self.0
    }
    pub fn revisions(&self) -> Result<Revisions, ModelError> {
        Ok(Revisions::of(self.nodes())?)
    }

    pub fn edit_field(
        &mut self,
        id: &NodeId,
        section: Section,
        key: &str,
        edit: Edit<Value>,
    ) -> Result<(), ModelError> {
        let node = self.0["nodes"]
            .as_array_mut()
            .expect("checked nodes")
            .iter_mut()
            .find(|n| n["id"] == id.as_str())
            .ok_or(ModelError::Incomplete("node"))?;
        let kind = node["type"].as_str().expect("checked type");
        if matches!(edit, Edit::Keep) {
            return Ok(());
        }
        if lookup(kind).is_none() {
            return Err(ModelError::Unsupported(kind.into()));
        }
        if matches!(section, Section::Outputs)
            && let Edit::Set(v) = &edit
            && v.as_array()
                .is_none_or(|items| !items.iter().all(Value::is_string))
        {
            return Err(ModelError::Incomplete("output links"));
        }
        let fields = node[section.key()]
            .as_object_mut()
            .ok_or(ModelError::Incomplete(section.key()))?;
        edit.apply(fields, key);
        Ok(())
    }
}
