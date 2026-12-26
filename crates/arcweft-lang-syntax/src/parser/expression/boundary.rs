//! Top-level expression separators. Angle brackets are operators unless
//! attached to a type application. A closure header owns its parameter commas.
use super::{DocumentParser, SyntaxKind, first_significant, previous_significant};
use crate::parser::cursor::is_trivia_kind;
use crate::parser::shadow_recovery::{
    find_matching_close_before, find_top_level_boundary, token_text,
};

pub(in crate::parser) fn find_expression_boundary(
    parser: &DocumentParser<'_, '_>,
    start: usize,
    end: usize,
    boundaries: &[&str],
) -> usize {
    find_boundary_by(parser, start, end, |_, _, text| boundaries.contains(&text))
}

pub(super) fn find_boundary_by(
    parser: &DocumentParser<'_, '_>,
    start: usize,
    end: usize,
    mut stop: impl FnMut(usize, SyntaxKind, &str) -> bool,
) -> usize {
    let mut depth = 0usize;
    let mut index = start;
    let mut previous = None;
    while index < end {
        let Some(token) = parser.token_at(index) else {
            break;
        };
        let text = parser.text_of(token);
        if depth == 0 {
            if stop(index, token.kind(), text) {
                return index;
            }
            if text == "<"
                && let Some(close) = type_argument_end(parser, start, index, end)
            {
                index = close + 1;
                previous = Some(">");
                continue;
            }
            if text == "|" && matches!(previous, None | Some("=" | "move" | "|>")) {
                let close = find_top_level_boundary(parser, index + 1, end, &["|", ")", "]", "}"]);
                if close < end && token_text(parser, close) == Some("|") {
                    index = close + 1;
                    previous = Some("|");
                    continue;
                }
            }
        }
        match text {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => depth = depth.saturating_sub(1),
            _ => {}
        }
        if !is_trivia_kind(token.kind()) {
            previous = Some(text);
        }
        index += 1;
    }
    end
}

fn type_argument_end(
    parser: &DocumentParser<'_, '_>,
    start: usize,
    open: usize,
    end: usize,
) -> Option<usize> {
    let left = previous_significant(parser, start, open)?;
    let head = parser.token_at(left)?;
    let turbofish = parser.text_of(head) == "::";
    if !turbofish && head.kind() != SyntaxKind::IdentifierToken {
        return None;
    }
    let close = find_matching_close_before(parser, open + 1, end, "<")?;
    let after = first_significant(parser, close + 1, end)?;
    match token_text(parser, after)? {
        // A parameterized receiver, e.g. Result<A, B>::ok(value).
        "::" | "." | "{" => Some(close),
        "(" if turbofish
            || previous_significant(parser, start, left).and_then(|i| token_text(parser, i))
                == Some(".") =>
        {
            Some(close)
        }
        _ => None,
    }
}
