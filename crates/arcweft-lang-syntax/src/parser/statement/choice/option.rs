//! Choice option-field grammar over the shared statement cursor.

use super::super::super::cursor::DocumentParser;
use super::super::super::expression::{emit_entity_reference, emit_expression};
use super::super::super::shadow_recovery::{
    bump_until, emit_close_delimiter, emit_missing_punctuation_node, emit_open_delimiter,
    emit_required_punctuation, find_matching_close_before, find_statement_terminator, trimmed_end,
};
use super::super::indentation::bump_trivia_before;
use super::super::{
    emit_braced_thread_flow_block_until, emit_statement_with_role, top_level_operator,
};
use super::{
    emit_missing_body, emit_missing_expression, emit_missing_token_diagnostic, emit_recovery,
    finish_choice_delimited_body,
};
use crate::grammar::kinds::{FixedPunctuation, SyntaxKind, SyntaxRole};

// Indentation and field parsing must recognize exactly the same heads.
pub(super) enum OptionFieldHead {
    Label,
    Assignment(SyntaxKind),
    View,
    Select,
    Let,
}

impl OptionFieldHead {
    pub(super) fn parse(spelling: &str) -> Option<Self> {
        Some(match spelling {
            "label" => Self::Label,
            "id" => Self::Assignment(SyntaxKind::ChoiceIdField),
            "value" => Self::Assignment(SyntaxKind::ChoiceValueField),
            "visible" => Self::Assignment(SyntaxKind::ChoiceVisibleField),
            "enabled" => Self::Assignment(SyntaxKind::ChoiceEnabledField),
            "order" => Self::Assignment(SyntaxKind::ChoiceOrderField),
            "hotkey" => Self::Assignment(SyntaxKind::ChoiceHotkeyField),
            "view" => Self::View,
            "select" => Self::Select,
            "let" => Self::Let,
            _ => return None,
        })
    }
}

pub(super) fn emit_choice_option_field(
    parser: &mut DocumentParser<'_, '_>,
    end: usize,
    item_kind: SyntaxKind,
    ordinal: u32,
) {
    match parser.current_text().and_then(OptionFieldHead::parse) {
        Some(OptionFieldHead::Label) => emit_choice_label_field(parser, end, ordinal),
        Some(OptionFieldHead::Assignment(kind)) => {
            emit_choice_assignment_field(parser, end, ordinal, kind);
        }
        Some(OptionFieldHead::View) => emit_choice_view_field(parser, end, ordinal),
        Some(OptionFieldHead::Select) => emit_choice_select_field(parser, end, item_kind, ordinal),
        Some(OptionFieldHead::Let) => {
            emit_statement_with_role(
                parser,
                super::super::StatementEnd::Boundary(end),
                item_kind,
                SyntaxRole::ChoiceOptionField(ordinal),
                super::super::StatementBodyContext::Ordinary,
            );
        }
        None => emit_recovery(
            parser,
            end,
            SyntaxRole::ChoiceOptionField(ordinal),
            "syntax.choice.invalid_option_field",
            "unknown Choice option field",
        ),
    }
}

fn emit_choice_assignment_field(
    parser: &mut DocumentParser<'_, '_>,
    end: usize,
    ordinal: u32,
    kind: SyntaxKind,
) {
    parser.start(kind, SyntaxRole::ChoiceOptionField(ordinal));
    parser.bump();
    bump_trivia_before(parser, end);
    emit_required_punctuation(
        parser,
        FixedPunctuation::EQUALS,
        SyntaxRole::Equals,
        "syntax.choice.field_missing_equals",
        "Choice option field requires `=`",
    );
    bump_trivia_before(parser, end);
    emit_expression(parser, end, SyntaxRole::Value);
    bump_until(parser, end);
    parser.finish();
}

fn emit_choice_label_field(parser: &mut DocumentParser<'_, '_>, end: usize, ordinal: u32) {
    parser.start(
        SyntaxKind::ChoiceLabelField,
        SyntaxRole::ChoiceOptionField(ordinal),
    );
    parser.bump();
    bump_trivia_before(parser, end);
    if parser.at("(") {
        emit_open_delimiter(parser, FixedPunctuation::OPEN_PAREN);
        bump_trivia_before(parser, end);
        if parser.at("id") {
            parser.bump();
        } else {
            emit_missing_token_diagnostic(
                parser,
                "syntax.choice.label_missing_id_key",
                "localized Choice label requires `id`",
            );
        }
        bump_trivia_before(parser, end);
        if parser.at("=") {
            parser.bump();
        } else {
            emit_missing_token_diagnostic(
                parser,
                "syntax.choice.label_id_missing_equals",
                "localized Choice label ID requires `=`",
            );
        }
        bump_trivia_before(parser, end);
        if parser.current_kind() == Some(SyntaxKind::EntityReferenceToken) {
            emit_entity_reference(parser, SyntaxRole::PublicId);
        } else {
            emit_missing_expression(
                parser,
                SyntaxRole::PublicId,
                "syntax.choice.label_missing_text_key",
                "localized Choice label requires a text-key entity reference",
            );
        }
        bump_trivia_before(parser, end);
        if parser.at(")") {
            emit_close_delimiter(
                parser,
                FixedPunctuation::CLOSE_PAREN,
                "syntax.choice.label_missing_close",
            );
        } else {
            emit_missing_punctuation_node(
                parser,
                FixedPunctuation::CLOSE_PAREN,
                SyntaxRole::CloseDelimiter,
            );
        }
        bump_trivia_before(parser, end);
    }
    emit_required_punctuation(
        parser,
        FixedPunctuation::EQUALS,
        SyntaxRole::Equals,
        "syntax.choice.label_missing_equals",
        "Choice label requires `=`",
    );
    bump_trivia_before(parser, end);
    emit_expression(parser, end, SyntaxRole::Value);
    bump_until(parser, end);
    parser.finish();
}

fn emit_choice_view_field(parser: &mut DocumentParser<'_, '_>, end: usize, ordinal: u32) {
    parser.start(
        SyntaxKind::ChoiceViewField,
        SyntaxRole::ChoiceOptionField(ordinal),
    );
    parser.bump();
    bump_trivia_before(parser, end);
    if parser.at("{") {
        emit_choice_view_body(parser, end);
    } else {
        emit_missing_body(
            parser,
            SyntaxRole::Body,
            "syntax.choice.view_missing_body",
            "missing Choice option view body",
        );
    }
    bump_until(parser, end);
    parser.finish();
}

fn emit_choice_view_body(parser: &mut DocumentParser<'_, '_>, end: usize) {
    parser.start(SyntaxKind::ChoiceViewBody, SyntaxRole::Body);
    emit_open_delimiter(parser, FixedPunctuation::OPEN_BRACE);
    let close = find_matching_close_before(parser, parser.cursor(), end, "{").unwrap_or(end);
    let mut ordinal = 0_u32;
    while parser.cursor() < close {
        bump_trivia_before(parser, close);
        if parser.cursor() >= close {
            break;
        }
        let start = parser.cursor();
        let terminator = find_statement_terminator(parser, start, close);
        let segment_end = terminator.map_or(close, |(index, _)| index);
        let significant_end = trimmed_end(parser, start, segment_end);
        parser.start(
            SyntaxKind::ChoiceViewField,
            SyntaxRole::ChoiceViewField(ordinal),
        );
        let equals =
            top_level_operator(parser, start, significant_end, "=").unwrap_or(significant_end);
        emit_expression(parser, equals, SyntaxRole::Key);
        bump_until(parser, equals);
        emit_required_punctuation(
            parser,
            FixedPunctuation::EQUALS,
            SyntaxRole::Equals,
            "syntax.choice.view_field_missing_equals",
            "Choice view field requires `=`",
        );
        bump_trivia_before(parser, significant_end);
        emit_expression(parser, significant_end, SyntaxRole::Value);
        bump_until(parser, significant_end);
        parser.finish();
        let consumed_end = if terminator.is_some_and(|(_, semicolon)| semicolon) {
            segment_end.saturating_add(1)
        } else {
            segment_end
        };
        bump_until(parser, consumed_end);
        ordinal = ordinal
            .checked_add(1)
            .expect("the grammar budget keeps Choice view fields within u32");
    }
    finish_choice_delimited_body(
        parser,
        "syntax.choice.view_missing_close",
        "missing closing `}` for Choice view body",
    );
}

fn emit_choice_select_field(
    parser: &mut DocumentParser<'_, '_>,
    end: usize,
    item_kind: SyntaxKind,
    ordinal: u32,
) {
    parser.start(
        SyntaxKind::ChoiceSelectField,
        SyntaxRole::ChoiceOptionField(ordinal),
    );
    parser.bump();
    bump_trivia_before(parser, end);
    if parser.at("{") {
        emit_braced_thread_flow_block_until(
            parser,
            end,
            item_kind,
            SyntaxKind::Block,
            SyntaxRole::Body,
            "syntax.choice.select_missing_close",
        );
    } else {
        emit_missing_body(
            parser,
            SyntaxRole::Body,
            "syntax.choice.select_missing_body",
            "missing Choice option select body",
        );
    }
    bump_until(parser, end);
    parser.finish();
}
