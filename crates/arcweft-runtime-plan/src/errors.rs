//! Diagnostics emitted while lowering final HIR into core runtime plans.

use arcweft_source::{Diagnostic, DiagnosticSeverity};
use thiserror::Error;

/// Error produced while projecting accepted final HIR into an executable runtime plan.
#[derive(Clone, Debug, Eq, Error, PartialEq)]
#[error("{message}")]
pub struct RuntimePlanLowerError {
    code: &'static str,
    message: String,
}

impl RuntimePlanLowerError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            code: "compiler.runtime_plan_lower",
            message: message.into(),
        }
    }

    pub(crate) fn missing_entry(owner: arcweft_lang_hir::identity::ItemId) -> Self {
        Self {
            code: "compiler.entry.missing_runtime_input",
            message: format!(
                "final-HIR Entry item {owner:?} is absent from the checked runtime Entry input"
            ),
        }
    }

    pub(crate) fn include_requires_inputs(identity: &arcweft_core::plan::FlowRuntimeId) -> Self {
        Self {
            code: "compiler.flow.include_requires_inputs",
            message: format!("Include cannot invoke Flow {identity} because it requires inputs"),
        }
    }

    /// Human-readable runtime lowering diagnostic.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// Builds the shared diagnostic representation for compiler, CLI, LSP, and Agent surfaces.
    pub fn diagnostic(&self) -> Diagnostic {
        Diagnostic::new(DiagnosticSeverity::Error, self.message.clone()).with_code(self.code)
    }
}
