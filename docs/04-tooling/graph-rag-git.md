# Graph / RAG / Git

## Source of truth

- Arcweft source and project inputs are versioned in Git.
- Git commit object IDs identify repository revisions.
- Project hashes, source-content hashes, semantic hashes, and graph-row IDs
  identify indexed Arcweft data; none replaces the Git revision.
- Graph, history, and RAG records in the Agent debug store are rebuildable
  indexes derived from accepted project inputs.

The CLI owns source/project indexing and debug-store queries. See
[CLI](cli.md) and [Agent Debug Bus / MCP / CLI](agent-debug-mcp-cli.md) for
current commands and MCP access.

## Graph nodes

The Agent debug store indexes project symbols as rebuildable graph rows. The
current row types and their field ownership are defined by
[`arcweft-debug-model::graph`](../../crates/arcweft-debug-model/src/graph.rs).
Source indexing derives symbols from the accepted project semantic index and
records their source path, source-content hash, byte span, semantic hash, and
summary when available. `kind` is an index value, not a closed node enum in
this store contract.

The program and the source-scoped symbol ID together identify one graph node.
Each input file contributes a distinct graph even when two files have the same
contents. Display names and public IDs can repeat across files. An edge must
refer to two nodes in its own program. History entries that identify a symbol
also identify its program.

The [Agent protocol](../../crates/arcweft-agent-protocol/src/ids.rs) defines
the project symbol IDs shared by the compiler and source index. A public
entity uses its project-wide ID. A module-local flow uses its declaration
digest. Project and environment callables have separate namespaces. An
action's key includes the owning entity's ID. Source indexing adds the file
scope to both endpoints of a project edge.

## Edges

Directed graph rows refer to indexed symbol IDs and carry an edge kind, weight,
and metadata. The row contract is owned by
[`arcweft-debug-model::graph`](../../crates/arcweft-debug-model/src/graph.rs).
The source index derives current relationships from accepted project entities
and actions. Privacy filtering applies before graph results are limited and
ranked.

## GraphPatch

The language contract includes `GraphPatch` as a structured
`PrecompileOutput` variant. Its owner is
[Precompile output](../01-language/macros-precompile.md#出力); this chapter does
not duplicate its operation schema. A patch operation ID is scoped to the patch
and is not a repository revision.

## Git and entity history

Git remains the authority for repository revision history. For example,
`70e24164373e7898ff9ef83f56f4c48523ce108e` is a full 40-character Git commit
object ID.

The debug store's current history row is owned by
[`arcweft-debug-model::history`](../../crates/arcweft-debug-model/src/history.rs).
It indexes a change ID, optional operation ID, before/after semantic hashes,
summary, and metadata. These rebuildable rows support history search; they are
not a replacement for `git log`.

## RAG

RAG combines exact-entity, lexical, vector, graph, history, diagnostic, trace,
and summary candidates. Exact matches require equality with an entity ID or a
source key. Titles, text fragments and partial names can contribute lexical
matches. A graph root selects a symbol by its public ID, qualified
name or graph ID. A positive depth follows relationships in either direction
up to that many edges. Depth zero keeps exact matches without expanding roots.
A candidate can receive graph credit through an explicit graph result or
reachability from a root. Each contributing search channel counts once per
chunk. Repeated provider hits in one channel use the strongest finite score.
Stored vectors must still match the chunk content hash. The CLI and MCP trim surrounding
whitespace from roots and reject empty identifiers.

The source program identity covers ordered source paths, contents and checked
project identities. A request without sources uses the admitted context as its
program identity. Each query ID covers both the program and the admitted
candidate set, including chunk IDs, content hashes, provenance, privacy and
ranking inputs. Two resources containing identical text can therefore have
separate query histories. Cache keys and persistence keys use the same encoding.

See [CLI](cli.md) for indexing and query options and
[Agent Debug Bus / MCP / CLI](agent-debug-mcp-cli.md) for MCP tools.

The current query and result types are owned by
[`arcweft-debug-model::rag`](../../crates/arcweft-debug-model/src/rag.rs).
A version-1 `RagContextPack` contains the query, selected context items, and a
truncation flag. Each item carries its chunk ID, source kind, `privacy`, title
and body, fused score, contributing channels, entity IDs and optional source
anchor. Filtering precedes ranking and byte limits. Omitted privacy labels
default to `project`. When labels on a record and its nested payloads differ,
the most restrictive label applies. Malformed labels require `secret` clearance.

A later read applies its own privacy ceiling before exposing metadata or text.
Persisted hits keep the selected UTF-8 byte limit and privacy label. Reading an
audit uses the stricter of that label and the current chunk label. Withholding
an earlier hit cannot extend the prefix of a later hit. Replacing a query and
its selected hits is a single SQLite transaction. Readers reject incomplete
selection policies. Rebuild derived indexes when their input format changes.
