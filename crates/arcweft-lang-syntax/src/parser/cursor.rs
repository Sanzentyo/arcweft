//! Shared token cursor and event sink for the accepted document grammar.

use std::sync::Arc;

use arcweft_source::SourceRange;

use crate::expressions::{
    CandidateNodeIndex, PendingCandidateGraph, PendingCandidateNode, PendingCandidateSemantic,
    PendingExpressionProjection,
};
use crate::grammar::assertion_projection::PendingAssertionProjection;
use crate::grammar::attribute_projection::PendingOuterAttributeProjection;
use crate::grammar::budget::{GrammarBudget, GrammarParserDepths};
use crate::grammar::callable_projection::PendingMethodReceiverProjection;
use crate::grammar::contract_projection::PendingContractClauseProjection;
use crate::grammar::declaration_projection::{
    PendingCharacterDeclarationProjection, PendingLayerDeclarationProjection,
};
use crate::grammar::entry_projection::PendingEntryDeclarationProjection;
#[cfg(test)]
use crate::grammar::event::PendingSyntaxDiagnostic;
use crate::grammar::event::{
    PendingPatternProjection, PendingStartProjection, PendingTypeProjection, SyntaxEvent,
};
use crate::grammar::flow_projection::PendingFlowDeclarationProjection;
use crate::grammar::keyword_statement_projection::PendingKeywordStatementProjection;
use crate::grammar::kinds::{IdentityClass, SyntaxKind, SyntaxRole};
use crate::grammar::source_projection::{
    PendingPathProjection, PendingUseProjection, PendingVisibilityKind,
};
use crate::grammar::style_projection::PendingStyleDeclarationProjection;
use crate::grammar::test_projection::PendingTestKindProjection;
use crate::grammar::view_projection::{PendingViewExportProjection, PendingViewFragmentProjection};
use crate::incremental::SyntaxLimit;
use crate::patterns::{AuthoredPattern, PatternNodePath};
use crate::types::{AuthoredTypeRef, TypeRefNodePath};

use super::lexer::LexToken;

/// Exact half-open token interval shared by both postfix candidates.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct CandidateTokenInterval {
    start: usize,
    end: usize,
}

impl CandidateTokenInterval {
    pub(super) const fn start(self) -> usize {
        self.start
    }

    pub(super) const fn end(self) -> usize {
        self.end
    }
}

/// Exact parser position before one bounded candidate attempt.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct ParserCheckpoint {
    interval: CandidateTokenInterval,
    event_position: usize,
    depths: GrammarParserDepths,
}

/// Balanced candidate event stream over one interval of the shared token list.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct StagedParserEvents {
    interval: CandidateTokenInterval,
    source: SourceRange,
    events: Vec<SyntaxEvent>,
}

impl StagedParserEvents {
    #[cfg(test)]
    pub(super) fn events(&self) -> &[SyntaxEvent] {
        &self.events
    }

    #[cfg(test)]
    pub(super) fn diagnostics(&self) -> impl Iterator<Item = &PendingSyntaxDiagnostic> {
        self.events.iter().filter_map(|event| match event {
            SyntaxEvent::Diagnostic(diagnostic) => Some(diagnostic),
            _ => None,
        })
    }

    #[cfg(test)]
    pub(super) fn has_recovery(&self) -> bool {
        self.clone().into_candidate_graph().recovery_status()
            != crate::incremental::ParseStatus::Clean
    }

    /// Consumes the candidate's balanced event stream into its sole retained
    /// tokenless semantic graph, including candidate-local recovery evidence.
    /// Raw tokens, Rowan nodes, and source text do not cross this boundary.
    pub(super) fn into_candidate_graph(self) -> PendingCandidateGraph {
        let mut open = Vec::<OpenCandidateNode>::new();
        let mut nodes = Vec::<CandidateNodeDraft>::new();
        let mut missing_tokens = Vec::new();
        let mut diagnostics = Vec::new();
        let mut cursor = self.source.start();

        for event in self.events {
            match event {
                SyntaxEvent::StartNode {
                    kind,
                    role,
                    transparent_expression_group,
                    projection,
                } => {
                    let navigation_role = if kind.is_expression() {
                        open.iter()
                            .rposition(|owner| owner.identity.is_some())
                            .and_then(|parent| {
                                open[parent + 1..]
                                    .iter()
                                    .find(|owner| owner.transparent_expression_group)
                                    .map(|owner| owner.role)
                            })
                            .unwrap_or(role)
                    } else {
                        role
                    };
                    let parent = open.iter().rev().find_map(|owner| owner.identity);
                    let identity = if kind.identity_class() == IdentityClass::IdentityBearing {
                        let semantic = candidate_semantic(projection);
                        let index = CandidateNodeIndex::try_new(nodes.len())
                            .expect("candidate node count remains grammar-bounded");
                        nodes.push(CandidateNodeDraft {
                            kind,
                            role: navigation_role,
                            parent,
                            start: cursor,
                            end: None,
                            semantic,
                        });
                        Some(index)
                    } else {
                        None
                    };
                    open.push(OpenCandidateNode {
                        role,
                        transparent_expression_group,
                        identity,
                    });
                }
                SyntaxEvent::Token { range, .. } => {
                    cursor = range.end();
                }
                SyntaxEvent::MissingToken { expected, at } => {
                    missing_tokens.push((expected, at));
                    cursor = at;
                }
                SyntaxEvent::Diagnostic(diagnostic) => diagnostics.push(diagnostic),
                SyntaxEvent::FinishNode => {
                    let owner = open
                        .pop()
                        .expect("validated candidate event stream remains balanced");
                    if let Some(index) = owner.identity {
                        nodes[index.as_usize()].end = Some(cursor);
                    }
                }
            }
        }
        assert!(
            open.is_empty(),
            "validated candidate event stream closes every node"
        );
        assert_eq!(
            cursor,
            self.source.end(),
            "candidate graph consumes its exact source interval"
        );

        PendingCandidateGraph::try_new(
            nodes
                .into_iter()
                .map(|node| {
                    PendingCandidateNode::new(
                        node.kind,
                        node.role,
                        node.parent,
                        SourceRange::new(node.start, node.end.unwrap_or(node.start)),
                        node.semantic,
                    )
                })
                .collect(),
            missing_tokens,
            diagnostics,
        )
        .expect("parser-produced candidate graph satisfies local adjacency invariants")
    }
}

#[derive(Clone, Copy, Debug)]
struct OpenCandidateNode {
    role: SyntaxRole,
    transparent_expression_group: bool,
    identity: Option<CandidateNodeIndex>,
}

#[derive(Clone, Debug)]
struct CandidateNodeDraft {
    kind: SyntaxKind,
    role: SyntaxRole,
    parent: Option<CandidateNodeIndex>,
    start: usize,
    end: Option<usize>,
    semantic: PendingCandidateSemantic,
}

fn candidate_semantic(projection: PendingStartProjection) -> PendingCandidateSemantic {
    match projection {
        PendingStartProjection::None => PendingCandidateSemantic::KindOnly,
        PendingStartProjection::Expression(projection) => {
            PendingCandidateSemantic::Expression(*projection)
        }
        PendingStartProjection::Assertion(projection) => {
            PendingCandidateSemantic::Assertion(projection)
        }
        PendingStartProjection::KeywordStatement(projection) => {
            PendingCandidateSemantic::KeywordStatement(*projection)
        }
        PendingStartProjection::Type(projection) => PendingCandidateSemantic::Type(*projection),
        PendingStartProjection::Pattern(projection) => {
            PendingCandidateSemantic::Pattern(*projection)
        }
        PendingStartProjection::Path(projection) => PendingCandidateSemantic::Path(*projection),
        PendingStartProjection::Use(_)
        | PendingStartProjection::Visibility(_)
        | PendingStartProjection::Attribute(_)
        | PendingStartProjection::DeclarationHeader(_)
        | PendingStartProjection::Character(_)
        | PendingStartProjection::TestKind(_)
        | PendingStartProjection::Layer(_)
        | PendingStartProjection::Entry(_)
        | PendingStartProjection::Style(_)
        | PendingStartProjection::MethodReceiver(_)
        | PendingStartProjection::ContractClause(_)
        | PendingStartProjection::FlowDeclaration(_)
        | PendingStartProjection::ViewExport(_)
        | PendingStartProjection::ViewFragment(_) => {
            panic!("postfix candidate grammar cannot retain item-owned projections")
        }
    }
}

/// Shared cursor and event sink for every private shadow grammar parser.
pub(super) struct DocumentParser<'source, 'events> {
    source: &'source str,
    tokens: &'source [LexToken],
    cursor: usize,
    empty_offset: usize,
    events: &'events mut Vec<SyntaxEvent>,
    budget: &'events mut GrammarBudget,
    expression_context: ExpressionContext,
}

/// Expression grammar selected by the owning lexical region.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ExpressionContext {
    Ordinary,
    /// Predicates, proofs, and contract operands cannot suspend for player input.
    Contract,
    Postcondition,
    ViewValue,
    /// A deferred executable body retains value tails while its statements
    /// use runtime grammar, independently of the enclosing declaration.
    RuntimeValue,
}

impl ExpressionContext {
    pub(super) const fn value(self) -> Self {
        match self {
            Self::Ordinary | Self::ViewValue => Self::Ordinary,
            Self::RuntimeValue | Self::Contract | Self::Postcondition => self,
        }
    }

    /// A lazy computation owns its statement grammar while retaining the
    /// enclosing value syntax, including immediate View child regions.
    pub(super) const fn lazy_body(self) -> Self {
        match self {
            Self::RuntimeValue => Self::Ordinary,
            Self::Postcondition | Self::Contract => Self::Contract,
            Self::Ordinary | Self::ViewValue => self,
        }
    }

    pub(super) const fn is_contract(self) -> bool {
        matches!(self, Self::Contract | Self::Postcondition)
    }

    /// A nested callable has no access to the caller's postcondition snapshots.
    pub(super) const fn callable_body(self) -> Self {
        if self.is_contract() {
            Self::Contract
        } else {
            Self::Ordinary
        }
    }

    pub(super) const fn block_item_kind(self) -> SyntaxKind {
        match self {
            Self::Ordinary | Self::ViewValue | Self::Contract | Self::Postcondition => {
                SyntaxKind::FunctionItem
            }
            Self::RuntimeValue => SyntaxKind::FlowItem,
        }
    }
}

impl<'source, 'events> DocumentParser<'source, 'events> {
    pub(super) fn new(
        source: &'source str,
        tokens: &'source [LexToken],
        events: &'events mut Vec<SyntaxEvent>,
        budget: &'events mut GrammarBudget,
    ) -> Self {
        Self {
            source,
            tokens,
            cursor: 0,
            empty_offset: 0,
            events,
            budget,
            expression_context: ExpressionContext::Ordinary,
        }
    }

    pub(super) fn for_fragment(
        source: &'source str,
        tokens: &'source [LexToken],
        empty_offset: usize,
        events: &'events mut Vec<SyntaxEvent>,
        budget: &'events mut GrammarBudget,
    ) -> Self {
        Self {
            source,
            tokens,
            cursor: 0,
            empty_offset,
            events,
            budget,
            expression_context: ExpressionContext::Ordinary,
        }
    }

    pub(super) const fn expression_context(&self) -> ExpressionContext {
        self.expression_context
    }

    pub(super) fn with_expression_context<R>(
        &mut self,
        context: ExpressionContext,
        emit: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let outer = self.expression_context;
        self.expression_context = context;
        let result = emit(self);
        self.expression_context = outer;
        result
    }

    pub(super) fn is_at_end(&self) -> bool {
        self.cursor == self.tokens.len()
    }

    pub(super) fn current(&self) -> Option<LexToken> {
        self.tokens.get(self.cursor).copied()
    }

    pub(super) fn current_kind(&self) -> Option<SyntaxKind> {
        self.current().map(LexToken::kind)
    }

    pub(super) fn current_text(&self) -> Option<&'source str> {
        self.current()
            .map(|token| &self.source[token.range().as_range()])
    }

    pub(super) const fn source(&self) -> &'source str {
        self.source
    }

    pub(super) fn current_offset(&self) -> usize {
        self.current().map_or_else(
            || {
                self.tokens
                    .last()
                    .map_or(self.empty_offset, |token| token.range().end())
            },
            |token| token.range().start(),
        )
    }

    pub(super) fn at(&self, spelling: &str) -> bool {
        self.current_text() == Some(spelling)
    }

    pub(super) fn bump(&mut self) -> Option<LexToken> {
        let token = self.current()?;
        let event = SyntaxEvent::token(token.kind(), token.range());
        if self.budget.event(&event) {
            self.events.push(event);
        }
        self.cursor += 1;
        Some(token)
    }

    /// Advances one already-lexed token without emitting it.
    ///
    /// `RichText` uses this only when the same token is partitioned into exact
    /// quote/content ranges in the current event transaction. The caller must
    /// emit lossless replacement token events before building the tree.
    pub(super) fn take_for_partition(&mut self) -> Option<LexToken> {
        let token = self.current()?;
        self.cursor += 1;
        Some(token)
    }

    pub(super) fn start(&mut self, kind: SyntaxKind, role: SyntaxRole) {
        if self.budget.start(kind, role) {
            self.events.push(SyntaxEvent::start(kind, role));
        }
    }

    pub(super) fn start_transparent_expression_group(&mut self, role: SyntaxRole) {
        if self.budget.start(SyntaxKind::DelimitedGroup, role) {
            self.events
                .push(SyntaxEvent::transparent_expression_group(role));
        }
    }

    pub(super) fn start_projected_owner(
        &mut self,
        kind: SyntaxKind,
        role: SyntaxRole,
    ) -> Option<usize> {
        if !self.budget.start(kind, role) {
            return None;
        }
        let position = self.events.len();
        self.events.push(SyntaxEvent::start(kind, role));
        Some(position)
    }

    fn select_start_projection(
        &mut self,
        position: Option<usize>,
        projection: PendingStartProjection,
        marker: &'static str,
    ) {
        let Some(position) = position else {
            return;
        };
        let Some(SyntaxEvent::StartNode {
            kind,
            projection: selected,
            ..
        }) = self.events.get_mut(position)
        else {
            panic!("{marker} must point to a node start event");
        };
        assert!(
            projection.accepts_kind(*kind),
            "{marker} must agree with its exact syntax kind"
        );
        selected.select(projection);
    }

    pub(super) fn set_path_projection(
        &mut self,
        position: Option<usize>,
        projection: PendingPathProjection,
    ) {
        self.select_start_projection(
            position,
            PendingStartProjection::Path(Box::new(projection)),
            "path projection marker",
        );
    }

    pub(super) fn set_view_export_projection(
        &mut self,
        position: Option<usize>,
        projection: PendingViewExportProjection,
    ) {
        self.select_start_projection(
            position,
            PendingStartProjection::ViewExport(Box::new(projection)),
            "View export projection marker",
        );
    }

    pub(super) fn set_view_fragment_projection(
        &mut self,
        position: Option<usize>,
        projection: PendingViewFragmentProjection,
    ) {
        self.select_start_projection(
            position,
            PendingStartProjection::ViewFragment(Box::new(projection)),
            "View fragment projection marker",
        );
    }

    pub(super) fn set_method_receiver_projection(
        &mut self,
        position: Option<usize>,
        projection: PendingMethodReceiverProjection,
    ) {
        self.select_start_projection(
            position,
            PendingStartProjection::MethodReceiver(Box::new(projection)),
            "method receiver projection marker",
        );
    }

    pub(super) fn set_assertion_projection(
        &mut self,
        position: Option<usize>,
        projection: PendingAssertionProjection,
    ) {
        self.select_start_projection(
            position,
            PendingStartProjection::Assertion(projection),
            "assertion projection marker",
        );
    }

    pub(super) fn set_keyword_statement_projection(
        &mut self,
        position: Option<usize>,
        projection: PendingKeywordStatementProjection,
    ) {
        self.select_start_projection(
            position,
            PendingStartProjection::KeywordStatement(Box::new(projection)),
            "keyword statement projection marker",
        );
    }

    pub(super) fn set_character_projection(
        &mut self,
        position: Option<usize>,
        projection: PendingCharacterDeclarationProjection,
    ) {
        self.select_start_projection(
            position,
            PendingStartProjection::Character(Box::new(projection)),
            "Character projection marker",
        );
    }

    pub(super) fn set_test_kind_projection(
        &mut self,
        position: Option<usize>,
        projection: PendingTestKindProjection,
    ) {
        self.select_start_projection(
            position,
            PendingStartProjection::TestKind(Box::new(projection)),
            "Test kind projection marker",
        );
    }

    pub(super) fn set_layer_projection(
        &mut self,
        position: Option<usize>,
        projection: PendingLayerDeclarationProjection,
    ) {
        self.select_start_projection(
            position,
            PendingStartProjection::Layer(Box::new(projection)),
            "Layer projection marker",
        );
    }

    pub(super) fn set_entry_projection(
        &mut self,
        position: Option<usize>,
        projection: PendingEntryDeclarationProjection,
    ) {
        self.select_start_projection(
            position,
            PendingStartProjection::Entry(Box::new(projection)),
            "Entry projection marker",
        );
    }

    pub(super) fn set_style_projection(
        &mut self,
        position: Option<usize>,
        projection: PendingStyleDeclarationProjection,
    ) {
        self.select_start_projection(
            position,
            PendingStartProjection::Style(Box::new(projection)),
            "Style projection marker",
        );
    }

    pub(super) fn set_contract_clause_projection(
        &mut self,
        position: Option<usize>,
        projection: PendingContractClauseProjection,
    ) {
        self.select_start_projection(
            position,
            PendingStartProjection::ContractClause(Box::new(projection)),
            "Flow contract projection marker",
        );
    }

    pub(super) fn set_flow_declaration_projection(
        &mut self,
        position: Option<usize>,
        projection: PendingFlowDeclarationProjection,
    ) {
        self.select_start_projection(
            position,
            PendingStartProjection::FlowDeclaration(Box::new(projection)),
            "Flow projection marker",
        );
    }

    /// Returns the outermost completed expression projection with this exact
    /// source range. Parser-owned declaration projections use this after a
    /// shared expression transaction has completed; it does not reopen or
    /// reparse source text.
    pub(super) fn expression_projection_for_range(
        &self,
        range: SourceRange,
    ) -> Option<&PendingExpressionProjection> {
        self.events
            .iter()
            .enumerate()
            .find_map(|(position, event)| {
                let SyntaxEvent::StartNode {
                    projection: PendingStartProjection::Expression(projection),
                    ..
                } = event
                else {
                    return None;
                };
                (self.completed_range(position) == Some(range)).then_some(projection.as_ref())
            })
    }

    pub(super) fn set_declaration_header_projection(
        &mut self,
        position: Option<usize>,
        projection: crate::grammar::declaration_projection::PendingDeclarationHeaderProjection,
    ) {
        self.select_start_projection(
            position,
            PendingStartProjection::DeclarationHeader(Box::new(projection)),
            "declaration-header projection marker",
        );
    }

    pub(super) fn set_attribute_projection(
        &mut self,
        position: Option<usize>,
        projection: PendingOuterAttributeProjection,
    ) {
        self.select_start_projection(
            position,
            PendingStartProjection::Attribute(Box::new(projection)),
            "attribute projection marker",
        );
    }

    pub(super) fn set_expression_projection(
        &mut self,
        position: Option<usize>,
        projection: PendingExpressionProjection,
    ) {
        self.select_start_projection(
            position,
            PendingStartProjection::Expression(Box::new(projection)),
            "expression projection marker",
        );
    }

    pub(super) fn set_use_projection(
        &mut self,
        position: Option<usize>,
        projection: PendingUseProjection,
    ) {
        self.select_start_projection(
            position,
            PendingStartProjection::Use(Box::new(projection)),
            "use projection marker",
        );
    }

    pub(super) fn set_visibility_projection(
        &mut self,
        position: Option<usize>,
        projection: PendingVisibilityKind,
    ) {
        self.select_start_projection(
            position,
            PendingStartProjection::Visibility(projection),
            "visibility projection marker",
        );
    }

    pub(super) fn start_type(
        &mut self,
        kind: SyntaxKind,
        role: SyntaxRole,
        tree: u64,
        authored: Arc<AuthoredTypeRef>,
        path: TypeRefNodePath,
    ) {
        if self.budget.start(kind, role) {
            self.events.push(SyntaxEvent::type_start(
                kind,
                role,
                PendingTypeProjection::new(tree, authored, path),
            ));
        }
    }

    pub(super) fn start_pattern(&mut self, kind: SyntaxKind, role: SyntaxRole) -> Option<usize> {
        if !self.budget.start(kind, role) {
            return None;
        }
        let position = self.events.len();
        self.events.push(SyntaxEvent::start(kind, role));
        Some(position)
    }

    pub(super) fn set_pattern_projection(
        &mut self,
        position: Option<usize>,
        tree: u64,
        authored: Arc<AuthoredPattern>,
        path: PatternNodePath,
    ) {
        self.select_start_projection(
            position,
            PendingStartProjection::Pattern(Box::new(PendingPatternProjection::new(
                tree, authored, path,
            ))),
            "Pattern marker",
        );
    }

    pub(super) fn event_position(&self) -> usize {
        self.events.len()
    }

    /// Selects one exact lexer interval for both bounded candidate attempts.
    pub(super) fn candidate_interval(&self, end: usize) -> Option<CandidateTokenInterval> {
        (self.cursor <= end && end <= self.tokens.len()).then_some(CandidateTokenInterval {
            start: self.cursor,
            end,
        })
    }

    /// Begins one candidate attempt without cloning or reparsing source.
    pub(super) fn checkpoint_candidate(
        &self,
        interval: CandidateTokenInterval,
    ) -> ParserCheckpoint {
        assert_eq!(
            self.cursor, interval.start,
            "candidate starts at its exact shared token boundary"
        );
        ParserCheckpoint {
            interval,
            event_position: self.events.len(),
            depths: self.budget.parser_depths(),
        }
    }

    /// Removes the candidate's events and restores its token cursor.
    ///
    /// Grammar-budget work remains charged. This is intentional: discarded
    /// postfix candidates still consume the global document work limits, while
    /// their diagnostics and token owners remain unpublished.
    pub(super) fn stage_candidate(
        &mut self,
        checkpoint: ParserCheckpoint,
    ) -> Result<StagedParserEvents, SyntaxLimit> {
        if let Some(limit) = self.budget.failure() {
            self.events.truncate(checkpoint.event_position);
            self.cursor = checkpoint.interval.start;
            return Err(limit);
        }
        assert_eq!(
            self.budget.parser_depths(),
            checkpoint.depths,
            "candidate parser must return to its exact enclosing owner"
        );
        assert_eq!(
            self.cursor, checkpoint.interval.end,
            "candidate parser must consume its exact shared token interval"
        );
        assert!(
            checkpoint.event_position <= self.events.len(),
            "candidate event checkpoint remains live"
        );
        let events = self.events.split_off(checkpoint.event_position);
        self.validate_candidate_events(checkpoint.interval, &events);
        self.cursor = checkpoint.interval.start;
        Ok(StagedParserEvents {
            interval: checkpoint.interval,
            source: SourceRange::new(
                self.offset_at_token_boundary(checkpoint.interval.start)
                    .expect("candidate interval starts at a lexer boundary"),
                self.offset_at_token_boundary(checkpoint.interval.end)
                    .expect("candidate interval ends at a lexer boundary"),
            ),
            events,
        })
    }

    /// Publishes one already charged candidate stream without visiting its
    /// tokens or charging its grammar work a second time.
    pub(super) fn commit_selected(&mut self, staged: StagedParserEvents) {
        assert_eq!(
            self.cursor, staged.interval.start,
            "selected candidate starts at its shared token boundary"
        );
        self.events.extend(staged.events);
        self.cursor = staged.interval.end;
    }

    /// Emits the shared payload once when neither candidate event tree is the
    /// public CST owner (ambiguous or invalid classification).
    pub(super) fn emit_raw_interval(&mut self, interval: CandidateTokenInterval) {
        assert_eq!(
            self.cursor, interval.start,
            "raw candidate payload starts at its shared token boundary"
        );
        while self.cursor < interval.end {
            let _ = self
                .bump()
                .expect("validated candidate interval remains inside the token list");
        }
    }

    pub(super) fn started_kind_since(&self, position: usize, kind: SyntaxKind) -> bool {
        self.events[position..].iter().any(
            |event| matches!(event, SyntaxEvent::StartNode { kind: actual, .. } if *actual == kind),
        )
    }

    pub(super) fn insert_start(&mut self, position: usize, kind: SyntaxKind, role: SyntaxRole) {
        let _ = self.insert_projected_start(position, kind, role);
    }

    pub(super) fn insert_projected_start(
        &mut self,
        position: usize,
        kind: SyntaxKind,
        role: SyntaxRole,
    ) -> Option<usize> {
        if self.budget.start(kind, role) {
            self.events.insert(position, SyntaxEvent::start(kind, role));
            Some(position)
        } else {
            None
        }
    }

    pub(super) fn completed_kind(&self, position: usize) -> Option<SyntaxKind> {
        match self.events.get(position)? {
            SyntaxEvent::StartNode { kind, .. } => Some(*kind),
            _ => None,
        }
    }

    /// Visits direct child projections of a started owner. The owner can still
    /// be open, e.g. while checking an attribute with completed arguments.
    pub(super) fn child_projections(
        &self,
        owner: usize,
    ) -> impl Iterator<Item = (usize, SyntaxRole, &PendingStartProjection)> {
        let mut events = self.events.iter().enumerate().skip(owner + 1);
        let mut depth = 0_usize;
        std::iter::from_fn(move || {
            for (position, event) in events.by_ref() {
                match event {
                    SyntaxEvent::StartNode {
                        role, projection, ..
                    } => {
                        depth += 1;
                        if depth == 1 {
                            return Some((position, *role, projection));
                        }
                    }
                    SyntaxEvent::FinishNode => depth = depth.checked_sub(1)?,
                    _ => {}
                }
            }
            None
        })
        .fuse()
    }

    /// Returns the exact token/insertion range of one balanced completed node.
    pub(super) fn completed_range(&self, position: usize) -> Option<SourceRange> {
        if !matches!(
            self.events.get(position),
            Some(SyntaxEvent::StartNode { .. })
        ) {
            return None;
        }
        let mut depth = 0_usize;
        let mut start = None;
        let mut end = None;
        for event in &self.events[position..] {
            match event {
                SyntaxEvent::StartNode { .. } => depth = depth.checked_add(1)?,
                SyntaxEvent::Token { range, .. } if depth > 0 => {
                    start.get_or_insert(range.start());
                    end = Some(range.end());
                }
                SyntaxEvent::MissingToken { at, .. } if depth > 0 => {
                    start.get_or_insert(*at);
                    end = Some(*at);
                }
                SyntaxEvent::FinishNode => {
                    depth = depth.checked_sub(1)?;
                    if depth == 0 {
                        let start = start.unwrap_or_else(|| self.current_offset());
                        return Some(SourceRange::new(start, end.unwrap_or(start)));
                    }
                }
                SyntaxEvent::Diagnostic(_)
                | SyntaxEvent::Token { .. }
                | SyntaxEvent::MissingToken { .. } => {}
            }
        }
        None
    }

    pub(super) fn set_start_role(&mut self, position: usize, role: SyntaxRole) {
        if self.budget.failure().is_some() {
            return;
        }
        let Some(SyntaxEvent::StartNode {
            role: current_role, ..
        }) = self.events.get_mut(position)
        else {
            panic!("completed grammar marker must point to a node start event");
        };
        *current_role = role;
    }

    pub(super) fn set_start_kind(&mut self, position: usize, kind: SyntaxKind) {
        if self.budget.failure().is_some() {
            return;
        }
        let Some(SyntaxEvent::StartNode {
            kind: current_kind, ..
        }) = self.events.get_mut(position)
        else {
            panic!("completed grammar marker must point to a node start event");
        };
        *current_kind = kind;
    }

    pub(super) fn finish(&mut self) {
        if self.budget.finish() {
            self.events.push(SyntaxEvent::FinishNode);
        }
    }

    pub(super) fn push(&mut self, event: SyntaxEvent) {
        if self.budget.event(&event) {
            self.events.push(event);
        }
    }

    pub(super) fn charge_assertion_condition(&mut self) {
        self.budget.assertion_condition();
    }

    pub(super) fn charge_grouped_use_member(&mut self) -> bool {
        self.budget.grouped_use_member()
    }

    pub(super) fn enter_prefix_expression(&mut self) -> bool {
        self.budget.enter_prefix_expression()
    }

    pub(super) fn leave_prefix_expression(&mut self) {
        self.budget.leave_prefix_expression();
    }

    pub(super) const fn budget_failed(&self) -> bool {
        self.budget.failure().is_some()
    }

    pub(super) fn bump_trivia(&mut self) {
        while self.current_kind().is_some_and(is_trivia_kind) {
            self.bump();
        }
    }

    /// Consumes trivia owned by one bounded grammar transaction without
    /// crossing the transaction's exclusive token boundary.
    pub(super) fn bump_trivia_before(&mut self, end: usize) {
        while self.cursor < end && self.current_kind().is_some_and(is_trivia_kind) {
            self.bump();
        }
    }

    pub(super) fn next_significant(&self) -> Option<(usize, LexToken, &'source str)> {
        self.tokens[self.cursor..]
            .iter()
            .copied()
            .enumerate()
            .find(|(_, token)| !is_trivia_kind(token.kind()))
            .map(|(relative, token)| {
                (
                    self.cursor + relative,
                    token,
                    &self.source[token.range().as_range()],
                )
            })
    }

    pub(super) fn bump_through(&mut self, inclusive_index: usize) {
        while self.cursor <= inclusive_index && !self.is_at_end() {
            self.bump();
        }
    }

    pub(super) const fn cursor(&self) -> usize {
        self.cursor
    }

    pub(super) fn token_at(&self, index: usize) -> Option<LexToken> {
        self.tokens.get(index).copied()
    }

    pub(super) fn offset_at_token_boundary(&self, index: usize) -> Option<usize> {
        if let Some(token) = self.tokens.get(index) {
            return Some(token.range().start());
        }
        (index == self.tokens.len()).then(|| {
            self.tokens
                .last()
                .map_or(self.empty_offset, |token| token.range().end())
        })
    }

    pub(super) fn token_boundary_index(&self, offset: usize) -> Option<usize> {
        if offset
            == self
                .tokens
                .last()
                .map_or(self.empty_offset, |token| token.range().end())
        {
            return Some(self.tokens.len());
        }
        self.tokens[self.cursor..]
            .iter()
            .position(|token| token.range().start() == offset)
            .map(|relative| self.cursor + relative)
    }

    pub(super) fn text_of(&self, token: LexToken) -> &'source str {
        &self.source[token.range().as_range()]
    }

    fn validate_candidate_events(&self, interval: CandidateTokenInterval, events: &[SyntaxEvent]) {
        let expected_start = self
            .offset_at_token_boundary(interval.start)
            .expect("candidate interval starts at a lexer boundary");
        let expected_end = self
            .offset_at_token_boundary(interval.end)
            .expect("candidate interval ends at a lexer boundary");
        let mut depth = 0_usize;
        let mut covered = expected_start;
        for event in events {
            match event {
                SyntaxEvent::StartNode { kind, .. } => {
                    assert_ne!(
                        *kind,
                        SyntaxKind::SourceFile,
                        "candidate event stream cannot own a document root"
                    );
                    depth = depth
                        .checked_add(1)
                        .expect("candidate event nesting remains bounded");
                }
                SyntaxEvent::FinishNode => {
                    depth = depth
                        .checked_sub(1)
                        .expect("candidate event stream cannot close its envelope owner");
                }
                SyntaxEvent::Token { kind, range } => {
                    assert_ne!(
                        *kind,
                        SyntaxKind::EofToken,
                        "candidate event stream cannot own EOF"
                    );
                    assert_eq!(
                        range.start(),
                        covered,
                        "candidate tokens cover the shared interval exactly once"
                    );
                    assert!(
                        range.end() <= expected_end && self.source.is_char_boundary(range.end()),
                        "candidate token range remains inside its UTF-8 interval"
                    );
                    covered = range.end();
                }
                SyntaxEvent::MissingToken { at, .. } => assert!(
                    expected_start <= *at && *at <= expected_end,
                    "candidate recovery insertion remains inside its interval"
                ),
                SyntaxEvent::Diagnostic(diagnostic) => {
                    let range = diagnostic.range();
                    assert!(
                        expected_start <= range.start()
                            && range.end() <= expected_end
                            && self.source.is_char_boundary(range.start())
                            && self.source.is_char_boundary(range.end()),
                        "candidate diagnostic remains inside its UTF-8 interval"
                    );
                }
            }
        }
        assert_eq!(depth, 0, "candidate event stream is structurally balanced");
        assert_eq!(
            covered, expected_end,
            "candidate tokens consume the complete shared interval"
        );
    }
}

pub(super) const fn is_trivia_kind(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::WhitespaceToken
            | SyntaxKind::NewlineToken
            | SyntaxKind::CommentToken
            | SyntaxKind::DocCommentToken
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::expressions::ExpressionProjection;
    use crate::parser::lexer::DocumentLexer;

    #[test]
    fn selected_candidate_commits_precharged_events_once() {
        let source = "index";
        let tokens = DocumentLexer::new(source).lex();
        let mut events = Vec::new();
        let mut budget = GrammarBudget::default();
        let mut parser = DocumentParser::new(source, &tokens, &mut events, &mut budget);
        let interval = parser
            .candidate_interval(tokens.len())
            .expect("whole token interval");
        let checkpoint = parser.checkpoint_candidate(interval);

        parser.start(SyntaxKind::PathExpression, SyntaxRole::Argument(0));
        let _ = parser.bump();
        parser.finish();
        let staged = parser
            .stage_candidate(checkpoint)
            .expect("balanced candidate");

        assert_eq!(parser.cursor(), interval.start());
        assert!(parser.events.is_empty());
        assert_eq!(staged.events().len(), 3);
        assert!(!staged.has_recovery());

        parser.commit_selected(staged);
        assert_eq!(parser.cursor(), interval.end());
        assert_eq!(parser.events.len(), 3);
    }

    #[test]
    fn retained_candidate_normalizes_to_one_tokenless_semantic_graph() {
        let source = "index";
        let tokens = DocumentLexer::new(source).lex();
        let mut events = Vec::new();
        let mut budget = GrammarBudget::default();
        let mut parser = DocumentParser::new(source, &tokens, &mut events, &mut budget);
        let interval = parser
            .candidate_interval(tokens.len())
            .expect("whole token interval");
        let checkpoint = parser.checkpoint_candidate(interval);

        let owner =
            parser.start_projected_owner(SyntaxKind::PathExpression, SyntaxRole::Argument(0));
        let _ = parser.bump();
        parser.set_expression_projection(
            owner,
            PendingExpressionProjection::new(ExpressionProjection::Path, Vec::new()),
        );
        parser.finish();
        let graph = parser
            .stage_candidate(checkpoint)
            .expect("balanced candidate")
            .into_candidate_graph();

        assert_eq!(graph.roots().len(), 1);
        assert_eq!(graph.nodes().len(), 1);
        let root = graph.roots()[0];
        let node = graph.node(root).expect("candidate root");
        assert_eq!(node.kind(), SyntaxKind::PathExpression);
        assert_eq!(node.role(), SyntaxRole::Argument(0));
        assert_eq!(node.parent(), None);
        assert_eq!(node.source(), SourceRange::new(0, source.len()));
        assert!(matches!(
            node.semantic(),
            PendingCandidateSemantic::Expression(projection)
                if matches!(projection.projection(), ExpressionProjection::Path)
        ));
        assert!(graph.children(root).expect("root children").is_empty());
        assert!(parser.events.is_empty());
        assert_eq!(parser.cursor(), interval.start());
    }

    #[test]
    fn discarded_candidate_events_and_diagnostics_stay_unpublished() {
        let source = "value";
        let tokens = DocumentLexer::new(source).lex();
        let mut events = Vec::new();
        let mut budget = GrammarBudget::default();
        let mut parser = DocumentParser::new(source, &tokens, &mut events, &mut budget);
        let interval = parser
            .candidate_interval(tokens.len())
            .expect("whole token interval");

        let rejected = parser.checkpoint_candidate(interval);
        parser.start(SyntaxKind::ErrorExpression, SyntaxRole::Argument(0));
        let _ = parser.bump();
        parser.push(SyntaxEvent::Diagnostic(PendingSyntaxDiagnostic::new(
            "syntax.expression.candidate_rejected",
            SourceRange::new(0, source.len()),
            "discarded candidate",
        )));
        parser.finish();
        let rejected = parser
            .stage_candidate(rejected)
            .expect("balanced candidate");
        assert!(rejected.has_recovery());
        assert_eq!(rejected.diagnostics().count(), 1);
        assert!(parser.events.is_empty());

        let selected = parser.checkpoint_candidate(interval);
        parser.start(SyntaxKind::PathExpression, SyntaxRole::Argument(0));
        let _ = parser.bump();
        parser.finish();
        let selected = parser
            .stage_candidate(selected)
            .expect("balanced candidate");
        parser.commit_selected(selected);

        assert!(
            !parser
                .events
                .iter()
                .any(|event| matches!(event, SyntaxEvent::Diagnostic(_)))
        );
    }

    #[test]
    fn discarded_candidate_work_still_reaches_the_global_expression_limit() {
        let source = "";
        let tokens = DocumentLexer::new(source).lex();
        let mut events = Vec::new();
        let mut budget = GrammarBudget::default();
        let mut parser = DocumentParser::new(source, &tokens, &mut events, &mut budget);
        let interval = parser
            .candidate_interval(tokens.len())
            .expect("empty token interval");

        let first = parser.checkpoint_candidate(interval);
        for _ in 0..SyntaxLimit::Expressions.maximum() {
            parser.start(SyntaxKind::MissingExpression, SyntaxRole::Argument(0));
            parser.finish();
        }
        let _discarded = parser
            .stage_candidate(first)
            .expect("exact limit is inclusive");
        assert!(parser.events.is_empty());

        let one_over = parser.checkpoint_candidate(interval);
        parser.start(SyntaxKind::MissingExpression, SyntaxRole::Argument(0));
        assert_eq!(
            parser.stage_candidate(one_over),
            Err(SyntaxLimit::Expressions)
        );
        assert_eq!(parser.cursor(), interval.start());
        assert!(parser.events.is_empty());
    }
}
