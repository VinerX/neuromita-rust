use std::collections::{BTreeMap, BTreeSet};

type Nodes = BTreeSet<String>;
type Graph = BTreeMap<String, Nodes>;

fn reachable(start: &str, graph: &Graph) -> Nodes {
    let mut seen = Nodes::new();
    let mut stack = vec![start.to_owned()];
    while let Some(node) = stack.pop() {
        if seen.insert(node.clone()) {
            stack.extend(graph.get(&node).into_iter().flatten().cloned());
        }
    }
    seen
}

/// Mutual reachability within the unprocessed part of a topological sort.
pub fn split<'a>(
    mut pending: Nodes,
    edges: impl Iterator<Item = &'a (String, String)>,
) -> (Vec<Nodes>, Nodes) {
    let mut forward = Graph::new();
    let mut reverse = Graph::new();
    for (a, b) in edges {
        if pending.contains(a) && pending.contains(b) {
            forward.entry(a.clone()).or_default().insert(b.clone());
            reverse.entry(b.clone()).or_default().insert(a.clone());
        }
    }
    let mut groups = Vec::new();
    let mut dependents = Nodes::new();
    while let Some(node) = pending.pop_first() {
        let group: Nodes = reachable(&node, &forward)
            .intersection(&reachable(&node, &reverse))
            .cloned()
            .collect();
        if group.len() > 1
            || forward
                .get(&node)
                .is_some_and(|targets| targets.contains(&node))
        {
            pending.retain(|n| !group.contains(n));
            groups.push(group);
        } else {
            dependents.insert(node);
        }
    }
    (groups, dependents)
}

#[test]
fn separates_one_way_dependents_and_disjoint_cycles() {
    let edges: Vec<(String, String)> = [
        ("a", "b"),
        ("b", "a"),
        ("b", "c"),
        ("c", "d"),
        ("d", "c"),
        ("e", "a"),
        ("f", "e"),
        ("g", "g"),
    ]
    .into_iter()
    .map(|(a, b)| (a.into(), b.into()))
    .collect();
    let nodes = |s: &str| s.split_whitespace().map(str::to_owned).collect::<Nodes>();
    let result = split(nodes("a b c d e f g"), edges.iter());
    assert_eq!(
        result,
        (vec![nodes("a b"), nodes("c d"), nodes("g")], nodes("e f"))
    );
}
