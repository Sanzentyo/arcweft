#[path = "../../../tests/support/dependency_graph.rs"]
pub mod dependency_graph;

use dependency_graph::{Scope, WorkspaceGraph};

#[test]
fn semantic_and_loading_layers_do_not_pull_in_the_editor_transport() {
    let graph = WorkspaceGraph::load();
    let layers = [
        "arcweft-lang-hir",
        "arcweft-lang-sema",
        "arcweft-project-loader",
        "arcweft-lsp",
    ];
    for (index, owner) in layers.iter().enumerate() {
        let dependencies = graph.from(owner, Scope::Normal);
        for lower in &layers[..index] {
            assert!(dependencies.direct(lower), "{owner} needs {lower} directly");
        }
        dependencies.excludes_members(&layers[index + 1..]);
        if *owner == "arcweft-lsp" {
            assert!(dependencies.direct("lsp-server"));
            assert!(dependencies.direct("lsp-types"));
        } else {
            dependencies.excludes_packages(&["lsp-server", "lsp-types"]);
        }
        if matches!(*owner, "arcweft-lang-hir" | "arcweft-lang-sema") {
            dependencies.excludes_members(&[
                "arcweft-compiler",
                "arcweft-runtime-host",
                "arcweft-player-native",
            ]);
            dependencies.excludes_packages(&["ureq"]);
        }
    }
}
