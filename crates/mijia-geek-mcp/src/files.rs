use mijia_service::language::msg;
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
};

use mijia_mcp::client::{Client, Tools, require_callable};
use mijia_service::{
    Error, Result,
    query::{check_round_trip, valid_file_revision},
};
use serde_json::{Value, json};
use tempfile::NamedTempFile;

mod rehearsal;
mod scan;
pub use rehearsal::Rehearsal;
mod shared;
#[cfg(test)]
mod tests;

pub enum Command {
    Pull(PathBuf, Vec<String>),
    Status(PathBuf),
    Recovery(mijia_mcp::client::Recovery),
    Push(Vec<PathBuf>, bool),
    Call(String, Value),
    Check(Vec<String>),
    Scan {
        ids: Vec<String>,
        local: bool,
        shared: bool,
        details: bool,
        verify: bool,
    },
}

struct Rule {
    id: String,
    name: Option<String>,
    enabled: Option<bool>,
    base: String,
    layout: Option<String>,
    text: String,
}

fn check_id(id: &str) -> Result<()> {
    if id.is_empty()
        || id == "undefined"
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(Error::Invalid("invalid rule file ID"));
    }
    Ok(())
}

fn hash(value: Option<&str>) -> Result<String> {
    value
        .filter(|v| valid_file_revision(v))
        .map(str::to_owned)
        .ok_or(Error::Invalid("missing or invalid revision"))
}

fn layout_receipt(data: &Value, required: bool) -> Result<Option<String>> {
    match data.get("layoutHash") {
        Some(value) => hash(value.as_str()).map(Some),
        None if required => Err(Error::Protocol("missing layout receipt")),
        None => Ok(None),
    }
}

fn has_body(text: &str) -> bool {
    text.lines().map(str::trim).any(|line|{
        let mut fields=line.split_whitespace();
        !line.is_empty() && !line.starts_with('#') && !matches!((fields.next(),fields.next()),(Some("var"),Some(name)) if name.starts_with('$'))
    })
}

// Preserve the original body and identify reserved headers without a full
// encode/parse round-trip. Notes after the first card are part of the body.
fn split_headers(mut rest: &str) -> Result<(HashMap<&str, &str>, &str)> {
    let mut header = HashMap::new();
    while !rest.is_empty() {
        let (line, next) = rest.split_once('\n').unwrap_or((rest, ""));
        let line = line.trim();
        if !line.is_empty() && !line.starts_with('#') {
            break;
        }
        if let Some((key, value)) = line.strip_prefix("# ").and_then(|s| s.split_once(':'))
            && matches!(key, "id" | "name" | "enable" | "base" | "layout")
            && header.insert(key, value.trim()).is_some()
        {
            return Err(Error::Invalid("ambiguous rule file header"));
        }
        rest = next;
    }
    Ok((header, rest.trim_end()))
}

impl Rule {
    fn parse(source: &str) -> Result<Self> {
        let (header, body) = split_headers(source.trim_start_matches('\u{feff}'))?;
        let id = header
            .get("id")
            .copied()
            .ok_or(Error::Invalid("missing rule ID"))?;
        check_id(id)?;
        let base = hash(header.get("base").copied())?;
        let layout = header.get("layout").map(|s| hash(Some(s))).transpose()?;
        let enabled = header
            .get("enable")
            .map(|v| {
                v.parse::<bool>()
                    .map_err(|_| Error::Invalid("invalid enable header"))
            })
            .transpose()?;
        let text = body.replace("\r\n", "\n");
        if !has_body(&text) {
            return Err(Error::Invalid("rule file has no cards"));
        }
        Ok(Self {
            id: id.into(),
            name: header.get("name").copied().map(str::to_owned),
            enabled,
            base,
            layout,
            text,
        })
    }

    fn receipt(data: &Value, id: &str, previous: Option<&Self>) -> Result<Self> {
        check_id(id)?;
        if data["truncated"] == true
            || data
                .get("id")
                .or_else(|| data.get("graphId"))
                .is_none_or(|v| v != id)
            || data.get("graphId").is_some_and(|v| v != id)
            || previous.is_some_and(|p| p.id != id)
        {
            return Err(Error::Conflict(
                "receipt incomplete or for a different rule; verify the hub before retrying",
            ));
        }
        let base = hash(data["hash"].as_str())?;
        let layout = layout_receipt(data, previous.is_some_and(|p| p.layout.is_some()))?;
        if data.get("enable").is_some_and(|value| !value.is_boolean())
            || data.get("name").is_some_and(|value| !value.is_string())
        {
            return Err(Error::Protocol("invalid rule metadata"));
        }
        let text = Self::receipt_text(data)?.to_owned();
        let name = data["name"]
            .as_str()
            .or_else(|| previous.and_then(|p| p.name.as_deref()))
            .map(|s| s.replace(['\n', '\r'], " ").trim().to_owned());
        let enabled = data["enable"]
            .as_bool()
            .or_else(|| previous.and_then(|p| p.enabled));
        Ok(Self {
            id: id.to_owned(),
            name,
            enabled,
            base,
            layout,
            text,
        })
    }

    fn receipt_text(data: &Value) -> Result<&str> {
        let text = data["text"]
            .as_str()
            .filter(|s| has_body(s))
            .ok_or(Error::Protocol("empty receipt body"))?;
        if !split_headers(text)?.0.is_empty() {
            return Err(Error::Protocol("unexpected metadata in rule body"));
        }
        Ok(text)
    }

    fn matches_status(&self, data: &Value) -> Result<bool> {
        if data["id"] != self.id
            || data.get("graphId").is_some_and(|id| id != &self.id)
            || data["truncated"] == true
        {
            return Err(Error::Protocol("invalid status receipt"));
        }
        let base = hash(data["hash"].as_str())?;
        let layout = layout_receipt(data, self.layout.is_some())?;
        Ok(self.base == base && (self.layout.is_none() || self.layout == layout))
    }

    fn metadata_matches(&self, data: &Value) -> bool {
        // Old rule files may omit one or both metadata headers.
        self.name.as_deref().is_none_or(|name| {
            data.get("name").is_none_or(|raw| {
                raw.as_str()
                    .is_some_and(|s| s.replace(['\n', '\r'], " ").trim() == name)
            })
        }) && self
            .enabled
            .is_none_or(|enabled| data.get("enable").is_none_or(|v| *v == enabled))
    }

    fn status(&self, data: &Value) -> Result<&'static str> {
        if !self.matches_status(data)? {
            return Ok(msg("中枢版本已变", "hub revision changed"));
        }
        let saved = Self::receipt_text(data)?;
        if !self.metadata_matches(data) {
            return Ok(msg(
                "名称或启用状态与中枢不同",
                "name or enabled state differs from hub",
            ));
        }
        if self.text != saved.trim_end().replace("\r\n", "\n") {
            return Ok(msg("本地正文未提交", "local edits not pushed"));
        }
        Ok(msg("未变更", "unchanged"))
    }

    fn encode(&self) -> String {
        let mut header = format!("# id: {}\n", self.id);
        if let Some(name) = &self.name {
            header.push_str(&format!("# name: {name}\n"));
        }
        if let Some(value) = self.enabled {
            header.push_str(&format!("# enable: {value}\n"));
        }
        header.push_str(&format!("# base: {}\n", self.base));
        if let Some(layout) = &self.layout {
            header.push_str(&format!("# layout: {layout}\n"));
        }
        format!("{header}\n{}\n", self.text.trim_end())
    }

    fn arguments(&self, preview: bool) -> Value {
        let mut args = json!({"id":self.id,"text":self.text,"baseHash":self.base,"dryRun":preview});
        if let Some(layout) = &self.layout {
            args["baseLayoutHash"] = json!(layout);
        }
        args
    }
}

fn read(path: &Path) -> Result<String> {
    let meta = path
        .symlink_metadata()
        .map_err(|_| Error::Storage("missing rule file"))?;
    if !meta.is_file() || meta.len() > 8 * 1024 * 1024 {
        return Err(Error::Invalid(
            "expected regular UTF-8 rule file under 8 MiB",
        ));
    }
    fs::read_to_string(path).map_err(|_| Error::Storage("unreadable rule file"))
}

fn save(rule: &Rule, path: &Path, previous: Option<&str>) -> Result<()> {
    let encoded = rule.encode();
    if previous == Some(encoded.as_str()) {
        if read(path)? != encoded {
            return Err(Error::Conflict("rule file changed during the request"));
        }
        return Ok(());
    }
    store_text(path, &encoded, previous)
}

fn store_text(path: &Path, encoded: &str, previous: Option<&str>) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut file =
        NamedTempFile::new_in(parent).map_err(|_| Error::Storage("cannot create private file"))?;
    file.write_all(encoded.as_bytes())
        .map_err(|_| Error::Storage("cannot write rule file"))?;
    file.as_file()
        .sync_all()
        .map_err(|_| Error::Storage("cannot sync rule file"))?;
    if let Some(before) = previous {
        if read(path)? != before {
            return Err(Error::Conflict("rule file changed during the request"));
        }
        file.persist(path)
            .map_err(|_| Error::Storage("cannot replace rule file"))?;
    } else {
        file.persist_noclobber(path)
            .map_err(|_| Error::Storage("cannot create rule file"))?;
    }
    Ok(())
}

enum List {
    Graphs,
    Devices,
}

async fn targets(client: &dyn Tools, ids: &[String], list: List) -> Result<Vec<String>> {
    if !ids.is_empty() {
        return Ok(ids.to_vec());
    }
    let (tool, field, key) = match list {
        List::Graphs => ("mijia_get_graphs", "graphs", "id"),
        List::Devices => ("mijia_get_devices", "devices", "did"),
    };
    let result = client.call(tool, json!({"response_format":"json"})).await?;
    let rows = result[field]
        .as_array()
        .ok_or(Error::Protocol("missing inventory"))?;
    if result["truncated"] == true || result["count"].as_u64() != Some(rows.len() as u64) {
        return Err(Error::Protocol("incomplete inventory"));
    }
    let mut seen = HashSet::with_capacity(rows.len());
    rows.iter()
        .map(|g| {
            let id = g[key]
                .as_str()
                .filter(|id| !id.trim().is_empty())
                .ok_or(Error::Protocol("missing ID"))?;
            if matches!(list, List::Graphs) {
                check_id(id)?;
            }
            if !seen.insert(id) {
                return Err(Error::Protocol("duplicate inventory ID"));
            }
            Ok(id.to_owned())
        })
        .collect()
}

impl Command {
    pub fn parse(args: &[String]) -> std::result::Result<Self, &'static str> {
        let (command, rest) = args
            .split_first()
            .ok_or(msg("请指定 rules 子命令", "expected rules subcommand"))?;
        let mut dir = None;
        let mut preview = false;
        let mut local = false;
        let mut shared = false;
        let mut details = false;
        let mut verify = false;
        let mut items = vec![];
        let mut args = rest.iter();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--dry-run" if command == "push" => preview = true,
                "--local" if command == "scan" && !local => local = true,
                "--shared" if command == "scan" && !shared => shared = true,
                "--details" if command == "scan" && !details => details = true,
                "--verify" if command == "scan" && !verify => verify = true,
                "--dir" if matches!(command.as_str(), "pull" | "status") => {
                    dir = Some(PathBuf::from(
                        args.next()
                            .filter(|s| !s.is_empty() && !s.starts_with('-'))
                            .ok_or(msg("请指定目录", "missing directory"))?,
                    ))
                }
                other if other.starts_with('-') => {
                    return Err(msg("rules 选项无效", "invalid rules option"));
                }
                _ => items.push(arg.clone()),
            }
        }
        let dir = dir.unwrap_or_else(|| "rules".into());
        match command.as_str() {
            "pull" => Ok(Self::Pull(dir, items)),
            "status" if items.is_empty() => Ok(Self::Status(dir)),
            "recovery" => mijia_mcp::client::Recovery::parse(&items).map(Self::Recovery),
            "push" if !items.is_empty() => Ok(Self::Push(
                items.into_iter().map(PathBuf::from).collect(),
                preview,
            )),
            "check" => Ok(Self::Check(items)),
            "scan" => {
                let mut seen = HashSet::new();
                if items
                    .iter()
                    .any(|id| id.trim().is_empty() || !seen.insert(id))
                {
                    return Err(msg(
                        "请提供非空且不重复的设备 ID",
                        "expected nonempty, unique device IDs",
                    ));
                }
                Ok(Self::Scan {
                    ids: items,
                    local,
                    shared,
                    details,
                    verify,
                })
            }
            "call" if (1..=2).contains(&items.len()) => {
                require_callable(&items[0])?;
                let args = if let Some(text) = items.get(1) {
                    serde_json::from_str(text)
                        .map_err(|_| msg("参数不是有效的 JSON", "invalid argument JSON"))?
                } else {
                    json!({})
                };
                if !args.is_object() || !items[0].starts_with("mijia_") {
                    return Err(msg(
                        "请使用米家工具名和 JSON 对象参数",
                        "expected a Mijia tool and object arguments",
                    ));
                }
                Ok(Self::Call(items[0].clone(), args))
            }
            _ => Err(msg(
                "请使用 rules pull、status、push、call、check、simulate、compare 或 scan",
                "expected rules pull, status, push, call, check, simulate, compare or scan",
            )),
        }
    }

    pub async fn run(&self) -> Result<()> {
        let endpoint = std::env::var("OH_MY_SAGE_URL")
            .map_err(|_| Error::Invalid(msg("缺少 OH_MY_SAGE_URL", "missing OH_MY_SAGE_URL")))?;
        let token = std::env::var("OH_MY_SAGE_TOKEN").ok();
        if let Self::Recovery(request) = self {
            println!("{}", request.run(&endpoint, token).await?);
            return Ok(());
        }
        let client = Client::connect(&endpoint, token).await?;
        let result = if matches!(self, Self::Scan { shared: true, .. }) {
            match shared::Reader::new(client.shared_reader()) {
                Ok(reader) => self.execute(&reader).await,
                Err(error) => Err(error),
            }
        } else {
            self.execute(&client).await
        };
        client.close().await;
        result
    }

    async fn execute(&self, client: &dyn Tools) -> Result<()> {
        match self {
            Self::Recovery(_) => return Err(Error::Invalid("local recovery only")),
            Self::Pull(dir, ids) => {
                fs::create_dir_all(dir)
                    .map_err(|_| Error::Storage("cannot create rules directory"))?;
                for id in targets(client, ids, List::Graphs).await? {
                    check_id(&id)?;
                    let path = dir.join(format!("{id}.rule"));
                    let prior = if path
                        .try_exists()
                        .map_err(|_| Error::Storage("cannot inspect local file"))?
                    {
                        Some(read(&path)?)
                    } else {
                        None
                    };
                    let previous = prior.as_deref().map(Rule::parse).transpose()?;
                    if previous.as_ref().is_some_and(|r| r.id != id) {
                        return Err(Error::Conflict("local rule ID differs from requested ID"));
                    }
                    let data = client
                        .call("mijia_get_graph", json!({"id":id,"format":"text"}))
                        .await?;
                    let rule = Rule::receipt(&data, &id, previous.as_ref())?;
                    // The header tracks the last hub revision, not local edits.
                    // Refresh metadata only when the two rule bodies agree.
                    if let Some(local) = previous
                        && local.text != rule.text.trim_end().replace("\r\n", "\n")
                    {
                        return Err(Error::Conflict(
                            "local rule body differs from the hub; file retained, review edits before pulling again",
                        ));
                    }
                    save(&rule, &path, prior.as_deref())?;
                    println!("{} {}", rule.id, rule.name.as_deref().unwrap_or(&rule.id));
                }
            }
            Self::Status(dir) => {
                let mut entries = fs::read_dir(dir)
                    .map_err(|_| Error::Storage("cannot list rules"))?
                    .map(|entry| entry.map(|e| e.path()))
                    .collect::<std::io::Result<Vec<_>>>()
                    .map_err(|_| Error::Storage("cannot list rules"))?;
                entries.sort();
                for path in entries
                    .into_iter()
                    .filter(|p| p.extension().is_some_and(|s| s == "rule"))
                {
                    let rule = Rule::parse(&read(&path)?)?;
                    let data = client
                        .call("mijia_get_graph", json!({"id":rule.id,"format":"text"}))
                        .await?;
                    println!("{} {}", rule.status(&data)?, path.display());
                }
            }
            Self::Push(paths, preview) => {
                for path in paths {
                    let source = read(path)?;
                    let rule = Rule::parse(&source)?;
                    // Text replacement cannot change metadata. Reject stale or edited
                    // headers before sending anything, including a dry run.
                    let saved = client
                        .call("mijia_get_graph", json!({"id":rule.id,"detail":"summary"}))
                        .await?;
                    if !rule.matches_status(&saved)? {
                        return Err(Error::Conflict(msg(
                            "中枢版本已变，请先核对本地改动",
                            "hub revision changed, review local edits",
                        )));
                    }
                    if !rule.metadata_matches(&saved) {
                        return Err(Error::Conflict(msg(
                            "文件头的名称和启用状态与中枢不符。请单独修改规则名称或启用状态，再同步文件头",
                            "name or enabled state differs from hub. Edit these separately and sync headers",
                        )));
                    }
                    let data = client
                        .call("mijia_put_graph_text", rule.arguments(*preview))
                        .await?;
                    if *preview
                        && (data["truncated"] == true
                            || data.get("id").is_some_and(|id| id != rule.id.as_str())
                            || data["graphId"] != rule.id
                            || hash(data["hash"].as_str()).is_err()
                            || layout_receipt(&data, rule.layout.is_some()).is_err())
                    {
                        return Err(Error::Protocol("incomplete or mismatched preview"));
                    }
                    if data["truncated"] == true {
                        return Err(Error::Partial(mijia_service::localized_format!(
                            "{}：回执被截断，保留本地文件，勿重复提交",
                            "{}: truncated receipt; local file retained, do not resubmit",
                            rule.id
                        )));
                    }
                    if !*preview {
                        let updated = Rule::receipt(&data, &rule.id, Some(&rule))
                            .and_then(|next| save(&next, path, Some(&source)));
                        if updated.is_err() {
                            return Err(Error::Partial(mijia_service::localized_format!(
                                "{}：保留了本地文件，再次提交前请先核对中枢",
                                "{}: local file retained; check the hub before resubmitting",
                                rule.id
                            )));
                        }
                    }
                    println!("{data}");
                }
            }
            Self::Check(ids) => {
                let mut listing = client
                    .call("mijia_call_api", json!({"method":"getDevList","params":{}}))
                    .await?;
                if listing["truncated"] == true {
                    return Err(Error::Protocol("incomplete devices"));
                }
                let devices = listing
                    .get_mut("result")
                    .and_then(|d| d.get_mut("devList"))
                    .and_then(Value::as_object_mut)
                    .ok_or(Error::Protocol("missing devices"))?;
                for id in targets(client, ids, List::Graphs).await? {
                    check_id(&id)?;
                    let mut data = client
                        .call("mijia_get_graph", json!({"id":id,"detail":"full"}))
                        .await?;
                    if data["truncated"] == true || data["graph"]["id"] != id {
                        return Err(Error::Conflict("mismatched graph ID"));
                    }
                    let count = check_round_trip(data["graph"].take(), devices)?;
                    println!("{id}: {count} {}", msg("个节点", "nodes"));
                }
            }
            Self::Scan {
                ids,
                local,
                shared,
                details,
                verify,
            } => {
                let archive = std::env::var_os("OH_MY_SAGE_EVIDENCE_DIR").map(PathBuf::from);
                if archive
                    .as_ref()
                    .is_some_and(|d| !d.is_absolute() || !d.is_dir())
                {
                    return Err(Error::Invalid("OH_MY_SAGE_EVIDENCE_DIR"));
                }
                let result = scan::run(client, ids, *local, *shared, *details, *verify).await?;
                let text = result.to_string();
                if let Some(dir) = archive {
                    let stamp = result["checkedAt"]
                        .as_u64()
                        .ok_or(Error::Protocol("scan time"))?;
                    store_text(&dir.join(format!("scan-{stamp}.json")), &text, None)?;
                }
                println!("{text}");
            }
            Self::Call(name, args) => {
                require_callable(name).map_err(Error::Invalid)?;
                println!("{}", client.call(name, args.clone()).await?);
            }
        }
        Ok(())
    }
}
