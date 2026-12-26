//! Shared presentation for typed runtime assertion failures.

use std::sync::Arc;

use arcweft_core::effect::{RuntimeAssertionFailure, RuntimeAssertionGuardId};
use arcweft_runtime_plan::assertion_identity::{RuntimeAssertionFault, RuntimeAssertionMode};
use arcweft_source::{Diagnostic, DiagnosticLabel, DiagnosticSeverity, SourceSpan};
use serde::{Serialize, Serializer, ser::SerializeMap};

/// Stable diagnostic code for every runtime assertion failure.
pub const RUNTIME_ASSERTION_FAILED_CODE: &str = "runtime.assertion_failed";

/// Typed identity available to a runtime assertion diagnostic.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum RuntimeAssertionDiagnosticIdentity {
    /// Exact identity projected through a matching fresh-session inventory.
    Session {
        mode: RuntimeAssertionMode,
        condition_index: u8,
    },
    /// Only persisted core/source-map evidence was available.
    PersistedOnly,
}

/// One source label in a runtime diagnostic.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeDiagnosticLabel {
    span: SourceSpan,
    message: Arc<str>,
}

impl RuntimeDiagnosticLabel {
    fn new(span: SourceSpan, message: impl Into<Arc<str>>) -> Self {
        Self {
            span,
            message: message.into(),
        }
    }

    pub const fn span(&self) -> &SourceSpan {
        &self.span
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

/// Adapter-neutral runtime assertion diagnostic.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeAssertionDiagnostic {
    guard: RuntimeAssertionGuardId,
    message: String,
    primary: Option<RuntimeDiagnosticLabel>,
    secondary: Box<[RuntimeDiagnosticLabel]>,
    identity: RuntimeAssertionDiagnosticIdentity,
}

impl RuntimeAssertionDiagnostic {
    fn new(
        guard: RuntimeAssertionGuardId,
        message: String,
        primary: Option<RuntimeDiagnosticLabel>,
        secondary: impl Into<Box<[RuntimeDiagnosticLabel]>>,
        identity: RuntimeAssertionDiagnosticIdentity,
    ) -> Self {
        Self {
            guard,
            message,
            primary,
            secondary: secondary.into(),
            identity,
        }
    }

    pub const fn guard(&self) -> RuntimeAssertionGuardId {
        self.guard
    }

    pub const fn code(&self) -> &'static str {
        RUNTIME_ASSERTION_FAILED_CODE
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    pub const fn primary(&self) -> Option<&RuntimeDiagnosticLabel> {
        self.primary.as_ref()
    }

    pub fn secondary(&self) -> &[RuntimeDiagnosticLabel] {
        &self.secondary
    }

    pub const fn identity(&self) -> &RuntimeAssertionDiagnosticIdentity {
        &self.identity
    }

    /// Moves all labels to another validated source coordinate space.
    /// A rejected span discards the partial projection.
    pub fn try_map_spans<E>(
        mut self,
        mut project: impl FnMut(&SourceSpan) -> Result<SourceSpan, E>,
    ) -> Result<Self, E> {
        for label in self.primary.iter_mut().chain(&mut self.secondary) {
            label.span = project(&label.span)?;
        }
        Ok(self)
    }

    /// Projects the shared runtime model into the existing source-diagnostic
    /// boundary consumed by CLI, LSP, Agent, and debug adapters.
    ///
    /// Session-only HIR identifiers remain in this in-memory object; the
    /// returned diagnostic contains only the stable code, message, and exact
    /// source spans already admitted by the projection path.
    pub fn to_source_diagnostic(&self) -> Diagnostic {
        let mut diagnostic = Diagnostic::new(DiagnosticSeverity::Error, self.message.clone())
            .with_code(RUNTIME_ASSERTION_FAILED_CODE);
        if let Some(primary) = &self.primary {
            diagnostic = diagnostic.with_label(DiagnosticLabel::primary(
                primary.span.clone(),
                Some(primary.message.to_string()),
            ));
        }
        for secondary in &self.secondary {
            diagnostic = diagnostic.with_label(DiagnosticLabel::secondary(
                secondary.span.clone(),
                Some(secondary.message.to_string()),
            ));
        }
        diagnostic
    }
}

// Protocol-facing spans identify the exact revision without publishing a
// local path. The diagnostic's source and debug projections retain their own
// labels and document identities.
impl Serialize for RuntimeDiagnosticLabel {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(4))?;
        map.serialize_entry("source_revision", &self.span.source().revision().to_hex())?;
        map.serialize_entry("coordinate_space", "source_utf8_bytes")?;
        map.serialize_entry("start", &self.span.range().start())?;
        map.serialize_entry("end", &self.span.range().end())?;
        map.end()
    }
}

impl Serialize for RuntimeAssertionDiagnostic {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("guard", &self.guard)?;
        map.serialize_entry("code", self.code())?;
        map.serialize_entry("message", self.message())?;
        match self.identity {
            RuntimeAssertionDiagnosticIdentity::Session {
                mode,
                condition_index,
            } => {
                map.serialize_entry("identity", "session")?;
                map.serialize_entry("mode", mode.as_str())?;
                map.serialize_entry("condition_index", &condition_index)?;
            }
            RuntimeAssertionDiagnosticIdentity::PersistedOnly => {
                map.serialize_entry("identity", "persisted_only")?;
            }
        }
        map.serialize_entry("primary", &self.primary)?;
        map.serialize_entry("secondary", &self.secondary)?;
        map.end()
    }
}

/// Projects an exact fresh-session fault without parsing runtime strings.
pub fn project_runtime_assertion_fault(
    fault: &RuntimeAssertionFault,
) -> RuntimeAssertionDiagnostic {
    let condition = fault.identity().condition().get();
    let message = materialized_failure_message(fault.observed().message(), condition);
    let primary = RuntimeDiagnosticLabel::new(
        fault.identity().span().clone(),
        Arc::<str>::from(fault.presentation().condition_label()),
    );
    let secondary = RuntimeDiagnosticLabel::new(
        fault.presentation().statement_span().clone(),
        Arc::<str>::from("assertion statement"),
    );
    RuntimeAssertionDiagnostic::new(
        fault.guard(),
        message,
        Some(primary),
        vec![secondary],
        RuntimeAssertionDiagnosticIdentity::Session {
            mode: fault.identity().mode(),
            condition_index: condition,
        },
    )
}

/// Projects a persisted failure when no exact fresh-session inventory exists.
///
/// The optional span must come from persisted source-map evidence. This path
/// never claims a statement ID, condition index, or runtime assertion mode.
pub fn project_persisted_assertion_failure(
    failure: &RuntimeAssertionFailure,
    persisted_span: Option<SourceSpan>,
) -> RuntimeAssertionDiagnostic {
    let assertion = failure.assertion();
    let message = if assertion.message().is_empty() {
        "runtime assertion failed".to_owned()
    } else {
        assertion.message().to_owned()
    };
    let primary = persisted_span.map(|span| {
        let label = if assertion.condition().is_empty() {
            Arc::<str>::from("assertion condition")
        } else {
            Arc::<str>::from(assertion.condition())
        };
        RuntimeDiagnosticLabel::new(span, label)
    });
    RuntimeAssertionDiagnostic::new(
        assertion.guard(),
        message,
        primary,
        Vec::new(),
        RuntimeAssertionDiagnosticIdentity::PersistedOnly,
    )
}

fn materialized_failure_message(message: &str, condition_index: u8) -> String {
    if message.is_empty() {
        format!("assertion condition {condition_index} failed")
    } else {
        message.to_owned()
    }
}
