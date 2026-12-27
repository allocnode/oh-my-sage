//! Only counts for nodes explicitly referenced by the current graph.
use super::{BTreeSet, HashMap, Tools, Value, json};

pub(super) const MINUTES: u64 = 7 * 24 * 60;
const LIMIT: usize = 2000;
type Counts = HashMap<String, Value>;

fn empty() -> Value {
    json!({"success":0,"failure":0,"outgoing":0})
}

// Legacy summary only counts values. Recognize its exact graph-filtered
// display format, splitting the last port so old IDs containing dots survive.
// Never include payloads or arbitrary strings in an evidence archive.
fn legacy(page: &Value, nodes: &BTreeSet<String>) -> Option<(Counts, bool)> {
    let total = page["total"].as_u64()?;
    let lines = page["lines"].as_str()?;
    if total > LIMIT as u64 || lines.lines().count() as u64 != total {
        return None;
    }
    let mut counts = Counts::new();
    for line in lines.lines() {
        let (stamp, body) = line.split_at_checked(24)?;
        if !stamp
            .bytes()
            .zip(b"0000-00-00 00:00:00.000 ")
            .all(|(a, b)| {
                if *b == b'0' {
                    a.is_ascii_digit()
                } else {
                    a == *b
                }
            })
        {
            return None;
        }
        let (id, key) = if let Some((id, marker)) = body.split_once(" = ") {
            match marker {
                "success" => (id, "success"),
                "error" | "failed" | "fail" | "failure" => (id, "failure"),
                _ => continue,
            }
        } else if let Some((source, _)) = body.split_once(" -> ") {
            (source.rsplit_once('.')?.0, "outgoing")
        } else {
            continue;
        };
        if nodes.contains(id) {
            let row = counts.entry(id.to_owned()).or_insert_with(empty);
            row[key] = json!(row[key].as_u64()? + 1);
        }
    }
    Some((counts, total == LIMIT as u64))
}

pub(super) async fn summary(client: &dyn Tools) -> Option<Value> {
    let page = client
        .call("mijia_get_log", json!({"minutes":MINUTES,"summary":true}))
        .await
        .ok()?;
    (page["truncated"] != true && page["activity"].is_object()).then_some(page)
}

pub(super) async fn read(
    client: &dyn Tools,
    graph: &str,
    nodes: &BTreeSet<String>,
    shared: bool,
) -> Option<(Counts, bool)> {
    let (counts, limited) = page(client, graph, nodes, shared).await?;
    if !limited || nodes.len() < 2 {
        return Some((counts, limited));
    }
    // 每个节点只属于一个分组。丢弃截断的父页，连线跨组也不重复计数。
    let mut result = Counts::new();
    let mut limited = false;
    let group_size = nodes.len().div_ceil(4);
    for chunk in nodes.iter().collect::<Vec<_>>().chunks(group_size) {
        let selected = chunk.iter().copied().cloned().collect();
        let (part, cut) = page(client, graph, &selected, shared).await?;
        result.extend(part);
        limited |= cut;
    }
    Some((result, limited))
}

async fn page(
    client: &dyn Tools,
    graph: &str,
    nodes: &BTreeSet<String>,
    shared: bool,
) -> Option<(Counts, bool)> {
    let page = client
        .call(
            "mijia_get_log",
            json!({
                "graph":graph,"nodes":nodes,"minutes":MINUTES,"limit":LIMIT,"summary":!shared
            }),
        )
        .await
        .ok()?;
    if page["truncated"] == true {
        return None;
    }
    if shared {
        return legacy(&page, nodes);
    }
    project(&page, graph, nodes)
}

pub(super) fn project(
    page: &Value,
    graph: &str,
    nodes: &BTreeSet<String>,
) -> Option<(Counts, bool)> {
    let activity = page["activity"].as_object()?;
    let mut counts = Counts::new();
    for node in nodes {
        if let Some(source) = activity.get(&format!("{graph}/{node}")) {
            let mut row = empty();
            for key in ["success", "failure", "outgoing"] {
                row[key] = json!(source[key].as_u64()?);
            }
            counts.insert(node.clone(), row);
        }
    }
    Some((counts, false))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn capped_pages_are_replaced_by_disjoint_groups() {
        struct Reader;
        impl Tools for Reader {
            fn call<'a>(
                &'a self,
                name: &'a str,
                args: Value,
            ) -> mijia_service::ports::Operation<'a, Value> {
                assert_eq!(name, "mijia_get_log");
                Box::pin(async move {
                    let nodes = args["nodes"].as_array().unwrap();
                    let node = nodes[0].as_str().unwrap();
                    let n = if nodes.len() > 1 { LIMIT } else { 1 };
                    let lines = format!("2026-03-02 00:00:00.000 {node} = success\n").repeat(n);
                    Ok(json!({"total":n,"lines":lines}))
                })
            }
        }
        let (rows, cut) = read(
            &Reader,
            "g",
            &BTreeSet::from(["a".into(), "b".into()]),
            true,
        )
        .await
        .unwrap();
        assert!(!cut);
        assert_eq!(rows["a"]["success"], 1);
        assert_eq!(rows["b"]["success"], 1);
    }
    #[test]
    fn only_use_the_requested_graph_and_exact_node_id() {
        let row = json!({"success":2,"failure":1,"outgoing":4,"values":8});
        let page = json!({"activity":{"first/a.b":row,"other/a":row}});
        let (counts, limited) =
            project(&page, "first", &BTreeSet::from(["a.b".into(), "a".into()])).unwrap();
        assert_eq!(counts.len(), 1);
        assert_eq!(counts["a.b"], json!({"success":2,"failure":1,"outgoing":4}));
        assert!(!limited);
    }
    #[test]
    fn legacy_never_promotes_payloads_or_edges_to_receipts() {
        let nodes = BTreeSet::from(["a.b".to_owned(), "a".to_owned()]);
        let lines = [
            "a.b = success",
            "a.b.out -> c.in",
            "a.b = secret = success",
            "other = success",
            "a = failed",
        ]
        .map(|v| format!("2026-03-02 00:00:00.000 {v}"))
        .join("\n");
        let (counts, limited) = legacy(&json!({"total":5,"lines":lines}), &nodes).unwrap();
        assert!(!limited);
        assert_eq!(counts["a.b"], json!({"success":1,"failure":0,"outgoing":1}));
        assert_eq!(counts["a"], json!({"success":0,"failure":1,"outgoing":0}));
        assert_eq!(counts.len(), 2);
        assert!(legacy(&json!({"total":1,"lines":"not a log"}), &nodes).is_none());
        assert!(
            legacy(
                &json!({"total":2,"lines":"2026-03-02 00:00:00.000 a = success"}),
                &nodes
            )
            .is_none()
        );
    }
}
