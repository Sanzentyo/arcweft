//! Exact grammar transactions for keyword-owned control statements.

use arcweft_source::SourceRange;

use super::top_level_operator;
use crate::grammar::event::{PendingSyntaxDiagnostic, SyntaxEvent};
use crate::grammar::keyword_statement_projection::PendingKeywordStatementProjection;
use crate::grammar::kinds::{SyntaxKind, SyntaxRole};
use crate::name::{SyntaxName, SyntaxNameIssue};
use crate::parser::cursor::DocumentParser;
use crate::parser::expression::emit_expression;
use crate::parser::shadow_recovery::bump_until;

pub(in crate::parser) fn emit_keyword_statement(
    parser: &mut DocumentParser<'_, '_>,
    end: usize,
    kind: SyntaxKind,
) -> PendingKeywordStatementProjection {
    parser.bump();
    parser.bump_trivia_before(end);

    match kind {
        SyntaxKind::OutStatement => {
            let label = emit_optional_label(parser, end);
            emit_expression(parser, end, SyntaxRole::Initializer);
            PendingKeywordStatementProjection::Out { label }
        }
        SyntaxKind::GotoStatement => {
            emit_expression(parser, end, SyntaxRole::Target);
            PendingKeywordStatementProjection::Goto
        }
        SyntaxKind::DeferStatement => {
            emit_expression(parser, end, SyntaxRole::Initializer);
            PendingKeywordStatementProjection::Defer
        }
        SyntaxKind::SignalStatement => {
            emit_signal(parser, end);
            PendingKeywordStatementProjection::Signal
        }
        SyntaxKind::BreakStatement => {
            let label = emit_optional_label(parser, end);
            if parser.cursor() < end {
                emit_expression(parser, end, SyntaxRole::Initializer);
            }
            PendingKeywordStatementProjection::Break { label }
        }
        SyntaxKind::ContinueStatement => {
            let label = emit_optional_label(parser, end);
            if parser.cursor() < end {
                emit_unexpected_continue_suffix(parser, end);
            }
            PendingKeywordStatementProjection::Continue { label }
        }
        _ => unreachable!("keyword statement dispatcher is closed over six families"),
    }
}

fn emit_optional_label(
    parser: &mut DocumentParser<'_, '_>,
    end: usize,
) -> Option<Result<SyntaxName, SyntaxNameIssue>> {
    if parser.cursor() >= end || parser.current_kind() != Some(SyntaxKind::LifetimeToken) {
        return None;
    }

    let token = parser.current().expect("preflighted control label token");
    let spelling = parser.text_of(token);
    let label = SyntaxName::try_new(spelling.strip_prefix('\'').unwrap_or(""));
    parser.start(SyntaxKind::NameReference, SyntaxRole::Label(0));
    parser.bump();
    parser.finish();
    parser.bump_trivia_before(end);
    Some(label)
}

fn emit_signal(parser: &mut DocumentParser<'_, '_>, end: usize) {
    let arrow = top_level_operator(parser, parser.cursor(), end, "<-");
    let target_end = arrow.unwrap_or(end);
    emit_expression(parser, target_end, SyntaxRole::Target);
    bump_until(parser, target_end);

    if arrow.is_some() && parser.at("<-") {
        parser.bump();
        parser.bump_trivia_before(end);
    } else {
        let at = parser.current_offset();
        parser.start(SyntaxKind::ErrorNode, SyntaxRole::Recovery(0));
        parser.push(SyntaxEvent::MissingToken {
            expected: crate::grammar::event::ExpectedToken::try_with_spelling(
                SyntaxKind::PunctuationToken,
                "<-",
            )
            .expect("real grammar punctuation token"),
            at,
        });
        parser.finish();
        parser.push(SyntaxEvent::Diagnostic(PendingSyntaxDiagnostic::new(
            "syntax.statement.missing_signal_arrow",
            SourceRange::new(at, at),
            "signal requires `<-` between its target and value",
        )));
    }

    emit_expression(parser, end, SyntaxRole::Initializer);
}

fn emit_unexpected_continue_suffix(parser: &mut DocumentParser<'_, '_>, end: usize) {
    let start = parser.current_offset();
    parser.start(SyntaxKind::ErrorNode, SyntaxRole::Recovery(0));
    bump_until(parser, end);
    parser.finish();
    parser.push(SyntaxEvent::Diagnostic(PendingSyntaxDiagnostic::new(
        "syntax.statement.unexpected_continue_value",
        SourceRange::new(start, parser.current_offset()),
        "continue accepts an optional label but no value",
    )));
}
