//! Revision-bound source edits for accepted dialogue lines.

use std::collections::{BTreeMap, BTreeSet};

use crate::model::TextEdit;
use arcweft_id::dialogue::{DialogueIdentityError, DialogueLineId};
use arcweft_lang_hir::{
    dialogue_application::HirAttachedContentApplicationFamily,
    expr::HirExprKind,
    identity::ExprId,
    line_identity::{DialogueLineIdOrigin, DialogueTextKeyOrigin},
    module::HirModule,
    project::{
        AcceptedDialogueLine, AcceptedDialogueLineInventory, HirPackageModuleKey, HirProject,
    },
    source_index::{
        HirExprSourceRole, HirSourceOwnerStatus, HirSourcePresence, HirSourceQuery, HirSourceSite,
    },
};
use arcweft_lang_sema::project_index::ProjectSemanticIndex;
use arcweft_source::{SourceDocumentIdentity, SourceRange, SourceSpan};
use thiserror::Error;

/// A complete set of edits against one accepted generation, including uses.
#[derive(Clone, Debug, Default)]
pub struct DialogueEdits {
    replacements: BTreeMap<DialogueLineId, DialogueLineId>,
    documents: BTreeMap<SourceDocumentIdentity, Vec<TextEdit>>,
}

#[derive(Debug, Error)]
pub enum DialogueEditError {
    #[error(transparent)]
    InvalidId(#[from] DialogueIdentityError),
    #[error("line ID already in use: {0}")]
    LineConflict(DialogueLineId),
    #[error("the derived translation key for {0} is already in use")]
    TextConflict(DialogueLineId),
    #[error("no accepted source for {0}")]
    MissingSource(DialogueLineId),
    #[error("dialogue ID allocation exhausted")]
    Exhausted,
}

impl DialogueEdits {
    /// Rename a single line and redirect its resolved references atomically.
    pub fn rename(
        hir: &HirProject,
        lines: &AcceptedDialogueLineInventory,
        index: &ProjectSemanticIndex,
        current: &DialogueLineId,
        replacement: DialogueLineId,
    ) -> Result<Self, DialogueEditError> {
        let line = lines
            .get(current)
            .ok_or_else(|| DialogueEditError::MissingSource(current.clone()))?;
        if *current != replacement && lines.get(&replacement).is_some() {
            return Err(DialogueEditError::LineConflict(replacement));
        }
        if line.text_key_origin() == DialogueTextKeyOrigin::Derived {
            let key = replacement.generated_text_key()?;
            if lines
                .records()
                .iter()
                .any(|entry| entry.id() != current && entry.text_key() == &key)
            {
                return Err(DialogueEditError::TextConflict(replacement));
            }
        }
        let mut edits = Self::default();
        edits.replace(hir, line, replacement)?;
        edits.redirect(index);
        Ok(edits)
    }

    /// Give every draft line a distinct absolute ID. Reserve all accepted IDs
    /// and text keys up front, including declarations later in source order.
    pub fn stabilize(
        hir: &HirProject,
        lines: &AcceptedDialogueLineInventory,
        index: &ProjectSemanticIndex,
    ) -> Result<Self, DialogueEditError> {
        let mut edits = Self::default();
        let mut keys = lines
            .records()
            .iter()
            .map(|line| line.text_key().clone())
            .collect::<BTreeSet<_>>();
        let mut ids = BTreeSet::new();
        let mut counters = BTreeMap::<&str, u32>::new();
        for line in lines
            .source_ordered()
            .filter(|line| line.id_origin() == DialogueLineIdOrigin::Generated)
        {
            let (owner, _) = line
                .id()
                .as_str()
                .rsplit_once('.')
                .ok_or_else(|| DialogueEditError::MissingSource(line.id().clone()))?;
            // Reserve enough room for the entire counter and the longer text family.
            let prefix = if owner.len() + ".line_4294967295".len()
                < usize::from(arcweft_id::dialogue::MAX_DIALOGUE_ID_BYTES)
            {
                owner
            } else {
                DialogueLineId::family_prefix()
            };
            let ordinal = counters.entry(prefix).or_default();
            let replacement = loop {
                *ordinal = ordinal.checked_add(1).ok_or(DialogueEditError::Exhausted)?;
                let candidate = DialogueLineId::try_new(format!("{prefix}.line_{ordinal:03}"))?;
                if lines.get(&candidate).is_some() || !ids.insert(candidate.clone()) {
                    continue;
                }
                if line.text_key_origin() == DialogueTextKeyOrigin::Derived
                    && !keys.insert(candidate.generated_text_key()?)
                {
                    continue;
                }
                break candidate;
            };
            edits.replace(hir, line, replacement)?;
        }
        edits.redirect(index);
        Ok(edits)
    }

    pub fn replacements(&self) -> &BTreeMap<DialogueLineId, DialogueLineId> {
        &self.replacements
    }

    pub fn documents(&self) -> &BTreeMap<SourceDocumentIdentity, Vec<TextEdit>> {
        &self.documents
    }

    fn replace(
        &mut self,
        hir: &HirProject,
        line: &AcceptedDialogueLine,
        replacement: DialogueLineId,
    ) -> Result<(), DialogueEditError> {
        let source = line.source();
        let (range, value) = if let Some(declaration) = source.id_coordinate_span() {
            (declaration.range(), format!("@{replacement}"))
        } else {
            insertion(hir, line, &replacement)
                .ok_or_else(|| DialogueEditError::MissingSource(line.id().clone()))?
        };
        self.documents
            .entry(source.application_span().source().clone())
            .or_default()
            .push(TextEdit {
                start: range.start(),
                end: range.end(),
                replacement: value,
            });
        self.replacements.insert(line.id().clone(), replacement);
        Ok(())
    }

    fn redirect(&mut self, index: &ProjectSemanticIndex) {
        for reference in index.dialogue_line_references() {
            if let Some(replacement) = self.replacements.get(reference.target()) {
                let span = reference.source();
                self.documents
                    .entry(span.source().clone())
                    .or_default()
                    .push(TextEdit {
                        start: span.range().start(),
                        end: span.range().end(),
                        replacement: format!("@{replacement}"),
                    });
            }
        }
        for edits in self.documents.values_mut() {
            edits.sort_by_key(|edit| (edit.start, edit.end));
            edits.dedup();
        }
    }
}

/// Extract the exact source spelling of accepted dialogue atoms. The content
/// container also owns indentation, comments and separator trivia. Those bytes
/// must never change the translation just because an author reformats a line.
pub fn content_text(
    hir: &HirProject,
    line: &AcceptedDialogueLine,
    document: &arcweft_source::SourceDocument,
) -> Option<(SourceRange, String)> {
    use arcweft_lang_hir::source_index::HirDialogueNodeSourcePart;

    let source = line.source();
    let module = hir
        .module_by_key(&HirPackageModuleKey::from(source.module()))?
        .module();
    let owner = source.semantic_application();
    let HirExprKind::AttachedContentApplication(application) =
        module.resolve_expr(owner).ok()?.kind()
    else {
        return None;
    };
    let body = present_span(
        module,
        document.identity(),
        owner,
        HirExprSourceRole::ContentBody,
    )?;
    let mut text = String::new();
    let mut start = None;
    let mut end = body.range().start();
    for node in application.content().nodes() {
        let role = HirExprSourceRole::DialogueNode {
            ordinal: node.id().ordinal(),
            part: HirDialogueNodeSourcePart::Whole,
        };
        let span = present_span(module, document.identity(), owner, role)?;
        let range = span.range();
        if range.start() < end || range.end() > body.range().end() {
            return None;
        }
        start.get_or_insert(range.start());
        end = range.end();
        text.push_str(document.text().get(range.as_range())?);
    }
    Some((SourceRange::new(start.unwrap_or(end), end), text))
}

/// The delimiter from which a user can rename an implicit dialogue ID.
pub fn generated_anchor<'project>(
    hir: &'project HirProject,
    line: &'project AcceptedDialogueLine,
) -> Option<&'project SourceSpan> {
    let source = line.source();
    let module = hir
        .module_by_key(&HirPackageModuleKey::from(source.module()))?
        .module();
    [HirExprSourceRole::OpenBracket, HirExprSourceRole::Colon]
        .into_iter()
        .find_map(|role| {
            present_span(
                module,
                source.application_span().source(),
                source.source_application(),
                role,
            )
        })
}

fn insertion(
    hir: &HirProject,
    line: &AcceptedDialogueLine,
    replacement: &DialogueLineId,
) -> Option<(SourceRange, String)> {
    let source = line.source();
    let module = hir
        .module_by_key(&HirPackageModuleKey::from(source.module()))?
        .module();
    let application = module.resolve_expr(source.semantic_application()).ok()?;
    let HirExprKind::AttachedContentApplication(application) = application.kind() else {
        return None;
    };
    let HirAttachedContentApplicationFamily::DialogueLine { target, .. } = application.family()
    else {
        return None;
    };
    let identity = source.application_span().source();
    let site = |role| present_site(module, identity, *target, role);
    let (offset, text) = match module.resolve_expr(*target).ok()?.kind() {
        HirExprKind::Call(call) if call.arguments().is_empty() => (
            site(HirExprSourceRole::CallArgumentListEmptyInsertion)?
                .range()
                .start(),
            format!("id = @{replacement}"),
        ),
        HirExprKind::Call(_) => {
            let close = site(HirExprSourceRole::CallArgumentListClose)?;
            let separator = if site(HirExprSourceRole::CallArgumentTrailingSeparator).is_some() {
                " "
            } else {
                ", "
            };
            (
                close.range().start(),
                format!("{separator}id = @{replacement}"),
            )
        }
        _ => {
            generated_anchor(hir, line)?;
            let target = present_span(
                module,
                identity,
                source.source_application(),
                HirExprSourceRole::Target,
            )?;
            (target.range().end(), format!("(id = @{replacement})"))
        }
    };
    Some((SourceRange::new(offset, offset), text))
}

fn present_site<'module>(
    module: &'module HirModule,
    source: &SourceDocumentIdentity,
    owner: ExprId,
    role: HirExprSourceRole,
) -> Option<&'module HirSourceSite> {
    let lookup = module
        .source_site(source, HirSourceQuery::Expr { owner, role })
        .ok()?;
    if lookup.owner_status() != HirSourceOwnerStatus::Clean {
        return None;
    }
    match lookup.presence() {
        HirSourcePresence::Present(site) => Some(site),
        HirSourcePresence::AbsentOptional => None,
    }
}

fn present_span<'module>(
    module: &'module HirModule,
    source: &SourceDocumentIdentity,
    owner: ExprId,
    role: HirExprSourceRole,
) -> Option<&'module SourceSpan> {
    match present_site(module, source, owner, role)? {
        HirSourceSite::Span(span) => Some(span),
        HirSourceSite::Insertion(_) => None,
    }
}
