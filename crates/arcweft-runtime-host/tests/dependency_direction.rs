#[path = "../../../tests/support/dependency_graph.rs"]
pub mod dependency_graph;

use dependency_graph::{Scope, WorkspaceGraph};

#[test]
fn runtime_and_adapter_graphs_exclude_compiler_layers() {
    let graph = WorkspaceGraph::load();
    graph
        .from("arcweft-runtime-host", Scope::Normal)
        .excludes_members(&[
            "arcweft-lang-syntax",
            "arcweft-lang-hir",
            "arcweft-runtime-plan",
            "arcweft-compiler",
        ]);
    graph
        .from("arcweft-adapter-context", Scope::Normal)
        .excludes_members(&[
            "arcweft-lang-syntax",
            "arcweft-lang-hir",
            "arcweft-lang-sema",
        ]);
    // Even development and build dependencies of Core must stay independent.
    graph.from("arcweft-core", Scope::All).excludes_members(&[
        "arcweft-lang-syntax",
        "arcweft-lang-hir",
        "arcweft-lang-sema",
        "arcweft-runtime-plan",
        "arcweft-compiler",
        "arcweft-cli",
        "arcweft-lsp",
    ]);
}
