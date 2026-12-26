//! Dialogue-line navigation and explicit-ID rename over one accepted project.

use std::{collections::HashMap, sync::Arc};

use arcweft_id::dialogue::DialogueLineId;
use arcweft_lang_hir::project::{AcceptedDialogueLine, AcceptedDialogueLineInventory, HirProject};
use arcweft_lang_sema::project_index::ProjectSemanticIndex;
use arcweft_source::{SourceDocumentIdentity, SourceSpan};
use arcweft_tooling::dialogue::{DialogueEdits, generated_anchor};
use arcweft_verify_lsp::LspPositionMapper;
use lsp_types::{
    GotoDefinitionResponse, Location, PrepareRenameResponse, TextEdit, Uri, WorkspaceEdit,
};

use crate::{
    documents::{DocumentSnapshot, DocumentStore},
    profiles::{
        LspProfile, accepted_project::AcceptedProjectSnapshot, state::AcceptedProfileEnvironment,
    },
};

#[derive(Clone, Copy)]
struct DialogueLineCursor<'a> {
    line: &'a AcceptedDialogueLine,
    source: &'a SourceSpan,
}

pub(crate) fn definition(
    profile: &LspProfile,
    document: &DocumentSnapshot,
    offset: usize,
) -> Option<GotoDefinitionResponse> {
    let accepted = exact_environment(profile, document)?;
    let semantic = accepted.analysis()?;
    let project = accepted.project();
    let hir = project.hir_project();
    let index = semantic.semantic_index();
    let cursor = symbol_at(
        project,
        hir,
        semantic.final_analysis().dialogue_lines(),
        index,
        document,
        offset,
    )?;
    Some(GotoDefinitionResponse::Scalar(location(
        project,
        declaration_source(cursor.line),
    )?))
}

pub(crate) fn references(
    profile: &LspProfile,
    document: &DocumentSnapshot,
    offset: usize,
) -> Option<Vec<Location>> {
    let accepted = exact_environment(profile, document)?;
    let semantic = accepted.analysis()?;
    let project = accepted.project();
    let hir = project.hir_project();
    let index = semantic.semantic_index();
    let cursor = symbol_at(
        project,
        hir,
        semantic.final_analysis().dialogue_lines(),
        index,
        document,
        offset,
    )?;
    let mut locations = vec![location(project, declaration_source(cursor.line))?];
    locations.extend(
        index
            .dialogue_line_references()
            .iter()
            .filter(|reference| reference.target() == cursor.line.id())
            .filter_map(|reference| location(project, reference.source())),
    );
    locations.sort_by(|left, right| {
        left.uri
            .as_str()
            .cmp(right.uri.as_str())
            .then_with(|| left.range.start.cmp(&right.range.start))
            .then_with(|| left.range.end.cmp(&right.range.end))
    });
    locations.dedup();
    Some(locations)
}

pub(crate) fn prepare_rename(
    profile: &LspProfile,
    document: &DocumentSnapshot,
    offset: usize,
) -> Option<PrepareRenameResponse> {
    let accepted = exact_environment(profile, document)?;
    let semantic = accepted.analysis()?;
    let project = accepted.project();
    let hir = project.hir_project();
    let index = semantic.semantic_index();
    let cursor = symbol_at(
        project,
        hir,
        semantic.final_analysis().dialogue_lines(),
        index,
        document,
        offset,
    )?;
    if cursor.line.source().id_coordinate_span().is_none() {
        return Some(PrepareRenameResponse::DefaultBehavior {
            default_behavior: true,
        });
    }
    Some(PrepareRenameResponse::RangeWithPlaceholder {
        range: document
            .line_index()
            .range_from_byte_span(cursor.source.range().start(), cursor.source.range().end()),
        placeholder: format!("@{}", cursor.line.id()),
    })
}

pub(crate) fn rename(
    profile: &LspProfile,
    documents: &DocumentStore,
    document: &DocumentSnapshot,
    offset: usize,
    new_name: &str,
) -> Option<WorkspaceEdit> {
    let accepted = exact_environment(profile, document)?;
    let semantic = accepted.analysis()?;
    let project = accepted.project();
    let hir = project.hir_project();
    let index = semantic.semantic_index();
    let lines = semantic.final_analysis().dialogue_lines();
    let cursor = symbol_at(project, hir, lines, index, document, offset)?;
    let replacement = DialogueLineId::try_new(new_name.to_owned()).ok()?;
    let edits = DialogueEdits::rename(hir, lines, index, cursor.line.id(), replacement).ok()?;
    workspace_edit(project, documents, &edits)
}

/// Offer one project-wide edit from a draft line. The action must not silently
/// renumber other drafts while materializing just the selected declaration.
pub(crate) fn stabilize_action(
    profile: &LspProfile,
    documents: &DocumentStore,
    document: &DocumentSnapshot,
    position: lsp_types::Position,
) -> Option<lsp_types::CodeAction> {
    let accepted = exact_environment(profile, document)?;
    let semantic = accepted.analysis()?;
    let project = accepted.project();
    let lines = semantic.final_analysis().dialogue_lines();
    let offset = document
        .line_index()
        .try_byte_offset_from_position(position)
        .ok()?;
    let identity = document.source_document().identity();
    if !lines.records().iter().any(|line| {
        line.source().id_coordinate_span().is_none()
            && span_contains(line.source().application_span(), identity, offset)
    }) {
        return None;
    }
    let edits =
        DialogueEdits::stabilize(project.hir_project(), lines, semantic.semantic_index()).ok()?;
    Some(lsp_types::CodeAction {
        title: format!(
            "Assign stable IDs to {} draft dialogue lines",
            edits.replacements().len()
        ),
        kind: Some(lsp_types::CodeActionKind::REFACTOR_REWRITE),
        edit: Some(workspace_edit(project, documents, &edits)?),
        ..lsp_types::CodeAction::default()
    })
}

#[allow(
    clippy::mutable_key_type,
    reason = "LSP WorkspaceEdit requires Uri keys"
)]
fn workspace_edit(
    project: &AcceptedProjectSnapshot,
    documents: &DocumentStore,
    edits: &DialogueEdits,
) -> Option<WorkspaceEdit> {
    let mut changes = HashMap::<Uri, Vec<TextEdit>>::new();
    for (identity, replacements) in edits.documents() {
        let accepted = project.source(identity)?;
        let uri = accepted.locator().uri()?.clone();
        if documents
            .get(&uri)
            .is_some_and(|open| open.text() != accepted.document().text())
        {
            return None;
        }
        let changes = changes.entry(uri).or_default();
        changes.extend(replacements.iter().map(|edit| {
            TextEdit::new(
                accepted
                    .line_index()
                    .range_from_byte_span(edit.start, edit.end),
                edit.replacement.clone(),
            )
        }));
    }
    Some(WorkspaceEdit {
        changes: Some(changes),
        document_changes: None,
        change_annotations: None,
    })
}

fn exact_environment(
    profile: &LspProfile,
    document: &DocumentSnapshot,
) -> Option<Arc<AcceptedProfileEnvironment>> {
    let accepted = profile.accepted_environment()?;
    let project = accepted.project();
    project
        .sources()
        .by_uri(document.uri())
        .is_some_and(|source| Arc::ptr_eq(source.document(), document.source_document()))
        .then_some(accepted)
}

fn symbol_at<'a>(
    project: &AcceptedProjectSnapshot,
    hir: &'a HirProject,
    lines: &'a AcceptedDialogueLineInventory,
    index: &'a ProjectSemanticIndex,
    document: &DocumentSnapshot,
    offset: usize,
) -> Option<DialogueLineCursor<'a>> {
    let identity = project
        .sources()
        .by_uri(document.uri())?
        .document()
        .identity();
    lines
        .records()
        .iter()
        .filter_map(|line| {
            line.source()
                .id_coordinate_span()
                .or_else(|| generated_anchor(hir, line))
                .filter(|source| span_contains(source, identity, offset))
                .map(|source| DialogueLineCursor { line, source })
        })
        .chain(
            index
                .dialogue_line_references()
                .iter()
                .filter_map(|reference| {
                    let source = reference.source();
                    if !span_contains(source, identity, offset) {
                        return None;
                    }
                    Some(DialogueLineCursor {
                        line: lines.get(reference.target())?,
                        source,
                    })
                }),
        )
        .min_by_key(|cursor| cursor.source.range().end() - cursor.source.range().start())
}

fn declaration_source(line: &AcceptedDialogueLine) -> &SourceSpan {
    line.source()
        .id_coordinate_span()
        .unwrap_or_else(|| line.source().application_span())
}

fn span_contains(source: &SourceSpan, identity: &SourceDocumentIdentity, offset: usize) -> bool {
    source.source() == identity && source.range().start() <= offset && offset < source.range().end()
}

fn location(project: &AcceptedProjectSnapshot, source: &SourceSpan) -> Option<Location> {
    let accepted = project.source(source.source())?;
    Some(Location::new(
        accepted.locator().uri()?.clone(),
        accepted
            .line_index()
            .range_from_byte_span(source.range().start(), source.range().end()),
    ))
}
