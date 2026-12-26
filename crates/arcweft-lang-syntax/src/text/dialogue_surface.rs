//! Typed lexical surfaces consumed by the attached dialogue-content grammar.
//!
//! This scanner runs inside the document parser over its already accepted
//! source interval.  It retains semantic text plus exact authored ranges and
//! never constructs the legacy dialogue AST or reparses an expression.

use crate::ast::common::TextRange;
use crate::name::{is_identifier_continue, is_identifier_start};

/// One grammar-recognized non-plain-text dialogue surface.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ScannedDialogueSurface {
    range: TextRange,
    kind: ScannedDialogueSurfaceKind,
    point_actions: usize,
    action_arguments: usize,
}

impl ScannedDialogueSurface {
    pub(crate) const fn range(&self) -> TextRange {
        self.range
    }

    pub(crate) const fn end(&self) -> usize {
        self.range.end()
    }

    pub(crate) const fn kind(&self) -> &ScannedDialogueSurfaceKind {
        &self.kind
    }

    pub(crate) const fn point_actions(&self) -> usize {
        self.point_actions
    }

    pub(crate) const fn action_arguments(&self) -> usize {
        self.action_arguments
    }
}

/// Exact semantic family and authored parts of one recognized surface.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ScannedDialogueSurfaceKind {
    Escape {
        marker: TextRange,
        escaped: TextRange,
        value: char,
    },
    Ruby(ScannedDialogueRuby),
    Interpolation {
        open: TextRange,
        payload: TextRange,
        /// A bare path ends at the last identifier, without a closing token.
        close: Option<TextRange>,
    },
    /// A `#` content escape whose head and optional attached body are parsed
    /// by their owning grammars.  The body is deliberately kept out of the
    /// ordinary Pratt head range so its brackets cannot become an index
    /// postfix.
    ContentApplication {
        hash: TextRange,
        head: TextRange,
        callee: ScannedContentApplicationCallee,
        body: Option<ScannedContentApplicationBody>,
    },
}

/// Typed lexical shape of a content-application callee.  The ordinary
/// expression projection remains authoritative for call arity and recovery;
/// this shape only distinguishes an implicit-root path from a qualified path.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ScannedContentApplicationCallee {
    ImplicitRoot(crate::name::SyntaxName),
    Qualified,
    /// Reserved no-parse body grammar; call validity remains Pratt-owned.
    RawLiteral,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ScannedDialogueRuby {
    form: ScannedRubyForm,
    base: ScannedDialogueText,
    ruby: ScannedDialogueText,
}

impl ScannedDialogueRuby {
    pub(crate) const fn base(&self) -> &ScannedDialogueText {
        &self.base
    }

    pub(crate) const fn ruby(&self) -> &ScannedDialogueText {
        &self.ruby
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) enum ScannedRubyForm {
    Natural,
    AsciiExplicit,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ScannedDialogueText {
    decoded: Box<str>,
    range: TextRange,
}

impl ScannedDialogueText {
    fn from_source(source: &str, range: TextRange) -> Option<Self> {
        Some(Self {
            decoded: source.get(range.as_range())?.into(),
            range,
        })
    }

    pub(crate) fn value(&self) -> &str {
        &self.decoded
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ScannedContentApplicationBody {
    open: TextRange,
    content: TextRange,
    close: Option<TextRange>,
}

impl ScannedContentApplicationBody {
    pub(crate) const fn open(self) -> TextRange {
        self.open
    }

    pub(crate) const fn content(self) -> TextRange {
        self.content
    }

    pub(crate) const fn close(self) -> Option<TextRange> {
        self.close
    }

    pub(crate) const fn end(self) -> usize {
        match self.close {
            Some(close) => close.end(),
            None => self.content.end(),
        }
    }
}

/// Scans one typed dialogue surface beginning at `start` without reading past
/// the accepted content boundary `end`.
pub(crate) fn scan_dialogue_surface(
    source: &str,
    start: usize,
    end: usize,
) -> Option<ScannedDialogueSurface> {
    let bounded = source.get(..end)?;
    let tail = bounded.get(start..)?;
    let first = tail.chars().next()?;

    match first {
        '\\' => scan_escape(tail, start),
        '|' => scan_ascii_explicit_ruby(bounded, start),
        '｜' => scan_natural_ruby(bounded, start),
        '#' => scan_hash_escape(bounded, start),
        _ => None,
    }
}

fn scanned(
    range: TextRange,
    kind: ScannedDialogueSurfaceKind,
    point_actions: usize,
    action_arguments: usize,
) -> ScannedDialogueSurface {
    ScannedDialogueSurface {
        range,
        kind,
        point_actions,
        action_arguments,
    }
}

fn scan_escape(tail: &str, start: usize) -> Option<ScannedDialogueSurface> {
    let value = tail['\\'.len_utf8()..].chars().next()?;
    let marker = TextRange::new(start, start + '\\'.len_utf8());
    let escaped = TextRange::new(marker.end(), marker.end() + value.len_utf8());
    Some(scanned(
        TextRange::new(start, escaped.end()),
        ScannedDialogueSurfaceKind::Escape {
            marker,
            escaped,
            value,
        },
        0,
        0,
    ))
}

fn scan_natural_ruby(source: &str, start: usize) -> Option<ScannedDialogueSurface> {
    let after_marker = start + '｜'.len_utf8();
    let tail = source.get(after_marker..)?;
    let open_relative = tail.find('《')?;
    let base_range = TextRange::new(after_marker, after_marker + open_relative);
    (base_range.start() < base_range.end()).then_some(())?;
    let ruby_start = base_range.end() + '《'.len_utf8();
    let ruby_tail = source.get(ruby_start..)?;
    let close_relative = ruby_tail.find('》')?;
    let ruby_range = TextRange::new(ruby_start, ruby_start + close_relative);
    (ruby_range.start() < ruby_range.end()).then_some(())?;
    let end = ruby_range.end() + '》'.len_utf8();
    Some(scanned(
        TextRange::new(start, end),
        ScannedDialogueSurfaceKind::Ruby(ScannedDialogueRuby {
            form: ScannedRubyForm::Natural,
            base: ScannedDialogueText::from_source(source, base_range)?,
            ruby: ScannedDialogueText::from_source(source, ruby_range)?,
        }),
        0,
        0,
    ))
}

fn scan_ascii_explicit_ruby(source: &str, start: usize) -> Option<ScannedDialogueSurface> {
    let base_start = start + "|[".len();
    source.get(start..)?.starts_with("|[").then_some(())?;
    let base_tail = source.get(base_start..)?;
    let base_end = base_start + base_tail.find(']')?;
    (base_start < base_end).then_some(())?;
    let ruby_start = base_end + "](".len();
    source.get(base_end..)?.starts_with("](").then_some(())?;
    let ruby_tail = source.get(ruby_start..)?;
    let ruby_end = ruby_start + ruby_tail.find(')')?;
    (ruby_start < ruby_end).then_some(())?;
    let end = ruby_end + ')'.len_utf8();
    Some(scanned(
        TextRange::new(start, end),
        ScannedDialogueSurfaceKind::Ruby(ScannedDialogueRuby {
            form: ScannedRubyForm::AsciiExplicit,
            base: ScannedDialogueText::from_source(source, TextRange::new(base_start, base_end))?,
            ruby: ScannedDialogueText::from_source(source, TextRange::new(ruby_start, ruby_end))?,
        }),
        0,
        0,
    ))
}

fn scan_hash_escape(source: &str, start: usize) -> Option<ScannedDialogueSurface> {
    let hash_end = start + '#'.len_utf8();
    if source.get(hash_end..)?.starts_with('[') {
        let payload_start = hash_end + '['.len_utf8();
        let close = balanced_close(source, payload_start, '[', ']')?;
        let end = close + ']'.len_utf8();
        return Some(scanned(
            TextRange::new(start, end),
            ScannedDialogueSurfaceKind::Interpolation {
                open: TextRange::new(start, payload_start),
                payload: TextRange::new(payload_start, close),
                close: Some(TextRange::new(close, end)),
            },
            0,
            0,
        ));
    }

    let head = scan_content_expression_head(source, hash_end)?;
    let hash = TextRange::new(start, hash_end);
    let expression = TextRange::new(hash_end, head.end);
    let Some(callee) = head.call else {
        return Some(scanned(
            TextRange::new(start, head.end),
            ScannedDialogueSurfaceKind::Interpolation {
                open: hash,
                payload: expression,
                close: None,
            },
            0,
            0,
        ));
    };
    let body = scan_content_application_body(source, head.end, &callee);
    let end = body.map_or(head.end, ScannedContentApplicationBody::end);
    Some(scanned(
        TextRange::new(start, end),
        ScannedDialogueSurfaceKind::ContentApplication {
            hash,
            head: expression,
            callee,
            body,
        },
        0,
        0,
    ))
}

fn scan_content_application_body(
    source: &str,
    start: usize,
    callee: &ScannedContentApplicationCallee,
) -> Option<ScannedContentApplicationBody> {
    let open_end = start.checked_add('['.len_utf8())?;
    source.get(start..)?.starts_with('[').then_some(())?;
    let close = match callee {
        ScannedContentApplicationCallee::RawLiteral => balanced_close(source, open_end, '[', ']'),
        ScannedContentApplicationCallee::ImplicitRoot(_)
        | ScannedContentApplicationCallee::Qualified => content_bracket_close(source, open_end),
    }
    .and_then(|start| {
        let end = start.checked_add(']'.len_utf8())?;
        Some(TextRange::new(start, end))
    });
    let content_end = close.map_or(source.len(), |close| close.start());
    Some(ScannedContentApplicationBody {
        open: TextRange::new(start, open_end),
        content: TextRange::new(open_end, content_end),
        close,
    })
}

struct ContentExpressionHead {
    end: usize,
    call: Option<ScannedContentApplicationCallee>,
}

fn identifier_end(source: &str, start: usize) -> Option<usize> {
    let identifier = source.get(start..)?;
    let first = identifier
        .chars()
        .next()
        .filter(|&ch| is_identifier_start(ch))?;
    let rest = &identifier[first.len_utf8()..];
    Some(source.len() - rest.trim_start_matches(is_identifier_continue).len())
}

/// Finds the deterministic lexical boundary handed to the ordinary Pratt
/// parser for a `#` escape. All heads use the same expression boundary rule;
/// the reserved raw callee retains its distinct no-parse body grammar.
fn scan_content_expression_head(source: &str, start: usize) -> Option<ContentExpressionHead> {
    let first_end = identifier_end(source, start)?;
    let mut cursor = first_end;
    loop {
        let rest = source.get(cursor..)?;
        let Some(segment) = rest.strip_prefix('.').or_else(|| rest.strip_prefix("::")) else {
            break;
        };
        let Some(end) = identifier_end(source, source.len() - segment.len()) else {
            break;
        };
        cursor = end;
    }

    // Only consume horizontal whitespace if it belongs to a call. In particular
    // a following point action or a new dialogue line owns its own separator.
    let arguments = source
        .get(cursor..)?
        .trim_start_matches(|ch: char| ch.is_whitespace() && !matches!(ch, '\n' | '\r'));
    let Some(payload) = arguments.strip_prefix('(') else {
        return Some(ContentExpressionHead {
            end: cursor,
            call: None,
        });
    };
    let end = balanced_close(source, source.len() - payload.len(), '(', ')')
        .map_or(source.len(), |close| close + ')'.len_utf8());
    let qualified = cursor != first_end;
    let callee = if qualified {
        ScannedContentApplicationCallee::Qualified
    } else if source.get(start..first_end)? == "raw" {
        ScannedContentApplicationCallee::RawLiteral
    } else {
        ScannedContentApplicationCallee::ImplicitRoot(
            crate::name::SyntaxName::try_new(source.get(start..first_end)?).ok()?,
        )
    };
    Some(ContentExpressionHead {
        end,
        call: Some(callee),
    })
}

/// Ordinary expression strings use double quotes; an apostrophe introduces
/// a lifetime and must not hide an expression's closing delimiter.
fn balanced_close(source: &str, start: usize, open: char, close: char) -> Option<usize> {
    let mut depth = 1_u32;
    let mut quote = None;
    let mut escaped = false;
    for (relative, character) in source.get(start..)?.char_indices() {
        if let Some(active) = quote {
            if escaped {
                escaped = false;
            } else if character == '\\' {
                escaped = true;
            } else if character == active {
                quote = None;
            }
            continue;
        }
        if character == '"' {
            quote = Some(character);
            continue;
        }
        if character == open {
            depth = depth.checked_add(1)?;
        } else if character == close {
            depth = depth.checked_sub(1)?;
            if depth == 0 {
                return Some(start + relative);
            }
        }
    }
    None
}

#[derive(Clone, Copy)]
enum ContentBracketRegion {
    Content,
    PointHead,
}

/// Content apostrophes are text. Nested point heads own quoted argument values,
/// while hash heads and interpolations own ordinary expression delimiters.
/// The explicit region stack keeps deeply nested bodies off the Rust stack.
fn content_bracket_close(source: &str, start: usize) -> Option<usize> {
    let mut regions = vec![ContentBracketRegion::Content];
    let mut cursor = start;
    let mut quote = None;
    let mut escaped = false;
    while let Some(character) = source.get(cursor..)?.chars().next() {
        let width = character.len_utf8();
        if escaped {
            escaped = false;
            cursor += width;
            continue;
        }
        if character == '\\' {
            escaped = true;
            cursor += width;
            continue;
        }
        if let Some(active) = quote {
            if character == active {
                quote = None;
            }
            cursor += width;
            continue;
        }
        match (regions.last()?, character) {
            (ContentBracketRegion::Content, '"') => quote = Some(character),
            (ContentBracketRegion::PointHead, '"' | '\'') => quote = Some(character),
            (_, '[') => regions.push(ContentBracketRegion::PointHead),
            (_, ']') => {
                regions.pop();
                if regions.is_empty() {
                    return Some(cursor);
                }
            }
            (ContentBracketRegion::Content, '#') => {
                let after_hash = cursor.checked_add(width)?;
                if source.get(after_hash..)?.starts_with('[') {
                    cursor = balanced_close(source, after_hash + 1, '[', ']')?.checked_add(1)?;
                    continue;
                }
                if let Some(head) = scan_content_expression_head(source, after_hash) {
                    cursor = head.end;
                    if let Some(callee) = head.call
                        && source.get(cursor..)?.starts_with('[')
                    {
                        if matches!(callee, ScannedContentApplicationCallee::RawLiteral) {
                            cursor =
                                balanced_close(source, cursor + 1, '[', ']')?.checked_add(1)?;
                            continue;
                        }
                        regions.push(ContentBracketRegion::Content);
                        cursor += 1;
                    }
                    continue;
                }
            }
            _ => {}
        }
        cursor += width;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{ScannedDialogueSurfaceKind, scan_dialogue_surface};
    use crate::ast::common::TextRange;

    #[test]
    fn content_boundaries_distinguish_text_expression_and_point_head_quotes() {
        for source in [
            "#wrap()[O'K]tail",
            "#wrap()[\"O'K\"]tail",
            "#wrap()[\"]\"]tail",
            "#wrap('scope)[O'K]tail",
            "#wrap()[#nested()[O'K] #[\"a]b\"] [signal note='a]b'] \\[text\\]]tail",
            "#raw()[a[b[c]d]e]tail",
            "#raw()[O'K #unfinished(]tail",
            "#wrap()[#raw()[O'K #unfinished(]]tail",
        ] {
            let expected_end = source.len() - "tail".len();
            let surface = scan_dialogue_surface(source, 0, source.len()).expect(source);
            assert_eq!(surface.end(), expected_end, "{source}");
            let ScannedDialogueSurfaceKind::ContentApplication { body, .. } = surface.kind() else {
                panic!("content application")
            };
            let body = body.expect("body");
            assert_eq!(
                body.close(),
                Some(TextRange::new(expected_end - 1, expected_end))
            );
        }
    }

    #[test]
    fn hash_interpolation_lifetime_does_not_hide_its_close() {
        let source = "#['scope]tail";
        let surface = scan_dialogue_surface(source, 0, source.len()).unwrap();
        assert_eq!(surface.end(), source.len() - "tail".len());
        assert!(matches!(
            surface.kind(),
            ScannedDialogueSurfaceKind::Interpolation { .. }
        ));
    }

    #[test]
    fn content_boundary_scan_is_iterative_for_deep_hash_bodies() {
        let depth = 20_000;
        let source = format!("{}O'K{}tail", "#wrap()[".repeat(depth), "]".repeat(depth));
        let surface = scan_dialogue_surface(&source, 0, source.len()).unwrap();
        assert_eq!(surface.end(), source.len() - "tail".len());
    }

    #[test]
    fn scans_retained_surfaces_and_canonical_content_calls() {
        for (source, expected) in [
            ("\\[", "escape"),
            ("｜漢字《かんじ》", "ruby"),
            ("|[base](ruby)", "ruby"),
            ("#[actor.name]", "interpolation"),
            ("#name", "interpolation"),
            ("#call(args)[#nested()[text]]", "content_application"),
        ] {
            let surface = scan_dialogue_surface(source, 0, source.len()).expect(source);
            assert_eq!(surface.range(), TextRange::new(0, source.len()), "{source}");
            match expected {
                "escape" => assert!(matches!(
                    surface.kind(),
                    ScannedDialogueSurfaceKind::Escape { value: '[', .. }
                )),
                "ruby" => assert!(matches!(
                    surface.kind(),
                    ScannedDialogueSurfaceKind::Ruby(_)
                )),
                "interpolation" => assert!(matches!(
                    surface.kind(),
                    ScannedDialogueSurfaceKind::Interpolation { .. }
                )),
                "content_application" => assert!(matches!(
                    surface.kind(),
                    ScannedDialogueSurfaceKind::ContentApplication { .. }
                )),
                _ => panic!("unexpected expected surface `{expected}`"),
            }
        }
    }

    #[test]
    fn shorthand_consumes_complete_identifiers_but_never_following_text_or_actions() {
        for (head, tail) in [
            ("#name", "。[p]"),
            ("#name", "."),
            ("#name", " [p]"),
            ("#名前", "　[p]"),
            ("#名前", "\n(text)"),
            ("#名前さん", "、"),
            ("#profile.display_name", "[p]"),
            ("#module::value", "!"),
            ("#name", ". [p]"),
        ] {
            let source = format!("「{head}{tail}");
            let start = "「".len();
            let surface = scan_dialogue_surface(&source, start, source.len()).expect(&source);
            let ScannedDialogueSurfaceKind::Interpolation {
                payload,
                close: None,
                ..
            } = surface.kind()
            else {
                panic!("expected a shorthand interpolation for {source}");
            };
            assert_eq!(&source[payload.as_range()], &head[1..]);
            assert_eq!(&source[surface.end()..], tail);
        }
    }

    #[test]
    fn raw_is_retained_only_as_the_canonical_hash_call_body() {
        let source = "#raw()[a[b]c]";
        let surface = scan_dialogue_surface(source, 0, source.len()).expect("raw call");
        let ScannedDialogueSurfaceKind::ContentApplication { head, body, .. } = surface.kind()
        else {
            panic!("raw content application surface");
        };
        assert_eq!(*head, TextRange::new(1, 6));
        let body = body.expect("raw body");
        assert_eq!(body.content(), TextRange::new(7, 12));
        assert_eq!(body.close(), Some(TextRange::new(12, 13)));
    }

    #[test]
    fn spaced_raw_and_non_raw_heads_have_distinct_typed_shapes() {
        let raw_source = "#raw ()[a[b]]";
        let raw = scan_dialogue_surface(raw_source, 0, raw_source.len()).expect("spaced raw");
        let ordinary_source = "#object ()[#[value]]";
        let ordinary =
            scan_dialogue_surface(ordinary_source, 0, ordinary_source.len()).expect("ordinary");
        let ScannedDialogueSurfaceKind::ContentApplication { head, .. } = raw.kind() else {
            panic!("raw surface");
        };
        assert_eq!(*head, TextRange::new(1, 7));
        let ScannedDialogueSurfaceKind::ContentApplication { callee, .. } = ordinary.kind() else {
            panic!("ordinary surface");
        };
        assert!(matches!(
            callee,
            super::ScannedContentApplicationCallee::ImplicitRoot(_)
        ));
    }
}
