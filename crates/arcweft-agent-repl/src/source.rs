use std::{fmt::Write as _, sync::Arc};

use arcweft_lang_syntax::{
    incremental::{ParseStatus, ParsedSource, SyntaxDatabase},
    parser::{
        FragmentKind, FunctionBodyShape, ParseCompletion, ParseOptions, UnboundFragment,
        parse_expression_fragment, parse_function_body_fragment,
    },
};
use arcweft_source::{
    SourceDocument, SourceDocumentId, SourceName, SourceRange, identity::SourceSnapshotId,
};

use crate::cell::{ReplCellId, ReplCellInput, ReplCellKind};
use crate::error::{ReplParseCoordinateSpace, ReplTransactionError, ReplTransactionPhase};
use crate::hash::stable_hash;

/// One cell parsed against the exact current live binding prelude. Parsing
/// does not execute the body or advance the session's next cell ID.
pub struct ParsedReplCell {
    pub(crate) id: ReplCellId,
    pub(crate) kind: ReplCellKind,
    pub(crate) ends_in_return: bool,
    pub(crate) source: String,
    pub(crate) source_hash: String,
    pub(crate) synthetic_source_hash: String,
    pub(crate) synthetic_entry_id: String,
    pub(crate) synthetic_controller_name: String,
    pub(crate) source_map: crate::diagnostics::ReplSourceMapping,
    pub(crate) parsed_source: ParsedSource,
}

/// An attached node inside the submitted cell. Parent indices refer to
/// the same preorder list, never to the generated controller.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReplSyntaxNode {
    pub parent: Option<usize>,
    pub kind: arcweft_lang_syntax::grammar::SyntaxKind,
    pub span: arcweft_source::SourceSpan,
}

impl ParsedReplCell {
    #[must_use]
    pub const fn kind(&self) -> ReplCellKind {
        self.kind
    }

    /// Omit the synthetic controller and live binding prelude. Each retained
    /// node is validated against the exact input document.
    pub fn syntax_nodes(&self) -> Result<Vec<ReplSyntaxNode>, crate::AgentSourceProjectionError> {
        let mut ancestors = Vec::new();
        let mut nodes = Vec::new();
        let input = self.source_map.range();
        for (depth, node) in self.parsed_source.syntax_outline() {
            ancestors.truncate(depth);
            let range = node.range();
            let within = input.start() <= range.start()
                && range.end() <= input.end()
                && range.start() != range.end();
            let parent = ancestors.last().copied().flatten();
            let index = if within {
                nodes.push(ReplSyntaxNode {
                    parent,
                    kind: node.kind(),
                    span: self.source_map.input_span(&node.source_span())?,
                });
                Some(nodes.len() - 1)
            } else {
                parent
            };
            ancestors.push(index);
        }
        Ok(nodes)
    }
}

struct SyntheticCellSource {
    text: String,
    cell_range: SourceRange,
}

pub(crate) fn classify_repl_cell(
    id: ReplCellId,
    input: &ReplCellInput,
    live_binding_prelude: &str,
) -> Result<ParsedReplCell, ReplTransactionError> {
    let source = input.source_text().to_owned();
    if let Some(command) = source
        .trim()
        .strip_prefix(':')
        .and_then(|rest| rest.split_whitespace().next())
    {
        return Err(ReplTransactionError::CommandInputDelegated {
            command: format!(":{command}"),
        });
    }

    let synthetic_entry_id = format!("entry.agent.repl.cell_{}", id.as_u64());
    let synthetic_controller_name = format!("repl_cell_{}", id.as_u64());
    // The generated entry and success tail must never supply missing user input.
    let (kind, ends_in_return) = classify_input(id, input)?;
    let synthetic = cell_source(
        kind,
        &synthetic_entry_id,
        &synthetic_controller_name,
        &source,
        live_binding_prelude,
        ends_in_return,
    );
    let parsed = parse_document(id, kind.as_str(), &synthetic.text)?;
    require_ready(&parsed, ReplParseCoordinateSpace::SyntheticSourceUtf8Bytes)?;

    let synthetic_source_hash =
        stable_hash("repl.cell.synthetic-source", synthetic.text.as_bytes());
    let source_map = crate::diagnostics::ReplSourceMapping::new(
        Arc::clone(parsed.document_lease()),
        cell_document(id, "input", &source)?,
        synthetic.cell_range,
    )?;
    Ok(ParsedReplCell {
        id,
        kind,
        ends_in_return,
        source_hash: stable_hash("repl.cell.source", source.as_bytes()),
        synthetic_source_hash,
        source,
        synthetic_entry_id,
        synthetic_controller_name,
        source_map,
        parsed_source: parsed,
    })
}

fn classify_input(
    id: ReplCellId,
    input: &ReplCellInput,
) -> Result<(ReplCellKind, bool), ReplTransactionError> {
    let source = input.source_text();
    let options = ParseOptions::default();
    match input.expected_kind() {
        Some(ReplCellKind::Item) => {
            require_items(id, source)?;
            Ok((ReplCellKind::Item, false))
        }
        Some(ReplCellKind::Expression) => {
            require_complete(id, &parse_expression_fragment(source, options))?;
            Ok((ReplCellKind::Expression, false))
        }
        expected => {
            let body = parse_function_body_fragment(source, options);
            if expected.is_none() && body.completion() != &ParseCompletion::Complete {
                match require_items(id, source) {
                    Ok(()) => return Ok((ReplCellKind::Item, false)),
                    Err(
                        ReplTransactionError::AttachedParse { .. }
                        | ReplTransactionError::InvalidInput,
                    ) => {}
                    Err(error) => return Err(error),
                }
            }
            require_complete(id, &body)?;
            let shape = body.shape().ok_or(ReplTransactionError::InvalidInput)?;
            let kind = match (expected, shape) {
                (None, FunctionBodyShape::Expression) => ReplCellKind::Expression,
                _ => ReplCellKind::Statement,
            };
            Ok((kind, shape == FunctionBodyShape::EndsInReturn))
        }
    }
}

fn require_items(id: ReplCellId, source: &str) -> Result<(), ReplTransactionError> {
    let input = parse_document(id, "input", source)?;
    require_ready(&input, ReplParseCoordinateSpace::SourceUtf8Bytes)?;
    if input
        .items()
        .map_err(|error| classify_error(&error))?
        .is_empty()
    {
        return Err(ReplTransactionError::InvalidInput);
    }
    Ok(())
}

fn require_complete<K: FragmentKind>(
    id: ReplCellId,
    fragment: &UnboundFragment<K>,
) -> Result<(), ReplTransactionError> {
    if fragment.completion() == &ParseCompletion::Complete && fragment.diagnostics().is_empty() {
        return Ok(());
    }
    let document = cell_document(id, "input", fragment.text())?;
    let diagnostics = fragment
        .diagnostics_for(&document)
        .map_err(|error| classify_error(&error))?;
    if let ParseCompletion::Incomplete { expected } = fragment.completion() {
        return Err(ReplTransactionError::Incomplete {
            expected: expected.clone(),
            diagnostics,
        });
    }
    if diagnostics.is_empty() {
        return Err(ReplTransactionError::InvalidInput);
    }
    Err(ReplTransactionError::AttachedParse {
        diagnostics,
        coordinate_space: ReplParseCoordinateSpace::SourceUtf8Bytes,
    })
}

pub(crate) fn cell_document(
    id: ReplCellId,
    kind: &str,
    text: &str,
) -> Result<SourceDocument, ReplTransactionError> {
    let source_hash = stable_hash("repl.synthetic.document", text.as_bytes());
    let name = SourceName::path(format!("repl/{kind}/cell-{}.arcw", id.as_u64()));
    let document_id = SourceDocumentId::try_new(format!(
        "arcweft-repl://cell/{}/{kind}/{source_hash}",
        id.as_u64()
    ))
    .map_err(|error| classify_error(&error))?;
    SourceDocument::try_new(document_id, name, text).map_err(|error| classify_error(&error))
}

fn parse_document(
    id: ReplCellId,
    name: &str,
    text: &str,
) -> Result<ParsedSource, ReplTransactionError> {
    let document = Arc::new(cell_document(id, name, text)?);
    let mut syntax = SyntaxDatabase::try_new().map_err(|error| classify_error(&error))?;
    syntax
        .parse_initial(
            SourceSnapshotId::initial(document.display_name().clone()),
            document,
            ParseOptions::default(),
        )
        .map_err(|error| classify_error(&error))
}

fn require_ready(
    parsed: &ParsedSource,
    coordinate_space: ReplParseCoordinateSpace,
) -> Result<(), ReplTransactionError> {
    if !parsed.diagnostics().is_empty() {
        return Err(ReplTransactionError::AttachedParse {
            diagnostics: parsed.diagnostics().to_vec(),
            coordinate_space,
        });
    }
    if parsed.status() == ParseStatus::Recovered {
        return Err(ReplTransactionError::InvalidInput);
    }
    Ok(())
}

fn classify_error(error: &impl ToString) -> ReplTransactionError {
    ReplTransactionError::Compile {
        phase: ReplTransactionPhase::ClassifyParse,
        message: error.to_string(),
    }
}

fn cell_source(
    kind: ReplCellKind,
    synthetic_entry_id: &str,
    synthetic_controller_name: &str,
    input: &str,
    live_binding_prelude: &str,
    ends_in_return: bool,
) -> SyntheticCellSource {
    let mut text = String::new();
    if kind == ReplCellKind::Item {
        text.push_str(input);
        text.push_str("\n\n");
    }
    start_controller(&mut text, synthetic_controller_name);
    if !live_binding_prelude.is_empty() {
        text.push_str(live_binding_prelude);
        text.push('\n');
    }
    let cell_range = if kind == ReplCellKind::Item {
        SourceRange::new(0, input.len())
    } else {
        append_body_cell(&mut text, kind, input)
    };
    finish_controller(
        &mut text,
        synthetic_controller_name,
        synthetic_entry_id,
        ends_in_return,
    );
    SyntheticCellSource { text, cell_range }
}

fn start_controller(text: &mut String, name: &str) {
    write!(text,
        "fn {name}() -> Result<Unit, AgentError>\neffects {{ agent.observe, agent.act.semantic, agent.act.physical, agent.wait, agent.capture, agent.resource.read, debug.read, debug.record, rag.query }}\n{{\n"
    ).expect("writing to String cannot fail");
}

fn append_body_cell(text: &mut String, kind: ReplCellKind, input: &str) -> SourceRange {
    if kind == ReplCellKind::Expression {
        text.push_str("    let _ = ");
    }
    // Indenting or normalizing the input would change multiline literals
    // and invalidate attached byte offsets.
    let start = text.len();
    text.push_str(input);
    let range = SourceRange::new(start, text.len());
    text.push('\n');
    range
}

fn finish_controller(text: &mut String, name: &str, entry: &str, ends_in_return: bool) {
    if !ends_in_return {
        text.push_str("    Ok(())\n");
    }
    write!(
        text,
        "}}\n\nentry agent @{entry} {{\n    controller = {name}\n}}\n"
    )
    .expect("writing to String cannot fail");
}

pub(crate) fn saved_source(cells: &[crate::ReplCellRecord]) -> String {
    let executed = cells
        .iter()
        .filter(|cell| cell.execution.status == crate::ReplCellExecutionStatus::Executed);
    let mut text = String::new();
    for item in executed
        .clone()
        .filter(|cell| cell.kind == ReplCellKind::Item)
    {
        text.push_str(&item.source);
        text.push_str("\n\n");
    }
    let name = "repl_saved";
    start_controller(&mut text, name);
    let mut ends_in_return = false;
    for cell in executed.filter(|cell| cell.kind != ReplCellKind::Item) {
        append_body_cell(&mut text, cell.kind, &cell.source);
        ends_in_return = cell.ends_in_return;
    }
    finish_controller(&mut text, name, "entry.agent.main", ends_in_return);
    text
}

#[cfg(test)]
mod tests {
    use crate::cell::{ReplCellId, ReplCellInput, ReplCellKind};
    use crate::error::{ReplParseCoordinateSpace, ReplTransactionError};

    use super::classify_repl_cell;

    #[test]
    fn accepted_cell_retains_the_exact_synthetic_parse_lease() {
        let cell = classify_repl_cell(
            ReplCellId::new(1),
            &ReplCellInput::statement("let observed = try observe(@flow.opening)"),
            "",
        )
        .expect("statement candidate parses once");
        assert_eq!(cell.kind, ReplCellKind::Statement);
        assert_eq!(
            cell.parsed_source.document().text(),
            cell.parsed_source.source()
        );
        assert_eq!(
            cell.parsed_source.source_snapshot_id().name(),
            cell.parsed_source.document().display_name()
        );
    }

    #[test]
    fn ordinary_function_item_uses_a_whole_synthetic_document() {
        let cell = classify_repl_cell(
            ReplCellId::new(1),
            &ReplCellInput::item("fn helper(value: i64) -> i64 { value + 1 }"),
            "",
        )
        .expect("ordinary item parses as a whole document");
        assert_eq!(cell.kind, ReplCellKind::Item);
        assert_eq!(
            &cell.parsed_source.source()[cell.source_map.range().as_range()],
            "fn helper(value: i64) -> i64 { value + 1 }"
        );
    }

    #[test]
    fn rejected_expression_keeps_input_coordinates_and_a_working_edit() {
        let source = "/* 前 */ 10%3";
        let id = ReplCellId::new(7);
        let Err(error) = classify_repl_cell(id, &ReplCellInput::expression(source), "") else {
            panic!("a percentage unit adjacent to another number must be rejected");
        };
        let json = crate::command::repl_transaction_error_json(&error);
        let issue = json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .find(|issue| issue["code"] == "syntax.expression.percent_suffix")
            .unwrap();
        let edit = &issue["recovery"][0]["edits"][0];
        assert_eq!(edit["range"], issue["range"]);
        assert_eq!(edit["range"]["coordinate_space"], "source_utf8_bytes");
        let mut fixed = source.to_owned();
        let start = usize::try_from(edit["range"]["start"].as_u64().unwrap()).unwrap();
        let end = usize::try_from(edit["range"]["end"].as_u64().unwrap()).unwrap();
        fixed.replace_range(start..end, edit["replacement"].as_str().unwrap());
        assert_eq!(fixed, "/* 前 */ 10 % 3");
        let accepted = classify_repl_cell(id, &ReplCellInput::expression(fixed), "").unwrap();
        assert_eq!(accepted.kind, ReplCellKind::Expression);
    }

    #[test]
    fn rejected_item_is_diagnosed_before_the_controller_is_appended() {
        let source = "\n  pub view Card() {\n    export part タイトル heading\n    Panel()\n}\n  ";
        let Err(error) = classify_repl_cell(ReplCellId::new(1), &ReplCellInput::item(source), "")
        else {
            panic!("malformed View export must fail classification");
        };
        let ReplTransactionError::AttachedParse {
            diagnostics,
            coordinate_space,
        } = error
        else {
            panic!("classification must retain attached parser diagnostics");
        };
        assert_eq!(coordinate_space, ReplParseCoordinateSpace::SourceUtf8Bytes);
        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| { diagnostic.code() == "view::export_part_missing_as" })
        );
    }
}
