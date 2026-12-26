//! Read-only projections of the session's cell parser and compiler.

use arcweft_agent_repl::{
    ReplCellInput, ReplCellKind, ReplSession, ReplTransactionError,
    command::{
        ReplCommandDiagnostic, ReplCommandDiagnosticCode, ReplCommandId,
        repl_transaction_error_json,
    },
};
use arcweft_tooling::agent_repl::{
    AgentReplCellClassification, AgentReplCellCompletionKind, AgentReplFragmentKind,
    agent_repl_classify_cell,
};
use serde_json::{Value, json};

use super::super::repl_command_bridge::transaction_message;
use super::types::{
    CliInspectionCommand, CliInspectionKind, CliReplCommandEvidence, CliReplCommandResult,
};

fn complete(kind: ReplCellKind) -> AgentReplCellClassification {
    AgentReplCellClassification::complete(match kind {
        ReplCellKind::Item => AgentReplFragmentKind::Items,
        ReplCellKind::Statement => AgentReplFragmentKind::Statements,
        ReplCellKind::Expression => AgentReplFragmentKind::Expression,
    })
}

pub(super) fn classify(source: &str, session: Option<&ReplSession>) -> Value {
    let report = agent_repl_classify_cell(source);
    // A standalone fragment has no item owner. Only an accepted document
    // can establish that this input is a complete item.
    if report.completion.kind != AgentReplCellCompletionKind::Complete
        && let Some(session) = session
        && let Ok(parsed) = session.parse_cell(&ReplCellInput::item(source))
    {
        return json!(complete(parsed.kind()));
    }
    json!(report)
}

impl CliInspectionCommand {
    pub(super) fn inspect(
        self,
        id: ReplCommandId,
        session: Option<&ReplSession>,
    ) -> CliReplCommandResult {
        let name = self.kind.name();
        let Some(session) = session else {
            return CliReplCommandResult::error(
                id,
                name,
                CliReplCommandEvidence::Empty,
                ReplCommandDiagnostic::error(
                    ReplCommandDiagnosticCode::SessionError,
                    "no active REPL session",
                )
                .with_field(name),
            );
        };
        let result = self.project(session);
        let evidence = |value| CliReplCommandEvidence::Inspection {
            kind: self.kind,
            source: self.source,
            value,
        };
        match result {
            Ok(Some(value)) => CliReplCommandResult::ok(id, name, evidence(value)),
            Ok(None) => CliReplCommandResult::error(
                id,
                name,
                CliReplCommandEvidence::Empty,
                ReplCommandDiagnostic::error(
                    ReplCommandDiagnosticCode::MissingEvidence,
                    "the submitted expression has no value type",
                )
                .with_field(name),
            ),
            Err(error) => CliReplCommandResult::rejected(
                id,
                name,
                evidence(json!({ "transaction_error": repl_transaction_error_json(&error) })),
                ReplCommandDiagnostic::error(
                    ReplCommandDiagnosticCode::SessionError,
                    transaction_message(&error),
                )
                .with_field(name),
            ),
        }
    }

    fn project(&self, session: &ReplSession) -> Result<Option<Value>, ReplTransactionError> {
        let source = self.source.as_str();
        let inspected = match self.kind {
            CliInspectionKind::Ast => {
                let parsed = session.parse_cell(&ReplCellInput::source(source))?;
                let nodes = parsed
                    .syntax_nodes()?
                    .into_iter()
                    .map(|node| {
                        json!({
                            "kind": node.kind.name(),
                            "parent": node.parent,
                            "span": node.span,
                        })
                    })
                    .collect::<Vec<_>>();
                return Ok(Some(
                    json!({ "parse": complete(parsed.kind()), "ast": nodes }),
                ));
            }
            CliInspectionKind::Type => {
                let inspected = session.inspect_cell(&ReplCellInput::expression(source))?;
                return Ok(inspected.expression_type().map(|ty| {
                    json!({
                        "type": ty.to_string(), "parse": complete(inspected.kind()),
                    })
                }));
            }
            CliInspectionKind::Hir | CliInspectionKind::Bytecode => {
                session.inspect_cell(&ReplCellInput::source(source))?
            }
        };
        let parse = complete(inspected.kind());
        let compiled = inspected.artifact();
        if self.kind == CliInspectionKind::Hir {
            return Ok(Some(json!({
                "parse": parse,
                "hir": agent_repl_format_hir_project(compiled.analysis.hir_project()),
            })));
        }
        let product = compiled.bundle.product_awbc();
        let program = product.program();
        let stats = arcweft_runtime_plan::awbc_lower::AwbcLowerStats::from_program(program);
        Ok(Some(json!({
            "parse": parse,
            "entry_id": compiled.manifest.entry_id.as_str(),
            "controller_id": compiled.manifest.controller_id.as_str(),
            "entries": &program.entries,
            "stats": {
                "flows": stats.flow_bindings,
                "instructions": stats.instructions,
                "line_task_groups": stats.line_task_groups,
                "stream_plans": stats.stream_plans,
            },
            "program": format!("{program:#?}"),
        })))
    }
}

fn agent_repl_format_hir_project(project: &arcweft_lang_hir::project::HirProject) -> String {
    use std::fmt::Write as _;

    let mut output = String::new();
    writeln!(
        output,
        "package={:?} database={:?}",
        project.package(),
        project.database_id()
    )
    .expect("writing REPL HIR metadata to a String cannot fail");
    let view = project.view();
    for item in view.items() {
        writeln!(
            output,
            "\nmodule={} item={:?}\n{:#?}",
            item.module_path(),
            item.id(),
            item.item()
        )
        .expect("writing REPL HIR item to a String cannot fail");
    }
    output
}
