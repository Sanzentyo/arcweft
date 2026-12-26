//! Private retained Action channel declaration grammar.

use arcweft_id::DeclarationIdentityFamily;
use arcweft_source::SourceRange;

use super::cursor::DocumentParser;
use super::declaration::emit_retained_declaration_header;
use super::expression::emit_expression;
use super::lexer::LexToken;
use super::pattern::emit_pattern;
use super::shadow_recovery::{
    bump_until, emit_close_delimiter, emit_missing_punctuation_node, emit_open_delimiter,
    emit_required_punctuation, find_matching_close, find_top_level_boundary, token_count,
    trimmed_end,
};
use super::type_ref::emit_type;
use crate::grammar::budget::GrammarBudget;
use crate::grammar::event::{PendingSyntaxDiagnostic, SyntaxEvent};
use crate::grammar::kinds::{FixedPunctuation, SyntaxKind, SyntaxRole};

pub(super) fn emit_declaration(
    source: &str,
    tokens: &[LexToken],
    role: SyntaxRole,
    events: &mut Vec<SyntaxEvent>,
    budget: &mut GrammarBudget,
) {
    let mut parser = DocumentParser::new(source, tokens, events, budget);
    parser.start(SyntaxKind::ActionDeclarationItem, role);
    emit_retained_declaration_header(
        &mut parser,
        DeclarationIdentityFamily::Action,
        emit_action_signature,
    );
    emit_action_terminator_and_recovery(&mut parser);
    parser.finish();
}

fn emit_action_signature(parser: &mut DocumentParser<'_, '_>) {
    parser.start(SyntaxKind::ActionSignature, SyntaxRole::ParameterGroup);
    if !parser.at("(") {
        let at = parser.current_offset();
        parser.start(SyntaxKind::FixedParameterGroup, SyntaxRole::ParameterGroup);
        emit_missing_punctuation_node(
            parser,
            FixedPunctuation::OPEN_PAREN,
            SyntaxRole::OpenDelimiter,
        );
        parser.start(SyntaxKind::ParameterList, SyntaxRole::Element(0));
        parser.finish();
        emit_missing_punctuation_node(
            parser,
            FixedPunctuation::CLOSE_PAREN,
            SyntaxRole::CloseDelimiter,
        );
        parser.finish();
        parser.push(SyntaxEvent::Diagnostic(PendingSyntaxDiagnostic::new(
            "syntax.action.missing_parameters",
            SourceRange::new(at, at),
            "Action declaration requires one fixed parameter group",
        )));
        parser.finish();
        return;
    }

    parser.start(SyntaxKind::FixedParameterGroup, SyntaxRole::ParameterGroup);
    emit_open_delimiter(parser, FixedPunctuation::OPEN_PAREN);
    parser.start(SyntaxKind::ParameterList, SyntaxRole::Element(0));
    let mut ordinal = 0_u16;
    loop {
        parser.bump_trivia();
        if parser.is_at_end() || parser.at(")") {
            break;
        }
        let end =
            find_top_level_boundary(parser, parser.cursor(), token_count(parser), &[",", ")"]);
        emit_action_parameter(parser, end, ordinal);
        bump_until(parser, end);
        ordinal = ordinal.saturating_add(1);
        if parser.at(",") {
            parser.bump();
        }
    }
    parser.finish();
    emit_close_delimiter(
        parser,
        FixedPunctuation::CLOSE_PAREN,
        "syntax.action.missing_parameter_close",
    );
    parser.finish();
    parser.finish();
}

fn emit_action_parameter(parser: &mut DocumentParser<'_, '_>, end: usize, ordinal: u16) {
    parser.start(SyntaxKind::Parameter, SyntaxRole::Parameter(ordinal));
    let colon = find_top_level_boundary(parser, parser.cursor(), end, &[":"]);
    let colon = (colon < end
        && parser
            .token_at(colon)
            .is_some_and(|token| parser.text_of(token) == ":"))
    .then_some(colon);
    let pattern_end = colon.unwrap_or(end);
    let pattern_start = parser.cursor();
    let valid_binding = action_parameter_is_binding(parser, pattern_start, pattern_end);
    emit_pattern(parser, pattern_end, SyntaxRole::ParameterPattern);
    if !valid_binding {
        let range = token_range(parser, pattern_start, pattern_end);
        parser.push(SyntaxEvent::Diagnostic(PendingSyntaxDiagnostic::new(
            "syntax.action.invalid_parameter",
            range,
            "Action parameters must be ordinary binding names",
        )));
    }
    bump_until(parser, pattern_end);

    let authored_colon = colon.is_some();
    emit_required_punctuation(
        parser,
        FixedPunctuation::COLON,
        SyntaxRole::Colon,
        "syntax.parameter.missing_type",
        "Action parameter requires `: Type`",
    );
    if !authored_colon {
        emit_type(parser, end, SyntaxRole::ParameterType);
        parser.finish();
        return;
    }

    parser.bump_trivia();
    let default = find_top_level_boundary(parser, parser.cursor(), end, &["="]);
    let type_end = trimmed_end(parser, parser.cursor(), default);
    let type_start = parser.cursor();
    emit_type(parser, type_end, SyntaxRole::ParameterType);
    if type_start == type_end {
        let at = parser.current_offset();
        parser.push(SyntaxEvent::Diagnostic(PendingSyntaxDiagnostic::new(
            "syntax.parameter.missing_type",
            SourceRange::new(at, at),
            "Action parameter requires `: Type`",
        )));
    }
    bump_until(parser, default);
    if default < end && parser.at("=") {
        let default_start = parser.current_offset();
        parser.start(SyntaxKind::ErrorNode, SyntaxRole::Recovery(0));
        parser.start(SyntaxKind::EqualsNode, SyntaxRole::Equals);
        parser.bump();
        parser.finish();
        parser.bump_trivia();
        let expression_end = trimmed_end(parser, parser.cursor(), end);
        emit_expression(parser, expression_end, SyntaxRole::Initializer);
        bump_until(parser, end);
        parser.finish();
        parser.push(SyntaxEvent::Diagnostic(PendingSyntaxDiagnostic::new(
            "syntax.action.default_not_allowed",
            SourceRange::new(default_start, parser.current_offset()),
            "Action channel parameters do not accept defaults",
        )));
    }
    parser.finish();
}

fn action_parameter_is_binding(parser: &DocumentParser<'_, '_>, start: usize, end: usize) -> bool {
    let significant = (start..end)
        .filter_map(|index| {
            let token = parser.token_at(index)?;
            (!matches!(
                token.kind(),
                SyntaxKind::WhitespaceToken
                    | SyntaxKind::NewlineToken
                    | SyntaxKind::CommentToken
                    | SyntaxKind::DocCommentToken
            ))
            .then_some(token)
        })
        .collect::<Vec<_>>();
    matches!(
        significant.as_slice(),
        [token]
            if matches!(
                token.kind(),
                SyntaxKind::IdentifierToken | SyntaxKind::KeywordToken
            )
    )
}

fn emit_action_terminator_and_recovery(parser: &mut DocumentParser<'_, '_>) {
    parser.bump_trivia();
    if parser.at(";") {
        parser.bump();
        parser.bump_trivia();
    }
    if parser.is_at_end() {
        return;
    }

    let start = parser.current_offset();
    if parser.at("{") {
        parser.start(SyntaxKind::ErrorNode, SyntaxRole::Recovery(0));
        parser.bump();
        let close = find_matching_close(parser, parser.cursor(), "{");
        bump_until(
            parser,
            close.map_or_else(|| token_count(parser), |index| index + 1),
        );
        parser.finish();
        parser.push(SyntaxEvent::Diagnostic(PendingSyntaxDiagnostic::new(
            "syntax.action.body_not_allowed",
            SourceRange::new(start, parser.current_offset()),
            "Action is a bodyless typed channel",
        )));
    } else {
        let return_type = parser.at("->");
        let end = trimmed_end(parser, parser.cursor(), token_count(parser));
        parser.start(SyntaxKind::ErrorNode, SyntaxRole::Recovery(0));
        bump_until(parser, end);
        parser.finish();
        parser.push(SyntaxEvent::Diagnostic(PendingSyntaxDiagnostic::new(
            if return_type {
                "syntax.action.return_not_allowed"
            } else {
                "syntax.declaration.trailing_syntax"
            },
            SourceRange::new(start, parser.current_offset()),
            if return_type {
                "Action channels do not declare return types"
            } else {
                "unexpected syntax after Action signature"
            },
        )));
    }
    while parser.bump().is_some() {}
}

fn token_range(parser: &DocumentParser<'_, '_>, start: usize, end: usize) -> SourceRange {
    let start = parser
        .token_at(start)
        .map_or(parser.current_offset(), |token| token.range().start());
    let end = end
        .checked_sub(1)
        .and_then(|index| parser.token_at(index))
        .map_or(start, |token| token.range().end());
    SourceRange::new(start, end)
}
