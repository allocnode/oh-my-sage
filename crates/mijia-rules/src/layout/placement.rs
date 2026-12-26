use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};

use super::{
    Edge, GAP, HGAP, Layout, Mode, ORIGIN, Options, REGION_GAP, Rect, VGAP, edges, groups, name,
    report,
};
use crate::model::ModelError;

/// Assign longest-path ranks after removing DFS back edges. The actual links
/// are preserved. Process sources first, including disconnected cycles.
fn columns(group: &[usize], edges: &[Edge]) -> Vec<Vec<usize>> {
    let members: HashSet<usize> = group.iter().copied().collect();
    let mut adj: HashMap<usize, Vec<usize>> = group.iter().map(|&i| (i, vec![])).collect();
    let mut incoming = HashSet::new();
    for edge in edges {
        if members.contains(&edge.from) && members.contains(&edge.to) {
            adj.get_mut(&edge.from).unwrap().push(edge.to);
            incoming.insert(edge.to);
        }
    }
    let mut forward = Vec::new();
    let mut seen = HashSet::new();
    let mut active = HashSet::new();
    for start in group
        .iter()
        .filter(|id| !incoming.contains(id))
        .chain(group)
    {
        if !seen.insert(*start) {
            continue;
        }
        active.insert(*start);
        let mut stack = vec![(*start, 0)];
        while let Some((node, index)) = stack.pop() {
            let Some(&next) = adj[&node].get(index) else {
                active.remove(&node);
                continue;
            };
            stack.push((node, index + 1));
            if active.contains(&next) {
                forward.push((next, node));
                continue;
            }
            forward.push((node, next));
            if seen.insert(next) {
                active.insert(next);
                stack.push((next, 0));
            }
        }
    }
    let mut predecessors: HashMap<usize, Vec<usize>> = group.iter().map(|&n| (n, vec![])).collect();
    let mut successors = predecessors.clone();
    for (source, target) in forward {
        predecessors.get_mut(&target).unwrap().push(source);
        successors.get_mut(&source).unwrap().push(target);
    }
    let mut degrees: HashMap<_, _> = group.iter().map(|&i| (i, predecessors[&i].len())).collect();
    let mut queue: VecDeque<_> = group.iter().copied().filter(|n| degrees[n] == 0).collect();
    let mut order = Vec::new();
    let mut ranks = HashMap::new();
    while let Some(node) = queue.pop_front() {
        ranks.insert(
            node,
            predecessors[&node]
                .iter()
                .map(|n| ranks[n] + 1)
                .max()
                .unwrap_or(0usize),
        );
        order.push(node);
        for next in &successors[&node] {
            let degree = degrees.get_mut(next).unwrap();
            *degree -= 1;
            if *degree == 0 {
                queue.push_back(*next);
            }
        }
    }
    let mut columns = vec![vec![]; ranks.values().max().copied().unwrap_or(0) + 1];
    for &node in &order {
        if predecessors[&node].is_empty()
            && let Some(nearest) = successors[&node].iter().map(|n| ranks[n]).min()
        {
            ranks.insert(node, nearest.saturating_sub(1));
        }
        columns[ranks[&node]].push(node);
    }
    // Barycentric ordering reduces crossings without reversing sibling order on ties.
    let mut position = HashMap::new();
    for column in &columns {
        for (row, &i) in column.iter().enumerate() {
            position.insert(i, row);
        }
    }
    for sweep in 0..8 {
        for step in 0..columns.len() {
            let (i, adjacent) = if sweep % 2 == 0 {
                (step, &predecessors)
            } else {
                (columns.len() - 1 - step, &successors)
            };
            let score = |id: &usize| {
                let neighbors = &adjacent[id];
                if neighbors.is_empty() {
                    position[id] as f64
                } else {
                    neighbors.iter().map(|n| position[n] as f64).sum::<f64>()
                        / neighbors.len() as f64
                }
            };
            columns[i].sort_by(|a, b| score(a).total_cmp(&score(b)));
            for (row, &n) in columns[i].iter().enumerate() {
                position.insert(n, row);
            }
        }
    }
    columns
}

fn rounded(value: f64) -> f64 {
    (value + 0.5).floor()
}

fn free(desired: Rect, size: Rect, placed: &[Option<Rect>]) -> Rect {
    let mut best = None;
    for column in 0..4 {
        let x = rounded(desired.x + column as f64 * (size.width + HGAP));
        for step in 0..=400 {
            let distance = ((step + 1) / 2) as f64 * 20.;
            let cost = distance + column as f64 * 600.;
            if best.is_some_and(|(score, _)| cost >= score) {
                break;
            }
            let y = rounded(desired.y + if step % 2 == 0 { distance } else { -distance });
            let safe = Rect { x, y, ..size };
            if placed.iter().flatten().all(|r| !r.intersects(safe, GAP)) {
                best = Some((cost, Rect { x, y, ..desired }));
                break;
            }
        }
    }
    best.map(|(_, rect)| rect).unwrap_or_else(|| Rect {
        y: placed
            .iter()
            .flatten()
            .map(|p| p.bottom())
            .fold(ORIGIN, f64::max)
            + VGAP,
        ..desired
    })
}

pub fn arrange(source: &[Value], options: &Options) -> Result<Layout, ModelError> {
    let mut nodes = source.to_vec();
    let mut seen = HashSet::new();
    if nodes
        .iter()
        .any(|n| name(n).is_empty() || !seen.insert(name(n)) || !n["cfg"].is_object())
    {
        return Err(ModelError::Incomplete("node ID or cfg"));
    }
    if options.pinned.iter().any(|id| !seen.contains(id.as_str())) {
        return Err(ModelError::Incomplete("pinned node"));
    }
    let edges = edges(&nodes);
    let fixed = |n: &Value| {
        options.mode == Mode::Incremental || options.pinned.iter().any(|id| id == name(n))
    };
    let mut positions: Vec<_> = nodes
        .iter()
        .map(|n| Rect::stored(n).filter(|_| fixed(n)))
        .collect();
    let mut safe: Vec<_> = nodes
        .iter()
        .zip(&positions)
        .map(|(n, p)| p.map(|r| r.safe(n)))
        .collect();
    let flow: Vec<_> = nodes
        .iter()
        .enumerate()
        .filter_map(|(i, n)| (n["type"] != "nop").then_some(i))
        .collect();
    let loose: Vec<_> = flow
        .iter()
        .copied()
        .filter(|&i| positions[i].is_none())
        .collect();
    let mut placed = vec![];
    for group in groups(&loose, &edges) {
        let bounds = Rect::bounds(flow.iter().filter_map(|&i| safe[i]));
        let mut x = bounds.map_or(ORIGIN, |b| b.x);
        let y0 = bounds.map_or(ORIGIN, |b| b.bottom() + REGION_GAP);
        let anchored = edges.iter().any(|e| {
            (group.contains(&e.from) && safe[e.to].is_some())
                || (group.contains(&e.to) && safe[e.from].is_some())
        });
        let ranks = columns(&group, &edges);
        let rank_of: HashMap<_, _> = ranks
            .iter()
            .enumerate()
            .flat_map(|(rank, ids)| ids.iter().map(move |id| (*id, rank)))
            .collect();
        for (rank, column) in ranks.iter().enumerate() {
            let mut y = y0;
            let mut next_x = x;
            for &i in column {
                let size = Rect::dimensions(&nodes[i]);
                let measured = size.safe(&nodes[i]);
                let pred = edges
                    .iter()
                    .filter(|e| e.to == i && rank_of.get(&e.from).is_none_or(|r| *r < rank))
                    .filter_map(|e| safe[e.from])
                    .collect::<Vec<_>>();
                let succ = edges
                    .iter()
                    .filter(|e| e.from == i && !rank_of.contains_key(&e.to))
                    .filter_map(|e| safe[e.to])
                    .collect::<Vec<_>>();
                let mut desired = Rect { x, y, ..size };
                let anchors = if !pred.is_empty() { &pred } else { &succ };
                if !anchors.is_empty() {
                    let center =
                        anchors.iter().map(|r| r.center()).sum::<f64>() / anchors.len() as f64;
                    desired.y = center - size.height / 2.;
                    if !anchored {
                        desired.y = desired.y.max(y);
                    } else if !pred.is_empty() {
                        desired.x = pred
                            .iter()
                            .map(|r| r.right())
                            .fold(f64::NEG_INFINITY, f64::max)
                            + HGAP;
                    } else {
                        desired.x = succ.iter().map(|r| r.x).fold(f64::INFINITY, f64::min)
                            - HGAP
                            - measured.width;
                    }
                }
                let actual = free(desired, measured, &safe);
                positions[i] = Some(actual);
                safe[i] = Some(actual.safe(&nodes[i]));
                next_x = next_x.max(actual.x + measured.width + HGAP);
                y = actual.y + measured.height + VGAP;
                placed.push(i);
            }
            x = next_x;
        }
    }
    let mut top = positions
        .iter()
        .flatten()
        .map(|p| p.y)
        .fold(ORIGIN, f64::min);
    let x = Rect::bounds(flow.iter().filter_map(|&i| positions[i])).map_or(ORIGIN, |b| b.x);
    for (i, node) in nodes.iter().enumerate() {
        if node["type"] == "nop" && positions[i].is_none() {
            let size = Rect::dimensions(node);
            top -= size.height + VGAP;
            positions[i] = Some(Rect { x, y: top, ..size });
            placed.push(i);
        }
    }
    let mut ids = Vec::new();
    for i in placed {
        let rect = positions[i].ok_or(ModelError::Incomplete("position"))?;
        let cfg = &mut nodes[i]["cfg"];
        if !cfg["pos"].is_object() {
            cfg["pos"] = json!({});
        }
        for (key, value) in [
            ("x", rect.x),
            ("y", rect.y),
            ("width", rect.width),
            ("height", rect.height),
        ] {
            if !value.is_finite() || value.abs() > 9_007_199_254_740_991. {
                return Err(ModelError::Incomplete("layout bounds"));
            }
            cfg["pos"][key] = json!(rounded(value) as i64);
        }
        ids.push(name(&nodes[i]).to_owned());
    }
    let report = report(&nodes);
    Ok(Layout {
        nodes,
        placed: ids,
        report,
    })
}
