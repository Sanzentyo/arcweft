//! Sans I/O LSP helpers for Arcweft verifier diagnostics.
//!
//! This crate does not open sockets or own a language-server transport. It
//! converts verifier reports into `lsp-types` values that a future server,
//! editor plugin, or tests can reuse.

use arcweft_adapter_context::capabilities::{
    RuntimeHostCapabilities, RuntimeHostConformanceDiagnosticKind, RuntimeHostConformanceReport,
    RuntimeHostRunnerKind,
};
use arcweft_adapter_context::manifest::{
    AdapterCallablePath, AdapterEffectCapability, AdapterFreeCallableKind,
    AdapterFunctionSignature, AdapterHostCallId, AdapterManifest, AdapterToolingSubject,
    AdapterTypeKind,
};
use arcweft_rust_abi::{ArcweftRustTypeDecl, ArcweftRustTypeKind};
use arcweft_source::{DiagnosticCommandKind, SourceCoordinateResolveError, SourceDocument};
use arcweft_verify::{
    Severity as VerifySeverity, ToolActionSourceEdit, VerificationDiagnostic, VerificationReport,
};
use lsp_types::{
    CodeAction, CodeActionKind, CompletionItem, CompletionItemKind, Diagnostic, DiagnosticSeverity,
    Hover, HoverContents, MarkedString, NumberOrString, Position, Range, TextEdit, Uri,
    WorkspaceEdit,
};
use std::collections::HashMap;
use std::fmt::Write as _;

/// Sans I/O LSP context supplied by the caller after resolving profiles.
pub struct ArcweftLspContext<'a> {
    adapter: &'a AdapterManifest,
    runtime_host: Option<RuntimeHostCapabilities>,
}

/// Builder used by transports after resolving a profile and runner.
pub struct ArcweftLspProfileContextBuilder<'a> {
    adapter: &'a AdapterManifest,
    runtime_host: Option<RuntimeHostCapabilities>,
}

/// Adapter-supplied fact required by a document, profile, or runtime plan.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AdapterManifestRequirement {
    /// A runtime host call must be exported by the active adapter manifest.
    HostCall(AdapterHostCallId),
    /// An effect capability must be granted by the active adapter manifest.
    EffectCapability(AdapterEffectCapability),
}

/// Converts Arcweft byte spans into negotiated LSP ranges.
///
/// The implementation belongs to the transport layer because it needs the
/// current document text and negotiated position encoding.
pub trait LspPositionMapper {
    /// Converts a UTF-8 byte span in the current source document into an LSP range.
    fn range_from_byte_span(&self, start: usize, end: usize) -> Range;
}

impl<'a> ArcweftLspContext<'a> {
    /// Creates an LSP context from already-resolved adapter metadata.
    pub const fn new(adapter: &'a AdapterManifest) -> Self {
        Self {
            adapter,
            runtime_host: None,
        }
    }

    /// Adapter metadata visible to tooling.
    pub const fn adapter(&self) -> &'a AdapterManifest {
        self.adapter
    }

    /// Creates a context that also includes the selected runner's capabilities.
    #[must_use]
    pub fn with_runtime_host(mut self, runtime_host: RuntimeHostCapabilities) -> Self {
        self.runtime_host = Some(runtime_host);
        self
    }

    /// Runtime-host call set supplied by the selected runner, when known.
    pub fn runtime_host(&self) -> Option<&RuntimeHostCapabilities> {
        self.runtime_host.as_ref()
    }
}

impl<'a> ArcweftLspProfileContextBuilder<'a> {
    /// Creates a profile-context builder from the resolved adapter manifest.
    pub const fn new(adapter: &'a AdapterManifest) -> Self {
        Self {
            adapter,
            runtime_host: None,
        }
    }

    /// Adds the selected runner's capabilities.
    #[must_use]
    pub fn with_runtime_host(mut self, runtime_host: RuntimeHostCapabilities) -> Self {
        self.runtime_host = Some(runtime_host);
        self
    }

    /// Selects one standard runner capability preset.
    #[must_use]
    pub fn with_runner_kind(mut self, runner: RuntimeHostRunnerKind) -> Self {
        self.runtime_host = Some(runner.capabilities());
        self
    }

    /// Adds one concrete adapter manifest implemented by the selected runner.
    #[must_use]
    pub fn with_implemented_adapter_manifest(mut self, manifest: &AdapterManifest) -> Self {
        let capabilities = self
            .runtime_host
            .take()
            .unwrap_or_default()
            .with_adapter_manifest(manifest);
        self.runtime_host = Some(capabilities);
        self
    }

    /// Adds concrete adapter manifests implemented by the selected runner.
    #[must_use]
    pub fn with_implemented_adapter_manifests<'b>(
        mut self,
        manifests: impl IntoIterator<Item = &'b AdapterManifest>,
    ) -> Self {
        let capabilities = self
            .runtime_host
            .take()
            .unwrap_or_default()
            .with_adapter_manifests(manifests);
        self.runtime_host = Some(capabilities);
        self
    }

    /// Builds the Sans I/O LSP context.
    pub fn build(self) -> ArcweftLspContext<'a> {
        ArcweftLspContext {
            adapter: self.adapter,
            runtime_host: self.runtime_host,
        }
    }
}

impl AdapterManifestRequirement {
    /// Requires one runtime host-call id.
    pub fn host_call(id: impl Into<String>) -> Self {
        Self::HostCall(AdapterHostCallId::new(id))
    }

    /// Requires one effect capability.
    pub fn effect_capability(id: impl Into<String>) -> Self {
        Self::EffectCapability(AdapterEffectCapability::new(id))
    }
}

/// Maps diagnostics only after resolving their coordinates against the current document.
pub fn diagnostics_from_report(
    report: &VerificationReport,
    document: &SourceDocument,
    mapper: &impl LspPositionMapper,
) -> Vec<Diagnostic> {
    report
        .diagnostics
        .iter()
        .filter_map(|diagnostic| diagnostic_from_verify(diagnostic, document, mapper))
        .collect()
}

/// Diagnoses adapter manifest requirements not provided by the active manifest.
pub fn adapter_manifest_requirement_diagnostics(
    context: &ArcweftLspContext<'_>,
    requirements: &[AdapterManifestRequirement],
) -> Vec<Diagnostic> {
    requirements
        .iter()
        .filter_map(|requirement| adapter_manifest_requirement_diagnostic(context, requirement))
        .collect()
}

/// Diagnoses adapter and runtime-host requirements for the active LSP context.
pub fn profile_requirement_diagnostics(
    context: &ArcweftLspContext<'_>,
    requirements: &[AdapterManifestRequirement],
) -> Vec<Diagnostic> {
    let mut diagnostics = adapter_manifest_requirement_diagnostics(context, requirements);
    if let Some(runtime_host) = context.runtime_host() {
        diagnostics.extend(runtime_host_requirement_diagnostics(
            runtime_host,
            requirements,
        ));
    }
    diagnostics
}

/// Diagnoses adapter manifests whose declared host calls are not implemented by
/// the selected runtime host.
pub fn profile_manifest_conformance_diagnostics(
    context: &ArcweftLspContext<'_>,
    manifests: &[AdapterManifest],
) -> Vec<Diagnostic> {
    context
        .runtime_host()
        .map_or_else(Vec::new, |runtime_host| {
            runtime_host_conformance_diagnostics(
                &runtime_host.check_adapter_manifests(manifests.iter()),
            )
        })
}

/// Diagnoses host calls required by source or profile metadata but missing from
/// the selected runtime host implementation.
pub fn runtime_host_requirement_diagnostics(
    runtime_host: &RuntimeHostCapabilities,
    requirements: &[AdapterManifestRequirement],
) -> Vec<Diagnostic> {
    requirements
        .iter()
        .filter_map(|requirement| runtime_host_requirement_diagnostic(runtime_host, requirement))
        .collect()
}

/// Converts runtime-host conformance reports into LSP diagnostics.
pub fn runtime_host_conformance_diagnostics(
    report: &RuntimeHostConformanceReport,
) -> Vec<Diagnostic> {
    report
        .diagnostics()
        .iter()
        .map(|diagnostic| {
            let message = match diagnostic.kind() {
                RuntimeHostConformanceDiagnosticKind::MissingHostCallImplementation => format!(
                    "adapter manifest `{}` declares host call `{}` but the selected runtime host does not implement it",
                    diagnostic.adapter_id(),
                    diagnostic.host_call().as_str()
                ),
            };
            runtime_host_diagnostic(diagnostic.host_call(), message)
        })
        .collect()
}

/// Completes adapter manifest facts and selected runtime-host calls together.
pub fn profile_completions(context: &ArcweftLspContext<'_>) -> Vec<CompletionItem> {
    let mut completions = adapter_manifest_completions(context);
    if let Some(runtime_host) = context.runtime_host() {
        completions.extend(runtime_host_completions(runtime_host));
    }
    completions
}

/// Completes runtime-host calls provided by the selected embedding runner.
pub fn runtime_host_completions(runtime_host: &RuntimeHostCapabilities) -> Vec<CompletionItem> {
    runtime_host
        .host_call_ids()
        .map(|id| CompletionItem {
            label: id.to_owned(),
            kind: Some(CompletionItemKind::FUNCTION),
            detail: Some("runtime host call".to_owned()),
            ..CompletionItem::default()
        })
        .collect()
}

/// Builds hover text for adapter facts, Rust exports, or selected runtime-host calls.
pub fn profile_hover(context: &ArcweftLspContext<'_>, name: &str) -> Option<Hover> {
    adapter_manifest_hover(context, name).or_else(|| {
        context
            .runtime_host()
            .and_then(|runtime_host| runtime_host_hover(runtime_host, name))
    })
}

/// Builds hover text for a runtime-host call supplied by the selected runner.
pub fn runtime_host_hover(runtime_host: &RuntimeHostCapabilities, name: &str) -> Option<Hover> {
    runtime_host
        .host_call_ids()
        .any(|id| id == name)
        .then(|| string_hover(format!("runtime host call {name}")))
}

/// Completes Rust adapter functions and exported Rust types visible to Arcweft.
pub fn rust_adapter_completions(context: &ArcweftLspContext<'_>) -> Vec<CompletionItem> {
    let functions = context.adapter().rust_functions().iter().map(|function| {
        let label = callable_path_label(function.path());
        CompletionItem {
            label: label.clone(),
            kind: Some(CompletionItemKind::FUNCTION),
            detail: Some(signature_label(&label, function.signature())),
            documentation: Some(lsp_types::Documentation::String(format!(
                "Rust export: {}\nPackage: {}",
                function.rust_path(),
                function.package().id
            ))),
            ..CompletionItem::default()
        }
    });
    let types = context
        .adapter()
        .rust_types()
        .iter()
        .map(|ty| CompletionItem {
            label: ty.accepted_path().source_label().to_string(),
            kind: Some(rust_type_completion_kind(ty.decl())),
            detail: Some(ty.decl().to_string()),
            documentation: Some(lsp_types::Documentation::String(format!(
                "Rust type: {}\nPackage: {}",
                ty.decl().rust_path,
                ty.package().id
            ))),
            ..CompletionItem::default()
        });
    functions.chain(types).collect()
}

/// Completes all adapter manifest facts visible to Arcweft tooling.
pub fn adapter_manifest_completions(context: &ArcweftLspContext<'_>) -> Vec<CompletionItem> {
    let adapter = context.adapter();
    let symbols = adapter.symbols().iter().map(|symbol| CompletionItem {
        label: symbol.path().to_string(),
        kind: Some(CompletionItemKind::VARIABLE),
        detail: Some(symbol.ty().to_string()),
        documentation: None,
        ..CompletionItem::default()
    });
    let methods = adapter.methods().iter().map(|method| {
        let label = method_label(method.receiver(), method.name());
        let subject = AdapterToolingSubject::Method {
            receiver: method.receiver().clone(),
            name: method.callable_name().clone(),
            overload: method.overload(),
        };
        CompletionItem {
            label: label.clone(),
            kind: Some(CompletionItemKind::METHOD),
            detail: Some(method_signature_label(
                method.receiver(),
                method.name(),
                method.signature(),
            )),
            documentation: tooling_doc(adapter, &subject),
            ..CompletionItem::default()
        }
    });
    let functions = adapter.functions().iter().map(|function| {
        let label = callable_path_label(function.path());
        let subject = AdapterToolingSubject::Free {
            kind: AdapterFreeCallableKind::Function,
            path: function.path().clone(),
            overload: function.overload(),
        };
        CompletionItem {
            label: label.clone(),
            kind: Some(CompletionItemKind::FUNCTION),
            detail: Some(signature_label(&label, function.signature())),
            documentation: tooling_doc(adapter, &subject),
            ..CompletionItem::default()
        }
    });
    let effects = adapter.effects().iter().map(|effect| CompletionItem {
        label: effect.as_str().to_owned(),
        kind: Some(CompletionItemKind::INTERFACE),
        detail: Some("effect capability".to_owned()),
        documentation: None,
        ..CompletionItem::default()
    });
    let host_calls = adapter.host_calls().iter().map(|host_call| CompletionItem {
        label: host_call.id().to_owned(),
        kind: Some(CompletionItemKind::FUNCTION),
        detail: Some("host call".to_owned()),
        documentation: None,
        ..CompletionItem::default()
    });
    symbols
        .chain(methods)
        .chain(functions)
        .chain(effects)
        .chain(host_calls)
        .chain(rust_adapter_completions(context))
        .collect()
}

/// Builds hover text for one Rust adapter function or type name.
pub fn rust_adapter_hover(context: &ArcweftLspContext<'_>, name: &str) -> Option<Hover> {
    if let Some(function) = context
        .adapter()
        .rust_functions()
        .iter()
        .find(|function| callable_path_label(function.path()) == name)
    {
        let label = callable_path_label(function.path());
        return Some(Hover {
            contents: HoverContents::Scalar(MarkedString::String(format!(
                "{}\nRust: {}\nPackage: {}",
                signature_label(&label, function.signature()),
                function.rust_path(),
                function.package().id
            ))),
            range: None,
        });
    }
    context
        .adapter()
        .rust_types()
        .iter()
        .find(|ty| {
            ty.accepted_path()
                .segments()
                .iter()
                .map(arcweft_adapter_context::manifest::AdapterNominalPathSegment::as_str)
                .eq(name.split('.'))
        })
        .map(|ty| Hover {
            contents: HoverContents::Scalar(MarkedString::String(format!(
                "{}\nRust: {}\nPackage: {}",
                ty.decl(),
                ty.decl().rust_path,
                ty.package().id
            ))),
            range: None,
        })
}

/// Builds hover text for one adapter manifest fact.
pub fn adapter_manifest_hover(context: &ArcweftLspContext<'_>, name: &str) -> Option<Hover> {
    let adapter = context.adapter();
    if let Some(symbol) = adapter
        .symbols()
        .iter()
        .find(|symbol| symbol.path().to_string() == name)
    {
        return Some(string_hover(format!("{}: {}", symbol.path(), symbol.ty())));
    }
    if let Some(method) = adapter
        .methods()
        .iter()
        .find(|method| method_label(method.receiver(), method.name()) == name)
    {
        let subject = AdapterToolingSubject::Method {
            receiver: method.receiver().clone(),
            name: method.callable_name().clone(),
            overload: method.overload(),
        };
        return Some(string_hover(format!(
            "{}{}",
            method_signature_label(method.receiver(), method.name(), method.signature()),
            tooling_doc_text(adapter, &subject)
        )));
    }
    if let Some(function) = adapter
        .functions()
        .iter()
        .find(|function| callable_path_label(function.path()) == name)
    {
        let subject = AdapterToolingSubject::Free {
            kind: AdapterFreeCallableKind::Function,
            path: function.path().clone(),
            overload: function.overload(),
        };
        return Some(string_hover(format!(
            "{}{}",
            signature_label(name, function.signature()),
            tooling_doc_text(adapter, &subject)
        )));
    }
    if adapter
        .effects()
        .iter()
        .any(|effect| effect.as_str() == name)
    {
        return Some(string_hover(format!("effect capability {name}")));
    }
    if adapter
        .host_calls()
        .iter()
        .any(|host_call| host_call.id() == name)
    {
        return Some(string_hover(format!("host call {name}")));
    }
    rust_adapter_hover(context, name)
}

/// Maps verifier actions and their diagnostics against the same document.
/// A rejected edit is never retried as a host command.
pub fn code_actions_from_report(
    uri: &Uri,
    document: &SourceDocument,
    report: &VerificationReport,
    mapper: &impl LspPositionMapper,
) -> Vec<CodeAction> {
    let mut actions = Vec::new();
    for diagnostic in &report.diagnostics {
        let Some(lsp_diagnostic) = diagnostic_from_verify(diagnostic, document, mapper) else {
            continue;
        };
        for action in &diagnostic.actions {
            let mut code_action = CodeAction {
                title: action.label.clone(),
                kind: Some(diagnostic_action_kind(action.kind.into())),
                diagnostics: Some(vec![lsp_diagnostic.clone()]),
                ..CodeAction::default()
            };
            if let Some(source_edit) = action.source_edit() {
                let Ok(edit) =
                    workspace_edit_from_tool_action_edit(uri, document, source_edit, mapper)
                else {
                    continue;
                };
                code_action.edit = Some(edit);
            } else {
                let command = action.host_command();
                code_action.command = Some(lsp_types::Command {
                    title: command.title().to_owned(),
                    command: command.id().to_owned(),
                    arguments: Some(vec![
                        serde_json::json!(uri.to_string()),
                        serde_json::json!(diagnostic.obligation),
                        serde_json::json!(action.id),
                    ]),
                });
            }
            actions.push(code_action);
        }
    }
    actions
}

/// Maps the same action intent for a verifier report and a rejected project.
pub const fn diagnostic_action_kind(kind: DiagnosticCommandKind) -> CodeActionKind {
    match kind {
        DiagnosticCommandKind::Fix => CodeActionKind::QUICKFIX,
        DiagnosticCommandKind::Inspect => CodeActionKind::REFACTOR,
    }
}

/// Converts one verifier-owned source edit into an LSP workspace edit.
pub fn workspace_edit_from_tool_action_edit(
    uri: &Uri,
    current: &SourceDocument,
    edit: &ToolActionSourceEdit,
    mapper: &impl LspPositionMapper,
) -> Result<WorkspaceEdit, SourceCoordinateResolveError> {
    let range = edit.span().resolve(current)?.range();
    let text_edit = TextEdit::new(
        mapper.range_from_byte_span(range.start(), range.end()),
        edit.replacement().to_owned(),
    );
    Ok(WorkspaceEdit::new(HashMap::from([(
        uri.clone(),
        vec![text_edit],
    )])))
}

fn diagnostic_from_verify(
    diagnostic: &VerificationDiagnostic,
    document: &SourceDocument,
    mapper: &impl LspPositionMapper,
) -> Option<Diagnostic> {
    let range = diagnostic.source.as_ref()?.resolve(document).ok()?.range();
    Some(Diagnostic {
        range: mapper.range_from_byte_span(range.start(), range.end()),
        severity: Some(match diagnostic.severity {
            VerifySeverity::Info => DiagnosticSeverity::INFORMATION,
            VerifySeverity::Warning => DiagnosticSeverity::WARNING,
            VerifySeverity::Error => DiagnosticSeverity::ERROR,
        }),
        code: diagnostic.obligation.clone().map(NumberOrString::String),
        source: Some("arcweft-verify".to_owned()),
        message: diagnostic.message.clone(),
        ..Diagnostic::default()
    })
}

fn adapter_manifest_requirement_diagnostic(
    context: &ArcweftLspContext<'_>,
    requirement: &AdapterManifestRequirement,
) -> Option<Diagnostic> {
    match requirement {
        AdapterManifestRequirement::HostCall(id) => {
            (!context.adapter().has_host_call(id)).then(|| {
                missing_requirement(
                    "arcweft-adapter",
                    "adapter.host_call.missing",
                    id.as_str(),
                    format!(
                        "adapter manifest `{}` does not provide host call `{}`",
                        context.adapter().id().as_str(),
                        id.as_str()
                    ),
                )
            })
        }
        AdapterManifestRequirement::EffectCapability(capability) => {
            (!context.adapter().has_effect(capability)).then(|| {
                missing_requirement(
                    "arcweft-adapter",
                    "adapter.effect_capability.missing",
                    capability.as_str(),
                    format!(
                        "adapter manifest `{}` does not grant effect capability `{}`",
                        context.adapter().id().as_str(),
                        capability.as_str()
                    ),
                )
            })
        }
    }
}

fn runtime_host_requirement_diagnostic(
    runtime_host: &RuntimeHostCapabilities,
    requirement: &AdapterManifestRequirement,
) -> Option<Diagnostic> {
    match requirement {
        AdapterManifestRequirement::HostCall(id) => (!runtime_host.has_host_call(id)).then(|| {
            runtime_host_diagnostic(
                id,
                format!(
                    "runtime host does not provide implementation for host call `{}`",
                    id.as_str()
                ),
            )
        }),
        AdapterManifestRequirement::EffectCapability(_) => None,
    }
}

fn runtime_host_diagnostic(host_call: &AdapterHostCallId, message: String) -> Diagnostic {
    missing_requirement(
        "arcweft-runtime-host",
        "runtime_host.host_call.missing",
        host_call.as_str(),
        message,
    )
}

fn missing_requirement(source: &str, code: &str, requirement: &str, message: String) -> Diagnostic {
    Diagnostic {
        range: default_range(),
        severity: Some(DiagnosticSeverity::ERROR),
        code: Some(NumberOrString::String(code.to_owned())),
        source: Some(source.to_owned()),
        data: Some(serde_json::json!({ "requirement": requirement })),
        message,
        ..Diagnostic::default()
    }
}

fn default_range() -> Range {
    Range {
        start: Position::new(0, 0),
        end: Position::new(0, 0),
    }
}

fn signature_label(name: &str, signature: &AdapterFunctionSignature) -> String {
    let mut label = String::from(name);
    for group in signature.groups() {
        label.push('(');
        for (index, parameter) in group.parameters().iter().enumerate() {
            if index > 0 {
                label.push_str(", ");
            }
            label.push_str(parameter.name().map_or("_", |name| name.as_str()));
            write!(label, ": {}", parameter.ty()).expect("writing to String cannot fail");
        }
        label.push(')');
    }
    write!(label, " -> {}", signature.return_type()).expect("writing to String cannot fail");
    label
}

fn method_signature_label(
    receiver: &AdapterTypeKind,
    name: &str,
    signature: &AdapterFunctionSignature,
) -> String {
    signature_label(&method_label(receiver, name), signature)
}

fn method_label(receiver: &AdapterTypeKind, name: &str) -> String {
    format!("{receiver}.{name}")
}

fn rust_type_completion_kind(decl: &ArcweftRustTypeDecl) -> CompletionItemKind {
    match &decl.kind {
        ArcweftRustTypeKind::Enum { .. } => CompletionItemKind::ENUM,
        ArcweftRustTypeKind::Struct { .. } | ArcweftRustTypeKind::Newtype { .. } => {
            CompletionItemKind::STRUCT
        }
    }
}

fn string_hover(value: String) -> Hover {
    Hover {
        contents: HoverContents::Scalar(MarkedString::String(value)),
        range: None,
    }
}

fn tooling_doc(
    adapter: &AdapterManifest,
    subject: &AdapterToolingSubject,
) -> Option<lsp_types::Documentation> {
    adapter
        .tooling_docs()
        .iter()
        .find(|doc| doc.subject() == subject)
        .map(|doc| {
            lsp_types::Documentation::String(
                doc.summary()
                    .into_iter()
                    .chain(doc.details())
                    .collect::<Vec<_>>()
                    .join("\n\n"),
            )
        })
}

fn tooling_doc_text(adapter: &AdapterManifest, subject: &AdapterToolingSubject) -> String {
    tooling_doc(adapter, subject).map_or_else(String::new, |doc| match doc {
        lsp_types::Documentation::String(text) => format!("\n{text}"),
        lsp_types::Documentation::MarkupContent(markup) => format!("\n{}", markup.value),
    })
}

fn callable_path_label(path: &AdapterCallablePath) -> String {
    path.segments()
        .iter()
        .map(arcweft_adapter_context::callable::AdapterCallableName::as_str)
        .collect::<Vec<_>>()
        .join(".")
}

#[cfg(test)]
mod tests {
    use super::*;
    use arcweft_adapter_context::manifest::{
        AdapterCallableGroupIndex, AdapterCallableName, AdapterCallableOverloadIndex,
        AdapterCallableParameterIndex, AdapterEnvironmentOwnerId, AdapterFunctionParam,
        AdapterHostCall, AdapterId, AdapterManifest, AdapterNominalDeclaration,
        AdapterNominalOwner, AdapterNominalPath, AdapterNominalPathPrefix,
        AdapterNominalPathSegment, AdapterNominalTypeRef, AdapterNominalVisibility,
        AdapterOpaqueTypeProducerId, AdapterParameterGroup, AdapterParameterPassing,
        AdapterParameterPresence, AdapterSymbol, AdapterSymbolPath, AdapterSymbolSegment,
        AdapterToolingDoc,
    };
    use arcweft_rust_abi::{
        ArcweftRustField, ArcweftRustFunction, ArcweftRustManifest, ArcweftRustPackage,
        ArcweftRustPackageId, ArcweftRustParam, ArcweftRustPurity, ArcweftRustStructShape,
        ArcweftRustTypeDecl, ArcweftRustTypeKind, ArcweftRustTypePath, ArcweftRustTypePathSegment,
        ArcweftRustTypeRef, ArcweftRustVariant, ArcweftRustVariantPayload,
    };
    use arcweft_verify::{
        ToolAction, ToolActionApplicability, ToolActionCommand, ToolActionKind,
        VerificationDiagnostic, VerificationReport,
    };

    use arcweft_source::{SourceCoordinate, SourceDocumentId, SourceRange, SourceSpanError};

    struct Utf16Line<'a>(&'a str);

    impl LspPositionMapper for Utf16Line<'_> {
        fn range_from_byte_span(&self, start: usize, end: usize) -> Range {
            let position = |offset| {
                Position::new(
                    0,
                    u32::try_from(self.0[..offset].encode_utf16().count()).unwrap(),
                )
            };
            Range::new(position(start), position(end))
        }
    }

    fn verifier_document(uri: &Uri, text: &str) -> SourceDocument {
        SourceDocument::try_new(
            SourceDocumentId::try_new(uri.to_string()).unwrap(),
            arcweft_source::SourceName::path(uri.to_string()),
            text,
        )
        .unwrap()
    }

    fn verification_report(
        document: &SourceDocument,
        edit: SourceCoordinate,
    ) -> VerificationReport {
        VerificationReport {
            diagnostics: vec![VerificationDiagnostic {
                id: "d1".to_owned(),
                severity: VerifySeverity::Warning,
                message: "missing proof".to_owned(),
                source: Some(SourceCoordinate::from_span(
                    &document.span(SourceRange::new(0, 4)).unwrap(),
                )),
                obligation: Some("obligation.0001".to_owned()),
                pending_owner: None,
                related_ids: Vec::new(),
                actions: vec![
                    ToolAction {
                        id: "action.generate_proof_stub".to_owned(),
                        label: "Generate proof stub".to_owned(),
                        kind: ToolActionKind::GenerateProofStub,
                        source_edit: None,
                        command: Some(ToolActionCommand::new(
                            "arcweft.verify.generateProofStub",
                            "Generate proof stub",
                        )),
                    }
                    .with_source_edit(
                        edit,
                        "proof pending() {}",
                        ToolActionApplicability::HasPlaceholders,
                    ),
                    ToolAction {
                        id: "action.show_obligation".to_owned(),
                        label: "Show proof obligation".to_owned(),
                        kind: ToolActionKind::ShowObligation,
                        source_edit: None,
                        command: Some(ToolActionCommand::new(
                            "arcweft.verify.showObligation",
                            "Show proof obligation",
                        )),
                    },
                ],
            }],
            ..VerificationReport::default()
        }
    }

    #[test]
    fn rejected_and_accepted_projects_agree_on_command_intent() {
        let uri = "file:///game/audit.arcw".parse::<Uri>().unwrap();
        let document = verifier_document(&uri, "🌅 edit");
        let span = document.span(SourceRange::new(0, 4)).unwrap();
        let mut report = verification_report(&document, SourceCoordinate::from_span(&span));
        report.diagnostics[0].actions[0] = ToolAction {
            id: "action.generate_unsafe_audit".into(),
            label: "Audit".into(),
            kind: ToolActionKind::GenerateUnsafeAudit,
            source_edit: None,
            command: Some(ToolActionCommand::new("host.custom.audit", "Audit")),
        };
        let rejected = report.diagnostics[0].source_diagnostic(&document);
        let accepted =
            code_actions_from_report(&uri, &document, &report, &Utf16Line(document.text()));
        let [fix, inspect] = rejected.commands() else {
            panic!("two diagnostic commands")
        };
        assert_eq!(fix.kind(), DiagnosticCommandKind::Fix);
        assert_eq!(inspect.kind(), DiagnosticCommandKind::Inspect);
        assert_eq!(accepted.len(), rejected.commands().len());
        for (action, command) in accepted.iter().zip(rejected.commands()) {
            assert_eq!(action.kind, Some(diagnostic_action_kind(command.kind())));
            assert_eq!(action.command.as_ref().unwrap().command, command.id());
        }
    }

    #[test]
    fn verifier_diagnostic_edit_and_command_share_one_utf16_projection() {
        let uri = "file:///game/opening.arcw".parse::<Uri>().unwrap();
        let document = verifier_document(&uri, "🌅 edit");
        let mapper = Utf16Line(document.text());
        for (start, column) in [(5, 3), (9, 7)] {
            let coordinate =
                SourceCoordinate::from_span(&document.span(SourceRange::new(start, 9)).unwrap());
            let report = verification_report(&document, coordinate);
            let diagnostics = diagnostics_from_report(&report, &document, &mapper);
            assert_eq!(diagnostics.len(), 1);
            assert_eq!(diagnostics[0].severity, Some(DiagnosticSeverity::WARNING));
            assert_eq!(
                diagnostics[0].range,
                Range::new(Position::new(0, 0), Position::new(0, 2))
            );

            let actions = code_actions_from_report(&uri, &document, &report, &mapper);
            let [quickfix, show] = actions.as_slice() else {
                panic!("expected one edit and one command");
            };
            for action in &actions {
                assert_eq!(action.diagnostics.as_ref(), Some(&diagnostics));
            }
            assert_eq!(quickfix.kind, Some(CodeActionKind::QUICKFIX));
            assert!(quickfix.command.is_none());
            let edit = report.diagnostics[0].actions[0].source_edit().unwrap();
            let replacement = TextEdit::new(
                Range::new(Position::new(0, column), Position::new(0, 7)),
                edit.replacement().to_owned(),
            );
            assert_eq!(
                quickfix.edit,
                Some(WorkspaceEdit::new(HashMap::from([(
                    uri.clone(),
                    vec![replacement]
                )])))
            );
            assert_eq!(show.kind, Some(CodeActionKind::REFACTOR));
            assert!(show.edit.is_none());
            let command = show.command.as_ref().unwrap();
            assert_eq!(command.command, "arcweft.verify.showObligation");
            assert_eq!(
                command.arguments.as_deref(),
                Some(
                    [
                        serde_json::json!(uri.to_string()),
                        serde_json::json!("obligation.0001"),
                        serde_json::json!("action.show_obligation"),
                    ]
                    .as_slice()
                )
            );
        }
    }

    #[test]
    fn an_invalid_edit_cannot_be_mapped_or_retried_as_a_command() {
        let uri = "file:///game/opening.arcw".parse::<Uri>().unwrap();
        let document = verifier_document(&uri, "🌅 edit");
        let changed = verifier_document(&uri, "🌅 note");
        let mapper = Utf16Line(document.text());
        let split =
            SourceCoordinate::try_new(document.identity().clone(), SourceRange::new(1, 4)).unwrap();
        let stale = SourceCoordinate::from_span(&changed.end_span());
        for (span, error) in [
            (
                split,
                SourceCoordinateResolveError::InvalidUtf8Range(SourceSpanError::NotUtf8Boundary),
            ),
            (
                stale,
                SourceCoordinateResolveError::WrongRevision {
                    expected: document.identity().revision(),
                    actual: changed.identity().revision(),
                },
            ),
        ] {
            let report = verification_report(&document, span);
            let invalid = &report.diagnostics[0].actions[0];
            assert!(invalid.diagnostic_suggestion(&document).is_none());
            assert_eq!(
                workspace_edit_from_tool_action_edit(
                    &uri,
                    &document,
                    invalid.source_edit().unwrap(),
                    &mapper,
                ),
                Err(error)
            );
            let actions = code_actions_from_report(&uri, &document, &report, &mapper);
            assert_eq!(actions.len(), 1);
            assert_eq!(
                actions[0].command.as_ref().unwrap().command,
                "arcweft.verify.showObligation"
            );
            assert!(diagnostics_from_report(&report, &changed, &mapper).is_empty());
            assert!(code_actions_from_report(&uri, &changed, &report, &mapper).is_empty());
        }
    }

    #[test]
    fn adapter_completions_use_primitive_names_accepted_by_the_language() {
        use arcweft_lang_sema::types::TypeKind;
        for (ty, rust) in [
            (AdapterTypeKind::Bool, ArcweftRustTypeRef::Bool),
            (AdapterTypeKind::Char, ArcweftRustTypeRef::Char),
            (AdapterTypeKind::Unit, ArcweftRustTypeRef::Unit),
            (AdapterTypeKind::F16, ArcweftRustTypeRef::F16),
            (AdapterTypeKind::BF16, ArcweftRustTypeRef::BF16),
            (AdapterTypeKind::F128, ArcweftRustTypeRef::F128),
        ] {
            let adapter = AdapterManifest::new("fixture", "Fixture").with_symbol(
                AdapterSymbol::new(adapter_symbol_path(["sample"]), ty.clone()),
            );
            let context = ArcweftLspContext::new(&adapter);
            let [item]: [CompletionItem; 1] = profile_completions(&context)
                .try_into()
                .expect("one typed symbol");
            let label = item.detail.unwrap();
            let parsed = TypeKind::primitive_name(&label).expect("Arcweft primitive name");
            assert_eq!(parsed.source_label(), label);
            assert_eq!(AdapterTypeKind::primitive_name(&label), Some(ty));
            assert_eq!(label, rust.to_string());
            assert_eq!(
                profile_hover(&context, &item.label),
                Some(string_hover(format!("sample: {label}")))
            );
        }
    }

    #[test]
    fn exposes_rust_adapter_completion_and_hover() {
        let package = rust_package_id("truck_game");
        let manifest = ArcweftRustManifest::new(ArcweftRustPackage {
            id: package.clone(),
            version: "0.1.0".to_owned(),
            metadata_hash: None,
        })
        .with_type(ArcweftRustTypeDecl {
            data_policy: None,
            path: rust_type_path(["Rank"]),
            rust_path: "truck_game::Rank".to_owned(),
            parameters: Vec::new(),
            kind: ArcweftRustTypeKind::Enum {
                variants: Vec::new(),
            },
        })
        .with_function(ArcweftRustFunction {
            role: Default::default(),
            name: "score_to_rank".to_owned(),
            rust_path: "truck_game::score_to_rank".to_owned(),
            params: vec![ArcweftRustParam {
                name: "score".to_owned(),
                ty: ArcweftRustTypeRef::I32,
            }],
            return_type: ArcweftRustTypeRef::Nominal {
                package: package.clone(),
                path: rust_type_path(["Rank"]),
                arguments: Vec::new(),
            },
            purity: ArcweftRustPurity::Pure,
            effects: Vec::new(),
        });
        let adapter = AdapterManifest::new("fixture", "Fixture")
            .try_with_rust_package_mount(package, empty_rust_mount())
            .expect("test Rust package mount is unique")
            .try_with_rust_manifest(&manifest)
            .expect("Rust callable metadata is typed");
        let context = ArcweftLspContext::new(&adapter);

        let completions = rust_adapter_completions(&context);
        let function = completions
            .iter()
            .find(|item| item.label == "score_to_rank")
            .unwrap();
        assert_eq!(function.kind, Some(CompletionItemKind::FUNCTION));
        assert_eq!(
            function.detail.as_deref(),
            Some("score_to_rank(score: i32) -> Rank")
        );
        assert!(
            completions
                .iter()
                .any(|item| item.label == "Rank" && item.kind == Some(CompletionItemKind::ENUM))
        );
        assert_eq!(
            rust_adapter_hover(&context, &function.label),
            Some(string_hover(format!(
                "{}\nRust: truck_game::score_to_rank\nPackage: truck_game",
                function.detail.as_ref().unwrap()
            )))
        );
    }

    #[test]
    fn exposes_complex_rust_adapter_type_shapes_from_metadata() {
        let manifest = complex_rust_manifest();
        let mount =
            AdapterNominalPathPrefix::try_new([
                AdapterNominalPathSegment::try_new("quest").unwrap()
            ])
            .unwrap();
        let adapter = AdapterManifest::new("fixture", "Fixture")
            .try_with_rust_package_mount(manifest.package.id.clone(), mount)
            .expect("test Rust package mount is unique")
            .try_with_rust_manifest(&manifest)
            .expect("Rust callable metadata is typed");
        let context = ArcweftLspContext::new(&adapter);
        let completions = rust_adapter_completions(&context);

        for (path, kind, declaration) in [
            (
                "quest.PlayerStats",
                CompletionItemKind::STRUCT,
                player_stats_type(),
            ),
            ("quest.Rank", CompletionItemKind::ENUM, rank_type()),
            (
                "quest.SessionId",
                CompletionItemKind::STRUCT,
                session_id_type(),
            ),
        ] {
            let item = completions.iter().find(|item| item.label == path).unwrap();
            assert_eq!(item.kind, Some(kind));
            assert_eq!(item.detail, Some(declaration.to_string()));
            assert_eq!(
                rust_adapter_hover(&context, path),
                Some(string_hover(format!(
                    "{declaration}\nRust: {}\nPackage: {}",
                    declaration.rust_path, manifest.package.id
                )))
            );
        }
        assert!(rust_adapter_hover(&context, "PlayerStats").is_none());
        assert!(rust_adapter_hover(&context, "quest::PlayerStats").is_none());
    }

    fn complex_rust_manifest() -> ArcweftRustManifest {
        ArcweftRustManifest::new(ArcweftRustPackage {
            id: rust_package_id("quest_logic"),
            version: "0.1.0".to_owned(),
            metadata_hash: None,
        })
        .with_type(player_stats_type())
        .with_type(rank_type())
        .with_type(session_id_type())
        .with_function(evaluate_function())
    }

    fn player_stats_type() -> ArcweftRustTypeDecl {
        ArcweftRustTypeDecl {
            data_policy: None,
            path: rust_type_path(["PlayerStats"]),
            rust_path: "quest_logic::PlayerStats".to_owned(),
            parameters: Vec::new(),
            kind: ArcweftRustTypeKind::Struct {
                shape: ArcweftRustStructShape::Record {
                    fields: vec![
                        ArcweftRustField {
                            wire_name: None,
                            bytes_format: None,
                            default: None,
                            skip: false,
                            name: "score".to_owned(),
                            ty: ArcweftRustTypeRef::I32,
                        },
                        ArcweftRustField {
                            wire_name: None,
                            bytes_format: None,
                            default: None,
                            skip: false,
                            name: "tags".to_owned(),
                            ty: ArcweftRustTypeRef::Vec {
                                item: Box::new(ArcweftRustTypeRef::String),
                            },
                        },
                        ArcweftRustField {
                            wire_name: None,
                            bytes_format: None,
                            default: None,
                            skip: false,
                            name: "rank".to_owned(),
                            ty: ArcweftRustTypeRef::Option {
                                item: Box::new(rust_nominal("quest_logic", ["Rank"])),
                            },
                        },
                    ],
                },
            },
        }
    }

    fn rank_type() -> ArcweftRustTypeDecl {
        ArcweftRustTypeDecl {
            data_policy: None,
            path: rust_type_path(["Rank"]),
            rust_path: "quest_logic::Rank".to_owned(),
            parameters: Vec::new(),
            kind: ArcweftRustTypeKind::Enum {
                variants: vec![
                    ArcweftRustVariant {
                        wire_name: None,
                        discriminant: None,
                        name: "Bronze".to_owned(),
                        payload: ArcweftRustVariantPayload::Unit,
                    },
                    ArcweftRustVariant {
                        wire_name: None,
                        discriminant: None,
                        name: "Custom".to_owned(),
                        payload: ArcweftRustVariantPayload::Record {
                            fields: vec![ArcweftRustField {
                                wire_name: None,
                                bytes_format: None,
                                default: None,
                                skip: false,
                                name: "label".to_owned(),
                                ty: ArcweftRustTypeRef::String,
                            }],
                        },
                    },
                ],
            },
        }
    }

    fn session_id_type() -> ArcweftRustTypeDecl {
        ArcweftRustTypeDecl {
            data_policy: None,
            path: rust_type_path(["SessionId"]),
            rust_path: "quest_logic::SessionId".to_owned(),
            parameters: Vec::new(),
            kind: ArcweftRustTypeKind::Newtype {
                inner: ArcweftRustTypeRef::U64,
            },
        }
    }

    fn evaluate_function() -> ArcweftRustFunction {
        ArcweftRustFunction {
            role: Default::default(),
            name: "quest_evaluate".to_owned(),
            rust_path: "quest_logic::evaluate".to_owned(),
            params: vec![
                ArcweftRustParam {
                    name: "stats".to_owned(),
                    ty: rust_nominal("quest_logic", ["PlayerStats"]),
                },
                ArcweftRustParam {
                    name: "seed".to_owned(),
                    ty: ArcweftRustTypeRef::Result {
                        ok: Box::new(ArcweftRustTypeRef::Tuple {
                            items: vec![ArcweftRustTypeRef::U32, ArcweftRustTypeRef::U32],
                        }),
                        error: Box::new(ArcweftRustTypeRef::String),
                    },
                },
            ],
            return_type: rust_nominal("quest_logic", ["Rank"]),
            purity: ArcweftRustPurity::Pure,
            effects: Vec::new(),
        }
    }

    #[test]
    fn exposes_adapter_manifest_completions_and_hover() {
        let nominal_path = adapter_nominal_path(["CustomApi"]);
        let nominal_type = AdapterTypeKind::Nominal {
            nominal: AdapterNominalTypeRef::try_new(
                AdapterNominalOwner::Environment {
                    owner: AdapterEnvironmentOwnerId::for_adapter(&AdapterId::new("custom")),
                },
                nominal_path.clone(),
                [],
            )
            .expect("test nominal reference is valid"),
        };
        let adapter = AdapterManifest::new("custom", "Custom")
            .try_with_nominal_declaration(
                AdapterNominalDeclaration::try_new(
                    nominal_path,
                    0,
                    AdapterOpaqueTypeProducerId::try_new("fixture.project.external-types")
                        .expect("fixture producer is valid"),
                    AdapterNominalVisibility::Public,
                    "CustomApi",
                )
                .expect("test nominal declaration is valid"),
            )
            .expect("test nominal declaration is unique")
            .with_symbol(AdapterSymbol::new(
                adapter_symbol_path(["custom"]),
                nominal_type.clone(),
            ))
            .with_method_signature(
                nominal_type,
                adapter_name("read"),
                adapter_overload(0),
                adapter_signature([("path", AdapterTypeKind::String)], AdapterTypeKind::String),
                [],
            )
            .with_function_signature(
                adapter_path(["custom", "read"]),
                adapter_overload(0),
                adapter_signature([("path", AdapterTypeKind::String)], AdapterTypeKind::String),
                [AdapterEffectCapability::new("custom.read")],
            )
            .with_effect(AdapterEffectCapability::new("custom.read"))
            .with_host_call(AdapterHostCall::new(
                "custom.read",
                [AdapterEffectCapability::new("custom.read")],
            ))
            .with_tooling_doc(
                AdapterToolingDoc::try_new(
                    AdapterToolingSubject::Free {
                        kind: AdapterFreeCallableKind::Function,
                        path: adapter_path(["custom", "read"]),
                        overload: adapter_overload(0),
                    },
                    Some("Read custom content.".to_owned()),
                    None,
                    Vec::new(),
                )
                .expect("test documentation is typed"),
            );
        let context = ArcweftLspContext::new(&adapter);
        let completions = adapter_manifest_completions(&context);

        for label in ["custom", "CustomApi.read", "custom.read"] {
            assert!(
                completions.iter().any(|item| item.label == label),
                "missing completion {label}"
            );
        }
        let hover = adapter_manifest_hover(&context, "custom.read").expect("manifest hover");
        assert!(
            matches!(hover.contents, HoverContents::Scalar(MarkedString::String(text)) if text.contains("Read custom content."))
        );
    }

    #[test]
    fn diagnoses_missing_adapter_manifest_requirements() {
        let adapter = AdapterManifest::new("native-http", "Native HTTP")
            .with_effect(AdapterEffectCapability::new("http.respond"))
            .with_host_call(AdapterHostCall::new(
                "http.respond",
                [AdapterEffectCapability::new("http.respond")],
            ));
        let context = ArcweftLspContext::new(&adapter);

        let diagnostics = adapter_manifest_requirement_diagnostics(
            &context,
            &[
                AdapterManifestRequirement::host_call("http.respond"),
                AdapterManifestRequirement::host_call("fs.read_text"),
                AdapterManifestRequirement::effect_capability("http.respond"),
                AdapterManifestRequirement::effect_capability("fs.read"),
            ],
        );

        assert_eq!(diagnostics.len(), 2);
        assert!(diagnostics.iter().any(|diagnostic| {
            diagnostic.code
                == Some(NumberOrString::String(
                    "adapter.host_call.missing".to_owned(),
                ))
                && diagnostic
                    .data
                    .as_ref()
                    .is_some_and(|data| data["requirement"] == "fs.read_text")
        }));
        assert!(diagnostics.iter().any(|diagnostic| {
            diagnostic.code
                == Some(NumberOrString::String(
                    "adapter.effect_capability.missing".to_owned(),
                ))
                && diagnostic
                    .data
                    .as_ref()
                    .is_some_and(|data| data["requirement"] == "fs.read")
        }));
    }

    #[test]
    fn exposes_runtime_host_completions_and_hover() {
        let runtime_host = RuntimeHostCapabilities::standard_native();
        let completions = runtime_host_completions(&runtime_host);

        for label in ["fs.read_text", "system.core_count"] {
            assert!(
                completions.iter().any(|item| item.label == label),
                "missing runtime-host completion {label}"
            );
        }
        assert!(
            !completions
                .iter()
                .any(|item| item.label == "flow_thread.run_child")
        );
        let hover =
            runtime_host_hover(&runtime_host, "system.core_count").expect("runtime-host hover");
        assert!(
            matches!(hover.contents, HoverContents::Scalar(MarkedString::String(text)) if text.contains("runtime host call system.core_count"))
        );
    }

    #[test]
    fn diagnoses_missing_runtime_host_call_implementation() {
        let runtime_host = RuntimeHostCapabilities::standard_native();
        let diagnostics = runtime_host_requirement_diagnostics(
            &runtime_host,
            &[
                AdapterManifestRequirement::host_call("system.core_count"),
                AdapterManifestRequirement::host_call("custom.read"),
                AdapterManifestRequirement::effect_capability("custom.read"),
            ],
        );

        assert_eq!(diagnostics.len(), 1);
        assert_eq!(
            diagnostics[0].code,
            Some(NumberOrString::String(
                "runtime_host.host_call.missing".to_owned()
            ))
        );
        assert_eq!(
            diagnostics[0].source,
            Some("arcweft-runtime-host".to_owned())
        );
        assert_eq!(
            diagnostics[0].data.as_ref().unwrap()["requirement"],
            "custom.read"
        );
    }

    #[test]
    fn profile_context_builder_accepts_runtime_host_capabilities() {
        let adapter = AdapterManifest::new("sans-io", "Sans I/O");
        let context = ArcweftLspProfileContextBuilder::new(&adapter)
            .with_runner_kind(RuntimeHostRunnerKind::BrowserWeb)
            .build();

        assert_eq!(context.adapter().id().as_str(), "sans-io");
        assert!(context.runtime_host().is_some());
    }

    #[test]
    fn profile_context_wires_adapter_manifest_and_runtime_host_helpers() {
        let adapter = AdapterManifest::new("custom", "Custom")
            .with_effect(AdapterEffectCapability::new("custom.read"))
            .with_host_call(AdapterHostCall::new(
                "custom.read",
                [AdapterEffectCapability::new("custom.read")],
            ));
        let context = ArcweftLspProfileContextBuilder::new(&adapter)
            .with_runner_kind(RuntimeHostRunnerKind::Native)
            .build();

        let diagnostics = profile_requirement_diagnostics(
            &context,
            &[
                AdapterManifestRequirement::host_call("custom.read"),
                AdapterManifestRequirement::effect_capability("custom.read"),
            ],
        );

        assert_eq!(diagnostics.len(), 1);
        assert_eq!(
            diagnostics[0].code,
            Some(NumberOrString::String(
                "runtime_host.host_call.missing".to_owned()
            ))
        );
        assert_eq!(
            diagnostics[0].data.as_ref().unwrap()["requirement"],
            "custom.read"
        );

        let completions = profile_completions(&context);
        assert!(completions.iter().any(|item| item.label == "custom.read"));
        assert!(
            completions
                .iter()
                .any(|item| item.label == "system.core_count")
        );

        assert!(profile_hover(&context, "custom.read").is_some());
        let host_hover = profile_hover(&context, "system.core_count").expect("runtime host hover");
        assert!(
            matches!(host_hover.contents, HoverContents::Scalar(MarkedString::String(text)) if text.contains("runtime host call system.core_count"))
        );
    }

    #[test]
    fn profile_context_can_extend_runner_with_implemented_manifest() {
        let adapter = AdapterManifest::new("custom", "Custom")
            .with_host_call(AdapterHostCall::new("custom.read", []));
        let context = ArcweftLspProfileContextBuilder::new(&adapter)
            .with_runner_kind(RuntimeHostRunnerKind::BrowserWeb)
            .with_implemented_adapter_manifest(&adapter)
            .build();

        let diagnostics =
            profile_manifest_conformance_diagnostics(&context, std::slice::from_ref(&adapter));

        assert!(diagnostics.is_empty());
        assert!(
            profile_completions(&context)
                .iter()
                .any(|item| item.label == "custom.read")
        );
    }

    #[test]
    fn profile_manifest_conformance_uses_runtime_host_report() {
        let adapter = AdapterManifest::new("custom", "Custom")
            .with_host_call(AdapterHostCall::new("custom.read", []));
        let context = ArcweftLspProfileContextBuilder::new(&adapter)
            .with_runner_kind(RuntimeHostRunnerKind::BrowserWeb)
            .build();

        let diagnostics =
            profile_manifest_conformance_diagnostics(&context, std::slice::from_ref(&adapter));

        assert_eq!(diagnostics.len(), 1);
        assert_eq!(
            diagnostics[0].code,
            Some(NumberOrString::String(
                "runtime_host.host_call.missing".to_owned()
            ))
        );
        assert_eq!(
            diagnostics[0].data.as_ref().unwrap()["requirement"],
            "custom.read"
        );
    }

    fn adapter_name(value: &str) -> AdapterCallableName {
        AdapterCallableName::try_new(value).expect("valid test callable name")
    }

    fn adapter_path<const N: usize>(segments: [&str; N]) -> AdapterCallablePath {
        AdapterCallablePath::try_new(segments.into_iter().map(adapter_name))
            .expect("test callable path is non-empty")
    }

    fn adapter_symbol_path<const N: usize>(segments: [&str; N]) -> AdapterSymbolPath {
        AdapterSymbolPath::try_new(segments.map(|segment| {
            AdapterSymbolSegment::try_new(segment).expect("valid test adapter symbol segment")
        }))
        .expect("test adapter symbol path is non-empty")
    }

    fn adapter_nominal_path<const N: usize>(segments: [&str; N]) -> AdapterNominalPath {
        AdapterNominalPath::try_new(segments.map(|segment| {
            AdapterNominalPathSegment::try_new(segment).expect("valid test adapter nominal segment")
        }))
        .expect("test adapter nominal path is non-empty")
    }

    fn empty_rust_mount() -> AdapterNominalPathPrefix {
        AdapterNominalPathPrefix::try_new([]).expect("empty Rust package mount is valid")
    }

    fn rust_package_id(value: &str) -> ArcweftRustPackageId {
        ArcweftRustPackageId::try_new(value).expect("valid test Rust package ID")
    }

    fn rust_type_path<const N: usize>(segments: [&str; N]) -> ArcweftRustTypePath {
        ArcweftRustTypePath::try_new(segments.map(|segment| {
            ArcweftRustTypePathSegment::try_new(segment).expect("valid test Rust path segment")
        }))
        .expect("test Rust type path is non-empty")
    }

    fn rust_nominal<const N: usize>(package: &str, segments: [&str; N]) -> ArcweftRustTypeRef {
        ArcweftRustTypeRef::Nominal {
            package: rust_package_id(package),
            path: rust_type_path(segments),
            arguments: Vec::new(),
        }
    }

    fn adapter_overload(value: usize) -> AdapterCallableOverloadIndex {
        AdapterCallableOverloadIndex::try_from_usize(value).expect("test overload fits")
    }

    fn adapter_signature<const N: usize>(
        parameters: [(&str, AdapterTypeKind); N],
        result: AdapterTypeKind,
    ) -> AdapterFunctionSignature {
        let parameters = parameters
            .into_iter()
            .enumerate()
            .map(|(index, (name, ty))| {
                AdapterFunctionParam::try_new(
                    AdapterCallableParameterIndex::try_from_usize(index)
                        .expect("test parameter index fits"),
                    Some(adapter_name(name)),
                    ty,
                    AdapterParameterPassing::PositionalOrNamed,
                    AdapterParameterPresence::Required,
                )
                .expect("test parameter is valid")
            })
            .collect();
        AdapterFunctionSignature::try_new(
            vec![
                AdapterParameterGroup::try_new(
                    AdapterCallableGroupIndex::try_from_usize(0).expect("initial group fits"),
                    parameters,
                )
                .expect("test parameter group is valid"),
            ],
            result,
        )
        .expect("test adapter signature is valid")
    }
}
