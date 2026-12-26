//! Cargo's resolved package IDs are the authority for the dependency tests.
//! Traverse all target-specific edges, with the caller's choice of dependency kinds.
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    process::Command,
};

#[derive(Deserialize)]
struct Metadata {
    workspace_members: BTreeSet<String>,
    packages: Vec<Package>,
    resolve: Resolve,
}

#[derive(Deserialize)]
struct Package {
    id: String,
    name: String,
}
#[derive(Deserialize)]
struct Resolve {
    nodes: Vec<Node>,
}
#[derive(Deserialize)]
struct Node {
    id: String,
    deps: Vec<Edge>,
}
#[derive(Deserialize)]
struct Edge {
    pkg: String,
    dep_kinds: Vec<DepKind>,
}
#[derive(Deserialize)]
struct DepKind {
    kind: Option<ExtraKind>,
}
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum ExtraKind {
    Build,
    Dev,
}

#[derive(Clone, Copy)]
pub enum Scope {
    Normal,
    NonDev,
    All,
}

impl Scope {
    fn includes(self, kind: &DepKind) -> bool {
        match self {
            Self::Normal => kind.kind.is_none(),
            Self::NonDev => !matches!(kind.kind, Some(ExtraKind::Dev)),
            Self::All => true,
        }
    }
}

pub struct WorkspaceGraph {
    members: BTreeMap<String, String>,
    names: BTreeMap<String, String>,
    edges: BTreeMap<String, Vec<Edge>>,
}

impl WorkspaceGraph {
    /// Reads the locked workspace graph with every feature enabled.
    ///
    /// # Panics
    /// Fails the owning test if Cargo cannot resolve the workspace or
    /// returns malformed metadata or ambiguous member names.
    pub fn load() -> Self {
        let output = Command::new(env!("CARGO"))
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .args([
                "metadata",
                "--locked",
                "--format-version",
                "1",
                "--all-features",
            ])
            .output()
            .expect("run cargo metadata");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let metadata: Metadata = serde_json::from_slice(&output.stdout).unwrap();
        let mut names = BTreeMap::new();
        let mut members = BTreeMap::new();
        for Package { id, name } in metadata.packages {
            if metadata.workspace_members.contains(&id) {
                assert!(
                    members.insert(name.clone(), id.clone()).is_none(),
                    "duplicate workspace name {name}"
                );
            }
            names.insert(id, name);
        }
        assert_eq!(members.len(), metadata.workspace_members.len());
        let edges = metadata
            .resolve
            .nodes
            .into_iter()
            .map(|node| (node.id, node.deps))
            .collect();
        Self {
            members,
            names,
            edges,
        }
    }

    fn member(&self, name: &str) -> &str {
        self.members
            .get(name)
            .unwrap_or_else(|| panic!("unknown workspace member {name}"))
    }

    pub fn from(&self, owner: &str, scope: Scope) -> Dependencies<'_> {
        let start = self.member(owner);
        let mut parents = BTreeMap::from([(start, None)]);
        let mut pending = VecDeque::from([start]);
        while let Some(id) = pending.pop_front() {
            for edge in &self.edges[id] {
                if edge.dep_kinds.iter().any(|kind| scope.includes(kind))
                    && let std::collections::btree_map::Entry::Vacant(entry) =
                        parents.entry(edge.pkg.as_str())
                {
                    entry.insert(Some(id));
                    pending.push_back(&edge.pkg);
                }
            }
        }
        Dependencies {
            graph: self,
            parents,
        }
    }
}

/// A single breadth-first traversal retains a shortest explanation for every dependency.
pub struct Dependencies<'a> {
    graph: &'a WorkspaceGraph,
    parents: BTreeMap<&'a str, Option<&'a str>>,
}

impl Dependencies<'_> {
    pub fn direct(&self, package: &str) -> bool {
        self.parents.iter().any(|(id, parent)| {
            parent.is_some_and(|parent| self.parents[parent].is_none())
                && self.graph.names[*id] == package
        })
    }

    #[track_caller]
    pub fn excludes_members(&self, forbidden: &[&str]) {
        for name in forbidden {
            let id = self.graph.member(name);
            if self.parents.contains_key(id) {
                self.forbidden(id);
            }
        }
    }

    /// Check every reachable version of an external package. It may be entirely absent.
    #[track_caller]
    pub fn excludes_packages(&self, forbidden: &[&str]) {
        for id in self.parents.keys().copied() {
            if forbidden.contains(&self.graph.names[id].as_str()) {
                self.forbidden(id);
            }
        }
    }

    #[track_caller]
    fn forbidden(&self, id: &str) -> ! {
        let mut path = vec![self.graph.names[id].as_str()];
        let mut next = self.parents[id];
        while let Some(parent) = next {
            path.push(self.graph.names[parent].as_str());
            next = self.parents[parent];
        }
        path.reverse();
        panic!("forbidden dependency path {}", path.join(" -> "))
    }
}
