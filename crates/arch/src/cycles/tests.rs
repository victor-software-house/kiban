use super::{detect_module_cycles, kosaraju_scc};
use crate::{
    config::ArchConfig,
    graph::{ModuleEdge, ModuleGraph, ModuleNode, ModuleRole},
};

#[test]
fn iterative_kosaraju_handles_deep_chain_without_stack_overflow() {
    let n = 12_000usize;
    let mut adj = vec![Vec::new(); n];
    let mut rev = vec![Vec::new(); n];
    for (idx, neighbors) in adj.iter_mut().enumerate() {
        let next = (idx + 1) % n;
        neighbors.push(next);
        rev[next].push(idx);
    }
    let sccs = kosaraju_scc(n, &adj, &rev);
    assert_eq!(sccs.len(), 1, "one 12k-node ring forms a single SCC");
    assert_eq!(
        sccs.first().map(Vec::len),
        Some(n),
        "all 12k nodes included"
    );
}

#[test]
fn multi_module_cycle_nominates_single_reverse_edge_as_breaker() {
    let nodes = vec![
        ModuleNode {
            id: 0,
            path: "src/a.rs".to_owned(),
            module_key: "src/a".to_owned(),
            owner: "app".to_owned(),
            role: ModuleRole::Public,
            parse_healthy: true,
            stub_hash: [0; 32],
        },
        ModuleNode {
            id: 1,
            path: "src/b.rs".to_owned(),
            module_key: "src/b".to_owned(),
            owner: "app".to_owned(),
            role: ModuleRole::Public,
            parse_healthy: true,
            stub_hash: [0; 32],
        },
        ModuleNode {
            id: 2,
            path: "src/c.rs".to_owned(),
            module_key: "src/c".to_owned(),
            owner: "app".to_owned(),
            role: ModuleRole::Public,
            parse_healthy: true,
            stub_hash: [0; 32],
        },
    ];
    // 5 forward edges (a->b x3, b->c x2) and 1 reverse edge (c->a x1).
    let mut edges = Vec::new();
    for line in 1..=3 {
        edges.push(ModuleEdge {
            from: 0,
            to: 1,
            raw_specifier: "b".to_owned(),
            line,
            is_indirect: false,
            is_dev: false,
        });
    }
    for line in 1..=2 {
        edges.push(ModuleEdge {
            from: 1,
            to: 2,
            raw_specifier: "c".to_owned(),
            line,
            is_indirect: false,
            is_dev: false,
        });
    }
    edges.push(ModuleEdge {
        from: 2,
        to: 0,
        raw_specifier: "a".to_owned(),
        line: 1,
        is_indirect: false,
        is_dev: false,
    });

    let graph = ModuleGraph::from_parts(nodes, edges);

    let reports = detect_module_cycles(&graph, &ArchConfig::default());
    assert_eq!(reports.len(), 1, "one 3-module cycle found");
    let first = reports.first().expect("cycle report");
    assert_eq!(
        first.breaker_edges,
        vec![("src/c.rs".to_owned(), "src/a.rs".to_owned())],
        "single reverse edge c->a picked as minimum-cut breaker"
    );
}
