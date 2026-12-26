//! Shared lossless cursor scans, delimiters, and missing-token recovery.

use arcweft_source::SourceRange;

use super::cursor::DocumentParser;
use crate::grammar::event::{ExpectedToken, PendingSyntaxDiagnostic, SyntaxEvent};
use crate::grammar::kinds::{FixedPunctuation, SyntaxKind, SyntaxRole};

pub(super) fn emit_open_delimiter(parser: &mut DocumentParser<'_, '_>, open: FixedPunctuation) {
    parser.start(open.node(), SyntaxRole::OpenDelimiter);
    debug_assert!(parser.at(open.spelling()));
    parser.bump();
    parser.finish();
}

pub(super) fn emit_close_delimiter(
    parser: &mut DocumentParser<'_, '_>,
    close: FixedPunctuation,
    diagnostic: &'static str,
) {
    parser.start(close.node(), SyntaxRole::CloseDelimiter);
    if parser.at(close.spelling()) {
        parser.bump();
    } else {
        let at = parser.current_offset();
        parser.push(SyntaxEvent::MissingToken {
            expected: close.expected(),
            at,
        });
        parser.push(SyntaxEvent::Diagnostic(PendingSyntaxDiagnostic::new(
            diagnostic,
            SourceRange::new(at, at),
            format!("missing closing `{}`", close.spelling()),
        )));
    }
    parser.finish();
}

pub(super) fn emit_missing_punctuation_node(
    parser: &mut DocumentParser<'_, '_>,
    punctuation: FixedPunctuation,
    role: SyntaxRole,
) {
    parser.start(punctuation.node(), role);
    parser.push(SyntaxEvent::MissingToken {
        expected: punctuation.expected(),
        at: parser.current_offset(),
    });
    parser.finish();
}

/// Preserve the exact token even when the grammar role has no authored bytes.
pub(super) fn emit_required_punctuation(
    parser: &mut DocumentParser<'_, '_>,
    punctuation: FixedPunctuation,
    role: SyntaxRole,
    diagnostic: &'static str,
    message: &'static str,
) -> bool {
    parser.start(punctuation.node(), role);
    let authored = if parser.at(punctuation.spelling()) {
        parser.bump();
        true
    } else {
        let at = parser.current_offset();
        parser.push(SyntaxEvent::MissingToken {
            expected: punctuation.expected(),
            at,
        });
        parser.push(SyntaxEvent::Diagnostic(PendingSyntaxDiagnostic::new(
            diagnostic,
            SourceRange::new(at, at),
            message,
        )));
        false
    };
    parser.finish();
    authored
}

/// Emits one required keyword owner as authored bytes or its exact insertion.
pub(super) fn emit_required_keyword(
    parser: &mut DocumentParser<'_, '_>,
    kind: SyntaxKind,
    role: SyntaxRole,
    spelling: &'static str,
    diagnostic: &'static str,
    message: &'static str,
) -> bool {
    parser.start(kind, role);
    let authored = if parser.at(spelling) {
        parser.bump();
        true
    } else {
        let at = parser.current_offset();
        parser.push(SyntaxEvent::MissingToken {
            expected: ExpectedToken::try_with_spelling(SyntaxKind::KeywordToken, spelling)
                .expect("real grammar keyword token"),
            at,
        });
        parser.push(SyntaxEvent::Diagnostic(PendingSyntaxDiagnostic::new(
            diagnostic,
            SourceRange::new(at, at),
            message,
        )));
        false
    };
    parser.finish();
    authored
}

pub(super) fn expected(kind: SyntaxKind) -> ExpectedToken {
    ExpectedToken::try_new(kind).expect("real grammar token kind")
}

pub(super) fn find_header_boundary(parser: &DocumentParser<'_, '_>, start: usize) -> usize {
    find_top_level_boundary(
        parser,
        start,
        token_count(parser),
        &[
            "where",
            "requires",
            "ensures",
            "invariant",
            "assume",
            "reads",
            "effects",
            "modifies",
            "decreases",
            "=",
            "{",
        ],
    )
}

pub(super) fn find_top_level_boundary(
    parser: &DocumentParser<'_, '_>,
    start: usize,
    end: usize,
    boundaries: &[&str],
) -> usize {
    let mut depth = 0_usize;
    let mut index = start;
    while index < end {
        let Some(token) = parser.token_at(index) else {
            return end;
        };
        let text = parser.text_of(token);
        if depth == 0 && boundaries.contains(&text) {
            return index;
        }
        match text {
            "(" | "[" | "{" | "<" => depth += 1,
            ")" | "]" | "}" | ">" => depth = depth.saturating_sub(1),
            _ => {}
        }
        index += 1;
    }
    end
}

pub(super) fn find_matching_close(
    parser: &DocumentParser<'_, '_>,
    start: usize,
    opening: &str,
) -> Option<usize> {
    find_matching_close_before(parser, start, token_count(parser), opening)
}

/// Finds the close paired with an already-consumed opening delimiter without
/// crossing a caller-selected grammar recovery boundary.
pub(super) fn find_matching_close_before(
    parser: &DocumentParser<'_, '_>,
    start: usize,
    end: usize,
    opening: &str,
) -> Option<usize> {
    let (open, close) = match opening {
        "(" => ("(", ")"),
        "[" => ("[", "]"),
        "{" => ("{", "}"),
        "<" => ("<", ">"),
        _ => return None,
    };
    let mut depth = 0_usize;
    for index in start..end {
        let token = parser.token_at(index)?;
        match parser.text_of(token) {
            text if text == open => depth += 1,
            text if text == close && depth == 0 => return Some(index),
            text if text == close => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    None
}

pub(super) fn find_statement_terminator(
    parser: &DocumentParser<'_, '_>,
    start: usize,
    end: usize,
) -> Option<(usize, bool)> {
    let mut delimiters = Vec::<&str>::new();
    let mut previous = None;
    let mut index = start;
    while index < end {
        let token = parser.token_at(index)?;
        let text = parser.text_of(token);
        if delimiters.is_empty()
            && text == "thread"
            && !matches!(previous, Some("." | "::"))
            && let Some(suite_end) =
                super::statement::indented_thread_expression_end(parser, index, end)
        {
            return Some((suite_end, false));
        }
        if delimiters.is_empty()
            && token.kind() == SyntaxKind::NewlineToken
            && previous.is_some()
            && let Some(next) = first_significant(parser, index + 1, end)
            && parser
                .token_at(next)
                .is_some_and(|next| matches!(parser.text_of(next), "." | "|>"))
        {
            // Consume trivia once; repeatedly looking through a long run of
            // empty/comment lines would make this boundary scan quadratic.
            index = next;
            continue;
        }
        if delimiters.is_empty() && (text == ";" || token.kind() == SyntaxKind::NewlineToken) {
            return Some((index, text == ";"));
        }
        match text {
            "(" | "[" | "{" => delimiters.push(text),
            ")" if delimiters.last() == Some(&"(") => {
                delimiters.pop();
            }
            "]" if delimiters.last() == Some(&"[") => {
                delimiters.pop();
            }
            "}" if delimiters.last() == Some(&"{") => {
                delimiters.pop();
            }
            _ => {}
        }
        if !is_trivia(token.kind()) {
            previous = Some(text);
        }
        index += 1;
    }
    None
}

pub(super) fn first_significant(
    parser: &DocumentParser<'_, '_>,
    start: usize,
    end: usize,
) -> Option<usize> {
    (start..end).find(|index| {
        parser
            .token_at(*index)
            .is_some_and(|token| !is_trivia(token.kind()))
    })
}

pub(super) fn trimmed_end(parser: &DocumentParser<'_, '_>, start: usize, end: usize) -> usize {
    (start..end)
        .rev()
        .find(|index| {
            parser
                .token_at(*index)
                .is_some_and(|token| !is_trivia(token.kind()))
        })
        .map_or(start, |index| index + 1)
}

pub(super) fn token_count(parser: &DocumentParser<'_, '_>) -> usize {
    let mut index = parser.cursor();
    while parser.token_at(index).is_some() {
        index += 1;
    }
    index
}

pub(super) fn token_text<'a>(parser: &'a DocumentParser<'_, '_>, index: usize) -> Option<&'a str> {
    parser.token_at(index).map(|token| parser.text_of(token))
}

pub(super) fn bump_until(parser: &mut DocumentParser<'_, '_>, exclusive: usize) {
    while parser.cursor() < exclusive && parser.bump().is_some() {}
}

const fn is_trivia(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::WhitespaceToken
            | SyntaxKind::NewlineToken
            | SyntaxKind::CommentToken
            | SyntaxKind::DocCommentToken
    )
}
