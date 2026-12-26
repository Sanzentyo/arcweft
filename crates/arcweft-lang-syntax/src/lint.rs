use crate::attachment::{
    AttachedDeclarationPublicId, AttachedFlowIdSyntax, AttachedFlowIdentity,
    AttachedInnerAttribute, AttachedItemPrefix, AttachedOuterAttribute, AttachedRequiredFlowBody,
    AttachedRetainedName, AttachedStyleId, SyntaxAccessError, SyntaxNodeHandle, TypedItemNode,
};
use crate::expressions::ExpressionProjection;
use crate::grammar::kinds::SyntaxKind;
use crate::id_ref::{AuthoredIdRef, AuthoredIdRoot, SyntaxIdRefPrefix, SyntaxIdRefSyntax};
use crate::incremental::ParsedSource;
use arcweft_source::{
    Diagnostic, DiagnosticApplicability, DiagnosticLabel, DiagnosticSeverity, DiagnosticSuggestion,
    SourceEdit, SourceSpan,
};

/// Syntax-level lint emitted before full name resolution.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SyntaxLint {
    code: SyntaxLintCode,
    diagnostic: Diagnostic,
}

/// Stable categories for editor and CLI filtering.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SyntaxLintCode {
    DeepDotRunRelativeId,
    FlowIdModuleMismatch,
    RedundantDeclIdentity,
    DeclBindingMismatch,
    ExplicitDeclId,
    GeneratedSurfaceForm,
}

impl SyntaxLintCode {
    pub(crate) const ALL: [Self; 6] = [
        Self::DeepDotRunRelativeId,
        Self::FlowIdModuleMismatch,
        Self::RedundantDeclIdentity,
        Self::DeclBindingMismatch,
        Self::ExplicitDeclId,
        Self::GeneratedSurfaceForm,
    ];

    pub const fn stable_code(self) -> &'static str {
        match self {
            Self::DeepDotRunRelativeId => "AWF0001",
            Self::FlowIdModuleMismatch => "AWF0002",
            Self::RedundantDeclIdentity => "AWF0101",
            Self::DeclBindingMismatch => "AWF0102",
            Self::ExplicitDeclId => "AWF0103",
            Self::GeneratedSurfaceForm => "AWF0104",
        }
    }

    pub const fn domain_name(self) -> &'static str {
        match self {
            Self::DeepDotRunRelativeId => "id::deep_dot_run",
            Self::FlowIdModuleMismatch => "id::flow_module_mismatch",
            Self::RedundantDeclIdentity => "style::redundant_decl_identity",
            Self::DeclBindingMismatch => "identity::decl_binding_mismatch",
            Self::ExplicitDeclId => "style::explicit_decl_id",
            Self::GeneratedSurfaceForm => "style::generated_surface_form",
        }
    }

    pub const fn default_severity(self) -> DiagnosticSeverity {
        match self {
            Self::DeclBindingMismatch => DiagnosticSeverity::Error,
            Self::DeepDotRunRelativeId
            | Self::FlowIdModuleMismatch
            | Self::RedundantDeclIdentity => DiagnosticSeverity::Warning,
            Self::GeneratedSurfaceForm => DiagnosticSeverity::Info,
            Self::ExplicitDeclId => DiagnosticSeverity::Hint,
        }
    }
}

const _: [(); SyntaxLintCode::ALL.len()] = [(); 6];

/// Source-only metadata resolved by the attribute grammar. Arguments never name
/// values in the enclosing scope. Provenance itself stays in the syntax tree.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SyntaxLintDirective {
    Allow(Box<[SyntaxLintCode]>),
    Generated { argument_count: usize },
    Invalid,
}

impl SyntaxLintDirective {
    pub const fn argument_count(&self) -> usize {
        match self {
            Self::Allow(codes) => codes.len(),
            Self::Generated { argument_count } => *argument_count,
            Self::Invalid => 0,
        }
    }
}

/// Lints ID policy choices from the accepted attached syntax snapshot.
pub fn lint_id_policy(source: &ParsedSource) -> Result<Vec<SyntaxLint>, SyntaxAccessError> {
    let mut lints = Vec::new();
    let source_attrs = source.inner_attributes()?;
    let module_tail = attached_module_tail(source)?;
    for item in source.items()? {
        lint_item_ids(&item, module_tail.as_deref(), &source_attrs, &mut lints)?;
    }
    Ok(lints)
}

fn lint_item_ids(
    item: &TypedItemNode,
    module_tail: Option<&str>,
    source_attrs: &[AttachedInnerAttribute],
    lints: &mut Vec<SyntaxLint>,
) -> Result<(), SyntaxAccessError> {
    match item {
        TypedItemNode::Flow(flow) => {
            lint_flow(flow, module_tail, source_attrs, lints)?;
        }
        TypedItemNode::Character(character) => {
            lint_character(character, source_attrs, lints)?;
        }
        TypedItemNode::View(item) => lint_retained_item("view", item, source_attrs, lints)?,
        TypedItemNode::Action(item) => lint_retained_item("action", item, source_attrs, lints)?,
        TypedItemNode::Activity(item) => {
            lint_retained_item("activity", item, source_attrs, lints)?;
        }
        TypedItemNode::Signal(item) => lint_retained_item("signal", item, source_attrs, lints)?,
        TypedItemNode::Metric(item) => lint_retained_item("metric", item, source_attrs, lints)?,
        TypedItemNode::Layer(item) => lint_retained_item("layer", item, source_attrs, lints)?,
        TypedItemNode::Proof(proof) => lint_proof(proof, source_attrs, lints)?,
        TypedItemNode::Style(style) => lint_style(style, source_attrs, lints)?,
        _ => {}
    }
    Ok(())
}

fn lint_character(
    character: &crate::attachment::AstNode<crate::attachment::node::CharacterDeclarationItemKind>,
    source_attrs: &[AttachedInnerAttribute],
    lints: &mut Vec<SyntaxLint>,
) -> Result<(), SyntaxAccessError> {
    let declaration = character.semantics()?;
    lint_retained_identity(
        "character",
        declaration.header(),
        declaration.prefix(),
        source_attrs,
        lints,
    );
    Ok(())
}

fn lint_proof(
    proof: &crate::attachment::AstNode<crate::attachment::node::ProofItemKind>,
    source_attrs: &[AttachedInnerAttribute],
    lints: &mut Vec<SyntaxLint>,
) -> Result<(), SyntaxAccessError> {
    let declaration = proof.semantics()?;
    if let (AttachedDeclarationPublicId::Explicit { syntax, value }, Some(name)) =
        (declaration.public_id(), declaration.name().value())
    {
        lint_decl_identity(
            "proof",
            value.as_str(),
            name.as_str(),
            syntax.source_span(),
            declaration.prefix(),
            source_attrs,
            lints,
        );
    }
    Ok(())
}

fn lint_style(
    style: &crate::attachment::AstNode<crate::attachment::node::StyleItemKind>,
    source_attrs: &[AttachedInnerAttribute],
    lints: &mut Vec<SyntaxLint>,
) -> Result<(), SyntaxAccessError> {
    let declaration = style.semantics()?;
    if let AttachedStyleId::Authored {
        syntax,
        reference,
        form: crate::attachment::StyleIdForm::Explicit,
        ..
    } = declaration.id()
        && let Some(id) = valid_id(reference)
    {
        let id = authored_id_text(id);
        let name = id.rsplit('.').next().unwrap_or("style");
        lint_explicit_decl_id(
            "style",
            &id,
            name,
            syntax.source_span(),
            declaration.prefix(),
            source_attrs,
            lints,
        );
    }
    Ok(())
}

fn lint_flow(
    flow: &crate::attachment::AstNode<crate::attachment::node::FlowItemKind>,
    module_tail: Option<&str>,
    source_attrs: &[AttachedInnerAttribute],
    lints: &mut Vec<SyntaxLint>,
) -> Result<(), SyntaxAccessError> {
    let declaration = flow.semantics()?;
    let prefix = declaration.prefix();
    let (public_id, name) = match declaration.identity() {
        AttachedFlowIdentity::Name { .. } | AttachedFlowIdentity::Missing { .. } => (None, None),
        AttachedFlowIdentity::PublicId { public_id } => (Some(public_id), None),
        AttachedFlowIdentity::PublicIdAndName { public_id, name } => {
            (Some(public_id), Some(name.value().as_str()))
        }
    };
    if let Some(public_id) = public_id
        && let AttachedFlowIdSyntax::Authored(reference) = public_id.value()
        && let Some(reference) = valid_id(reference)
    {
        let id = authored_id_text(reference);
        let id_span = public_id.syntax().source_span();
        if let Some(name) = name {
            lint_decl_identity(
                "flow",
                &id,
                name,
                id_span.clone(),
                prefix,
                source_attrs,
                lints,
            );
        } else if let Some(name) = id.rsplit('.').next() {
            lint_explicit_decl_id(
                "flow",
                &id,
                name,
                id_span.clone(),
                prefix,
                source_attrs,
                lints,
            );
        }
        if let Some(module_tail) = module_tail
            && reference
                .segments()
                .last()
                .is_some_and(|tail| tail.as_str() != module_tail)
            && !allows_lint(prefix, source_attrs, SyntaxLintCode::FlowIdModuleMismatch)
        {
            lints.push(SyntaxLint::new(
                SyntaxLintCode::FlowIdModuleMismatch,
                format!("flow id `{id}` does not follow module tail `{module_tail}`"),
                id_span,
            ));
        }
    }
    if let AttachedRequiredFlowBody::Present(body) = declaration.body()
        && !allows_lint(prefix, source_attrs, SyntaxLintCode::DeepDotRunRelativeId)
    {
        lint_choice_id_subtrees(&body.syntax().syntax(), lints)?;
    }
    Ok(())
}

fn lint_retained_item<K: crate::attachment::ExactAstKind>(
    kind: &str,
    item: &crate::attachment::AstNode<K>,
    source_attrs: &[AttachedInnerAttribute],
    lints: &mut Vec<SyntaxLint>,
) -> Result<(), SyntaxAccessError> {
    let typed = TypedItemNode::from_syntax(item.syntax())?;
    let Some(header) = typed.declaration_header()? else {
        return Ok(());
    };
    let header = header.retained_semantics()?;
    let prefix = typed.attached_prefix()?;
    lint_retained_identity(kind, &header, &prefix, source_attrs, lints);
    Ok(())
}

fn lint_retained_identity(
    kind: &str,
    header: &crate::attachment::AttachedRetainedHeader,
    prefix: &AttachedItemPrefix,
    source_attrs: &[AttachedInnerAttribute],
    lints: &mut Vec<SyntaxLint>,
) {
    let AttachedDeclarationPublicId::Explicit { syntax, value } = header.public_id() else {
        return;
    };
    let name = match header.name() {
        AttachedRetainedName::Resolved { value: binding, .. } => {
            let binding = binding.as_str();
            // A retained public ID is independent of the full local binding path.
            // Only a binding the compiler could derive from the ID is redundant.
            if value.last_segment() != Some(binding) {
                return;
            }
            binding
        }
        AttachedRetainedName::Derived { value, .. } => value.as_str(),
        AttachedRetainedName::Missing { .. } | AttachedRetainedName::Invalid { .. } => return,
    };
    lint_decl_identity(
        kind,
        value.as_str(),
        name,
        syntax.source_span(),
        prefix,
        source_attrs,
        lints,
    );
}

fn lint_decl_identity(
    kind: &str,
    id: &str,
    name: &str,
    span: SourceSpan,
    prefix: &AttachedItemPrefix,
    source_attrs: &[AttachedInnerAttribute],
    lints: &mut Vec<SyntaxLint>,
) {
    let Some(id_tail) = id.rsplit('.').next() else {
        return;
    };
    if id_tail == name {
        if is_generated(prefix, source_attrs) {
            lint_generated_surface_form(kind, id, name, span, prefix, source_attrs, lints);
            return;
        }
        if allows_lint(prefix, source_attrs, SyntaxLintCode::RedundantDeclIdentity) {
            return;
        }
        lints.push(SyntaxLint::new(
            SyntaxLintCode::RedundantDeclIdentity,
            format!("`{kind} @{id} {name}` repeats the same declaration identity twice"),
            span,
        ));
    } else {
        lints.push(SyntaxLint::new(
            SyntaxLintCode::DeclBindingMismatch,
            format!(
                "`{kind} @{id} {name}` binds declaration id `{id}` to mismatched name `{name}`"
            ),
            span,
        ));
    }
}

fn lint_explicit_decl_id(
    kind: &str,
    id: &str,
    name: &str,
    span: SourceSpan,
    prefix: &AttachedItemPrefix,
    source_attrs: &[AttachedInnerAttribute],
    lints: &mut Vec<SyntaxLint>,
) {
    if is_generated(prefix, source_attrs) {
        lint_generated_surface_form(kind, id, name, span, prefix, source_attrs, lints);
        return;
    }
    if allows_lint(prefix, source_attrs, SyntaxLintCode::ExplicitDeclId) {
        return;
    }
    let compact = compact_decl_name(kind, id, name);
    lints.push(
        SyntaxLint::replacement(
            SyntaxLintCode::ExplicitDeclId,
            format!("`{kind} @{id}` spells the default declaration family explicitly; `{kind} {compact}` is the compact authoring form"),
            span,
            format!("replace explicit `@{id}` with compact `{compact}`"),
            compact,
        ),
    );
}

fn compact_decl_name(kind: &str, id: &str, fallback: &str) -> String {
    let prefix = format!("{kind}.");
    id.strip_prefix(&prefix)
        .filter(|name| !name.is_empty())
        .unwrap_or(fallback)
        .to_owned()
}

fn lint_generated_surface_form(
    kind: &str,
    id: &str,
    name: &str,
    span: SourceSpan,
    prefix: &AttachedItemPrefix,
    source_attrs: &[AttachedInnerAttribute],
    lints: &mut Vec<SyntaxLint>,
) {
    if allows_lint(prefix, source_attrs, SyntaxLintCode::GeneratedSurfaceForm) {
        return;
    }
    lints.push(SyntaxLint::new(
        SyntaxLintCode::GeneratedSurfaceForm,
        format!("`{kind} @{id} {name}` is a generated or fully elaborated declaration surface"),
        span,
    ));
}

fn lint_directives<'a>(
    prefix: &'a AttachedItemPrefix,
    source_attrs: &'a [AttachedInnerAttribute],
) -> impl Iterator<Item = &'a SyntaxLintDirective> {
    prefix
        .attributes()
        .iter()
        .filter_map(AttachedOuterAttribute::lint_directive)
        .chain(
            source_attrs
                .iter()
                .filter_map(AttachedInnerAttribute::lint_directive),
        )
}

fn is_generated(prefix: &AttachedItemPrefix, source_attrs: &[AttachedInnerAttribute]) -> bool {
    lint_directives(prefix, source_attrs)
        .any(|directive| matches!(directive, SyntaxLintDirective::Generated { .. }))
}

fn allows_lint(
    prefix: &AttachedItemPrefix,
    source_attrs: &[AttachedInnerAttribute],
    code: SyntaxLintCode,
) -> bool {
    code.default_severity() != DiagnosticSeverity::Error
        && lint_directives(prefix, source_attrs)
            .any(|directive| matches!(directive, SyntaxLintDirective::Allow(codes) if codes.contains(&code)))
}

fn attached_module_tail(source: &ParsedSource) -> Result<Option<String>, SyntaxAccessError> {
    for item in source.items()? {
        if let TypedItemNode::Module(module) = item {
            return Ok(module
                .path()?
                .segments()
                .last()
                .map(|segment| segment.source_text().to_owned()));
        }
    }
    Ok(None)
}

fn valid_id(reference: &SyntaxIdRefSyntax) -> Option<&AuthoredIdRef> {
    reference.value().ok()
}

fn authored_id_text(reference: &AuthoredIdRef) -> String {
    let suffix = reference
        .segments()
        .iter()
        .map(crate::id_ref::AuthoredIdSegment::as_str)
        .collect::<Vec<_>>()
        .join(".");
    match reference.root() {
        AuthoredIdRoot::FamilyRelative { family, .. } if !suffix.is_empty() => {
            format!("{}.{}", family.as_str(), suffix)
        }
        AuthoredIdRoot::Absolute { .. }
        | AuthoredIdRoot::Relative { .. }
        | AuthoredIdRoot::FamilyRelative { .. } => suffix,
    }
}

fn lint_choice_id_subtrees(
    root: &SyntaxNodeHandle,
    lints: &mut Vec<SyntaxLint>,
) -> Result<(), SyntaxAccessError> {
    let mut pending = root.children();
    while let Some(node) = pending.pop() {
        if node.kind() == SyntaxKind::ChoiceExpression {
            lint_choice_entity_references(&node, lints)?;
        } else {
            pending.extend(node.children());
        }
    }
    Ok(())
}

fn lint_choice_entity_references(
    choice: &SyntaxNodeHandle,
    lints: &mut Vec<SyntaxLint>,
) -> Result<(), SyntaxAccessError> {
    let mut pending = choice.children();
    while let Some(node) = pending.pop() {
        if node.kind() == SyntaxKind::EntityReferenceExpression {
            lint_entity_reference(&node, lints)?;
        }
        pending.extend(node.children());
    }
    Ok(())
}

fn lint_entity_reference(
    syntax: &SyntaxNodeHandle,
    lints: &mut Vec<SyntaxLint>,
) -> Result<(), SyntaxAccessError> {
    let expression = crate::attachment::AttachedExpressionNode::from_syntax(syntax.clone())?;
    let ExpressionProjection::EntityReference(reference) = expression.projection() else {
        return Err(SyntaxAccessError::InvalidExpressionProjection { id: syntax.id() });
    };
    let Some(reference_value) = valid_id(reference) else {
        return Ok(());
    };
    let AuthoredIdRoot::Relative { parent_depth } = reference_value.root() else {
        return Ok(());
    };
    if *parent_depth < 2 || reference.shape().prefix() != SyntaxIdRefPrefix::DotRun {
        return Ok(());
    }
    let suffix = reference_value
        .segments()
        .iter()
        .map(crate::id_ref::AuthoredIdSegment::as_str)
        .collect::<Vec<_>>()
        .join(".");
    let replacement = explicit_super_relative_id(*parent_depth, &suffix);
    let span = expression.whole_source_span();
    lints.push(
        SyntaxLint::replacement(
            SyntaxLintCode::DeepDotRunRelativeId,
            format!(
                "`@...{suffix}` is accepted but hand-written source should prefer explicit `{replacement}`"
            ),
            span,
            format!("replace dot-run relative id with `{replacement}`"),
            replacement,
        ),
    );
    Ok(())
}

fn explicit_super_relative_id(parent_depth: usize, suffix: &str) -> String {
    format!("@{}.{}", vec!["super"; parent_depth].join("."), suffix)
}

impl SyntaxLint {
    fn new(code: SyntaxLintCode, message: String, span: SourceSpan) -> Self {
        let diagnostic = Diagnostic::new(code.default_severity(), message)
            .with_code(code.stable_code())
            .with_label(DiagnosticLabel::primary(
                span,
                Some(code.domain_name().to_owned()),
            ));
        Self { code, diagnostic }
    }

    fn replacement(
        code: SyntaxLintCode,
        message: String,
        span: SourceSpan,
        help: String,
        replacement: String,
    ) -> Self {
        let suggestion =
            DiagnosticSuggestion::new(help, DiagnosticApplicability::MachineApplicable)
                .with_edit(SourceEdit::new(span.clone(), replacement));
        let mut lint = Self::new(code, message, span);
        lint.diagnostic = lint.diagnostic.with_suggestion(suggestion);
        lint
    }

    pub const fn code(&self) -> SyntaxLintCode {
        self.code
    }

    pub const fn severity(&self) -> DiagnosticSeverity {
        self.diagnostic.severity()
    }

    /// The diagnostic and its edits belong to the original attached revision.
    pub const fn diagnostic(&self) -> &Diagnostic {
        &self.diagnostic
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    fn parse_lint_fixture(source: impl Into<String>) -> crate::incremental::ParsedSource {
        let name = arcweft_source::SourceName::path("lint.arcw");
        let document = lint_document(&name, source);
        crate::incremental::SyntaxDatabase::try_new()
            .expect("test syntax database")
            .parse_initial(
                arcweft_source::identity::SourceSnapshotId::initial(name),
                document,
                crate::parser::ParseOptions::default(),
            )
            .expect("attached syntax fixture")
    }

    fn lint_document(
        name: &arcweft_source::SourceName,
        source: impl Into<String>,
    ) -> std::sync::Arc<arcweft_source::SourceDocument> {
        std::sync::Arc::new(
            arcweft_source::SourceDocument::try_new(
                arcweft_source::SourceDocumentId::try_new("arcweft-test://syntax/lint")
                    .expect("fixed test document ID is valid"),
                name.clone(),
                source.into(),
            )
            .expect("test source document"),
        )
    }

    fn lint_codes(source: &str) -> Vec<SyntaxLintCode> {
        let parsed = parse_lint_fixture(source);
        lint_id_policy(&parsed)
            .expect("lint projection")
            .into_iter()
            .map(|lint| lint.code())
            .collect()
    }

    #[test]
    fn lint_code_inventory_is_complete_unique_and_stable() {
        let expected = [
            (
                SyntaxLintCode::DeepDotRunRelativeId,
                "AWF0001",
                "id::deep_dot_run",
                DiagnosticSeverity::Warning,
            ),
            (
                SyntaxLintCode::FlowIdModuleMismatch,
                "AWF0002",
                "id::flow_module_mismatch",
                DiagnosticSeverity::Warning,
            ),
            (
                SyntaxLintCode::RedundantDeclIdentity,
                "AWF0101",
                "style::redundant_decl_identity",
                DiagnosticSeverity::Warning,
            ),
            (
                SyntaxLintCode::DeclBindingMismatch,
                "AWF0102",
                "identity::decl_binding_mismatch",
                DiagnosticSeverity::Error,
            ),
            (
                SyntaxLintCode::ExplicitDeclId,
                "AWF0103",
                "style::explicit_decl_id",
                DiagnosticSeverity::Hint,
            ),
            (
                SyntaxLintCode::GeneratedSurfaceForm,
                "AWF0104",
                "style::generated_surface_form",
                DiagnosticSeverity::Info,
            ),
        ];

        assert_eq!(SyntaxLintCode::ALL, expected.map(|entry| entry.0));
        assert_eq!(SyntaxLintCode::ALL.len(), 6);
        assert_eq!(
            SyntaxLintCode::ALL
                .iter()
                .map(|code| code.stable_code())
                .collect::<BTreeSet<_>>()
                .len(),
            SyntaxLintCode::ALL.len()
        );
        assert_eq!(
            SyntaxLintCode::ALL
                .iter()
                .map(|code| code.domain_name())
                .collect::<BTreeSet<_>>()
                .len(),
            SyntaxLintCode::ALL.len()
        );
        for (code, stable_code, domain_name, severity) in expected {
            assert_eq!(code.stable_code(), stable_code);
            assert_eq!(code.domain_name(), domain_name);
            assert_eq!(code.default_severity(), severity);
        }
    }

    #[test]
    fn inner_attribute_projection_is_typed_source_bound_and_recovers_without_a_reader() {
        let parsed =
            parse_lint_fixture("#![allow(id::flow_module_mismatch, AWF0101)]\nflow opening {}\n");
        let attributes = parsed.inner_attributes().unwrap();
        let [attribute] = attributes.as_slice() else {
            panic!("one source attribute")
        };
        assert_eq!(attribute.path().segments()[0].source_text(), "allow");
        assert_eq!(attribute.arguments().len(), 2);
        assert!(matches!(
            attribute.lint_directive(),
            Some(SyntaxLintDirective::Allow(codes))
                if **codes == [SyntaxLintCode::FlowIdModuleMismatch, SyntaxLintCode::RedundantDeclIdentity]
        ));
        assert_eq!(
            attribute.syntax().source_span().source(),
            parsed.document().identity()
        );

        let recovered = parse_lint_fixture("#![]\nflow opening {}\n");
        let attributes = recovered.inner_attributes().unwrap();
        assert!(matches!(
            attributes[0].issue(),
            Some(crate::attachment::AttachedOuterAttributeIssue::MissingPath)
        ));
        assert!(lint_id_policy(&recovered).is_ok());
    }

    #[test]
    fn inner_attribute_handles_reject_foreign_and_stale_database_use() {
        use arcweft_source::identity::SourceSnapshotId;
        use arcweft_source::{SourceEdit, SourceRange};

        let name = arcweft_source::SourceName::path("lint-owner.arcw");
        let source = "#![generated(tool)]\nflow opening {}\n";
        let mut database = crate::incremental::SyntaxDatabase::try_new().unwrap();
        let initial = database
            .parse_initial(
                SourceSnapshotId::initial(name.clone()),
                lint_document(&name, source),
                crate::parser::ParseOptions::default(),
            )
            .unwrap();
        let old_attribute = initial.inner_attributes().unwrap()[0].syntax().clone();

        let mut foreign_database = crate::incremental::SyntaxDatabase::try_new().unwrap();
        let foreign = foreign_database
            .parse_initial(
                SourceSnapshotId::initial(name.clone()),
                lint_document(&name, source),
                crate::parser::ParseOptions::default(),
            )
            .unwrap();
        let foreign_attribute = foreign.inner_attributes().unwrap()[0].syntax().clone();
        assert!(matches!(
            database.resolve_current(&foreign_attribute),
            Err(crate::attachment::SyntaxLookupError::WrongDatabase { .. })
        ));

        let start = source.find("opening").unwrap();
        let edit = SourceEdit::new(
            initial
                .document()
                .span(SourceRange::new(start, start + "opening".len()))
                .unwrap(),
            "ending",
        );
        let current = database
            .reparse(&initial, &[edit], crate::parser::ParseOptions::default())
            .unwrap();
        assert!(matches!(
            database.resolve_current(&old_attribute),
            Err(crate::attachment::SyntaxLookupError::StaleGeneration {
                current: current_generation,
                supplied,
            }) if current_generation == current.source_snapshot_id().generation()
                && supplied == initial.source_snapshot_id().generation()
        ));
    }

    #[test]
    fn lints_redundant_flow_and_proof_decl_identity() {
        let codes = lint_codes(
            r"
flow @flow.opening opening {
}

proof @proof.http_requests http_requests {
}
",
        );

        assert_eq!(
            codes
                .iter()
                .filter(|code| **code == SyntaxLintCode::RedundantDeclIdentity)
                .count(),
            2
        );
    }

    #[test]
    fn lints_relative_entity_decl_identity_without_source_rescanning() {
        let codes = lint_codes(
            r"
character @.pulse pulse {
}
",
        );

        assert!(codes.contains(&SyntaxLintCode::RedundantDeclIdentity));
        assert!(!codes.contains(&SyntaxLintCode::DeclBindingMismatch));
    }

    #[test]
    fn lints_redundant_proof_decl_identity() {
        let codes = lint_codes(
            r"
proof @proof.opening opening {
}

proof @proof:.relative relative {
}

proof @.short short {
}
",
        );

        assert_eq!(
            codes
                .iter()
                .filter(|code| **code == SyntaxLintCode::RedundantDeclIdentity)
                .count(),
            3
        );
        assert!(!codes.contains(&SyntaxLintCode::DeclBindingMismatch));

        let bare_codes = lint_codes(
            r"
proof canonical {
}
",
        );
        assert!(!bare_codes.contains(&SyntaxLintCode::RedundantDeclIdentity));
    }

    #[test]
    fn proof_identity_style_lints_respect_allow_and_generated_attributes() {
        let allowed = lint_codes(
            r"
#[allow(style::redundant_decl_identity)]
proof @proof.allowed allowed {
}
",
        );
        assert!(!allowed.contains(&SyntaxLintCode::RedundantDeclIdentity));

        let generated = lint_codes(
            r"
#[generated]
proof @proof.generated generated {
}
",
        );
        assert!(generated.contains(&SyntaxLintCode::GeneratedSurfaceForm));
        assert!(!generated.contains(&SyntaxLintCode::RedundantDeclIdentity));
    }

    #[test]
    fn lints_decl_binding_mismatch_as_identity_error() {
        let codes = lint_codes(
            r"
flow @flow.opening start {
}

proof @proof.http_requests local_requests {
}
",
        );

        assert_eq!(
            codes
                .iter()
                .filter(|code| **code == SyntaxLintCode::DeclBindingMismatch)
                .count(),
            2
        );
    }

    #[test]
    fn character_public_id_and_local_binding_can_be_independent() {
        for name in ["アリス", "speaker"] {
            let source =
                format!(r#"pub character @character.alice {name} {{ display = "Alice" }}"#);
            assert!(lint_codes(&source).is_empty(), "{source}");
        }
    }

    #[test]
    fn retained_public_ids_allow_independent_local_paths() {
        for source in [
            "pub action @action:.feedback.submit feedback.send(value: i64)",
            "pub action @action:.feedback.submit feedback.submit(value: i64)",
            "pub view @view.Main Screen() {}",
        ] {
            assert!(lint_codes(source).is_empty(), "{source}");
        }
    }

    #[test]
    fn explicit_character_id_derives_binding_for_identity_lint() {
        let codes = lint_codes(
            r"
pub character @character.alice {
}
",
        );

        assert!(!codes.contains(&SyntaxLintCode::DeclBindingMismatch));
        assert!(codes.contains(&SyntaxLintCode::RedundantDeclIdentity));
    }

    #[test]
    fn generated_marker_surfaces_generated_decl_form() {
        let codes = lint_codes(
            r"
#[generated]
flow @flow.opening opening {
}
",
        );

        assert!(codes.contains(&SyntaxLintCode::GeneratedSurfaceForm));
        assert!(!codes.contains(&SyntaxLintCode::RedundantDeclIdentity));
    }

    #[test]
    fn generated_marker_surfaces_generated_id_only_form() {
        let codes = lint_codes(
            r"
#[generated]
flow @flow.opening {
}
",
        );

        assert!(codes.contains(&SyntaxLintCode::GeneratedSurfaceForm));
        assert!(!codes.contains(&SyntaxLintCode::ExplicitDeclId));
    }

    #[test]
    fn inner_generated_marker_applies_to_proof_decl_forms() {
        let codes = lint_codes(
            r"
#![generated(tool)]
flow @flow.opening opening {
}

proof @proof.http_requests http_requests {
}
",
        );

        assert_eq!(
            codes
                .iter()
                .filter(|code| **code == SyntaxLintCode::GeneratedSurfaceForm)
                .count(),
            2
        );
        assert!(!codes.contains(&SyntaxLintCode::RedundantDeclIdentity));
    }

    #[test]
    fn inner_generated_marker_does_not_suppress_decl_mismatch() {
        let codes = lint_codes(
            r"
#![generated(tool)]
flow @flow.opening start {
}
",
        );

        assert!(codes.contains(&SyntaxLintCode::DeclBindingMismatch));
    }

    #[test]
    fn invalid_directives_diagnose_the_operand_without_applying_a_partial_policy() {
        for (argument, code) in [
            ("id::unknown_lint", "syntax.attribute.unknown_lint"),
            ("compute(AWF0002)", "syntax.attribute.lint_argument"),
            ("reason = AWF0002", "syntax.attribute.lint_argument"),
        ] {
            for (header, marker, module) in [
                ("", "#!", "\nmod route.opening"),
                ("mod route.opening\n", "#", ""),
            ] {
                let source = format!(
                    "{header}{marker}[allow(AWF0002, {argument})]{module}\nflow @flow.prologue {{}}"
                );
                let parsed = parse_lint_fixture(&source);
                let [error] = parsed.diagnostics() else {
                    panic!("one attribute diagnostic for {source}")
                };
                assert_eq!(error.code(), code);
                assert_eq!(&source[error.primary().range().as_range()], argument);
                assert!(
                    lint_id_policy(&parsed)
                        .unwrap()
                        .iter()
                        .any(|lint| lint.code() == SyntaxLintCode::FlowIdModuleMismatch)
                );
            }
        }
    }

    #[test]
    fn provenance_requires_distinct_keys_and_complete_metadata_operands() {
        for (arguments, expected, rejected) in [
            (
                r#"tool = "arcw", tool = "other""#,
                "syntax.attribute.duplicate_key",
                r#"tool = "other""#,
            ),
            (
                "tool = make()",
                "syntax.attribute.lint_argument",
                "tool = make()",
            ),
        ] {
            let source = format!("#[generated({arguments})]\nflow @flow.opening opening {{}}");
            let parsed = parse_lint_fixture(&source);
            let [error] = parsed.diagnostics() else {
                panic!("one diagnostic for {source}")
            };
            assert_eq!(error.code(), expected);
            assert_eq!(&source[error.primary().range().as_range()], rejected);
            let warnings = lint_id_policy(&parsed).unwrap();
            assert!(
                matches!(warnings.as_slice(), [warning] if warning.code() == SyntaxLintCode::RedundantDeclIdentity)
            );
        }
    }

    #[test]
    fn lint_controls_apply_to_choice_ids_but_cannot_hide_binding_errors() {
        let flow = r#"flow opening {
    choice {
        @...ending "Next" -> @flow.ending
    }
}"#;
        for control in ["#[allow(id::deep_dot_run)]", "#![allow(AWF0001)]"] {
            let parsed = parse_lint_fixture(format!("{control}\n{flow}"));
            assert!(parsed.diagnostics().is_empty());
            assert!(lint_id_policy(&parsed).unwrap().is_empty());
        }
        assert_eq!(
            lint_codes("#[allow(AWF0102)]\nflow @flow.opening start {}"),
            [SyntaxLintCode::DeclBindingMismatch]
        );
    }

    #[test]
    fn flow_module_mismatch_requires_a_declared_module_and_respects_suppression() {
        for (source, mismatch) in [
            ("flow @flow.prologue {}", false),
            ("mod route.prologue\nflow @flow.prologue {}", false),
            ("mod route.opening\nflow @flow.prologue {}", true),
            (
                "mod route.opening\n#[allow(id::flow_module_mismatch)]\nflow @flow.prologue {}",
                false,
            ),
        ] {
            assert_eq!(
                lint_codes(source).contains(&SyntaxLintCode::FlowIdModuleMismatch),
                mismatch,
                "{source}",
            );
        }
    }

    #[test]
    fn inner_allow_attribute_suppresses_source_wide_id_lints() {
        let codes = lint_codes(
            r"
#![allow(id::flow_module_mismatch, style::redundant_decl_identity)]
mod route.opening

flow @flow.prologue prologue {
}
",
        );

        assert!(!codes.contains(&SyntaxLintCode::FlowIdModuleMismatch));
        assert!(!codes.contains(&SyntaxLintCode::RedundantDeclIdentity));
    }

    #[test]
    fn misplaced_inner_attribute_does_not_apply_to_source_lints() {
        let parsed = parse_lint_fixture(
            r"
flow @flow.opening opening {
}

#![generated(tool)]
flow @flow.generated generated {
}
",
        );

        assert!(
            parsed
                .diagnostics()
                .iter()
                .any(|error| { error.code() == "syntax.source.late_inner_attribute" })
        );
        assert!(parsed.inner_attributes().unwrap().is_empty());
        let codes = lint_id_policy(&parsed)
            .expect("lint projection")
            .into_iter()
            .map(|lint| lint.code())
            .collect::<Vec<_>>();
        assert!(codes.contains(&SyntaxLintCode::RedundantDeclIdentity));
        assert!(!codes.contains(&SyntaxLintCode::GeneratedSurfaceForm));
    }

    fn machine_edit(lint: &SyntaxLint) -> &SourceEdit {
        let diagnostic = lint.diagnostic();
        let [suggestion] = diagnostic.suggestions() else {
            panic!("expected one suggestion for {:?}", lint.code())
        };
        assert_eq!(
            suggestion.applicability(),
            DiagnosticApplicability::MachineApplicable
        );
        let [edit] = suggestion.edits() else {
            panic!("expected one replacement for {:?}", lint.code())
        };
        assert_eq!(Some(edit.span()), diagnostic.span());
        edit
    }

    #[test]
    fn applying_a_syntax_fix_removes_the_lint_and_invalidates_the_old_edit() {
        for (code, before, after) in [
            (
                SyntaxLintCode::ExplicitDeclId,
                "flow @flow.opening {}",
                "flow opening {}",
            ),
            (
                SyntaxLintCode::DeepDotRunRelativeId,
                r#"flow opening {
    choice {
        @...ending "Next" -> @flow.ending
    }
}"#,
                r#"flow opening {
    choice {
        @super.super.ending "Next" -> @flow.ending
    }
}"#,
            ),
        ] {
            let initial = parse_lint_fixture(before);
            let lints = lint_id_policy(&initial).unwrap();
            let lint = lints.iter().find(|lint| lint.code() == code).unwrap();
            let diagnostic = lint.diagnostic();
            diagnostic.validate_source(initial.document()).unwrap();
            assert_eq!(diagnostic.code().unwrap().as_str(), code.stable_code());
            assert_eq!(diagnostic.severity(), code.default_severity());
            let edit = machine_edit(lint);
            let fixed = edit.apply(initial.document()).unwrap();
            assert_eq!(fixed, after);
            let current = parse_lint_fixture(fixed);
            assert!(
                current.diagnostics().is_empty(),
                "{:?}",
                current.diagnostics()
            );
            assert!(
                !lint_id_policy(&current)
                    .unwrap()
                    .iter()
                    .any(|lint| lint.code() == code)
            );
            let stale = arcweft_source::SourceSpanValidationError::WrongRevision {
                expected: current.document().identity().revision(),
                actual: initial.document().identity().revision(),
            };
            assert_eq!(
                diagnostic.validate_source(current.document()).unwrap_err(),
                stale
            );
            assert_eq!(edit.apply(current.document()).unwrap_err(), stale);
        }
    }

    #[test]
    fn explicit_style_ids_prefer_compact_authoring_form() {
        let parsed = parse_lint_fixture(
            r"
style @.sample.pulse_sprite {
}

style @.chapter_two {
}
",
        );
        let lints = lint_id_policy(&parsed).expect("lint projection");
        let replacements = lints
            .iter()
            .filter(|lint| lint.code() == SyntaxLintCode::ExplicitDeclId)
            .map(|lint| machine_edit(lint).replacement())
            .collect::<Vec<_>>();
        assert_eq!(replacements, ["sample.pulse_sprite", "chapter_two"]);
    }

    #[test]
    fn bare_entity_decl_name_is_canonical_not_redundant() {
        let codes = lint_codes(
            r"
character alice {
}
",
        );

        assert!(!codes.contains(&SyntaxLintCode::RedundantDeclIdentity));
        assert!(!codes.contains(&SyntaxLintCode::DeclBindingMismatch));
        assert!(!codes.contains(&SyntaxLintCode::ExplicitDeclId));
    }

    #[test]
    fn compact_declaration_spelling_does_not_emit_explicit_id_hint() {
        let codes = lint_codes(
            r#"
pub character concierge {
}

pub view ModernFeedbackPanel() {
    Text("ok")
}

flow opening {
}
"#,
        );

        assert!(!codes.contains(&SyntaxLintCode::ExplicitDeclId));
    }
}
