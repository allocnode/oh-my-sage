//! One bounded queue for an authenticated hub, shared with session transitions.
//! Every decision is re-evaluated inside the queue. Previews use only readers.
use mijia_rules::language::msg;
use mijia_rules::localized_format;
pub mod camera;
mod editor;
mod recovery;

use futures_util::{StreamExt, stream};
use mijia_rules::{
    GraphId, Scope, VariableId,
    model::Graph,
    nodes::lookup,
    revision::canonical,
    text::Context,
    validation::{Variables, mentions_variable, references},
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};
use tokio::sync::Semaphore;
use uuid::Uuid;

use crate::{
    Error, Result,
    drafts::{Drafts, Reservation},
    inventory::{Inventory, READ_TIMEOUT, SCAN_LIMIT, graph_list},
    plan::{self, Action, Declaration, Intent, Plan, VariableEdit},
    ports::{Clock, Connections, Hub, HubIdentity, State, WriteMethod},
    query,
};
pub use recovery::{Expected, Record, Resource};
use recovery::{Journal, create_key, graph_digest, resources, scope_list};

const MAX_WRITERS: usize = 32;
type RequiredVariables = Vec<(Scope, VariableId, String)>;

pub struct Coordinator {
    connections: Arc<dyn Connections>,
    inventory: Arc<Inventory>,
    identity: Option<HubIdentity>,
    clock: Arc<dyn Clock>,
    journal: Journal,
    capacity: Semaphore,
}

struct Prepared {
    plan: Plan,
    variables: RequiredVariables,
}

/// A confirmed final write carries its journal slot until the receipt is ready.
/// For draft submissions the durable draft update comes before releasing it.
struct Applied {
    receipt: Value,
    terminal: Option<Record>,
}

fn warn(receipt: &mut Value, message: String) {
    if !receipt["warnings"].is_array() {
        receipt["warnings"] = json!([]);
    }
    receipt["warnings"]
        .as_array_mut()
        .unwrap()
        .push(json!(message));
}

/// The same journal slot survives each intermediate RPC. A crash between two
/// effects leaves a confirmed checkpoint, never a fresh, retryable request.
struct Progress {
    keys: Vec<Resource>,
    prior: Option<Record>,
    draft: Option<Uuid>,
    // 只有实际写请求被明确拒绝才能触发补偿，读请求也可能返回 Rejected。
    write_rejected: bool,
}

impl Progress {
    fn new(keys: Vec<Resource>) -> Self {
        Self {
            keys,
            prior: None,
            draft: None,
            write_rejected: false,
        }
    }
    fn owned(&self) -> &[Resource] {
        self.prior
            .as_ref()
            .map_or(&[], |record| record.acknowledged.as_slice())
    }
}

fn label(body: &Value) -> String {
    if let Some(scope) = body["scope"].as_str() {
        return format!("{scope}/{}", body["id"].as_str().unwrap_or("*"));
    }
    body["id"].as_str().unwrap_or("rule").to_owned()
}

fn effect_labels(effects: &[Resource]) -> String {
    effects
        .iter()
        .map(Resource::label)
        .collect::<Vec<_>>()
        .join(", ")
}

fn active_identity(hub: &dyn Hub) -> Result<HubIdentity> {
    if !hub.is_connected() {
        return Err(Error::Disconnected);
    }
    hub.identity()
        .ok_or(Error::Unavailable("verified hub identity"))
}

impl Coordinator {
    pub fn new(
        connections: Arc<dyn Connections>,
        inventory: Arc<Inventory>,
        state: Arc<dyn State>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        let identity = inventory.lease().hub.identity();
        Self {
            connections,
            inventory,
            identity,
            clock,
            journal: Journal(state),
            capacity: Semaphore::new(MAX_WRITERS),
        }
    }

    fn hub(&self) -> Result<&dyn Hub> {
        let lease = self.connections.active().ok_or(Error::Disconnected)?;
        let pinned = self.inventory.lease();
        if lease.generation != pinned.generation
            || !Arc::ptr_eq(&lease.hub, &pinned.hub)
            || lease.hub.identity() != self.identity
        {
            return Err(Error::Replaced);
        }
        Ok(pinned.hub.as_ref())
    }

    /// Confirm one pending effect through fresh reads. No auto-retry and no
    /// attempt to authenticate if the original hub is unavailable.
    pub async fn reconcile(&self, operation: Uuid) -> Result<Record> {
        let _slot = self
            .capacity
            .try_acquire()
            .map_err(|_| Error::Busy("mutation queue"))?;
        let _turn = self.connections.writer().lock().await;
        let _writer = self.journal.0.claim_writer().await?;
        let hub = self.hub()?;
        let identity = active_identity(hub)?;
        let record = self
            .journal
            .pending(identity)
            .await?
            .into_iter()
            .find(|r| r.operation == operation)
            .ok_or(Error::Unavailable("operation on this hub"))?;
        self.reconcile_locked(&record).await?;
        Ok(record)
    }

    /// Accept the effects of a reviewed, incomplete operation as they stand.
    /// Never called by automatic reconciliation or a normal tool invocation.
    /// Compare the entire reviewed checkpoint, not just its reusable slot ID.
    /// A draft stays confirmation-only even after the operator accepts a partial.
    pub async fn acknowledge_partial(&self, reviewed: &Record) -> Result<()> {
        let _slot = self
            .capacity
            .try_acquire()
            .map_err(|_| Error::Busy("mutation queue"))?;
        let _turn = self.connections.writer().lock().await;
        let _writer = self.journal.0.claim_writer().await?;
        self.acknowledge_locked(reviewed).await
    }

    async fn acknowledge_locked(&self, reviewed: &Record) -> Result<()> {
        if reviewed.terminal || !self.pending().await?.contains(reviewed) {
            return Err(Error::Conflict("missing or changed partial operation"));
        }
        if !self.confirm(reviewed).await {
            return Err(Error::Unknown(reviewed.description()));
        }
        self.clear_confirmed(reviewed).await
    }

    async fn remaining(&self, scope: &Scope) -> Result<Vec<String>> {
        let hub = self.hub()?;
        let mut variables = Vec::new();
        if scope_list(hub).await?.contains(scope.as_str()) {
            for var in query::variable_list(hub, scope.as_str()).await? {
                variables.push(
                    var["id"]
                        .as_str()
                        .ok_or(Error::Protocol("variable ID"))?
                        .to_owned(),
                );
            }
            variables.sort();
        }
        Ok(variables)
    }

    /// Review a confirmed deletion with retained variables. Acknowledging
    /// releases the journal only; neither branch repeats a gateway mutation.
    pub async fn review_deletion(&self, operation: Uuid, keep: Option<&str>) -> Result<Value> {
        let _slot = self
            .capacity
            .try_acquire()
            .map_err(|_| Error::Busy("mutation queue"))?;
        let _turn = self.connections.writer().lock().await;
        let _writer = self.journal.0.claim_writer().await?;
        let record = self
            .pending()
            .await?
            .into_iter()
            .find(|r| r.operation == operation)
            .ok_or(Error::Unavailable("operation on this hub"))?;
        let id = record
            .deleted_rule()
            .ok_or(Error::Conflict("not an interrupted deletion"))?;
        let scope = id.scope();
        let variables = self.remaining(&scope).await?;
        if variables.is_empty() {
            return Err(Error::Conflict("scope empty; run rules recovery reconcile"));
        }
        let checkpoint = record.review_key(&variables)?;
        if let Some(key) = keep {
            if key != checkpoint {
                return Err(Error::Conflict("checkpoint changed; review again"));
            }
            self.acknowledge_locked(&record).await?;
            return Ok(json!({"released":true,"retained":variables}));
        }
        if !self.confirm(&record).await {
            return Err(Error::Unknown(record.description()));
        }
        Ok(json!({"deleted":id,"scope":scope,"remaining":variables,"checkpoint":checkpoint}))
    }

    async fn reconcile_locked(&self, record: &Record) -> Result<()> {
        if !self.confirm(record).await {
            return Err(Error::Unknown(record.description()));
        }
        if !record.terminal {
            // 规则已删除但清理作用域中断。若原网关回读证明两个目标都已完成，
            // 只解除对应记录，不重复删除。补偿、建图和草稿使用各自的恢复流程。
            if let Some(id) = record.deleted_rule() {
                let scope = id.scope();
                let remaining = self.remaining(&scope).await?;
                if !self.confirm(record).await {
                    return Err(Error::Unknown(record.description()));
                }
                if remaining.is_empty() {
                    return self.clear_confirmed(record).await;
                }
                return Err(Error::Partial(localized_format!(
                    "规则 {id} 已删除，{scope} 仍有 {} 个变量。在服务所在机器用 rules recovery 查看恢复选项。未重发删除请求",
                    "Rule {id} has been deleted. Scope {scope} still contains {} variables. Run rules recovery on the service host. The delete request was not repeated.",
                    remaining.len()
                )));
            }
            let hint = match &record.expected {
                Expected::Graph { id, .. } => localized_format!(
                    "请用 mijia_get_graph 读取规则 {id} 的卡片和连线，核对启用状态。不要重复创建",
                    "Use mijia_get_graph to verify the cards, links and enabled state of rule {id}. Do not create it again."
                ),
                Expected::Variable { scope, id, .. } | Expected::AbsentVariable(scope, id) => {
                    localized_format!(
                        "请用 mijia_get_variables 核对 {scope} 下的变量 {id}，并检查引用它的卡片",
                        "Check variable {id} in scope {scope} using mijia_get_variables, then inspect its references"
                    )
                }
                _ => msg(
                    "请检查保留的卡片和变量",
                    "Check the remaining cards and variables",
                )
                .into(),
            };
            return Err(Error::Partial(localized_format!(
                "已回读确认 {}，后续步骤尚未确认。{hint}",
                "Readback confirmed {}. Later steps remain unconfirmed. {hint}",
                record.description()
            )));
        }
        if let Some(id) = record.draft {
            let drafts = self.journal.0.read(crate::ports::Document::Drafts).await?;
            if let Some(draft) = drafts.get(id.to_string())
                && draft["status"] != "committed"
                && !crate::drafts::expired(draft, self.clock.millis())
            {
                return Err(Error::Partial(format!(
                    "{} confirmed; finish the original draft receipt",
                    record.description()
                )));
            }
        }
        self.clear_confirmed(record).await
    }

    async fn clear_confirmed(&self, record: &Record) -> Result<()> {
        self.journal.clear(record).await?;
        for key in &record.resources {
            if let Resource::Rule(id) = key {
                self.inventory.invalidate(id).await;
            }
        }
        Ok(())
    }

    /// The first overlapping request after a reconnect is a read-back only.
    /// Even a matching create must not fall through with a newly allocated ID.
    async fn check_pending(&self, keys: &[Resource]) -> Result<()> {
        if let Some(record) = self
            .pending()
            .await?
            .into_iter()
            .find(|record| record.overlaps(keys))
        {
            self.reconcile_locked(&record).await?;
            return Err(Error::Reconciled(record.description()));
        }
        Ok(())
    }

    pub async fn pending(&self) -> Result<Vec<Record>> {
        self.journal.pending(active_identity(self.hub()?)?).await
    }

    async fn confirm(&self, record: &Record) -> bool {
        let Ok(hub) = self.hub() else {
            return false;
        };
        active_identity(hub).ok() == Some(record.hub)
            && tokio::time::timeout(READ_TIMEOUT, record.expected.matches(hub))
                .await
                .is_ok_and(|v| matches!(v, Ok(true)))
            && self.hub().and_then(active_identity).ok() == Some(record.hub)
    }

    async fn complete(&self, mut result: Applied) -> Value {
        if let Some(record) = result.terminal
            && self.journal.clear(&record).await.is_err()
        {
            warn(
                &mut result.receipt,
                localized_format!(
                    "网关操作已确认，本地恢复记录未能清除：{}。请勿重复提交",
                    "Hub operation confirmed but the local recovery record could not be cleared: {}. Do not resubmit.",
                    record.description()
                ),
            );
        }
        result.receipt
    }

    async fn candidate(
        &self,
        intent: &Intent,
        current: Option<Graph>,
        ctx: &Context,
    ) -> Result<plan::Candidate> {
        let intent = intent.clone();
        let ctx = ctx.clone();
        let now = self.clock.millis();
        crate::compute(move || plan::candidate(&intent, current, &ctx, now)).await
    }

    async fn prepare(&self, intent: &Intent, ctx: &Context, preview: bool) -> Result<Prepared> {
        let id = intent.id().ok_or(Error::Invalid("missing graph ID"))?;
        let hub = self.hub()?;
        let previous = match intent {
            Intent::Existing { .. } | Intent::Canvas { base: Some(_), .. } => {
                Some(query::graph(hub, id).await?)
            }
            Intent::Create { .. } | Intent::Canvas { base: None, .. } => {
                self.require_unused(id).await?;
                None
            }
            Intent::Variable(_) => return Err(Error::Invalid("graph operation")),
        };
        let candidate = self.candidate(intent, previous, ctx).await?;
        let mut facts = Variables::new();
        let scopes = if candidate.changes.any() || !candidate.declarations.is_empty() {
            plan::scopes(&candidate)
        } else {
            HashSet::new()
        };
        if !scopes.is_empty() {
            let known = scope_list(hub).await?;
            let local = id.scope();
            if scopes
                .iter()
                .any(|s| !known.contains(s) && s != local.as_str())
            {
                return Err(Error::Unavailable("external variable scope"));
            }
            // 只并行读取彼此独立的作用域。写入、版本检查和恢复记录仍按原顺序执行。
            let reads = stream::iter(scopes.into_iter().map(|scope| {
                let existing = known.contains(&scope);
                async move {
                    let rows = if existing {
                        query::variable_list(hub, &scope).await?
                    } else {
                        Vec::new()
                    };
                    Ok::<_, Error>((scope, rows))
                }
            }))
            .buffered(SCAN_LIMIT);
            tokio::pin!(reads);
            while let Some(result) = reads.next().await {
                let (scope, rows) = result?;
                let mut vars = HashMap::new();
                for v in rows {
                    vars.insert(
                        v["id"].as_str().unwrap().to_owned(),
                        v["type"].as_str().unwrap().to_owned(),
                    );
                }
                facts.insert(scope, vars);
            }
        }
        let mut required = vec![];
        for var in &candidate.declarations {
            required.push((
                var["scope"].as_str().unwrap().parse()?,
                var["id"].as_str().unwrap().parse()?,
                var["type"].as_str().unwrap().to_owned(),
            ));
        }
        if let Some(graph) = &candidate.graph
            && (candidate.changes.any() || !candidate.declarations.is_empty())
        {
            for r in references(graph.nodes()) {
                let key = (r.scope.parse()?, r.id.parse()?);
                if required
                    .iter()
                    .any(|(scope, id, _)| scope == &key.0 && id == &key.1)
                {
                    continue;
                }
                let kind = facts
                    .get(r.scope)
                    .and_then(|table| table.get(r.id))
                    .ok_or(Error::Unavailable("referenced variable"))?;
                required.push((key.0, key.1, kind.clone()));
            }
        }
        let mut resolved = Context::empty(ctx.scope.clone());
        let mut models = HashMap::new();
        if (candidate.changes.any() || !candidate.declarations.is_empty())
            && let Some(graph) = &candidate.graph
        {
            let mut dids = HashMap::<String, HashSet<(u64, u64)>>::new();
            for node in graph.nodes() {
                let p = &node["props"];
                if let Some(did) = p["did"].as_str() {
                    let ports = dids.entry(did.to_owned()).or_default();
                    if let (Some(siid), Some(piid)) = (p["siid"].as_u64(), p["piid"].as_u64()) {
                        ports.insert((siid, piid));
                    }
                }
            }
            if !dids.is_empty() {
                let ids: Vec<_> = dids.keys().cloned().collect();
                let lookup = self.inventory.catalog(&ids);
                // 写入和草稿提交持有切换连接的锁，所有批次共用一个查询时限。
                let (details, shared) = if preview {
                    lookup.await?
                } else {
                    tokio::time::timeout(READ_TIMEOUT, lookup)
                        .await
                        .map_err(|_| Error::Timeout("device capabilities"))??
                };
                models = shared;
                for (id, mut detail) in ids.into_iter().zip(details) {
                    // 回显文本仅用到当前规则包含的属性，完整规格供校验按型号共享。
                    if let Some(model) = detail["urn"].as_str().and_then(|u| models.get(u)) {
                        let ports = &dids[&id];
                        let properties = model["properties"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter(|p| {
                                matches!((p["siid"].as_u64(), p["piid"].as_u64()),
                                    (Some(s), Some(i)) if ports.contains(&(s, i)))
                            })
                            .cloned()
                            .collect();
                        detail["properties"] = Value::Array(properties);
                    }
                    resolved.devices.insert(id, detail);
                }
            }
        }
        let plan = crate::compute(move || {
            plan::validate_with_models(candidate, &resolved, facts, &models)
        })
        .await?;
        Ok(Prepared {
            plan,
            variables: required,
        })
    }

    async fn require_unused(&self, id: &GraphId) -> Result<()> {
        let hub = self.hub()?;
        let (rows, scopes) = tokio::try_join!(graph_list(hub), scope_list(hub))?;
        if rows.iter().any(|row| row["id"] == id.as_str()) || scopes.contains(id.scope().as_str()) {
            return Err(Error::Conflict("reserved rule ID already in use"));
        }
        Ok(())
    }

    async fn check_graph(&self, expected: &Graph, placeholder: bool) -> Result<()> {
        let latest = query::graph(self.hub()?, &expected.id().parse()?).await?;
        let matches = if placeholder {
            graph_digest(&latest)? == graph_digest(expected)?
        } else {
            canonical(latest.raw())? == canonical(expected.raw())?
        };
        if !matches {
            return Err(Error::Conflict("rule changed during planning"));
        }
        Ok(())
    }

    async fn check_references(
        &self,
        scope: &str,
        id: Option<&str>,
        except: Option<&str>,
    ) -> Result<()> {
        for graph in self.inventory.scan(true).await? {
            if except.is_some_and(|key| graph.summary["id"] == key) {
                continue;
            }
            let nodes = graph
                .nodes
                .ok_or(Error::Unavailable("incomplete reference scan"))?;
            if nodes
                .iter()
                .any(|node| node["type"].as_str().and_then(lookup).is_none())
            {
                return Err(Error::Unavailable("unknown card in reference scan"));
            }
            if nodes
                .iter()
                .any(|node| mentions_variable(&node["props"], Some(scope), id))
            {
                return Err(Error::Conflict("variable is referenced"));
            }
        }
        Ok(())
    }

    async fn submit(
        &self,
        method: WriteMethod,
        params: Value,
        expected: Expected,
        progress: &mut Progress,
        terminal: bool,
    ) -> Result<bool> {
        self.submit_guarded(method, params, expected, progress, terminal, &|| true)
            .await
    }

    async fn submit_guarded(
        &self,
        method: WriteMethod,
        params: Value,
        expected: Expected,
        progress: &mut Progress,
        terminal: bool,
        guard: &(dyn Fn() -> bool + Sync),
    ) -> Result<bool> {
        let hub = self.hub()?;
        let identity = active_identity(hub)?;
        if progress.prior.as_ref().is_some_and(|p| p.hub != identity) {
            return Err(Error::Replaced);
        }
        let operation = progress
            .prior
            .as_ref()
            .map_or_else(Uuid::new_v4, |record| record.operation);
        let record = Record {
            operation,
            draft: progress.draft,
            hub: identity,
            method,
            resources: progress.keys.clone(),
            expected,
            acknowledged: progress.owned().to_vec(),
            terminal,
            confirmed: false,
        };
        if let Err(error) = self.journal.reserve(&record, progress.prior.as_ref()).await {
            // The full dependency set, including the normalized create key,
            // becomes available only after planning. No RPC has been sent.
            if matches!(error, Error::Blocked(_))
                && progress.prior.is_none()
                && progress.draft.is_none()
            {
                self.check_pending(&progress.keys).await?;
            }
            return Err(error);
        }
        for key in &progress.keys {
            if let Resource::Rule(id) = key {
                self.inventory.invalidate(id).await;
            }
        }
        let outcome = if self.hub().and_then(active_identity).ok() == Some(identity) && guard() {
            hub.write(method, params, READ_TIMEOUT).await
        } else {
            Err(Error::NotSent("hub changed before dispatch"))
        };
        for key in &progress.keys {
            if let Resource::Rule(id) = key {
                self.inventory.invalidate(id).await;
            }
        }
        let acknowledged = match outcome {
            Ok(_) => true,
            Err(
                error @ (Error::Rejected(_)
                | Error::NotSent(_)
                | Error::Busy(_)
                | Error::Invalid(_)),
            ) => {
                // A rejection or a local refusal leaves previous steps intact.
                let restored = match &progress.prior {
                    Some(prior) => self.journal.reserve(prior, Some(&record)).await,
                    None => self.journal.clear(&record).await,
                };
                if restored.is_err() {
                    return Err(Error::Unknown(record.description()));
                }
                progress.write_rejected = matches!(error, Error::Rejected(_));
                return Err(error);
            }
            Err(_) if self.confirm(&record).await => false,
            Err(_) => return Err(Error::Unknown(record.description())),
        };
        // 非草稿的末次写入已经得到确认，下一步直接按原记录做 CAS 清除。
        // 若清除前进程退出，原 intent 仍在，重启只会按原网关和摘要回读。
        // 草稿还要持久化回执，中间步骤还要记录归属，两者仍先写检查点。
        if terminal && progress.draft.is_none() {
            progress.prior = Some(record);
            return Ok(acknowledged);
        }
        let checkpoint = record.clone().checkpoint(acknowledged);
        if self
            .journal
            .reserve(&checkpoint, Some(&record))
            .await
            .is_err()
        {
            if !terminal {
                return Err(Error::Partial(format!(
                    "{} confirmed; checkpoint pending",
                    record.description()
                )));
            }
            // The hub already accepted the final write. Never turn a local
            // failure into permission to send the mutation a second time.
            progress.prior = Some(record);
        } else {
            progress.prior = Some(checkpoint);
        }
        Ok(acknowledged)
    }

    async fn variable(
        &self,
        edit: &VariableEdit,
        preview: bool,
        guard: &(dyn Fn() -> bool + Sync),
    ) -> Result<Value> {
        let (scope, id) = match edit {
            VariableEdit::Create(var) => {
                let value = var.resolve(&"global".parse()?)?;
                (value["scope"].as_str().unwrap().to_owned(), var.id.clone())
            }
            VariableEdit::Set { scope, id, .. } | VariableEdit::Delete { scope, id } => {
                (scope.to_string(), id.clone())
            }
        };
        let hub = self.hub()?;
        if !preview {
            self.check_pending(&[Resource::Variable(scope.parse()?, id.clone())])
                .await?;
        }
        let list = if scope_list(hub).await?.contains(&scope) {
            query::variable_list(hub, &scope).await?
        } else {
            vec![]
        };
        let existing = list.iter().find(|v| v["id"] == id.as_str());
        if matches!(edit, VariableEdit::Delete { .. }) {
            self.check_references(&scope, Some(id.as_str()), None)
                .await?;
        }
        let (method, body) = plan::variable(edit, existing, false)?;
        let mut receipt = json!({"success":true,"id":id,"scope":scope});
        for key in ["value", "type"] {
            if let Some(value) = body.get(key) {
                receipt[key] = value.clone();
            }
        }
        if !preview {
            let expected = Expected::variable(method, &body)?;
            let key = Resource::variable(&body)?;
            if method == WriteMethod::DeleteVariable
                && !query::variable_list(hub, &scope)
                    .await?
                    .iter()
                    .any(|v| Some(v) == existing)
            {
                return Err(Error::Conflict("variable changed during scan"));
            }
            let mut progress = Progress::new(vec![key]);
            self.submit_guarded(method, body, expected, &mut progress, true, guard)
                .await?;
            return Ok(self
                .complete(Applied {
                    receipt,
                    terminal: progress.prior,
                })
                .await);
        }
        Ok(receipt)
    }

    async fn delete(&self, original: &Graph, preview: bool) -> Result<Applied> {
        let id: GraphId = original.id().parse()?;
        let scope = id.scope();
        let hub = self.hub()?;
        let locals = if scope_list(hub).await?.contains(scope.as_str()) {
            self.check_references(scope.as_str(), None, Some(id.as_str()))
                .await?;
            Some(query::variable_list(hub, scope.as_str()).await?)
        } else {
            None
        };
        if preview {
            return Ok(Applied {
                receipt: json!({"id":id,"message":msg("预览，未删除", "Preview only. Nothing deleted.")}),
                terminal: None,
            });
        }
        let mut keys = resources(original)?;
        keys.push(Resource::Scope(scope.clone()));
        let mut progress = Progress::new(keys);
        self.check_graph(original, false).await?;
        self.submit(
            WriteMethod::DeleteGraph,
            json!({"id":id}),
            Expected::AbsentGraph(id.clone()),
            &mut progress,
            locals.is_none(),
        )
        .await?;
        if let Some(previous) = locals {
            let cleanup = async {
                if graph_list(hub)
                    .await?
                    .iter()
                    .any(|row| row["id"] == id.as_str())
                {
                    return Err(Error::Conflict("rule still present"));
                }
                if !scope_list(hub).await?.contains(scope.as_str()) {
                    return Ok(());
                }
                self.check_references(scope.as_str(), None, None).await?;
                if previous != query::variable_list(hub, scope.as_str()).await? {
                    return Err(Error::Conflict("scope changed"));
                }
                self.submit(
                    WriteMethod::DeleteVariable,
                    json!({"scope":scope,"all":true}),
                    Expected::EmptyScope(scope.clone()),
                    &mut progress,
                    true,
                )
                .await?;
                Ok(())
            }
            .await;
            if let Err(error) = cleanup {
                if let Error::Unknown(detail) = error {
                    return Err(Error::Unknown(format!(
                        "rule {id} deleted; do not repeat deletion; cleanup of {scope}: {detail}"
                    )));
                }
                return Err(Error::Partial(format!(
                    "rule {id} deleted; do not repeat deletion; inspect {scope}: {error}"
                )));
            }
        }
        Ok(Applied {
            receipt: json!({"success":true,"id":id}),
            terminal: progress.prior,
        })
    }

    /// Only a definite rejection can reach this path. Observing a resource on
    /// read-back never grants ownership. Keep the same journal slot through
    /// cleanup so a crash or missing receipt cannot start a new submission.
    async fn compensate(
        &self,
        progress: &mut Progress,
        effects: &mut Vec<Resource>,
        created: &[Value],
        shell: Option<&Graph>,
    ) -> Result<()> {
        let hub = self.hub()?;
        for body in created.iter().rev() {
            let key = Resource::variable(body)?;
            if !progress.owned().contains(&key) {
                continue;
            }
            let Resource::Variable(scope, id) = &key else {
                unreachable!()
            };
            self.check_references(scope.as_str(), Some(id.as_str()), None)
                .await?;
            if !Expected::variable(WriteMethod::CreateVariable, body)?
                .matches(hub)
                .await?
            {
                return Err(Error::Conflict("created variable changed before cleanup"));
            }
            let params = json!({"scope":scope,"id":id});
            self.submit(
                WriteMethod::DeleteVariable,
                params,
                Expected::AbsentVariable(scope.clone(), id.clone()),
                progress,
                false,
            )
            .await?;
            effects.retain(|resource| resource != &key);
        }
        if let Some(shell) = shell {
            let id = shell.id().parse::<GraphId>()?;
            let key = Resource::Rule(id.clone());
            if effects.as_slice() == [key.clone()] && progress.owned().contains(&key) {
                let scope = id.scope();
                self.check_references(scope.as_str(), None, None).await?;
                if scope_list(hub).await?.contains(scope.as_str())
                    && !query::variable_list(hub, scope.as_str()).await?.is_empty()
                {
                    return Err(Error::Conflict("placeholder scope no longer empty"));
                }
                self.check_graph(shell, true).await?;
                self.submit(
                    WriteMethod::DeleteGraph,
                    json!({"id":id}),
                    Expected::AbsentGraph(id),
                    progress,
                    false,
                )
                .await?;
                effects.clear();
            }
        }
        if effects.is_empty()
            && let Some(last) = progress.prior.take()
        {
            self.journal.clear(&last).await?;
        }
        Ok(())
    }

    async fn apply(
        &self,
        prepared: Prepared,
        preview: bool,
        draft: Option<Uuid>,
    ) -> Result<Applied> {
        let Prepared { plan, variables } = prepared;
        let source = plan.candidate.original.as_ref();
        if plan.action() == Action::Delete {
            let original = source.ok_or(Error::Invalid("missing delete target"))?;
            return self.delete(original, preview).await;
        }
        if preview {
            return Ok(Applied {
                receipt: plan.preview(),
                terminal: None,
            });
        }
        if plan.action() == Action::None && plan.create.is_empty() {
            return Ok(Applied {
                receipt: plan.receipt,
                terminal: None,
            });
        }
        let graph = plan.graph().ok_or(Error::Invalid("missing candidate"))?;
        let mut keys = resources(graph)?;
        if let Some(original) = source {
            keys.extend(resources(original)?);
        }
        if plan.action() == Action::Create {
            keys.push(create_key(graph)?);
        }
        for var in &plan.candidate.declarations {
            keys.push(Resource::variable(var)?);
        }
        let mut unique = HashSet::new();
        keys.retain(|r| unique.insert(r.clone()));
        let mut progress = Progress::new(keys);
        progress.draft = draft;
        let mut effects = Vec::new();
        let mut confirmed_vars = vec![];
        let mut observed_vars = vec![];
        let mut expected_base = source.cloned();
        if plan.action() == Action::Create && !plan.create.is_empty() {
            self.require_unused(&graph.id().parse()?).await?;
            let mut raw = graph.raw().clone();
            raw["cfg"]["enable"] = json!(false);
            raw["nodes"] = json!([lookup("onLoad").unwrap().template("setup")]);
            let shell = Graph::try_from(raw)?;
            self.submit(
                WriteMethod::SaveGraph,
                shell.raw().clone(),
                Expected::graph(&shell, vec![])?,
                &mut progress,
                false,
            )
            .await?;
            effects.push(Resource::Rule(graph.id().parse()?));
            expected_base = Some(shell);
        }
        let result = async {
            for (index, record) in plan.create.iter().enumerate() {
                if let Some(base) = &expected_base {
                    self.check_graph(base, source.is_none()).await?;
                }
                let scope = record["scope"].as_str().ok_or(Error::Invalid("scope"))?;
                if scope_list(self.hub()?).await?.contains(scope)
                    && query::variable_list(self.hub()?, scope)
                        .await?
                        .iter()
                        .any(|v| v["id"] == record["id"])
                {
                    return Err(Error::Conflict("variable appeared during planning"));
                }
                let expected = Expected::variable(WriteMethod::CreateVariable, record)?;
                let key = Resource::variable(record)?;
                let last = plan.action() == Action::None && index + 1 == plan.create.len();
                let acknowledged = self
                    .submit(
                        WriteMethod::CreateVariable,
                        record.clone(),
                        expected,
                        &mut progress,
                        last,
                    )
                    .await?;
                if acknowledged {
                    confirmed_vars.push(label(record));
                } else {
                    observed_vars.push(label(record));
                }
                effects.push(key);
            }
            if plan.action() == Action::None {
                return Ok(());
            }
            let scopes: HashSet<_> = variables.iter().map(|(scope, _, _)| scope).collect();
            for scope in scopes {
                let vars = query::variable_list(self.hub()?, scope.as_str()).await?;
                let mut required = variables.iter().filter(|(s, _, _)| s == scope);
                if required.any(|(_, id, kind)| {
                    !vars
                        .iter()
                        .any(|v| v["id"] == id.as_str() && v["type"] == *kind)
                }) {
                    return Err(Error::Conflict("referenced variable changed"));
                }
            }
            if let Some(base) = &expected_base {
                self.check_graph(base, source.is_none()).await?;
            } else {
                self.require_unused(&graph.id().parse()?).await?;
            }
            let (method, params) = if plan.action() == Action::Toggle {
                let patch = json!({
                    "id": graph.id(),
                    "enable": graph.enabled(),
                    "userData": graph.raw()["cfg"]["userData"]
                });
                (WriteMethod::ChangeGraphConfig, patch)
            } else {
                (WriteMethod::SaveGraph, graph.raw().clone())
            };
            let expected = Expected::graph(graph, variables)?;
            self.submit(method, params, expected, &mut progress, true)
                .await?;
            Ok(())
        }
        .await;
        match result {
            Err(error @ Error::Unknown(_)) => Err(error),
            Err(error) if !effects.is_empty() => {
                if progress.write_rejected && matches!(error, Error::Rejected(_)) {
                    let shell = expected_base.as_ref().filter(|_| source.is_none());
                    if let Err(cleanup) = self
                        .compensate(&mut progress, &mut effects, &plan.create, shell)
                        .await
                    {
                        if matches!(cleanup, Error::Unknown(_)) {
                            return Err(cleanup);
                        }
                        return Err(Error::Partial(format!(
                            "{error}; check {}: {cleanup}",
                            effect_labels(&effects)
                        )));
                    }
                }
                if effects.is_empty() {
                    return Err(error);
                }
                Err(Error::Partial(format!(
                    "{} retained; {error}",
                    effect_labels(&effects)
                )))
            }
            Err(error) => Err(error),
            Ok(()) => {
                let mut receipt = plan.receipt;
                receipt["createdVariables"] = json!(confirmed_vars);
                if !observed_vars.is_empty() {
                    warn(
                        &mut receipt,
                        localized_format!(
                            "回读确认变量已存在，未认定归属：{}",
                            "Variable already exists. Ownership not established: {}",
                            observed_vars.join("，")
                        ),
                    );
                }
                Ok(Applied {
                    receipt,
                    terminal: progress.prior,
                })
            }
        }
    }

    /// Only the private bridge uses rule-local output slots. Use the existing
    /// variable journal and serialize the revision check with all graph edits.
    pub async fn publish_sample(
        &self,
        graph: &GraphId,
        hash: &mijia_rules::ContentRevision,
        guard: &(dyn Fn() -> bool + Sync),
        expected: Option<(&VariableId, u64)>,
        id: &VariableId,
        value: Value,
    ) -> Result<()> {
        let _slot = self
            .capacity
            .try_acquire()
            .map_err(|_| Error::Busy("mutation queue"))?;
        let _turn = self.connections.writer().lock().await;
        let _writer = self.journal.0.claim_writer().await?;
        self.check_pending(&[Resource::Rule(graph.clone())]).await?;
        let current = query::graph(self.hub()?, graph).await?;
        if !current.enabled() || current.revisions()?.hash != *hash {
            return Err(Error::Conflict("bridge rule disabled or edited"));
        }
        if let Some((request, stamp)) = expected
            && query::request_timestamp(self.hub()?, graph, request).await? != stamp
        {
            return Err(Error::Conflict("bridge request superseded"));
        }
        self.variable(
            &VariableEdit::Set {
                scope: graph.scope(),
                id: id.clone(),
                value,
            },
            false,
            guard,
        )
        .await?;
        Ok(())
    }

    pub async fn execute(&self, intent: &Intent, ctx: &Context, preview: bool) -> Result<Value> {
        let _slot = if preview {
            None
        } else {
            Some(
                self.capacity
                    .try_acquire()
                    .map_err(|_| Error::Busy("mutation queue"))?,
            )
        };
        let _turn = if preview {
            None
        } else {
            Some(self.connections.writer().lock().await)
        };
        let _writer = if preview {
            None
        } else {
            Some(self.journal.0.claim_writer().await?)
        };
        if let Intent::Variable(edit) = intent {
            return self.variable(edit, preview, &|| true).await;
        }
        if !preview && let Some(id) = intent.id() {
            self.check_pending(&[Resource::Rule(id.clone())]).await?;
        }
        let prepared = self.prepare(intent, ctx, preview).await?;
        let result = self.apply(prepared, preview, None).await?;
        Ok(self.complete(result).await)
    }

    pub async fn draft(
        &self,
        drafts: &Drafts,
        id: Uuid,
        devices: serde_json::Map<String, Value>,
    ) -> Result<Value> {
        let _slot = self
            .capacity
            .try_acquire()
            .map_err(|_| Error::Busy("mutation queue"))?;
        let _turn = self.connections.writer().lock().await;
        let _writer = self.journal.0.claim_writer().await?;
        let hub = self.hub()?;
        let reservation = drafts.reserve_for(id, Some(active_identity(hub)?)).await?;
        let commit = match reservation {
            Reservation::Saved(graph_id) => {
                return Ok(
                    json!({"graphId":graph_id,"message":msg("草稿已提交", "Draft committed")}),
                );
            }
            Reservation::Active(commit) => *commit,
        };
        let graph_id = commit.graph_id().clone();
        let ctx = Context {
            scope: graph_id.scope(),
            devices,
        };
        let operation = async {
            let variables = commit
                .draft
                .variables
                .iter()
                .cloned()
                .map(|var| {
                    serde_json::from_value::<Declaration>(var)
                        .map_err(|_| Error::Invalid("draft variable"))
                })
                .collect::<Result<Vec<_>>>()?;
            let intent = Intent::Create {
                id: graph_id.clone(),
                name: commit.draft.name.clone(),
                enable: commit.draft.enable,
                nodes: commit.draft.nodes.clone(),
                variables,
            };
            if commit.recovering {
                let candidate = self.candidate(&intent, None, &ctx).await?;
                let graph = candidate
                    .graph
                    .as_ref()
                    .ok_or(Error::Invalid("missing draft candidate"))?;
                let digest = graph_digest(graph)?;
                let unknown = || Error::Unknown(format!("draft {id} / {graph_id}"));
                let mut variables = Vec::new();
                for declaration in &candidate.declarations {
                    variables.push((
                        ctx.scope.clone(),
                        declaration["id"].as_str().unwrap().parse()?,
                        declaration["type"].as_str().unwrap().to_owned(),
                    ));
                }
                let mut terminal = None;
                for pending in self.journal.pending(active_identity(hub)?).await? {
                    if pending.draft != Some(id) {
                        continue;
                    }
                    if terminal.is_some()
                        || !pending.terminal
                        || pending.method != WriteMethod::SaveGraph
                        || !pending.expected.is_save_of(&graph_id, digest)
                        || !self.confirm(&pending).await
                    {
                        return Err(Error::Unknown(pending.description()));
                    }
                    terminal = Some(pending);
                }
                if terminal.is_none() {
                    let expected = Expected::graph(graph, variables)?;
                    if !tokio::time::timeout(READ_TIMEOUT, expected.matches(hub))
                        .await
                        .is_ok_and(|r| matches!(r, Ok(true)))
                        || self.hub().is_err()
                    {
                        return Err(unknown());
                    }
                }
                return Ok(Applied {
                    receipt: json!({}),
                    terminal,
                });
            }
            let prepared = self.prepare(&intent, &ctx, false).await?;
            self.apply(prepared, false, Some(id)).await
        }
        .await;
        match operation {
            Err(error) => {
                if !commit.recovering && !matches!(error, Error::Unknown(_) | Error::Partial(_)) {
                    drafts.finish(commit, false).await?;
                }
                Err(error)
            }
            Ok(applied) => {
                let mut receipt = json!({"graphId":graph_id,"nodeCount":commit.draft.nodes.len(),"message":msg("草稿已提交", "Draft committed")});
                if let Some(warnings) = applied.receipt.get("warnings") {
                    receipt["warnings"] = warnings.clone();
                }
                match drafts.finish(commit, true).await {
                    Ok(true) => {}
                    Ok(false) => {
                        receipt["note"] = json!(msg(
                            "规则已保存，草稿已过期或被丢弃，请勿重复提交",
                            "Rule saved. The draft expired or was discarded. Do not resubmit."
                        ));
                    }
                    Err(_) => {
                        receipt["note"] = json!(msg(
                            "规则已保存，草稿状态未能更新，请勿重复提交",
                            "Rule saved. Draft status could not be updated. Do not resubmit."
                        ));
                        return Ok(receipt);
                    }
                }
                Ok(self
                    .complete(Applied {
                        receipt,
                        terminal: applied.terminal,
                    })
                    .await)
            }
        }
    }
}
