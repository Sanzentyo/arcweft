use crate::documents::DocumentSnapshot;
use crate::profiles::LspProfile;
use arcweft_lang_syntax::{incremental::ParsedSource, lint::lint_id_policy};
use arcweft_source::{
    Diagnostic as ArcDiagnostic, DiagnosticLabel, DiagnosticLabelStyle,
    DiagnosticSeverity as ArcDiagnosticSeverity, SourceSpan, SourceSpanValidationError,
};
use arcweft_verify::VerificationReport;
use arcweft_verify_lsp::{
    LspPositionMapper, diagnostics_from_report, profile_manifest_conformance_diagnostics,
};
use lsp_types::{
    CodeAction, Diagnostic, DiagnosticRelatedInformation, DiagnosticSeverity, Location,
    NumberOrString, Position, PublishDiagnosticsParams, Range, TextEdit,
};
use std::sync::Arc;

/// Diagnostics and actions for one editor snapshot and its resolved project.
#[derive(Clone, Debug)]
pub struct DocumentAnalysis {
    snapshot: DocumentSnapshot,
    diagnostics: Vec<Diagnostic>,
    actions: Vec<CodeAction>,
    verification_report: Option<Arc<VerificationReport>>,
}

impl DocumentAnalysis {
    /// Analyze a document using its own grammar lease and negotiated positions.
    pub fn analyze_snapshot(snapshot: &DocumentSnapshot, profile: &LspProfile) -> Self {
        let mut result = Self {
            snapshot: snapshot.clone(),
            diagnostics: Vec::new(),
            actions: Vec::new(),
            verification_report: None,
        };
        let parsed = snapshot.parsed_source();
        for error in parsed.diagnostics() {
            result.record(&error.diagnostic());
        }
        if parsed.diagnostics().is_empty() {
            match lint_id_policy(parsed) {
                Ok(lints) => {
                    for lint in lints {
                        result.record(lint.diagnostic());
                    }
                }
                Err(error) => result.record(
                    &ArcDiagnostic::new(ArcDiagnosticSeverity::Error, error.to_string())
                        .with_code("syntax.lint.projection")
                        .with_label(DiagnosticLabel::primary(
                            parsed.root_syntax().source_span(),
                            Some("attached syntax lint projection failed".to_owned()),
                        )),
                ),
            }
        }
        for diagnostic in project_source_diagnostics(profile) {
            result.record(diagnostic);
        }

        let document = snapshot.source_document();
        if let Some(accepted) = profile.accepted_environment()
            && let Some(source) = accepted.project().sources().get(document.identity())
            && Arc::ptr_eq(source.document(), document)
            && let Some(analysis) = accepted.analysis()
        {
            for diagnostic in analysis.final_analysis().diagnostics() {
                result.record(diagnostic);
            }
            if let Some(executable) = accepted.executable() {
                let report = executable.verification();
                result.diagnostics.extend(diagnostics_from_report(
                    report,
                    document,
                    snapshot.line_index(),
                ));
                result.verification_report = Some(Arc::clone(report));
            }
        }
        result
            .diagnostics
            .extend(profile_diagnostics(profile, parsed));
        result
    }

    fn record(&mut self, source: &ArcDiagnostic) {
        // Diagnostics from other files or revisions cannot contribute actions either.
        if let Ok((diagnostic, actions)) = self.snapshot.project_diagnostic(source) {
            self.diagnostics.push(diagnostic);
            self.actions.extend(actions);
        }
    }

    /// Exact document, version and position encoding of this analysis.
    pub const fn snapshot(&self) -> &DocumentSnapshot {
        &self.snapshot
    }

    /// Diagnostics emitted for the analyzed document.
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }

    pub(crate) fn diagnostic_actions(&self) -> &[CodeAction] {
        &self.actions
    }

    /// Verifier report retained for typed verifier code actions.
    pub fn verification_report(&self) -> Option<&VerificationReport> {
        self.verification_report.as_deref()
    }

    /// Publish only against the URI and version that produced the diagnostics.
    pub fn publish_diagnostics(&self) -> PublishDiagnosticsParams {
        PublishDiagnosticsParams::new(
            self.snapshot.uri().clone(),
            self.diagnostics.clone(),
            Some(self.snapshot.version()),
        )
    }
}

impl DocumentSnapshot {
    fn project_diagnostic(
        &self,
        source: &ArcDiagnostic,
    ) -> Result<(Diagnostic, Vec<CodeAction>), SourceSpanValidationError> {
        source.validate_source(self.source_document())?;
        let range = primary_span(source).map_or_else(start_range, |span| self.span_range(span));
        let mut actions = Vec::new();
        let mut suggestions = Vec::with_capacity(source.suggestions().len());
        for suggestion in source.suggestions() {
            let edits = suggestion
                .edits()
                .iter()
                .map(|edit| {
                    TextEdit::new(self.span_range(edit.span()), edit.replacement().to_owned())
                })
                .collect::<Vec<_>>();
            suggestions.push(serde_json::json!({
                "message": suggestion.message(),
                "applicability": suggestion.applicability(),
                "edits": edits.iter().map(|edit| serde_json::json!({
                    "range": edit.range,
                    "replacement": edit.new_text,
                })).collect::<Vec<_>>(),
            }));
            actions.extend(self.quick_fix(suggestion, edits));
        }
        actions.extend(
            source
                .commands()
                .iter()
                .map(|command| self.command_action(command)),
        );
        let diagnostic = Diagnostic {
            range,
            severity: Some(lsp_severity(source.severity())),
            code: source
                .code()
                .map(|code| NumberOrString::String(code.as_str().to_owned())),
            source: Some(lsp_source_name(source).to_owned()),
            message: source.message().to_owned(),
            related_information: self.related_information(source, range),
            data: (!suggestions.is_empty())
                .then(|| serde_json::json!({"suggestions": suggestions})),
            ..Diagnostic::default()
        };
        for action in &mut actions {
            action.diagnostics = Some(vec![diagnostic.clone()]);
        }
        Ok((diagnostic, actions))
    }

    fn span_range(&self, span: &SourceSpan) -> Range {
        self.line_index()
            .range_from_byte_span(span.range().start(), span.range().end())
    }

    fn related_information(
        &self,
        source: &ArcDiagnostic,
        primary: Range,
    ) -> Option<Vec<DiagnosticRelatedInformation>> {
        let location = |range, message| DiagnosticRelatedInformation {
            location: Location::new(self.uri().clone(), range),
            message,
        };
        let labels = source.labels().iter().map(|label| {
            let message = label.message().unwrap_or_else(|| match label.style() {
                DiagnosticLabelStyle::Primary => "primary location",
                DiagnosticLabelStyle::Secondary => "related location",
            });
            location(self.span_range(label.span()), message.to_owned())
        });
        let notes = source
            .notes()
            .iter()
            .map(|note| location(primary, note.clone()));
        let related = labels.chain(notes).collect::<Vec<_>>();
        (!related.is_empty()).then_some(related)
    }
}

fn profile_diagnostics(profile: &LspProfile, parsed: &ParsedSource) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    for diagnostic in profile.diagnostics() {
        // Only the same file and revision can subsume the profile error.
        // An invalid imported module must still be reported to the open file.
        if diagnostic.kind() == crate::profiles::LspProfileDiagnosticKind::ProjectSourceParse
            && diagnostic.source().is_some_and(|span| {
                parsed
                    .diagnostics()
                    .iter()
                    .any(|error| error.primary() == span)
            })
        {
            continue;
        }
        let compiler = diagnostic.project_compile_diagnostics();
        if compiler
            .iter()
            .all(|item| primary_span(item.diagnostic()).is_none())
        {
            diagnostics.push(profile_diagnostic(diagnostic));
        }
    }
    diagnostics.extend(profile_manifest_conformance_diagnostics(
        &profile.context(),
        profile.declared_manifests(),
    ));
    diagnostics
}

fn project_source_diagnostics(profile: &LspProfile) -> impl Iterator<Item = &ArcDiagnostic> {
    // The open document already contributes its current grammar diagnostics.
    profile
        .diagnostics()
        .iter()
        .flat_map(crate::profiles::LspProfileDiagnostic::project_compile_diagnostics)
        .filter(|item| item.syntax_diagnostic().is_none())
        .map(arcweft_compiler::project::ProjectCompileDiagnostic::diagnostic)
        .filter(|diagnostic| primary_span(diagnostic).is_some())
}

fn profile_diagnostic(diagnostic: &crate::profiles::LspProfileDiagnostic) -> Diagnostic {
    Diagnostic {
        range: start_range(),
        severity: Some(DiagnosticSeverity::WARNING),
        code: Some(NumberOrString::String(diagnostic.kind().code().to_owned())),
        source: Some("arcweft-lsp-profile".to_owned()),
        message: diagnostic.message().to_owned(),
        ..Diagnostic::default()
    }
}

fn primary_span(diagnostic: &ArcDiagnostic) -> Option<&SourceSpan> {
    diagnostic.span().or_else(|| {
        diagnostic
            .labels()
            .first()
            .map(arcweft_source::DiagnosticLabel::span)
    })
}

fn lsp_severity(severity: ArcDiagnosticSeverity) -> DiagnosticSeverity {
    match severity {
        ArcDiagnosticSeverity::Error => DiagnosticSeverity::ERROR,
        ArcDiagnosticSeverity::Warning => DiagnosticSeverity::WARNING,
        ArcDiagnosticSeverity::Info => DiagnosticSeverity::INFORMATION,
        ArcDiagnosticSeverity::Hint => DiagnosticSeverity::HINT,
    }
}

fn lsp_source_name(diagnostic: &ArcDiagnostic) -> &'static str {
    match diagnostic
        .code()
        .map(arcweft_source::DiagnosticCode::as_str)
    {
        Some(code) if code.starts_with("syntax.") || code.starts_with("AWF0") => "arcweft-syntax",
        Some(code) if code.starts_with("hir.") => "arcweft-hir",
        Some(code) if code.starts_with("sema.") || code.starts_with("AWF-EFX") => "arcweft-sema",
        Some(code) if code.starts_with("runtime.") => "arcweft-runtime",
        _ => "arcweft",
    }
}

fn start_range() -> Range {
    Range::new(Position::new(0, 0), Position::new(0, 0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::positions::PositionEncoding;
    use crate::test_support::{TestProject, agent_source};
    use arcweft_adapter_context::capabilities::RuntimeHostRunnerKind;
    use arcweft_adapter_context::manifest::{
        AdapterCallableGroupIndex, AdapterCallableName, AdapterCallableOverloadIndex,
        AdapterCallableParameterIndex, AdapterCallablePath, AdapterFunctionParam,
        AdapterFunctionSignature, AdapterManifest, AdapterParameterGroup, AdapterParameterPassing,
        AdapterParameterPresence, AdapterTypeKind,
    };
    use arcweft_core::effect::{
        RuntimeAssertion, RuntimeAssertionFailure, RuntimeAssertionGuardId, RuntimeAssertionProfile,
    };
    use arcweft_source::SourceRange;
    use arcweft_tooling::runtime_diagnostic::project_persisted_assertion_failure;

    fn open_fixture(source: &str, encoding: PositionEncoding) -> DocumentSnapshot {
        crate::documents::DocumentStore::default()
            .open(
                crate::test_support::open_params(
                    "file:///workspace/main.arcw".parse().unwrap(),
                    source,
                ),
                encoding,
            )
            .expect("attached LSP document")
    }

    fn analyze_fixture(
        source: &str,
        encoding: PositionEncoding,
        profile: &LspProfile,
    ) -> DocumentAnalysis {
        DocumentAnalysis::analyze_snapshot(&open_fixture(source, encoding), profile)
    }

    #[track_caller]
    fn diagnostic_by_code<'a>(analysis: &'a DocumentAnalysis, code: &str) -> &'a Diagnostic {
        let mut matching = analysis.diagnostics().iter().filter(|diagnostic| {
            matches!(&diagnostic.code, Some(NumberOrString::String(value)) if value == code)
        });
        let matched = matching
            .next()
            .unwrap_or_else(|| panic!("missing {code}: {:#?}", analysis.diagnostics()));
        assert!(
            matching.next().is_none(),
            "duplicate {code}: {:#?}",
            analysis.diagnostics()
        );
        matched
    }

    fn source_at(analysis: &DocumentAnalysis, range: Range) -> &str {
        let index = analysis.snapshot().line_index();
        let start = index.try_byte_offset_from_position(range.start).unwrap();
        let end = index.try_byte_offset_from_position(range.end).unwrap();
        &analysis.snapshot().text()[start..end]
    }

    #[track_caller]
    fn effect_sites<'a>(analysis: &'a DocumentAnalysis, contract: &str) -> Vec<&'a str> {
        let diagnostic = diagnostic_by_code(analysis, "AWF-EFX-001");
        assert_eq!(diagnostic.severity, Some(DiagnosticSeverity::ERROR));
        assert_eq!(diagnostic.source.as_deref(), Some("arcweft-sema"));
        assert_eq!(source_at(analysis, diagnostic.range), contract);
        diagnostic
            .related_information
            .as_ref()
            .expect("effect origins")
            .iter()
            .filter(|info| info.location.range != diagnostic.range)
            .map(|info| source_at(analysis, info.location.range))
            .collect()
    }

    fn analyze_project_fixture(source: &str, encoding: PositionEncoding) -> DocumentAnalysis {
        analyze_project_fixture_with_adapter(source, encoding, None)
    }

    #[test]
    fn rejected_call_diagnostic_preserves_the_call_range() {
        const SOURCE: &str = "fn identity(value: i64) -> i64 { value }\nflow main() -> Unit { identity(1i64, 2i64); }\nentry cli @entry.main { goto @flow.main }\n";
        for encoding in [PositionEncoding::Utf8, PositionEncoding::Utf16] {
            let analysis = analyze_project_fixture(SOURCE, encoding);
            let diagnostics = analysis
                .diagnostics()
                .iter()
                .filter(|diagnostic| {
                    diagnostic.code
                        == Some(NumberOrString::String(
                            "sema.call.no_viable_signature".into(),
                        ))
                })
                .collect::<Vec<_>>();
            let [diagnostic] = diagnostics.as_slice() else {
                panic!(
                    "one final callable diagnostic: {:?}",
                    analysis.diagnostics()
                );
            };
            assert_eq!(diagnostic.severity, Some(DiagnosticSeverity::ERROR));
            assert_eq!(
                diagnostic.range,
                Range::new(Position::new(1, 22), Position::new(1, 42))
            );
            assert!(analysis.verification_report().is_none());
        }
    }

    fn analyze_project_fixture_with_adapter(
        source: &str,
        encoding: PositionEncoding,
        adapter: Option<AdapterManifest>,
    ) -> DocumentAnalysis {
        let project = TestProject::new("lsp-diagnostics");
        project.write_manifest();
        let (profile, document) = project.open_agent(&agent_source(source), encoding);
        let profile = match adapter {
            Some(adapter) => profile.with_adapter_for_test(adapter),
            None => profile,
        };
        DocumentAnalysis::analyze_snapshot(&document, &profile)
    }

    #[test]
    fn lsp_projector_consumes_shared_runtime_assertion_diagnostic() {
        let source = "flow checks { assert.check(ready) }\n";
        let snapshot = open_fixture(source, PositionEncoding::Utf16);
        let document = snapshot.source_document();
        let condition_start = source.find("ready").expect("condition source");
        let condition_span = document
            .span(SourceRange::new(
                condition_start,
                condition_start + "ready".len(),
            ))
            .expect("condition span");
        let failure = RuntimeAssertionFailure::new(RuntimeAssertion::new(
            RuntimeAssertionGuardId::try_from_bytes([0x51; 16]).expect("fixture guard"),
            "ready".to_owned(),
            "runtime condition failed".to_owned(),
            RuntimeAssertionProfile::Always,
        ));
        let diagnostic = project_persisted_assertion_failure(&failure, Some(condition_span))
            .to_source_diagnostic();
        let (projected, _) = snapshot
            .project_diagnostic(&diagnostic)
            .expect("runtime diagnostic belongs to exact source revision");

        assert_eq!(
            projected.code,
            Some(NumberOrString::String(
                "runtime.assertion_failed".to_owned()
            ))
        );
        assert_eq!(projected.source.as_deref(), Some("arcweft-runtime"));
        assert_eq!(projected.range.start.line, 0);
        assert_eq!(
            projected.range.end.character - projected.range.start.character,
            5
        );
    }

    #[test]
    fn a_lint_or_its_edit_cannot_be_rebound_to_a_same_length_revision() {
        let first = open_fixture("flow @flow.first {}", PositionEncoding::Utf16);
        let next = open_fixture("flow @flow.other {}", PositionEncoding::Utf16);
        let original = first.source_document();
        let current = next.source_document();
        let lints = lint_id_policy(first.parsed_source()).unwrap();
        let old = lints
            .iter()
            .find(|lint| lint.code() == arcweft_lang_syntax::lint::SyntaxLintCode::ExplicitDeclId)
            .unwrap()
            .diagnostic();
        let [suggestion] = old.suggestions() else {
            panic!("explicit flow identity has one suggested edit");
        };
        // Only the edit is stale. The current label alone passes validation.
        let fresh = ArcDiagnostic::new(old.severity(), old.message())
            .with_span(current.span(old.span().unwrap().range()).unwrap());
        assert!(first.project_diagnostic(old).is_ok());
        assert!(next.project_diagnostic(&fresh).is_ok());
        let mixed = fresh.with_suggestion(suggestion.clone());
        for diagnostic in [old, &mixed] {
            assert!(matches!(
                next.project_diagnostic(diagnostic),
                Err(SourceSpanValidationError::WrongRevision { expected, actual })
                    if expected == current.identity().revision()
                        && actual == original.identity().revision()
            ));
        }
    }

    #[test]
    fn each_suggestion_is_offered_as_one_complete_nonoverlapping_edit() {
        use arcweft_source::{DiagnosticApplicability, DiagnosticSuggestion, SourceEdit};
        let snapshot = open_fixture("10%3", PositionEncoding::Utf16);
        let span = |start, end| {
            snapshot
                .source_document()
                .span(SourceRange::new(start, end))
                .unwrap()
        };
        let insert = |at| SourceEdit::new(span(at, at), " ");
        let spaces =
            DiagnosticSuggestion::new("space remainder", DiagnosticApplicability::MaybeIncorrect)
                .with_edit(insert(3))
                .with_edit(insert(2));
        let overlap = DiagnosticSuggestion::new(
            "conflicting edits",
            DiagnosticApplicability::MachineApplicable,
        )
        .with_edit(SourceEdit::new(span(1, 3), "0 % "))
        .with_edit(SourceEdit::new(span(2, 3), " % "));
        let source = ArcDiagnostic::new(ArcDiagnosticSeverity::Error, "remainder")
            .with_span(span(2, 3))
            .with_suggestion(spaces)
            .with_suggestion(overlap);
        let (_, actions) = snapshot.project_diagnostic(&source).unwrap();
        let [action] = actions.as_slice() else {
            panic!("only the complete repair is executable")
        };
        let changes = action.edit.as_ref().unwrap().changes.as_ref().unwrap();
        let edits = &changes[snapshot.uri()];
        let mut repaired = snapshot.text().to_owned();
        for edit in edits.iter().rev() {
            let index = snapshot.line_index();
            let from = index
                .try_byte_offset_from_position(edit.range.start)
                .unwrap();
            let to = index.try_byte_offset_from_position(edit.range.end).unwrap();
            repaired.replace_range(from..to, &edit.new_text);
        }
        assert_eq!(repaired, "10 % 3");
    }

    #[test]
    fn propagation_diagnostics_project_exact_try_operator() {
        for (parameter_type, expression, code, utf16, utf8) in [
            (
                "Result<i64, String>",
                "try value",
                "sema.try.error_mismatch",
                12..15,
                14..17,
            ),
            (
                "Need<Result<i64, String>>",
                "try await value",
                "sema.try.error_mismatch",
                12..15,
                14..17,
            ),
        ] {
            let source = format!(
                "fn demo(value: {parameter_type}) -> Result<i64, i64> {{\n    /* 前 */ {expression}\n}}\n"
            );
            let result_start = source
                .find("Result<i64, i64>")
                .expect("fixture declares a Result return");
            let result_end = result_start + "Result<i64, i64>".len();
            let result_start = u32::try_from(result_start).expect("fixture position fits LSP");
            let result_end = u32::try_from(result_end).expect("fixture position fits LSP");
            for (encoding, expected) in [
                (PositionEncoding::Utf16, utf16.clone()),
                (PositionEncoding::Utf8, utf8.clone()),
            ] {
                let analysis = analyze_project_fixture(&source, encoding);
                let diagnostic = analysis
                    .diagnostics()
                    .iter()
                    .find(|diagnostic| {
                        diagnostic.code == Some(NumberOrString::String(code.to_owned()))
                    })
                    .unwrap_or_else(|| {
                        panic!(
                            "missing {code} for {expression} under {encoding:?}: {:#?}",
                            analysis.diagnostics()
                        )
                    });

                assert_eq!(diagnostic.severity, Some(DiagnosticSeverity::ERROR));
                assert_eq!(
                    diagnostic.range,
                    Range::new(
                        Position::new(1, expected.start),
                        Position::new(1, expected.end),
                    )
                );
                let related = diagnostic
                    .related_information
                    .as_ref()
                    .expect("return boundary is projected as related information");
                assert!(
                    related.iter().any(|information| {
                        information.location.range
                            == Range::new(
                                Position::new(0, result_start),
                                Position::new(0, result_end),
                            )
                    }),
                    "related propagation boundary was {related:#?}"
                );
            }
        }
    }

    #[test]
    fn diagnostics_do_not_bypass_registered_callable_catalog() {
        let source = r#"
flow @flow.main main {
    let value = custom_echo("hello")
}
"#;
        let default_analysis = analyze_project_fixture(source, PositionEncoding::Utf16);
        let check = |analysis: &DocumentAnalysis| {
            let diagnostic = diagnostic_by_code(analysis, "sema.call.unknown_target");
            assert_eq!(diagnostic.severity, Some(DiagnosticSeverity::ERROR));
            assert_eq!(source_at(analysis, diagnostic.range), "custom_echo");
            assert!(analysis.verification_report().is_none());
        };
        check(&default_analysis);

        let adapter = AdapterManifest::new("custom", "Custom").with_function_signature(
            AdapterCallablePath::single(
                AdapterCallableName::try_new("custom_echo").expect("valid callable name"),
            ),
            AdapterCallableOverloadIndex::try_from_usize(0).expect("zero overload fits"),
            AdapterFunctionSignature::try_new(
                vec![
                    AdapterParameterGroup::try_new(
                        AdapterCallableGroupIndex::try_from_usize(0).expect("initial group fits"),
                        vec![
                            AdapterFunctionParam::try_new(
                                AdapterCallableParameterIndex::try_from_usize(0)
                                    .expect("parameter index fits"),
                                Some(
                                    AdapterCallableName::try_new("value")
                                        .expect("valid parameter name"),
                                ),
                                AdapterTypeKind::String,
                                AdapterParameterPassing::PositionalOrNamed,
                                AdapterParameterPresence::Required,
                            )
                            .expect("valid parameter"),
                        ],
                    )
                    .expect("valid initial group"),
                ],
                AdapterTypeKind::String,
            )
            .expect("valid callable signature"),
            [],
        );
        let profile_analysis =
            analyze_project_fixture_with_adapter(source, PositionEncoding::Utf16, Some(adapter));

        // A profile overlay cannot register a new callable in an accepted catalog.
        check(&profile_analysis);
    }

    #[test]
    fn diagnostics_accept_standard_enum_variant_shorthand() {
        let source = r"
fn round_trip(value: String) -> Result<DataValue, DataError> {
    let bytes = try data.encode(value, .Json)
    data.decode(bytes, .Json)
}
";
        let analysis = analyze_project_fixture(source, PositionEncoding::Utf16);

        assert!(
            analysis.verification_report().is_some(),
            "{:#?}",
            analysis.diagnostics()
        );
        assert!(
            !analysis
                .diagnostics()
                .iter()
                .any(|d| d.severity == Some(DiagnosticSeverity::ERROR)),
            "{:#?}",
            analysis.diagnostics()
        );
    }

    #[test]
    fn diagnostics_publish_numeric_fallback_warning() {
        let source = r"
flow @flow.closure_numeric_fallback closure_numeric_fallback {
    let fallback = || 1
}
";
        let analysis = analyze_project_fixture(source, PositionEncoding::Utf16);
        let diagnostic = analysis
            .diagnostics()
            .iter()
            .find(|diagnostic| {
                diagnostic.code
                    == Some(NumberOrString::String(
                        "sema.numeric.fallback_in_inferred_closure".into(),
                    ))
            })
            .expect("numeric fallback warning diagnostic");

        assert_eq!(diagnostic.severity, Some(DiagnosticSeverity::WARNING));
        assert_eq!(diagnostic.source.as_deref(), Some("arcweft-sema"));
        assert_eq!(source_at(&analysis, diagnostic.range), "1");
    }

    #[test]
    fn diagnostics_include_stable_syntax_lint_codes() {
        let source = r"
flow @flow.opening start {
}
";
        let profile = LspProfile::default_for_runner(RuntimeHostRunnerKind::Native);
        let analysis = analyze_fixture(source, PositionEncoding::Utf16, &profile);
        let diagnostic = analysis
            .diagnostics()
            .iter()
            .find(|diagnostic| diagnostic.code == Some(NumberOrString::String("AWF0102".into())))
            .expect("identity mismatch diagnostic");

        assert_eq!(diagnostic.severity, Some(DiagnosticSeverity::ERROR));
        assert_eq!(diagnostic.source.as_deref(), Some("arcweft-syntax"));
    }

    #[test]
    fn missing_as_points_to_the_public_name_without_offering_a_machine_edit() {
        let source = "pub view Card() {\n    export part タイトル heading\n    Panel()\n}\n";
        let profile = LspProfile::default_for_runner(RuntimeHostRunnerKind::Native);
        for (encoding, start) in [(PositionEncoding::Utf16, 21), (PositionEncoding::Utf8, 29)] {
            let analysis = analyze_fixture(source, encoding, &profile);
            let diagnostic = diagnostic_by_code(&analysis, "view::export_part_missing_as");
            assert_eq!(diagnostic.source.as_deref(), Some("arcweft"));
            assert_eq!(
                diagnostic.range,
                Range::new(Position::new(1, start), Position::new(1, start + 7))
            );
            assert_eq!(source_at(&analysis, diagnostic.range), "heading");
            assert!(
                diagnostic
                    .related_information
                    .as_ref()
                    .is_some_and(|items| items
                        .iter()
                        .any(|info| info.location.range == diagnostic.range))
            );
            assert!(analysis.diagnostic_actions().is_empty());
            let data = diagnostic.data.as_ref().expect("recovery information");
            let suggestions = data["suggestions"].as_array().unwrap();
            assert_eq!(suggestions.len(), 1);
            assert_eq!(suggestions[0]["applicability"], "unspecified");
            assert_eq!(suggestions[0]["edits"], serde_json::json!([]));
        }
    }

    #[test]
    fn bare_flow_item_uses_generic_declaration_only_syntax_diagnostics() {
        let source = "alice: hello\npub character bob {}\n";
        let profile = LspProfile::default_for_runner(RuntimeHostRunnerKind::Native);
        let analysis = analyze_fixture(source, PositionEncoding::Utf16, &profile);
        let diagnostic = analysis
            .diagnostics()
            .iter()
            .find(|diagnostic| {
                diagnostic.code == Some(NumberOrString::String("syntax.parse".to_owned()))
            })
            .expect("generic syntax diagnostic is published");

        assert_eq!(diagnostic.source.as_deref(), Some("arcweft-syntax"));
        assert_eq!(diagnostic.severity, Some(DiagnosticSeverity::ERROR));
        assert_eq!(diagnostic.range.start, Position::new(0, 0));
        assert_eq!(diagnostic.range.end, Position::new(0, 12));
        assert!(analysis.diagnostic_actions().is_empty());
        let data = diagnostic.data.as_ref().expect("generic recovery data");
        assert_eq!(data["suggestions"][0]["applicability"], "unspecified");
        assert_eq!(data["suggestions"][0]["edits"], serde_json::json!([]));
    }

    #[test]
    fn diagnostics_respect_allow_attribute_for_flow_module_mismatch() {
        let source = r"
mod route.opening

#[allow(id::flow_module_mismatch)]
flow @flow.prologue {
}
";
        let profile = LspProfile::default_for_runner(RuntimeHostRunnerKind::Native);
        let analysis = analyze_fixture(source, PositionEncoding::Utf16, &profile);

        let [hint] = analysis.diagnostics() else {
            panic!("only the explicit declaration hint should remain")
        };
        assert_eq!(hint.code, Some(NumberOrString::String("AWF0103".into())));
        assert_eq!(hint.severity, Some(DiagnosticSeverity::HINT));
    }

    #[test]
    fn diagnostics_respect_source_generated_attribute_for_decl_identity() {
        let source = r"
#![generated(tool)]
flow @flow.opening opening {
}

flow @flow.opening start {
}
";
        let profile = LspProfile::default_for_runner(RuntimeHostRunnerKind::Native);
        let analysis = analyze_fixture(source, PositionEncoding::Utf16, &profile);

        assert!(analysis.diagnostics().iter().any(|diagnostic| {
            diagnostic.code == Some(NumberOrString::String("AWF0104".into()))
                && diagnostic.severity == Some(DiagnosticSeverity::INFORMATION)
        }));
        assert!(!analysis.diagnostics().iter().any(|diagnostic| {
            diagnostic.code == Some(NumberOrString::String("AWF0101".into()))
        }));
        assert!(analysis.diagnostics().iter().any(|diagnostic| {
            diagnostic.code == Some(NumberOrString::String("AWF0102".into()))
                && diagnostic.severity == Some(DiagnosticSeverity::ERROR)
        }));
    }

    #[test]
    fn diagnostics_surface_public_abi_anonymous_sum_warning() {
        let source = r"
pub type Payload = String | Bytes
";
        let analysis = analyze_project_fixture(source, PositionEncoding::Utf16);
        let diagnostic = analysis
            .diagnostics()
            .iter()
            .find(|diagnostic| {
                diagnostic.code
                    == Some(NumberOrString::String(
                        "sema.public_abi.anonymous_sum".to_owned(),
                    ))
            })
            .expect("public ABI anonymous sum warning is surfaced");
        assert_eq!(diagnostic.severity, Some(DiagnosticSeverity::WARNING));
        assert_eq!(source_at(&analysis, diagnostic.range), "Payload");
    }

    #[test]
    fn unused_effects_in_a_valid_upper_bound_have_no_fix() {
        let source = "fn bounded() effects { fs.read, debug.record } {}";
        let analysis = analyze_project_fixture(source, PositionEncoding::Utf16);
        assert!(
            analysis.verification_report().is_some(),
            "{:?}",
            analysis.diagnostics()
        );
        let range = analysis
            .snapshot()
            .line_index()
            .range_from_byte_span(0, source.len());
        assert!(crate::features::actions::actions(&analysis, range).is_empty());
    }

    #[test]
    fn diagnostics_surface_upper_bound_exceeded_effect_error() {
        let source = r#"
extern capability fs {
    fn read_text(path: String) -> String effects { fs.read }
    fn read_metadata(path: String) -> String effects { fs.read }
    fn read_dormant(path: String) -> String effects { fs.read }
}

fn unrelated_read() -> String effects { fs.read } {
    fs.read_metadata(path = "unrelated.arcw")
}

fn unused_factory() -> ((Unit) -> String effects { fs.read }) {
    |_unit: Unit| -> String { fs.read_dormant(path = "dormant.arcw") }
}

fn load_story() -> String
effects {}
{
    fs.read_text(path = "story.arcw")
}
"#;
        let analysis = analyze_project_fixture(source, PositionEncoding::Utf16);

        let sites = effect_sites(&analysis, "effects {}");
        assert_eq!(sites, [r#"fs.read_text(path = "story.arcw")"#]);
    }

    #[test]
    fn diagnostics_surface_returned_closure_effect_trace() {
        let source = r#"
extern capability fs {
    fn read_text(path: String) -> String effects { fs.read }
}

fn make_loader(
    load: (String) -> String effects { fs.read }
) -> ((Unit) -> String effects { fs.read }) {
    |_unit: Unit| -> String { load("story.arcw") }
}

flow @flow.returned_closure_callback_call returned_closure_callback_call
effects { }
{
    let loader = make_loader(|path: String| -> String {
        fs.read_text(path = path)
    })
    let body = loader(())
}
"#;
        let analysis = analyze_project_fixture(source, PositionEncoding::Utf16);

        let sites = effect_sites(&analysis, "effects { }");
        assert_eq!(sites.len(), 4, "{sites:?}");
        assert!(sites.contains(&"loader(())"));
        assert!(sites.contains(&"fs.read_text(path = path)"));
        assert!(sites.contains(&"load"));
        assert!(sites.iter().any(|site| site.starts_with("make_loader(")));
    }

    #[test]
    fn diagnostics_surface_performed_effect_trace() {
        let source = r"
fn await_avatar(avatar: Need<Result<String, String>>) -> Result<String, String>
effects { }
{
    await avatar
}
";
        let analysis = analyze_project_fixture(source, PositionEncoding::Utf16);

        assert_eq!(effect_sites(&analysis, "effects { }"), ["await avatar"]);
    }

    #[test]
    fn diagnostics_include_machine_applicable_suggestions_in_lsp_data() {
        let source = r"
flow @flow.opening {
}
";
        let profile = LspProfile::default_for_runner(RuntimeHostRunnerKind::Native);
        let analysis = analyze_fixture(source, PositionEncoding::Utf16, &profile);
        let diagnostic = diagnostic_by_code(&analysis, "AWF0103");
        assert_eq!(diagnostic.severity, Some(DiagnosticSeverity::HINT));
        assert_eq!(diagnostic.source.as_deref(), Some("arcweft-syntax"));
        let data = diagnostic.data.as_ref().expect("suggestion data");
        let [action] = analysis.diagnostic_actions() else {
            panic!("one identity edit")
        };
        assert_eq!(action.is_preferred, Some(true));
        let suggestion = &data["suggestions"][0];
        assert_eq!(suggestion["applicability"], "machine_applicable");
        let edits = suggestion["edits"].as_array().unwrap();
        assert_eq!(edits.len(), 1);
        let range: Range = serde_json::from_value(edits[0]["range"].clone()).unwrap();
        let replacement = edits[0]["replacement"].as_str().unwrap();
        let changes = action.edit.as_ref().unwrap().changes.as_ref().unwrap();
        let [edit] = changes[analysis.snapshot().uri()].as_slice() else {
            panic!("one edit")
        };
        assert_eq!(edit.range, range);
        assert_eq!(edit.new_text, replacement);
        let mut fixed = source.to_owned();
        let index = analysis.snapshot().line_index();
        let start = index.try_byte_offset_from_position(range.start).unwrap();
        let end = index.try_byte_offset_from_position(range.end).unwrap();
        fixed.replace_range(start..end, replacement);
        assert_eq!(fixed, "\nflow opening {\n}\n");
        let accepted = analyze_fixture(&fixed, PositionEncoding::Utf16, &profile);
        assert!(
            accepted.diagnostics().is_empty(),
            "{:?}",
            accepted.diagnostics()
        );
    }
}
