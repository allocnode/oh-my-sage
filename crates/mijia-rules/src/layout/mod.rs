//! Pure layout and advisory geometry. The hub remains the owner of each
//! existing position unless the caller explicitly requests full layout.
use crate::language::msg;
mod placement;
mod routes;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

use crate::{
    model::ModelError,
    nodes::{WireIndex, links},
};

pub use placement::arrange;

const GAP: f64 = 24.;
const HGAP: f64 = 150.;
const VGAP: f64 = 80.;
const REGION_GAP: f64 = 240.;
const ORIGIN: f64 = 100.;

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    fn dimensions(node: &Value) -> Self {
        let p = &node["cfg"]["pos"];
        let ports = ["inputs", "outputs"]
            .iter()
            .filter_map(|key| node[key].as_object().map(|map| map.len()))
            .max()
            .unwrap_or_default();
        let estimate = if node["type"] == "nop" {
            400.
        } else {
            164. + 40. * ports.saturating_sub(3) as f64
        };
        Self {
            x: 0.,
            y: 0.,
            width: p["width"].as_f64().filter(|n| *n > 0.).unwrap_or(528.),
            height: p["height"].as_f64().filter(|n| *n > 0.).unwrap_or(estimate),
        }
    }
    fn stored(node: &Value) -> Option<Self> {
        let pos = &node["cfg"]["pos"];
        Some(Self {
            x: pos["x"].as_f64()?,
            y: pos["y"].as_f64()?,
            ..Self::dimensions(node)
        })
    }
    fn safe(self, node: &Value) -> Self {
        let (w, h) = match node["type"].as_str() {
            Some("deviceGet") => (748., 172.),
            Some("deviceOutput") => (736., 172.),
            Some("deviceInput") => (584., 224.),
            Some("logicOr" | "signalOr") => (528., 180.),
            _ => (0., 0.),
        };
        Self {
            width: self.width.max(w),
            height: self.height.max(h),
            ..self
        }
    }
    fn right(self) -> f64 {
        self.x + self.width
    }
    fn bottom(self) -> f64 {
        self.y + self.height
    }
    fn center(self) -> f64 {
        self.y + self.height / 2.
    }
    fn intersects(self, other: Self, margin: f64) -> bool {
        self.x < other.right() + margin
            && other.x < self.right() + margin
            && self.y < other.bottom() + margin
            && other.y < self.bottom() + margin
    }
    fn bounds(items: impl Iterator<Item = Self>) -> Option<Self> {
        items.reduce(|a, b| {
            let x = a.x.min(b.x);
            let y = a.y.min(b.y);
            Self {
                x,
                y,
                width: a.right().max(b.right()) - x,
                height: a.bottom().max(b.bottom()) - y,
            }
        })
    }
}

#[derive(Debug, Clone, Copy)]
struct Edge {
    from: usize,
    to: usize,
    output: usize,
    input: usize,
}

fn name(node: &Value) -> &str {
    node["id"].as_str().unwrap_or_default()
}

fn edges(nodes: &[Value]) -> Vec<Edge> {
    let wires = WireIndex::new(nodes);
    let ids: HashMap<_, _> = nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| n["type"] != "nop")
        .map(|(i, n)| (name(n), i))
        .collect();
    let mut result = vec![];
    for (from, node) in nodes.iter().enumerate() {
        if node["type"] == "nop" {
            continue;
        }
        for (port, link) in links(node) {
            let Some(target) = wires.destination(link) else {
                continue;
            };
            let dst = link
                .strip_prefix(target)
                .and_then(|suffix| suffix.strip_prefix('.'))
                .unwrap_or_default();
            let Some(&to) = ids.get(target) else {
                continue;
            };
            if to == from {
                continue;
            }
            let index = |v: &Value, key: &str| {
                v.as_object()
                    .and_then(|m| m.keys().position(|p| p == key))
                    .unwrap_or(0)
            };
            result.push(Edge {
                from,
                to,
                output: index(&node["outputs"], port),
                input: index(&nodes[to]["inputs"], dst),
            });
        }
    }
    result
}

fn groups(ids: &[usize], edges: &[Edge]) -> Vec<Vec<usize>> {
    let mut neighbors: HashMap<_, Vec<usize>> = ids.iter().map(|id| (*id, vec![])).collect();
    for edge in edges {
        if neighbors.contains_key(&edge.from) && neighbors.contains_key(&edge.to) {
            neighbors.get_mut(&edge.from).unwrap().push(edge.to);
            neighbors.get_mut(&edge.to).unwrap().push(edge.from);
        }
    }
    let mut visited = HashSet::new();
    let mut groups = vec![];
    for id in ids {
        if !visited.insert(*id) {
            continue;
        }
        let mut stack = vec![*id];
        let mut group = vec![];
        while let Some(i) = stack.pop() {
            group.push(i);
            for &j in &neighbors[&i] {
                if visited.insert(j) {
                    stack.push(j);
                }
            }
        }
        group.sort_unstable();
        groups.push(group);
    }
    groups
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Options {
    pub mode: Mode,
    pub pinned: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Incremental,
    Full,
}

pub struct Layout {
    pub nodes: Vec<Value>,
    pub placed: Vec<String>,
    pub report: Report,
}

#[derive(Default, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub node_count: usize,
    pub overlaps: Vec<[String; 2]>,
    pub possible_overlaps: Vec<[String; 2]>,
    pub edges_through_cards: Vec<Value>,
    pub crossings: usize,
    pub back_edges: usize,
    pub regions: Vec<Value>,
    pub missing_positions: Vec<String>,
    pub model: Value,
}

pub fn report(nodes: &[Value]) -> Report {
    let mut result = Report {
        node_count: nodes.len(),
        model: json!({"sizes":msg("按已保存尺寸检查重叠，按保守尺寸预留 24 像素", "Overlaps use saved sizes. Conservative sizes include 24 pixels of clearance."),"routes":msg("贝塞尔曲线近似，穿卡及交叉是估计值", "Routes use approximate Bézier curves. Crossings and links through cards are estimates."),"verifiedInNativeUi":false}),
        ..Default::default()
    };
    let positions: Vec<_> = nodes.iter().map(Rect::stored).collect();
    for (i, pos) in positions.iter().enumerate() {
        let Some(a) = pos else {
            result.missing_positions.push(name(&nodes[i]).into());
            continue;
        };
        for (j, pos) in positions.iter().enumerate().skip(i + 1) {
            let Some(b) = pos else {
                continue;
            };
            let pair = || [name(&nodes[i]).to_owned(), name(&nodes[j]).to_owned()];
            if a.intersects(*b, 0.) {
                result.overlaps.push(pair());
            } else if a.safe(&nodes[i]).intersects(b.safe(&nodes[j]), GAP) {
                result.possible_overlaps.push(pair());
            }
        }
    }
    let edges = edges(nodes);
    let ids: Vec<_> = nodes
        .iter()
        .enumerate()
        .filter_map(|(i, n)| (n["type"] != "nop").then_some(i))
        .collect();
    for group in groups(&ids, &edges) {
        if let Some(bounds) = Rect::bounds(group.iter().filter_map(|&i| positions[i])) {
            result.regions.push(json!({"ids":group.iter().map(|&i|name(&nodes[i])).collect::<Vec<_>>(),"box":bounds}));
        }
    }
    routes::inspect(nodes, &positions, &edges, &mut result);
    result
}

pub fn positions(nodes: &mut [Value], updates: &Value) -> Result<(), ModelError> {
    let update = updates
        .as_object()
        .ok_or(ModelError::Incomplete("positions"))?;
    for (id, pos) in update {
        if !nodes.iter().any(|node| name(node) == id)
            || !pos.is_object()
            || !pos["x"].is_number()
            || !pos["y"].is_number()
        {
            return Err(ModelError::Incomplete("position"));
        }
        for key in ["x", "y", "width", "height"] {
            if let Some(field) = pos.get(key)
                && field.as_f64().is_none_or(|n| {
                    !n.is_finite() || (matches!(key, "width" | "height") && n <= 0.)
                })
            {
                return Err(ModelError::Incomplete("dimensions"));
            }
        }
    }
    for node in nodes {
        if let Some(pos) = update.get(name(node)) {
            if !node["cfg"].is_object() {
                return Err(ModelError::Incomplete("cfg"));
            }
            if !node["cfg"]["pos"].is_object() {
                node["cfg"]["pos"] = json!({});
            }
            for key in ["x", "y", "width", "height"] {
                if let Some(value) = pos.get(key) {
                    node["cfg"]["pos"][key] = value.clone();
                }
            }
        }
    }
    Ok(())
}
