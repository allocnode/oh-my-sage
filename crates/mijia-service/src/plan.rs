//! Pure edit planning. No socket, clock, storage, credential or mutation API.
use mijia_rules::language::msg;
use std::collections::{HashMap, HashSet};

use mijia_rules::{
    GraphId, Scope, VariableId,
    diff::{self, Changes},
    layout::{self, Mode, Options},
    model::Graph,
    nodes::lookup,
    revision::{Base, Revisions, canonical, position_key},
    text::{self, Context},
    validation::{self, Variables, references},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{Error, Result};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Declaration {
    pub id: VariableId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<Scope>,
    #[serde(rename = "type")]
    pub kind: String,
    pub value: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl Declaration {
    pub fn resolve(&self, local: &Scope) -> Result<Value> {
        let scope = self
            .scope
            .as_ref()
            .filter(|s| s.as_str() != "rule")
            .unwrap_or(local);
        if !matches!(
            (self.kind.as_str(), &self.value),
            ("number", Value::Number(_)) | ("string", Value::String(_))
        ) {
            return Err(Error::Invalid("variable type or initial value"));
        }
        let name = self
            .name
            .as_deref()
            .map(str::trim)
            .unwrap_or(self.id.as_str());
        if name.is_empty() {
            return Err(Error::Invalid("empty variable name"));
        }
        canonical(&self.value)?;
        Ok(
            json!({"scope":scope,"id":self.id,"type":self.kind,"value":self.value,"userData":{"name":name}}),
        )
    }
}

#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Patch {
    pub add: String,
    pub replace: String,
    pub upsert: Vec<Value>,
    pub merge: Vec<Value>,
    pub remove_ids: Vec<String>,
    pub note: Vec<Value>,
    pub note_id: Option<String>,
    pub variables: Vec<Declaration>,
    pub name: Option<String>,
    pub enable: Option<bool>,
    pub positions: Option<Value>,
    pub layout: Options,
}

#[derive(Clone)]
pub enum Edit {
    Patch(Box<Patch>),
    Text {
        text: String,
        layout: Options,
    },
    Replace {
        nodes: Option<Vec<Value>>,
        name: Option<String>,
        enable: Option<bool>,
    },
    Toggle(bool),
    Delete,
}

#[derive(Clone)]
pub enum VariableEdit {
    Create(Declaration),
    Set {
        scope: Scope,
        id: VariableId,
        value: Value,
    },
    Delete {
        scope: Scope,
        id: VariableId,
    },
}

#[derive(Clone)]
pub enum Intent {
    /// The graphical editor owns the layout, tags and viewport. It still uses
    /// the normal validation, revision check and commit journal.
    Canvas {
        id: GraphId,
        base: Option<Base>,
        cfg: Value,
        nodes: Option<Vec<Value>>,
        variables: Vec<Declaration>,
    },
    Create {
        id: GraphId,
        name: String,
        enable: bool,
        nodes: Vec<Value>,
        variables: Vec<Declaration>,
    },
    Existing {
        id: GraphId,
        base: Base,
        edit: Edit,
    },
    Variable(VariableEdit),
}

impl Intent {
    pub fn id(&self) -> Option<&GraphId> {
        match self {
            Self::Create { id, .. } | Self::Existing { id, .. } | Self::Canvas { id, .. } => {
                Some(id)
            }
            Self::Variable(_) => None,
        }
    }
}

pub struct Candidate {
    pub original: Option<Graph>,
    pub graph: Option<Graph>,
    pub declarations: Vec<Value>,
    pub changes: Changes,
    pub placed: Vec<String>,
    pub report: Option<layout::Report>,
    pub mode: Action,
    pub return_text: bool,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Action {
    Create,
    Save,
    Toggle,
    Delete,
    None,
}

fn declarations(values: Vec<Value>) -> Result<Vec<Declaration>> {
    values
        .into_iter()
        .map(|v| serde_json::from_value(v).map_err(|_| Error::Invalid("variable declaration")))
        .collect()
}

fn localize(item: &mut Value, scope: &Scope) {
    match item {
        Value::Array(items) => {
            for item in items {
                localize(item, scope);
            }
        }
        Value::Object(fields) => {
            for (key, value) in fields {
                if key == "scope" && *value == "rule" {
                    *value = json!(scope);
                } else {
                    localize(value, scope);
                }
            }
        }
        _ => (),
    }
}

fn normalize(node: &mut Value) -> Result<()> {
    let kind = node["type"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or(Error::Invalid("node type"))?
        .to_owned();
    if !node["id"].is_string() {
        return Err(Error::Invalid("node ID"));
    }
    if !node["cfg"].is_object() {
        return Err(Error::Invalid("node configuration"));
    }
    if node["cfg"].get("name").is_none() {
        node["cfg"]["name"] = json!(kind);
    }
    if node["cfg"].get("version").is_none() {
        node["cfg"]["version"] = json!(1);
    }
    Ok(())
}

fn check_unknown(before: &[Value], candidate: &[Value]) -> Result<()> {
    for node in before.iter().chain(candidate) {
        let kind = node["type"].as_str().ok_or(Error::Invalid("node type"))?;
        if lookup(kind).is_some() {
            continue;
        }
        let original = before.iter().find(|item| item["id"] == node["id"]);
        let next = candidate.iter().find(|item| item["id"] == node["id"]);
        if original != next || original.is_none() {
            return Err(Error::Invalid("unsupported card cannot be changed"));
        }
    }
    Ok(())
}

fn apply_patch(
    patch: &Patch,
    existing: &[Value],
    ctx: &Context,
) -> Result<(Vec<Value>, Vec<Declaration>)> {
    let parsed = if patch.add.is_empty() && patch.replace.is_empty() {
        text::Parsed::default()
    } else {
        text::combined(&patch.add, &patch.replace, ctx, existing)?
    };
    let mut upsert = patch.upsert.clone();
    upsert.extend(parsed.nodes);
    let mut variables = patch.variables.clone();
    variables.extend(declarations(parsed.variables)?);
    let mut nodes = diff::patch(existing, upsert, &patch.merge, &patch.remove_ids)?;
    if !patch.note.is_empty() {
        diff::note(&mut nodes, patch.note_id.as_deref(), &patch.note)?;
    }
    if let Some(positions) = &patch.positions {
        layout::positions(&mut nodes, positions)?;
    }
    Ok((nodes, variables))
}

/// Candidate construction has no effects and validates revisions before any
/// potentially expensive edits. Time and reserved IDs are explicit inputs.
pub fn candidate(
    intent: &Intent,
    current: Option<Graph>,
    ctx: &Context,
    now: u64,
) -> Result<Candidate> {
    let id = intent
        .id()
        .ok_or(Error::Invalid("expected graph operation"))?;
    if ctx.scope != id.scope() {
        return Err(Error::Invalid("graph scope"));
    }
    let normalized;
    let mut canvas_cfg = None;
    let intent = if let Intent::Canvas {
        id,
        cfg,
        base,
        nodes,
        variables,
    } = intent
    {
        if !cfg.is_object() || cfg["id"] != id.as_str() {
            return Err(Error::Invalid("rule configuration"));
        }
        let name = cfg["userData"]
            .get("name")
            .map(|v| {
                v.as_str()
                    .filter(|n| !n.trim().is_empty())
                    .map(str::to_owned)
                    .ok_or(Error::Invalid("rule name"))
            })
            .transpose()?;
        let enable = cfg
            .get("enable")
            .map(|v| v.as_bool().ok_or(Error::Invalid("rule status")))
            .transpose()?;
        normalized = if let Some(base) = base {
            if !variables.is_empty() {
                return Err(Error::Invalid("variable declaration on existing graph"));
            }
            let edit = if nodes.is_none() {
                let previous = current.as_ref().ok_or(Error::Conflict("missing rule"))?;
                Edit::Toggle(enable.unwrap_or_else(|| previous.enabled()))
            } else {
                Edit::Replace {
                    nodes: nodes.clone(),
                    name,
                    enable,
                }
            };
            Intent::Existing {
                id: id.clone(),
                base: base.clone(),
                edit,
            }
        } else {
            Intent::Create {
                id: id.clone(),
                name: name.ok_or(Error::Invalid("new rule name"))?,
                enable: enable.unwrap_or(true),
                nodes: nodes.clone().ok_or(Error::Invalid("new rule nodes"))?,
                variables: variables.clone(),
            }
        };
        canvas_cfg = Some(cfg);
        &normalized
    } else {
        intent
    };
    let mut vars = vec![];
    let mut mode = Action::Save;
    let mut return_text = false;
    let mut options = Options::default();
    let before = current.as_ref().map(Graph::nodes).unwrap_or_default();
    let mut raw = match (intent, current.as_ref()) {
        (
            Intent::Create {
                id,
                name,
                enable,
                nodes,
                variables,
            },
            None,
        ) => {
            if !id.is_reservation() || name.trim().is_empty() || nodes.is_empty() {
                return Err(Error::Invalid("new rule"));
            }
            let mut after = nodes.clone();
            for node in &mut after {
                normalize(node)?;
                if let Some(props) = node.get_mut("props") {
                    localize(props, &ctx.scope);
                }
            }
            if variables.iter().any(|v| {
                v.scope
                    .as_ref()
                    .is_some_and(|scope| scope != &ctx.scope && scope.as_str() != "rule")
            }) {
                return Err(Error::Invalid("create only supports local variables"));
            }
            vars = variables.clone();
            mode = Action::Create;
            json!({"id":id,"nodes":after,"cfg":{"id":id,"enable":enable,"uiType":"graph","userData":{"name":name,"lastUpdateTime":now,"transform":{"x":0,"y":0,"scale":1,"rotate":0}}}})
        }
        (Intent::Existing { id, base, edit }, Some(graph)) if graph.id() == id.as_str() => {
            let revisions = graph.revisions()?;
            revisions.check(base, false)?;
            let mut raw = graph.raw().clone();
            let (mut after, name, enable) = match edit {
                Edit::Delete => {
                    return Ok(Candidate {
                        original: current,
                        graph: None,
                        declarations: vec![],
                        changes: Changes::default(),
                        placed: vec![],
                        report: None,
                        mode: Action::Delete,
                        return_text: false,
                    });
                }
                Edit::Toggle(value) => {
                    mode = Action::Toggle;
                    (before.to_owned(), None, Some(*value))
                }
                Edit::Replace {
                    nodes,
                    name,
                    enable,
                } => (
                    nodes.clone().unwrap_or_else(|| before.to_owned()),
                    name.as_deref(),
                    *enable,
                ),
                Edit::Patch(patch) => {
                    options = patch.layout.clone();
                    if patch
                        .positions
                        .as_ref()
                        .is_some_and(|v| v.as_object().is_some_and(|m| !m.is_empty()))
                    {
                        revisions.check(base, true)?;
                    }
                    let (after, declarations) = apply_patch(patch, before, ctx)?;
                    vars = declarations;
                    (after, patch.name.as_deref(), patch.enable)
                }
                Edit::Text { text, layout } => {
                    let parsed = text::replacement(text, ctx, before)?;
                    vars = declarations(parsed.variables)?;
                    options = layout.clone();
                    return_text = true;
                    (parsed.nodes, None, None)
                }
            };
            if after.is_empty() && !before.is_empty() {
                return Err(Error::Invalid("cannot clear a rule"));
            }
            if let Some(name) = name {
                if name.trim().is_empty() {
                    return Err(Error::Invalid("empty rule name"));
                }
                raw["cfg"]["userData"]["name"] = json!(name);
            }
            if let Some(enable) = enable {
                raw["cfg"]["enable"] = json!(enable);
            }
            let old: HashMap<_, _> = before
                .iter()
                .map(|node| (node["id"].as_str().unwrap(), node))
                .collect();
            let mut explicit_move = options.mode == Mode::Full;
            for n in &mut after {
                let Some(original) = n["id"].as_str().and_then(|key| old.get(key)) else {
                    // 只补全新增卡片。旧卡片的缺省字段也是已保存状态的一部分。
                    normalize(n)?;
                    continue;
                };
                if n["cfg"].get("pos").is_some() {
                    explicit_move |= position_key(n)? != position_key(original)?;
                }
            }
            revisions.check(base, explicit_move)?;
            if after != before {
                diff::carry(before, &mut after)?;
            }
            raw["nodes"] = Value::Array(after);
            raw
        }
        _ => return Err(Error::Conflict("graph identity or presence changed")),
    };
    if let Some(cfg) = canvas_cfg {
        if let Some(user) = cfg.get("userData") {
            let values = user.as_object().ok_or(Error::Invalid("rule metadata"))?;
            let data = raw["cfg"]["userData"]
                .as_object_mut()
                .ok_or(Error::Invalid("rule metadata"))?;
            for (k, v) in values {
                if k != "lastUpdateTime" {
                    data.insert(k.clone(), v.clone());
                }
            }
        }
        if let Some(kind) = cfg.get("uiType").and_then(Value::as_str) {
            raw["cfg"]["uiType"] = json!(kind);
        }
    }
    let nodes = raw["nodes"].as_array().ok_or(Error::Invalid("nodes"))?;
    check_unknown(before, nodes)?;
    if let Some(issue) = validation::edited_fields(before, nodes).first() {
        return Err(Error::Validation(format!(
            "[{}] {}: {}",
            issue.node_id, issue.kind, issue.message
        )));
    }
    let mut changes = Changes::between(before, nodes)?;
    let mut placed = vec![];
    let mut report = None;
    // The original canvas already positions and sizes each card. Reflowing
    // here would move deliberate groups, overlapping notes and bent wires.
    if canvas_cfg.is_none() && (changes.any() || options.mode == Mode::Full) {
        let layout = layout::arrange(nodes, &options)?;
        check_unknown(before, &layout.nodes)?;
        changes = Changes::between(before, &layout.nodes)?;
        if changes.conflicts(&layout.report.overlaps, &layout.placed) {
            return Err(Error::Invalid("new overlap"));
        }
        raw["nodes"] = Value::Array(layout.nodes);
        placed = layout.placed;
        report = Some(layout.report);
    }
    if let Some(original) = &current
        && !changes.any()
        && canonical(original.raw())? == canonical(&raw)?
    {
        raw = original.raw().clone();
        mode = Action::None;
    }
    if mode != Action::None {
        raw["cfg"]["userData"]["lastUpdateTime"] = json!(now);
    }
    let mut seen = HashMap::new();
    let mut defined = vec![];
    for var in vars {
        let record = var.resolve(&ctx.scope)?;
        let key = (record["scope"].to_string(), record["id"].to_string());
        if let Some(prior) = seen.insert(key, record.clone()) {
            if prior != record {
                return Err(Error::Conflict("inconsistent variable declaration"));
            }
        } else {
            defined.push(record);
        }
    }
    let graph = Graph::try_from(raw)?;
    graph.revisions()?;
    Ok(Candidate {
        original: current,
        graph: Some(graph),
        declarations: defined,
        changes,
        placed,
        report,
        mode,
        return_text,
    })
}

pub struct Plan {
    pub(crate) candidate: Candidate,
    pub(crate) create: Vec<Value>,
    pub(crate) receipt: Value,
}

impl Plan {
    pub fn preview(&self) -> Value {
        let mut value = self.receipt.clone();
        value["message"] = json!(msg("预览，未写入", "Preview only. Nothing written."));
        value["createdVariables"] = json!([]);
        if let Some(map) = value.as_object_mut() {
            map.shift_remove("text");
        }
        value
    }
    pub fn graph(&self) -> Option<&Graph> {
        self.candidate.graph.as_ref()
    }
    pub fn to_create(&self) -> &[Value] {
        &self.create
    }
    pub fn action(&self) -> Action {
        self.candidate.mode
    }
}

pub fn validate(candidate: Candidate, ctx: &Context, vars: Variables) -> Result<Plan> {
    validate_with_models(candidate, ctx, vars, &validation::Definitions::new())
}

pub(crate) fn validate_with_models(
    mut candidate: Candidate,
    ctx: &Context,
    mut vars: Variables,
    models: &validation::Definitions,
) -> Result<Plan> {
    let mut create = vec![];
    for record in &candidate.declarations {
        let scope = record["scope"].as_str().ok_or(Error::Invalid("scope"))?;
        let id = record["id"].as_str().ok_or(Error::Invalid("variable ID"))?;
        let kind = record["type"]
            .as_str()
            .ok_or(Error::Invalid("variable type"))?;
        let table = vars
            .get_mut(scope)
            .ok_or(Error::Unavailable("variable scope"))?;
        if let Some(existing) = table.get(id) {
            if existing != kind {
                return Err(Error::Conflict("variable type mismatch"));
            }
        } else {
            table.insert(id.into(), kind.into());
            create.push(record.clone());
        }
    }
    let graph = candidate
        .graph
        .as_ref()
        .or(candidate.original.as_ref())
        .ok_or(Error::Invalid("missing graph"))?;
    let nodes = graph.nodes();
    if candidate.changes.any() || !create.is_empty() {
        let before = candidate
            .original
            .as_ref()
            .map(Graph::nodes)
            .unwrap_or_default();
        let known_warnings = validation::structure_for_edit(before, before);
        let mut issues = validation::structure_for_edit(before, nodes);
        issues.extend(validation::capabilities_with_models(
            nodes,
            &ctx.devices,
            models,
        ));
        issues.extend(validation::variable_issues(nodes, &vars));
        let mut failures = vec![];
        for issue in issues {
            if issue.warning && known_warnings.contains(&issue) {
                continue;
            }
            let message = format!("[{}] {}: {}", issue.node_id, issue.kind, issue.message);
            if issue.warning {
                candidate.changes.warnings.push(message);
            } else {
                failures.push(message);
            }
        }
        if !failures.is_empty() {
            return Err(Error::Validation(failures.join("; ")));
        }
    }
    let change = &candidate.changes;
    let Revisions { hash, layout_hash } = graph.revisions()?;
    let mut receipt = json!({"graphId":graph.id(),"hash":hash,"layoutHash":layout_hash,"name":graph.name(),"enable":graph.enabled(),"nodeCount":nodes.len(),
        "added":change.added,"removed":change.removed,"changed":change.changed,"moved":change.moved,"placed":candidate.placed,"noteChanged":change.note_changed,
        "message":if candidate.mode==Action::None && create.is_empty(){msg("无变化", "No changes")}else if change.reordered{msg("节点顺序已调整", "Nodes reordered")}else{msg("操作已确认", "Operation confirmed")},
        "createdVariables":create.iter().map(|v|format!("{}/{}",v["scope"].as_str().unwrap(),v["id"].as_str().unwrap())).collect::<Vec<_>>()});
    let changed: HashSet<_> = change
        .added
        .iter()
        .chain(&change.changed)
        .map(String::as_str)
        .collect();
    if !changed.is_empty() {
        let blocks = text::matching_blocks(nodes, ctx, |node| {
            changed.contains(node["id"].as_str().unwrap())
        })?;
        receipt["diff"] = json!(blocks.join("\n"));
    }
    if candidate.return_text {
        receipt["text"] = json!(text::render(nodes, ctx)?);
    }
    if !change.warnings.is_empty() {
        receipt["warnings"] = json!(change.warnings);
    }
    if let Some(layout) = &candidate.report {
        receipt["layout"] = json!({"overlaps":layout.overlaps.iter().take(20).collect::<Vec<_>>(),"possibleOverlaps":layout.possible_overlaps.len(),
            "edgesThroughCards":layout.edges_through_cards.len(),"crossings":layout.crossings,"regions":layout.regions.len(),"note":msg("穿卡和交叉为估计值", "Links through cards and crossings are estimates")});
    }
    Ok(Plan {
        candidate,
        create,
        receipt,
    })
}

pub fn scopes(candidate: &Candidate) -> HashSet<String> {
    let mut scopes: HashSet<_> = candidate
        .declarations
        .iter()
        .filter_map(|v| v["scope"].as_str().map(str::to_owned))
        .collect();
    if let Some(graph) = &candidate.graph {
        scopes.extend(references(graph.nodes()).iter().map(|r| r.scope.to_owned()));
    }
    scopes
}

pub fn variable(
    edit: &VariableEdit,
    current: Option<&Value>,
    referenced: bool,
) -> Result<(crate::ports::WriteMethod, Value)> {
    use crate::ports::WriteMethod as Write;
    match edit {
        VariableEdit::Create(declaration) => {
            if current.is_some() {
                return Err(Error::Conflict("variable exists"));
            }
            Ok((
                Write::CreateVariable,
                declaration.resolve(&"global".parse()?)?,
            ))
        }
        VariableEdit::Set { scope, id, value } => {
            let current = current.ok_or(Error::Unavailable("variable"))?;
            if !matches!(
                (current["type"].as_str(), value),
                (Some("number"), Value::Number(_)) | (Some("string"), Value::String(_))
            ) {
                return Err(Error::Invalid("variable type"));
            }
            canonical(value)?;
            Ok((
                Write::SetVariable,
                json!({"scope":scope,"id":id,"value":value}),
            ))
        }
        VariableEdit::Delete { scope, id } => {
            if current.is_none() {
                return Err(Error::Unavailable("variable"));
            }
            if referenced {
                return Err(Error::Conflict("variable is referenced"));
            }
            Ok((Write::DeleteVariable, json!({"scope":scope,"id":id})))
        }
    }
}
