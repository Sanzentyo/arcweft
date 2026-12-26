//! Source-free fragment parsing and explicit source attachment products.

use std::sync::Arc;

use crate::incremental::{ParseFailure, SyntaxDiagnostic, SyntaxInvariantFailure};
use arcweft_source::{SourceDocument, SourceSpan};

use super::FragmentDiagnostic;
use crate::attachment::{
    AstKind, AstNode, ExpressionFragmentRootKind, PatternFragmentRootKind,
    StatementFragmentRootKind, SyntaxSnapshotData, SyntaxSnapshotId, TypeFragmentRootKind,
};
use crate::grammar::build::{GrammarBuild, GrammarBuildError};
use crate::grammar::event::SyntaxEvent;
use crate::grammar::kinds::SyntaxKind;

use super::document::{FragmentGrammar, parse_unbound_fragment};
use super::fragment::{ExpectedToken, ParseCompletion, ParseOptions};

/// Validated source-free event tree retained for later attachment.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct FragmentTree {
    events: Arc<[SyntaxEvent]>,
}

impl FragmentTree {
    pub(crate) fn events(&self) -> &[SyntaxEvent] {
        &self.events
    }

    fn primary_kind(&self) -> Option<SyntaxKind> {
        let mut depth = 0_usize;
        for event in self.events.iter() {
            match event {
                SyntaxEvent::StartNode { kind, .. } => {
                    if depth == 1 {
                        return Some(*kind);
                    }
                    depth += 1;
                }
                SyntaxEvent::FinishNode => depth = depth.saturating_sub(1),
                SyntaxEvent::Token { .. }
                | SyntaxEvent::MissingToken { .. }
                | SyntaxEvent::Diagnostic(_) => {}
            }
        }
        None
    }
}

mod sealed {
    pub trait Sealed {}
}

/// Sealed standalone-fragment family.
pub trait FragmentKind: sealed::Sealed + Copy + 'static {
    type AstKind: AstKind;
}

trait FragmentSpec: FragmentKind + Default {
    const GRAMMAR: FragmentGrammar;
    const EXPECTED: &'static str;

    fn project(_build: &GrammarBuild) -> Self {
        Self::default()
    }
}

macro_rules! define_fragment_kinds {
    ($($marker:ident => ($grammar:ident, $root:ident, $expected:literal)),+ $(,)?) => {
        $(
            #[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
            pub struct $marker;

            impl sealed::Sealed for $marker {}

            impl FragmentSpec for $marker {
                const GRAMMAR: FragmentGrammar = FragmentGrammar::$grammar;
                const EXPECTED: &'static str = $expected;
            }

            impl FragmentKind for $marker {
                type AstKind = $root;
            }
        )+
    };
}

define_fragment_kinds! {
    ExpressionFragment => (Expression, ExpressionFragmentRootKind, "expression"),
    TypeFragment => (Type, TypeFragmentRootKind, "type"),
    PatternFragment => (Pattern, PatternFragmentRootKind, "pattern"),
    StatementFragment => (Statement, StatementFragmentRootKind, "statement"),
}

/// Source-free fragment parse product with no syntax identity.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UnboundFragment<K: FragmentKind> {
    text: Arc<str>,
    tree: FragmentTree,
    diagnostics: Arc<[FragmentDiagnostic]>,
    completion: ParseCompletion,
    projection: K,
}

impl<K: FragmentKind> UnboundFragment<K> {
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn diagnostics(&self) -> &[FragmentDiagnostic] {
        &self.diagnostics
    }

    /// Binds fragment recovery facts only when the document contains exactly
    /// the parsed bytes. Invalid fragments do not acquire a syntax node.
    pub fn diagnostics_for(
        &self,
        document: &SourceDocument,
    ) -> Result<Vec<SyntaxDiagnostic>, ParseFailure> {
        if document.text() != self.text() {
            return Err(ParseFailure::SourceMismatch);
        }
        self.diagnostics()
            .iter()
            .map(|issue| {
                SyntaxDiagnostic::bind(document, issue)
                    .map_err(|_| SyntaxInvariantFailure::SnapshotOwnershipMismatch.into())
            })
            .collect()
    }

    pub const fn completion(&self) -> &ParseCompletion {
        &self.completion
    }

    pub(crate) fn into_parts(self) -> (Arc<str>, FragmentTree, ParseCompletion) {
        (self.text, self.tree, self.completion)
    }
}

impl UnboundFragment<StatementFragment> {
    pub fn root_kind(&self) -> Option<SyntaxKind> {
        self.tree.primary_kind()
    }
}

/// Fragment attached to one fresh database-owned syntax lineage.
#[derive(Clone)]
pub struct AttachedFragment<K: FragmentKind> {
    snapshot: Arc<SyntaxSnapshotData>,
    root: AstNode<K::AstKind>,
    whole: SourceSpan,
}

impl<K: FragmentKind> AttachedFragment<K> {
    pub(crate) fn new(
        snapshot: Arc<SyntaxSnapshotData>,
        root: AstNode<K::AstKind>,
        whole: SourceSpan,
    ) -> Self {
        Self {
            snapshot,
            root,
            whole,
        }
    }

    pub fn snapshot_id(&self) -> &SyntaxSnapshotId {
        self.snapshot.snapshot_id()
    }

    pub fn root(&self) -> AstNode<K::AstKind> {
        self.root.clone()
    }

    /// Exact target span occupied by the complete standalone fragment.
    ///
    /// For a parenthesized expression this includes the ID-less grouping while
    /// `root()` returns the inner identity-bearing semantic expression.
    pub const fn whole_source_span(&self) -> &SourceSpan {
        &self.whole
    }
}

pub fn parse_expression_fragment(
    text: &str,
    options: ParseOptions,
) -> UnboundFragment<ExpressionFragment> {
    parse_fragment_family(text, options)
}

pub fn parse_type_fragment(text: &str, options: ParseOptions) -> UnboundFragment<TypeFragment> {
    parse_fragment_family(text, options)
}

pub fn parse_pattern_fragment(
    text: &str,
    options: ParseOptions,
) -> UnboundFragment<PatternFragment> {
    parse_fragment_family(text, options)
}

/// Outermost syntax of a nonempty function body without its enclosing braces.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FunctionBodyShape {
    /// A single value tail with no preceding statements.
    Expression,
    /// One or more statements, optionally followed by a value tail.
    Statements,
    /// The last direct statement is a return and there is no value tail.
    EndsInReturn,
}

/// The contents of one function body without the surrounding braces.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct FunctionBodyFragment {
    shape: Option<FunctionBodyShape>,
}

impl sealed::Sealed for FunctionBodyFragment {}

impl FragmentKind for FunctionBodyFragment {
    type AstKind = crate::attachment::node::BlockKind;
}

impl FragmentSpec for FunctionBodyFragment {
    const GRAMMAR: FragmentGrammar = FragmentGrammar::FunctionBody;
    const EXPECTED: &'static str = "expression";

    fn project(build: &GrammarBuild) -> Self {
        let root = crate::attachment::SyntaxNode::new_root(build.green().clone());
        let shape = root.first_child().and_then(|body| {
            let statements = body.first_child()?;
            let tail = statements.next_sibling()?;
            let has_tail = tail.kind() != rowan::SyntaxKind(SyntaxKind::OmittedBlockTail as u16);
            match statements.last_child() {
                None => has_tail.then_some(FunctionBodyShape::Expression),
                Some(last)
                    if !has_tail
                        && last.kind() == rowan::SyntaxKind(SyntaxKind::ReturnStatement as u16) =>
                {
                    Some(FunctionBodyShape::EndsInReturn)
                }
                Some(_) => Some(FunctionBodyShape::Statements),
            }
        });
        Self { shape }
    }
}

impl UnboundFragment<FunctionBodyFragment> {
    /// The outer form, including the intended family during completion. Only a
    /// complete fragment is eligible for execution or attachment.
    #[must_use]
    pub fn shape(&self) -> Option<FunctionBodyShape> {
        match self.completion() {
            ParseCompletion::Invalid => None,
            _ => self.projection.shape,
        }
    }
}

/// Parse the entire statement sequence and optional value tail before any
/// surrounding code is generated. A body with no input is not a cell.
#[must_use]
pub fn parse_function_body_fragment(
    text: &str,
    options: ParseOptions,
) -> UnboundFragment<FunctionBodyFragment> {
    let mut body = parse_fragment_family::<FunctionBodyFragment>(text, options);
    if body.projection.shape.is_none() && body.completion == ParseCompletion::Complete {
        body.completion = ParseCompletion::Invalid;
    }
    body
}

pub fn parse_statement_fragment(
    text: &str,
    options: ParseOptions,
) -> UnboundFragment<StatementFragment> {
    parse_fragment_family(text, options)
}

fn parse_fragment_family<K: FragmentSpec>(text: &str, options: ParseOptions) -> UnboundFragment<K> {
    let ParseOptions {} = options;
    let (build, lexical) = match parse_unbound_fragment(text, K::GRAMMAR) {
        Ok(fragment) => fragment,
        Err(GrammarBuildError::LimitExceeded(_)) => {
            return UnboundFragment {
                text: Arc::from(text),
                tree: FragmentTree {
                    events: Arc::from([]),
                },
                diagnostics: Arc::from([]),
                completion: ParseCompletion::Invalid,
                projection: K::default(),
            };
        }
        Err(error) => panic!("fragment grammar violated losslessness: {error}"),
    };
    let completion = completion::<K>(text, &build, lexical);
    let projection = K::project(&build);
    let (events, diagnostics) = build.into_fragment_parts();
    UnboundFragment {
        text: Arc::from(text),
        tree: FragmentTree { events },
        diagnostics: diagnostics.into(),
        completion,
        projection,
    }
}

fn completion<K: FragmentSpec>(
    text: &str,
    build: &GrammarBuild,
    lexical: ParseCompletion,
) -> ParseCompletion {
    // Every missing construct must be at the same logical input boundary.
    // A later omission must not hide a syntax error before a separator.
    let events = build.events();
    let (tail, boundary) = events
        .iter()
        .enumerate()
        .rev()
        .find_map(|(index, event)| match event {
            SyntaxEvent::Token { kind, range } if !is_boundary_trivia(*kind) => {
                Some((index + 1, range.end()))
            }
            _ => None,
        })
        .unwrap_or((0, text.len()));
    let earlier_missing = events[..tail].iter().any(
        |event| matches!(event, SyntaxEvent::StartNode { kind, .. } if kind.is_missing_node()),
    );
    let has_error = events
        .iter()
        .any(|event| matches!(event, SyntaxEvent::StartNode { kind, .. } if kind.is_error_node()));
    let missing_family = events[tail..].iter().find_map(|event| match event {
        SyntaxEvent::StartNode {
            kind: SyntaxKind::MissingExpression,
            ..
        } => Some("expression"),
        SyntaxEvent::StartNode {
            kind: SyntaxKind::MissingType,
            ..
        } => Some("type"),
        SyntaxEvent::StartNode {
            kind: SyntaxKind::MissingPattern,
            ..
        } => Some("pattern"),
        SyntaxEvent::StartNode {
            kind: SyntaxKind::MissingName,
            ..
        } if matches!(
            K::GRAMMAR,
            FragmentGrammar::Expression | FragmentGrammar::FunctionBody
        ) =>
        {
            Some("expression")
        }
        _ => None,
    });
    let at_end = build
        .missing_tokens()
        .iter()
        .all(|missing| missing.at() >= boundary)
        && build
            .diagnostics()
            .iter()
            .all(|issue| issue.range().start() >= boundary);

    if earlier_missing || has_error || !at_end {
        return ParseCompletion::Invalid;
    }
    if lexical != ParseCompletion::Complete {
        return lexical;
    }
    if missing_family.is_some() || !build.missing_tokens().is_empty() {
        let expected = missing_family
            .or_else(|| {
                build.missing_tokens().iter().find_map(|missing| {
                    missing
                        .expected()
                        .spelling()
                        .or_else(|| missing.expected().kind().token_display_name())
                })
            })
            .unwrap_or(K::EXPECTED)
            .to_owned();
        ParseCompletion::Incomplete {
            expected: vec![ExpectedToken::new(expected)],
        }
    } else if build.recovery_status() == crate::incremental::ParseStatus::Recovered {
        ParseCompletion::Invalid
    } else {
        ParseCompletion::Complete
    }
}

fn is_boundary_trivia(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::WhitespaceToken
            | SyntaxKind::NewlineToken
            | SyntaxKind::CommentToken
            | SyntaxKind::DocCommentToken
            | SyntaxKind::EofToken
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expression_retains_exact_text_and_shared_grammar_completion() {
        let complete = parse_expression_fragment("call(value)", ParseOptions::default());
        assert_eq!(complete.text(), "call(value)");
        assert_eq!(complete.completion(), &ParseCompletion::Complete);

        let incomplete = parse_expression_fragment("call(value", ParseOptions::default());
        let ParseCompletion::Incomplete { expected } = incomplete.completion() else {
            panic!("expected incomplete expression fragment");
        };
        assert_eq!(
            expected.iter().map(ExpectedToken::text).collect::<Vec<_>>(),
            [")"]
        );
    }

    #[test]
    fn invalid_fragment_retains_recovery_only_for_its_exact_bytes() {
        use arcweft_source::{SourceDocumentId, SourceName};
        let source = "/* 前 */ 10%3";
        let parsed = parse_expression_fragment(source, ParseOptions::default());
        let document = |text: &str| {
            SourceDocument::try_new(
                SourceDocumentId::try_new("arcweft-test://fragment").unwrap(),
                SourceName::Generated,
                text,
            )
            .unwrap()
        };
        let current = document(source);
        assert_eq!(parsed.completion(), &ParseCompletion::Invalid);
        let unbound = parsed
            .diagnostics()
            .iter()
            .find(|issue| issue.code() == "syntax.expression.percent_suffix")
            .unwrap();
        let bound = parsed.diagnostics_for(&current).unwrap();
        let issue = bound
            .iter()
            .find(|item| item.code() == unbound.code())
            .unwrap();
        let edit = &issue.suggestions()[0].edits()[0];
        assert_eq!(
            edit.span().range(),
            unbound.suggestions()[0].edits()[0].range()
        );
        assert_eq!(edit.span(), issue.primary());
        assert_eq!(edit.apply(&current).unwrap(), "/* 前 */ 10 % 3");
        assert_eq!(
            parsed.diagnostics_for(&document("/* 前 */ 10+3")),
            Err(ParseFailure::SourceMismatch)
        );
    }

    #[test]
    fn every_family_uses_one_exact_entrypoint() {
        assert_eq!(
            parse_type_fragment("Result<Value>", ParseOptions::default()).completion(),
            &ParseCompletion::Complete
        );
        assert_eq!(
            parse_pattern_fragment("Some(value)", ParseOptions::default()).completion(),
            &ParseCompletion::Complete
        );
        assert_eq!(
            parse_statement_fragment("let value = source;", ParseOptions::default()).completion(),
            &ParseCompletion::Complete
        );
        assert_eq!(
            parse_expression_fragment(")", ParseOptions::default()).completion(),
            &ParseCompletion::Invalid
        );
        assert_eq!(
            parse_expression_fragment("call(, value)", ParseOptions::default()).completion(),
            &ParseCompletion::Invalid
        );
    }

    #[test]
    fn statement_completion_comes_from_typed_grammar_recovery() {
        let source = "let value =";
        let parsed = parse_statement_fragment(source, ParseOptions::default());
        let ParseCompletion::Incomplete { expected } = parsed.completion() else {
            panic!(
                "expected incomplete statement fragment for {source:?}, got {:?}",
                parsed.completion()
            );
        };
        assert_eq!(
            expected.iter().map(ExpectedToken::text).collect::<Vec<_>>(),
            ["expression"]
        );
    }

    #[test]
    fn function_body_shape_observes_only_direct_statements_and_the_value_tail() {
        use FunctionBodyShape::{EndsInReturn, Expression, Statements};
        for (source, expected) in [
            ("/* 前 */ return Ok(()) // trailing", Some(EndsInReturn)),
            ("let x = 1;\r\n    return x;", Some(EndsInReturn)),
            ("let x = 1; x", Some(Statements)),
            ("assert.check(false)", Some(Statements)),
            ("assert.check(false);", Some(Statements)),
            ("if flag { return 1 } else { 2 }", Some(Expression)),
            (r#""return Ok(())""#, Some(Expression)),
            ("observe(@flow.opening)", Some(Expression)),
            ("signal(@signal.ready)", Some(Expression)),
            ("signal /* call */ (@signal.ready)", Some(Expression)),
            ("signal::read(@signal.ready)", Some(Expression)),
            ("signal[@signal.ready]", Some(Expression)),
            ("signal.current", Some(Expression)),
            ("wait(1)", Some(Expression)),
            ("signal(@signal.ready);", Some(Statements)),
            ("signal ready <- true", Some(Statements)),
            ("signal ready => false", None),
            ("// comment", None),
            ("let x =", Some(Statements)),
        ] {
            assert_eq!(
                parse_function_body_fragment(source, ParseOptions::default()).shape(),
                expected,
                "{source:?}"
            );
        }
    }

    #[test]
    fn function_body_completion_uses_the_last_significant_boundary() {
        let options = ParseOptions::default();
        for source in [
            "let value =",
            "let previous = 1; let value =",
            "let previous = 1; previous +",
            "let value = // trailing comment",
            "/* 前 */ let value =   \r\n",
            "if true { 1 } else",
            "return",
        ] {
            let body = parse_function_body_fragment(source, options);
            let ParseCompletion::Incomplete { expected } = body.completion() else {
                panic!(
                    "expected a continuation for {source:?}: {:?}",
                    body.completion()
                );
            };
            assert_eq!(expected, &[ExpectedToken::new("expression")], "{source:?}");
        }
        for source in [
            "let = 1",
            "let = ; let next =",
            "bad(,1)",
            "// only a comment",
        ] {
            let body = parse_function_body_fragment(source, options);
            assert_eq!(body.completion(), &ParseCompletion::Invalid, "{source:?}");
            assert_eq!(body.shape(), None);
        }
    }

    #[test]
    fn completion_identifies_the_innermost_unfinished_construct() {
        for (source, next, rest) in [
            ("while true {", "}", ""),
            ("while true { let x = 1; ", "}", ""),
            ("while true { while true { let x = 1;", "}", " }"),
            ("if true { let x = 1", "}", ""),
            ("while true { f(", ")", " }"),
            ("f({", "}", ")"),
            ("let a = [1", "]", ""),
            ("let a = /* open", "*/", " 1"),
            ("let a = (/* across\r\nlines", "*/", " 1)"),
            ("let a = 1 /* across\r\nlines", "*/", ""),
            ("let a = 1 /** 文書", "*/", ""),
            ("let s = \"unfinished", "\"", ""),
            ("let s = r##\"raw\ntext", "\"##", ""),
        ] {
            let fragment = parse_function_body_fragment(source, ParseOptions::default());
            assert_eq!(
                fragment.completion(),
                &ParseCompletion::Incomplete {
                    expected: vec![ExpectedToken::new(next)]
                },
                "{source:?}"
            );
            let completed = format!("{source}{next}{rest}");
            assert_eq!(
                parse_function_body_fragment(&completed, ParseOptions::default()).completion(),
                &ParseCompletion::Complete,
                "{completed:?}"
            );
        }
    }

    #[test]
    fn statement_and_body_fragments_assign_semicolons_to_the_same_block() {
        let options = ParseOptions::default();
        for (source, expected) in [
            ("let x = 1;", ParseCompletion::Complete),
            ("while true { let x = 1; };", ParseCompletion::Complete),
            (
                "while true { let x = 1;",
                ParseCompletion::Incomplete {
                    expected: vec![ExpectedToken::new("}")],
                },
            ),
            ("let x = ;", ParseCompletion::Invalid),
        ] {
            let statement = parse_statement_fragment(source, options);
            let body = parse_function_body_fragment(source, options);
            assert_eq!(statement.completion(), &expected, "{source:?}");
            assert_eq!(body.completion(), &expected, "{source:?}");
        }
    }

    #[test]
    fn block_comments_preserve_statement_newlines_outside_grouping() {
        let options = ParseOptions::default();
        for newline in ["\n", "\r", "\r\n"] {
            let bare = format!("let a = /* across{newline}lines */ 1");
            let grouped = format!("let a = (/* across{newline}lines */ 1)");
            assert_eq!(
                parse_function_body_fragment(&bare, options).completion(),
                &ParseCompletion::Invalid
            );
            assert_eq!(
                parse_function_body_fragment(&grouped, options).completion(),
                &ParseCompletion::Complete
            );
        }
    }

    #[test]
    fn a_trailing_lexical_gap_cannot_hide_an_earlier_error() {
        for source in [
            "let = ; note(\"open",
            "let = ; let a = r#\"open",
            "let = ; /* open",
            "note(\"broken\nnext",
            "let a = [\"broken]next",
        ] {
            let fragment = parse_function_body_fragment(source, ParseOptions::default());
            assert_eq!(
                fragment.completion(),
                &ParseCompletion::Invalid,
                "{source:?}"
            );
        }
    }

    #[test]
    fn statement_exposes_its_primary_typed_kind_without_source_identity() {
        for (source, expected_kind) in [
            ("return", SyntaxKind::ReturnStatement),
            ("wait(", SyntaxKind::ExpressionStatement),
            ("if ready() { return value } else", SyntaxKind::IfStatement),
            ("try", SyntaxKind::ExpressionStatement),
        ] {
            let fragment = parse_statement_fragment(source, ParseOptions::default());
            assert_eq!(fragment.root_kind(), Some(expected_kind), "{source:?}");
        }
    }

    #[test]
    fn limit_failure_is_invalid_without_fabricating_an_attachable_tree() {
        let exact = format!("{}true", "!".repeat(64));
        assert_eq!(
            parse_expression_fragment(&exact, ParseOptions::default()).completion(),
            &ParseCompletion::Complete
        );

        let one_over = format!("{}true", "!".repeat(65));
        assert_eq!(
            parse_expression_fragment(&one_over, ParseOptions::default()).completion(),
            &ParseCompletion::Invalid
        );
    }
}
