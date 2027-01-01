//! Offline requests deliberately have no client, credentials or gateway fallback.
use super::{Value, msg, read};
use mijia_service::simulation;
use std::path::{Path, PathBuf};

pub struct Rehearsal {
    before: Option<PathBuf>,
    graph: PathBuf,
    scenario: PathBuf,
}

fn document(path: &Path) -> Result<Value, String> {
    let source = read(path).map_err(|e| e.user_message())?;
    serde_json::from_str(source.trim_start_matches('\u{feff}')).map_err(|error| {
        mijia_service::localized_format!(
            "JSON 文件格式有误，第 {} 行第 {} 列",
            "Invalid JSON at line {}, column {}",
            error.line(),
            error.column()
        )
    })
}

impl Rehearsal {
    pub fn parse(args: &[String]) -> Result<Self, &'static str> {
        let usage = msg(
            "请提供规则和场景 JSON 文件，compare 需要修改前后两份规则。详见 --help。",
            "Supply a graph and scenario JSON file. Compare requires both graphs. See --help.",
        );
        let (op, paths) = args.split_first().ok_or(usage)?;
        let paths = match paths.split_last() {
            Some((flag, rest)) if flag == "--json" => rest,
            _ => paths,
        };
        if paths.iter().any(|s| s.is_empty() || s.starts_with('-')) {
            return Err(usage);
        }
        let (before, graph, scenario) = match (op.as_str(), paths) {
            ("simulate", [graph, scenario]) => (None, graph, scenario),
            ("compare", [before, graph, scenario]) => (Some(before.into()), graph, scenario),
            _ => return Err(usage),
        };
        Ok(Self {
            before,
            graph: graph.into(),
            scenario: scenario.into(),
        })
    }

    pub fn run(&self) -> Result<Value, String> {
        let graph = document(&self.graph)?;
        let scenario = document(&self.scenario)?;
        match &self.before {
            Some(before) => simulation::compare(&document(before)?, &graph, &scenario),
            None => match graph {
                Value::Array(graphs)
                    if graphs.first().is_some_and(|g| g.get("nodes").is_some()) =>
                {
                    simulation::joint(graphs, scenario)
                }
                graph => simulation::simulate(&graph, &scenario),
            },
        }
    }
}
