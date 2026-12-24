use rstest::{fixture, rstest};

use super::{DsmOptions, build_dsm, render_dsm_ascii, render_dsm_html};
use crate::graph::{ModuleEdge, ModuleGraph, ModuleNode, ModuleRole};

fn node(id: usize, path: &str) -> ModuleNode {
    ModuleNode {
        id,
        path: path.to_owned(),
        module_key: path.to_owned(),
        owner: "app".to_owned(),
        role: ModuleRole::Public,
        parse_healthy: true,
        stub_hash: [0; 32],
    }
}

fn edge(from: usize, to: usize) -> ModuleEdge {
    ModuleEdge {
        from,
        to,
        raw_specifier: "use".to_owned(),
        line: 1,
        is_indirect: false,
        is_dev: false,
    }
}

#[fixture]
fn cyclic_sample_graph() -> ModuleGraph {
    ModuleGraph::from_parts(
        vec![
            node(0, "src/a/x.rs"),
            node(1, "src/b/y.rs"),
            node(2, "src/c/z.rs"),
        ],
        vec![edge(0, 1), edge(1, 0), edge(0, 2)],
    )
}

#[rstest]
#[case::full_ascii(false, None, "ascii")]
#[case::cycles_only_ascii(true, None, "ascii")]
#[case::focused_ascii(false, Some("src/c"), "ascii")]
#[case::full_html(false, None, "html")]
#[case::full_json(false, None, "json")]
fn dsm_renders_stable_snapshots_across_formats_and_filters(
    cyclic_sample_graph: ModuleGraph,
    #[case] cycles_only: bool,
    #[case] focus: Option<&str>,
    #[case] format: &str,
) {
    let opts = DsmOptions {
        depth: 2,
        focus: focus.map(str::to_owned),
        cycles_only,
    };
    let matrix = build_dsm(&cyclic_sample_graph, &opts);
    let rendered = match format {
        "ascii" => render_dsm_ascii(&matrix),
        "html" => render_dsm_html(&matrix),
        "json" => serde_json::to_string_pretty(&matrix).expect("serialize DSM json"),
        other => panic!("unexpected format {other}"),
    };
    let name = format!(
        "dsm_{}_{}_{}",
        format,
        if cycles_only { "cycles" } else { "all" },
        focus.unwrap_or("unfocused").replace('/', "_")
    );
    insta::assert_snapshot!(name, rendered);
}
