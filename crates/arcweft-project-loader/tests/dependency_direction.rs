#[path = "../../../tests/support/dependency_graph.rs"]
pub mod dependency_graph;

use dependency_graph::{Scope, WorkspaceGraph};

#[test]
fn project_construction_keeps_host_io_out_of_language_and_format_crates() {
    let graph = WorkspaceGraph::load();
    for (owner, required) in [
        ("arcweft-source", &["blake3"][..]),
        ("arcweft-bundle", &["arcweft-source"][..]),
        ("arcweft-view", &["blake3"][..]),
        ("arcweft-character", &["arcweft-source", "blake3"][..]),
        ("arcweft-launch", &["arcweft-source"][..]),
        ("arcweft-project", &["arcweft-source"][..]),
        (
            "arcweft-project-loader",
            &["arcweft-source", "arcweft-lang-hir", "arcweft-lang-sema"][..],
        ),
    ] {
        let dependencies = graph.from(owner, Scope::NonDev);
        for name in required {
            assert!(dependencies.direct(name), "{owner} needs {name} directly");
        }
    }

    graph
        .from("arcweft-source", Scope::NonDev)
        .excludes_members(&["arcweft-bundle"]);
    graph
        .from("arcweft-character", Scope::NonDev)
        .excludes_members(&["arcweft-lang-sema"]);
    graph
        .from("arcweft-lang-hir", Scope::NonDev)
        .excludes_members(&["arcweft-project-loader"]);
    graph
        .from("arcweft-lang-sema", Scope::NonDev)
        .excludes_members(&["arcweft-bundle"]);
    for owner in [
        "arcweft-lang-sema",
        "arcweft-core",
        "arcweft-data",
        "arcweft-data-derive",
        "arcweft-bundle",
        "arcweft-save",
        "arcweft-manifest-model",
    ] {
        let dependencies = graph.from(owner, Scope::NonDev);
        dependencies.excludes_members(&[
            "arcweft-project",
            "arcweft-project-loader",
            "arcweft-cli",
            "arcweft-launch",
        ]);
        dependencies.excludes_packages(&["ureq", "reqwest", "notify", "walkdir", "rfd"]);
    }
}
