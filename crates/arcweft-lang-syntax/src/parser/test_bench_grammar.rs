//! Private test and bench plan grammar over the shared document cursor.

use arcweft_source::SourceRange;
use std::num::NonZeroU64;

use super::cursor::DocumentParser;
use super::declaration::emit_outer_prefixes;
use super::expression::{emit_entity_reference, emit_expression, emit_named_plan_block};
use super::lexer::{LexToken, typed_literal};
use super::shadow_recovery::{
    bump_until, emit_close_delimiter, emit_missing_delimiter, emit_open_delimiter, expected,
    find_matching_close, find_statement_terminator, find_top_level_boundary, first_significant,
    token_count, trimmed_end,
};
use crate::grammar::budget::GrammarBudget;
use crate::grammar::event::{PendingSyntaxDiagnostic, SyntaxEvent};
use crate::grammar::kinds::{SyntaxKind, SyntaxRole};
use crate::grammar::test_projection::{KnownTestKind, PendingTestKindProjection};
use crate::literal::SyntaxLiteralValue;
use crate::name::SyntaxName;

pub(super) fn emit_declaration(
    source: &str,
    tokens: &[LexToken],
    kind: SyntaxKind,
    role: SyntaxRole,
    events: &mut Vec<SyntaxEvent>,
    budget: &mut GrammarBudget,
) {
    debug_assert!(matches!(kind, SyntaxKind::TestItem | SyntaxKind::BenchItem));
    let keyword = if kind == SyntaxKind::TestItem {
        "test"
    } else {
        "bench"
    };
    let mut parser = DocumentParser::new(source, tokens, events, budget);
    let test_owner = if kind == SyntaxKind::TestItem {
        parser.start_projected_owner(kind, role)
    } else {
        parser.start(kind, role);
        None
    };
    emit_outer_prefixes(&mut parser);
    parser.bump_trivia();

    if parser.at(keyword) {
        parser.bump();
    }
    parser.bump_trivia();
    emit_plan_id(&mut parser, keyword);
    parser.bump_trivia();
    let test_kind = if kind == SyntaxKind::TestItem {
        Some(emit_test_kind(&mut parser))
    } else {
        if matches!(
            parser.current_kind(),
            Some(SyntaxKind::IdentifierToken | SyntaxKind::KeywordToken)
        ) {
            parser.start(SyntaxKind::NameReference, SyntaxRole::Kind);
            parser.bump();
            parser.finish();
        }
        None
    };
    parser.bump_trivia();
    recover_trailing_header(&mut parser);
    emit_plan_body(&mut parser, keyword);

    while parser.bump().is_some() {}
    if let Some(test_kind) = test_kind {
        parser.set_test_kind_projection(test_owner, test_kind);
    }
    parser.finish();
}

fn emit_plan_id(parser: &mut DocumentParser<'_, '_>, keyword: &'static str) {
    if parser.current_kind() == Some(SyntaxKind::EntityReferenceToken) {
        let _ = emit_entity_reference(parser, SyntaxRole::Reference(0));
        return;
    }

    let at = parser.current_offset();
    parser.start(SyntaxKind::MissingExpression, SyntaxRole::Reference(0));
    parser.push(SyntaxEvent::MissingToken {
        expected: expected(SyntaxKind::EntityReferenceToken),
        at,
    });
    parser.finish();
    parser.push(SyntaxEvent::Diagnostic(PendingSyntaxDiagnostic::new(
        if keyword == "test" {
            "syntax.test.missing_id"
        } else {
            "syntax.bench.missing_id"
        },
        SourceRange::new(at, at),
        "plan declaration requires an entity ID",
    )));
}

fn emit_test_kind(parser: &mut DocumentParser<'_, '_>) -> PendingTestKindProjection {
    if matches!(
        parser.current_kind(),
        Some(SyntaxKind::IdentifierToken | SyntaxKind::KeywordToken)
    ) {
        let token = parser.current().expect("checked test adapter-kind token");
        let source = token.range();
        let spelling = parser.text_of(token);
        let projection = match spelling {
            "scenario" => PendingTestKindProjection::Known {
                value: KnownTestKind::Scenario,
                source,
            },
            "visual" => PendingTestKindProjection::Known {
                value: KnownTestKind::Visual,
                source,
            },
            "audio" => PendingTestKindProjection::Known {
                value: KnownTestKind::Audio,
                source,
            },
            "fixture" => PendingTestKindProjection::Known {
                value: KnownTestKind::Fixture,
                source,
            },
            _ => PendingTestKindProjection::Custom {
                value: SyntaxName::try_new(spelling)
                    .expect("identifier-like test adapter token is a validated name"),
                source,
            },
        };
        parser.start(SyntaxKind::NameReference, SyntaxRole::Kind);
        parser.bump();
        parser.finish();
        return projection;
    }

    let at = parser.current_offset();
    parser.start(SyntaxKind::MissingName, SyntaxRole::Kind);
    parser.push(SyntaxEvent::MissingToken {
        expected: expected(SyntaxKind::IdentifierToken),
        at,
    });
    parser.finish();
    parser.push(SyntaxEvent::Diagnostic(PendingSyntaxDiagnostic::new(
        "syntax.test.missing_kind",
        SourceRange::new(at, at),
        "test declaration requires an adapter kind",
    )));
    PendingTestKindProjection::Missing {
        insertion: SourceRange::new(at, at),
    }
}

fn recover_trailing_header(parser: &mut DocumentParser<'_, '_>) {
    if parser.at("{") {
        return;
    }
    let open = find_top_level_boundary(parser, parser.cursor(), token_count(parser), &["{"]);
    if open == token_count(parser) {
        return;
    }

    let start = parser.cursor();
    let recovery_end = trimmed_end(parser, start, open);
    parser.start(SyntaxKind::ErrorNode, SyntaxRole::Recovery(0));
    bump_until(parser, recovery_end);
    parser.finish();
    parser.push(SyntaxEvent::Diagnostic(PendingSyntaxDiagnostic::new(
        "syntax.item.unexpected_token",
        token_range(parser, start, recovery_end),
        "unexpected plan declaration header tokens",
    )));
    bump_until(parser, open);
}

fn emit_plan_body(parser: &mut DocumentParser<'_, '_>, keyword: &'static str) {
    if !parser.at("{") {
        let at = parser.current_offset();
        parser.start(SyntaxKind::MissingBody, SyntaxRole::Body);
        parser.push(SyntaxEvent::MissingToken {
            expected: expected(SyntaxKind::PunctuationToken),
            at,
        });
        parser.finish();
        parser.push(SyntaxEvent::Diagnostic(PendingSyntaxDiagnostic::new(
            missing_body_code(keyword),
            SourceRange::new(at, at),
            "plan declaration requires a braced body",
        )));
        return;
    }

    parser.start(SyntaxKind::Block, SyntaxRole::Body);
    emit_open_delimiter(parser, SyntaxKind::OpenBraceNode, "{");
    let end = token_count(parser);
    let close = find_matching_close(parser, parser.cursor(), "{").unwrap_or(end);
    parser.start(SyntaxKind::StatementList, SyntaxRole::Element(0));
    emit_plan_statements(parser, close, keyword == "bench");
    bump_until(parser, close);
    parser.finish();

    if parser.at("}") {
        emit_close_delimiter(
            parser,
            SyntaxKind::CloseBraceNode,
            "}",
            missing_body_code(keyword),
        );
    } else {
        emit_missing_delimiter(
            parser,
            SyntaxKind::CloseBraceNode,
            SyntaxRole::CloseDelimiter,
        );
        let at = parser.current_offset();
        parser.push(SyntaxEvent::Diagnostic(PendingSyntaxDiagnostic::new(
            missing_body_code(keyword),
            SourceRange::new(at, at),
            "plan body requires a closing `}`",
        )));
    }
    parser.finish();
}

fn emit_plan_statements(parser: &mut DocumentParser<'_, '_>, close: usize, benchmark: bool) {
    let mut ordinal = 0_u32;
    while parser.cursor() < close {
        parser.bump_trivia();
        if parser.cursor() >= close {
            break;
        }

        let start = parser.cursor();
        let terminator = find_statement_terminator(parser, start, close);
        let boundary = terminator.map_or(close, |(index, _)| index);
        let significant_end = trimmed_end(parser, start, boundary);
        if first_significant(parser, start, significant_end).is_none() {
            bump_until(parser, boundary.saturating_add(1).min(close));
            continue;
        }
        let statement_end = if terminator.is_some_and(|(_, semicolon)| semicolon) {
            boundary + 1
        } else {
            significant_end
        };
        emit_plan_statement(parser, statement_end, ordinal, benchmark);
        bump_until(parser, boundary);
        ordinal = ordinal.saturating_add(1);
    }
}

fn emit_plan_statement(
    parser: &mut DocumentParser<'_, '_>,
    end: usize,
    ordinal: u32,
    benchmark: bool,
) {
    let child_end = if end > parser.cursor()
        && parser
            .token_at(end - 1)
            .is_some_and(|token| parser.text_of(token) == ";")
    {
        end - 1
    } else {
        end
    };
    if matches!(
        parser.current_text(),
        Some("setup" | "measure" | "assert" | "report")
    ) && find_top_level_boundary(parser, parser.cursor(), child_end, &["{"]) < child_end
    {
        parser.start(
            SyntaxKind::ExpressionStatement,
            SyntaxRole::Statement(ordinal),
        );
        emit_named_plan_block(parser, child_end, SyntaxRole::Initializer, benchmark);
    } else if parser.at("goto") {
        let owner =
            parser.start_projected_owner(SyntaxKind::GotoStatement, SyntaxRole::Statement(ordinal));
        let projection = super::statement::keyword::emit_keyword_statement(
            parser,
            child_end,
            SyntaxKind::TestItem,
            SyntaxKind::GotoStatement,
        );
        parser.set_keyword_statement_projection(owner, projection);
    } else {
        parser.start(
            SyntaxKind::ExpressionStatement,
            SyntaxRole::Statement(ordinal),
        );
        emit_expression(parser, child_end, SyntaxRole::Initializer);
    }
    bump_until(parser, end);
    parser.finish();
}

/// Projects the optional Iterations header from the original, already lexed
/// tokens. The enclosing block retains these same tokens in lossless order.
pub(super) fn project_iterations(
    parser: &mut DocumentParser<'_, '_>,
    open: usize,
) -> Option<NonZeroU64> {
    let start = parser.cursor();
    if start >= open || !parser.at("iterations") {
        return None;
    }
    let count = (|| {
        let equals = first_significant(parser, start + 1, open)?;
        if parser.text_of(parser.token_at(equals)?) != "=" {
            return None;
        }
        let count = first_significant(parser, equals + 1, open)?;
        if first_significant(parser, count + 1, open).is_some() {
            return None;
        }
        let token = parser.token_at(count)?;
        let literal = typed_literal(token, parser.text_of(token));
        let SyntaxLiteralValue::Integer(integer) = literal.syntax().value() else {
            return None;
        };
        if integer.suffix().is_some() {
            return None;
        }
        u64::from_str_radix(integer.digits(), integer.radix().base())
            .ok()
            .and_then(NonZeroU64::new)
    })();
    if count.is_none() {
        parser.push(SyntaxEvent::Diagnostic(PendingSyntaxDiagnostic::new(
            "syntax.bench.invalid_iterations",
            token_range(parser, start, trimmed_end(parser, start, open)),
            "bench iterations require one positive integer literal without a suffix",
        )));
    }
    count
}

fn missing_body_code(keyword: &str) -> &'static str {
    match keyword {
        "test" => "syntax.test.missing_body",
        "bench" => "syntax.bench.missing_body",
        _ => unreachable!("plan grammar is only used by test and bench"),
    }
}

fn token_range(parser: &DocumentParser<'_, '_>, start: usize, end: usize) -> SourceRange {
    let start_offset = parser
        .token_at(start)
        .map_or_else(|| parser.current_offset(), |token| token.range().start());
    let end_offset = (start..end)
        .rev()
        .find_map(|index| parser.token_at(index).map(|token| token.range().end()))
        .unwrap_or(start_offset);
    SourceRange::new(start_offset, end_offset)
}
