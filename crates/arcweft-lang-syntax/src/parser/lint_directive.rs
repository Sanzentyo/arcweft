//! Resolve source and item lint controls from the parser's completed children.
//! Only the top-level operand belongs to a directive. A path inside a call
//! or arithmetic expression must never be mistaken for a lint name.

use std::collections::BTreeSet;

use arcweft_source::SourceRange;

use super::cursor::DocumentParser;
use crate::expressions::{ExpressionProjection, SyntaxCallArgumentProjection};
use crate::grammar::attribute_projection::{
    PendingOuterAttributeForm, PendingOuterAttributeProjection,
};
use crate::grammar::event::{PendingStartProjection, PendingSyntaxDiagnostic, SyntaxEvent};
use crate::grammar::kinds::{SyntaxKind, SyntaxRole};
use crate::grammar::source_projection::{
    PendingPathProjection, PendingPathRoot, PendingPathSegmentKind,
};
use crate::lint::{SyntaxLintCode, SyntaxLintDirective};

#[derive(Clone, Copy)]
enum DirectiveIssue {
    ExpectedSelector,
    ExpectedProvenance,
    DuplicateKey,
    UnknownLint,
}

impl DirectiveIssue {
    fn diagnostic(self, range: SourceRange) -> PendingSyntaxDiagnostic {
        let (code, message) = match self {
            Self::ExpectedSelector => (
                "syntax.attribute.lint_argument",
                "Expected a lint name or code",
            ),
            Self::ExpectedProvenance => (
                "syntax.attribute.lint_argument",
                "Expected a generator name or a literal",
            ),
            Self::DuplicateKey => (
                "syntax.attribute.duplicate_key",
                "Duplicate generator metadata key",
            ),
            Self::UnknownLint => ("syntax.attribute.unknown_lint", "Unknown lint name or code"),
        };
        PendingSyntaxDiagnostic::new(code, range, message)
    }
}

enum MetadataOperand<'a> {
    Path(&'a PendingPathProjection),
    Literal,
}

impl DocumentParser<'_, '_> {
    fn attribute_arguments<'a>(
        &'a self,
        owner: usize,
        arguments: &'a [SyntaxCallArgumentProjection],
    ) -> impl Iterator<Item = (usize, &'a SyntaxCallArgumentProjection)> {
        self.child_projections(owner)
            .find(|(position, _, _)| {
                self.completed_kind(*position) == Some(SyntaxKind::ArgumentList)
            })
            .into_iter()
            .flat_map(|(list, _, _)| self.child_projections(list))
            .filter_map(|(position, role, _)| {
                let SyntaxRole::Argument(ordinal) = role else {
                    return None;
                };
                Some((position, arguments.get(usize::from(ordinal))?))
            })
    }

    fn metadata_operand(&self, argument: usize) -> Option<MetadataOperand<'_>> {
        let (operand, expression) =
            self.child_projections(argument)
                .find_map(|(operand, role, value)| match (role, value) {
                    (SyntaxRole::Operand, PendingStartProjection::Expression(value)) => {
                        Some((operand, value.projection()))
                    }
                    _ => None,
                })?;
        match expression {
            ExpressionProjection::Literal(_) if !expression.has_recovery() => {
                Some(MetadataOperand::Literal)
            }
            ExpressionProjection::Path => {
                self.child_projections(operand)
                    .find_map(|(_, role, value)| match (role, value) {
                        (SyntaxRole::Target, PendingStartProjection::Path(path))
                            if matches!(path.root(), PendingPathRoot::ImplicitCrate)
                                && !path.segments().is_empty() =>
                        {
                            Some(MetadataOperand::Path(path))
                        }
                        _ => None,
                    })
            }
            _ => None,
        }
    }
}

impl SyntaxLintCode {
    fn from_selector(source: &str, path: &PendingPathProjection) -> Option<Self> {
        let segments = path
            .segments()
            .iter()
            .map(|part| &source[part.source().as_range()]);
        Self::ALL.into_iter().find(|code| {
            segments.clone().eq(code.domain_name().split("::"))
                || segments.clone().eq([code.stable_code()])
        })
    }
}

impl SyntaxLintDirective {
    pub(super) fn parse(
        parser: &mut DocumentParser<'_, '_>,
        owner: usize,
        path: &PendingPathProjection,
        attribute: &PendingOuterAttributeProjection,
        whole: SourceRange,
    ) -> Option<Self> {
        let [name] = path.segments() else { return None };
        if !matches!(path.root(), PendingPathRoot::ImplicitCrate)
            || name.kind() != PendingPathSegmentKind::Identifier
        {
            return None;
        }
        let arguments = match attribute.form() {
            PendingOuterAttributeForm::Marker => &[][..],
            PendingOuterAttributeForm::Parenthesized { arguments, .. } => arguments.as_ref(),
        };
        let result = match &parser.source()[name.source().as_range()] {
            "allow" => Self::allow(parser, owner, arguments, whole),
            "generated" => Self::generated(parser, owner, arguments, whole),
            _ => return None,
        };
        Some(result.unwrap_or_else(|(issue, range)| {
            parser.push(SyntaxEvent::Diagnostic(issue.diagnostic(range)));
            Self::Invalid
        }))
    }

    fn allow(
        parser: &DocumentParser<'_, '_>,
        owner: usize,
        arguments: &[SyntaxCallArgumentProjection],
        whole: SourceRange,
    ) -> Result<Self, (DirectiveIssue, SourceRange)> {
        if arguments.is_empty() {
            return Err((DirectiveIssue::ExpectedSelector, whole));
        }
        let mut codes = Vec::with_capacity(arguments.len());
        for (position, argument) in parser.attribute_arguments(owner, arguments) {
            let (
                SyntaxCallArgumentProjection::Positional { .. },
                Some(MetadataOperand::Path(path)),
            ) = (argument, parser.metadata_operand(position))
            else {
                return Err((
                    DirectiveIssue::ExpectedSelector,
                    parser.completed_range(position).unwrap_or(whole),
                ));
            };
            let code = SyntaxLintCode::from_selector(parser.source(), path).ok_or_else(|| {
                (
                    DirectiveIssue::UnknownLint,
                    parser.completed_range(position).unwrap_or(whole),
                )
            })?;
            codes.push(code);
        }
        if codes.len() != arguments.len() {
            return Err((DirectiveIssue::ExpectedSelector, whole));
        }
        Ok(Self::Allow(codes.into_boxed_slice()))
    }

    fn generated(
        parser: &DocumentParser<'_, '_>,
        owner: usize,
        arguments: &[SyntaxCallArgumentProjection],
        whole: SourceRange,
    ) -> Result<Self, (DirectiveIssue, SourceRange)> {
        let mut names = BTreeSet::new();
        let mut argument_count = 0;
        for (position, argument) in parser.attribute_arguments(owner, arguments) {
            let range = || parser.completed_range(position).unwrap_or(whole);
            match argument {
                SyntaxCallArgumentProjection::Positional { .. } => {}
                SyntaxCallArgumentProjection::Named { name: Ok(name), .. } => {
                    if !names.insert(name.as_str()) {
                        return Err((DirectiveIssue::DuplicateKey, range()));
                    }
                }
                _ => return Err((DirectiveIssue::ExpectedProvenance, range())),
            }
            if parser.metadata_operand(position).is_none() {
                return Err((DirectiveIssue::ExpectedProvenance, range()));
            }
            argument_count += 1;
        }
        if argument_count != arguments.len() {
            return Err((DirectiveIssue::ExpectedProvenance, whole));
        }
        Ok(Self::Generated { argument_count })
    }
}
