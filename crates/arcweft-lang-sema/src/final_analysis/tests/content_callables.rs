use crate::{
    callable::{
        CallAnalysisOutcome, CallableAttachedContentExecution, CallableAttachedContentPolicy,
        CallableParameterCoordinate, CallableParameterIndex, CallableParameterPresence,
        CheckedAttachedContentAdmission, CheckedCallApplication, CheckedCallAttachedContentOperand,
        CheckedCallExecutionSource, CheckedCallOperandDestination, CheckedCallRuntimeOperand,
        CheckedContentRole, CheckedFmtFailurePolicy, FmtParameterId,
    },
    checked_rich_text::{
        CheckedContentEmission, CheckedContentInsertion, CheckedDialogueToken,
        CheckedDisplayScalar, CheckedDisplayWitness, CheckedExpressionValueSource,
    },
    final_analysis::{
        CheckedCompileTimeValue, CheckedContentFxApplication, CheckedContentFxBinding,
        CheckedExpressionResolution, CheckedFxBindingDecision, CheckedFxConstructorArgumentValue,
        CheckedFxDefinitionRef, CheckedFxGraphExpression, CheckedFxSourceParameter,
        CheckedFxSymbolicValue, CheckedProjectFxDefinition, FinalSemanticAnalysis,
    },
    semantic_coordinate::{SemanticCoordinateIndex, StableCheckedValueCoordinate},
};
use arcweft_presentation::{
    fx::{BuiltinFxCallableRowId, BuiltinFxParameterId},
    rich_text::{
        PresentationContentCallableDefinitionId, PresentationContentCallableParameterId,
        RichTextStyleSelector,
    },
};

use super::{analyze, fixture, fixture_registration_error};

fn content_insertions(report: &FinalSemanticAnalysis) -> Vec<&CheckedContentInsertion> {
    fn visit<'a>(
        tokens: &'a [CheckedDialogueToken],
        insertions: &mut Vec<&'a CheckedContentInsertion>,
    ) {
        for token in tokens {
            let CheckedDialogueToken::ContentInsert(insertion) = token else {
                continue;
            };
            insertions.push(insertion);
            if let Some(content) = insertion.argument().checked_content() {
                visit(content.content().tokens(), insertions);
            }
        }
    }

    let mut insertions = Vec::new();
    for (_, expression) in report.expressions() {
        if let CheckedExpressionResolution::DialogueApplication { rich_text, .. } =
            expression.resolution()
        {
            visit(rich_text.content().tokens(), &mut insertions);
        }
    }
    insertions
}

fn content_values(
    report: &FinalSemanticAnalysis,
) -> Vec<(
    arcweft_lang_hir::identity::ExprId,
    &CheckedExpressionValueSource,
)> {
    let mut values = Vec::new();
    for (_, expression) in report.expressions() {
        let CheckedExpressionResolution::DialogueApplication { rich_text, .. } =
            expression.resolution()
        else {
            continue;
        };
        for token in rich_text.content().tokens() {
            if let CheckedDialogueToken::Interpolation {
                expression,
                source,
                witness: Some(CheckedDisplayWitness::Content),
            } = token
            {
                values.push((*expression, source));
            }
        }
    }
    values
}

#[test]
fn fmt_on_error_shorthand_discard_selects_the_inline_failure_type() {
    let fixture = fixture(
        r#"
pub character alice { display = "Alice" }

flow @flow.root root {
    let score: i64 = 42i64
    alice(id=@say.story.greeting)[#[fmt(score, on_error=.discard)][p]]
}
"#,
        None,
    );
    let report = analyze(&fixture).expect("fmt's contextual on_error type admits .discard");
    let discard = report
        .expressions()
        .find_map(|(_, expression)| match expression.resolution() {
            CheckedExpressionResolution::Variant(variant)
                if variant.selected().diagnostic_name() == Some("discard") =>
            {
                Some(expression)
            }
            _ => None,
        })
        .expect("discard retains its checked variant fact");
    assert!(matches!(
        discard.value_type(),
        Some(crate::types::TypeKind::Named(name)) if name == "InlineFailure"
    ));
}

#[test]
fn fmt_on_error_fully_qualified_discard_selects_the_inline_failure_type() {
    let fixture = fixture(
        r#"
pub enum DialogueMood { Calm, Bright }

fn dialogue_mood() -> DialogueMood { DialogueMood.Bright }
fn fallback_policy() -> InlineFailure {
    InlineFailure.fallback(InlineFallback.value_plain)
}

pub character alice { display = "Alice" }

flow @flow.root root {
    let score: i64 = 42i64
    alice(id=@say.story.greeting)[#[fmt(score, on_error=InlineFailure.discard)][p]]
}
"#,
        None,
    );
    let report = analyze(&fixture).expect("fully qualified InlineFailure case is accepted");
    let discard = report
        .expressions()
        .find_map(|(_, expression)| match expression.resolution() {
            CheckedExpressionResolution::Variant(variant)
                if variant.selected().diagnostic_name() == Some("discard") =>
            {
                Some(expression)
            }
            _ => None,
        })
        .expect("discard retains its checked variant fact");
    assert!(matches!(
        discard.value_type(),
        Some(crate::types::TypeKind::Named(name)) if name == "InlineFailure"
    ));
    let bright = report
        .expressions()
        .find_map(|(_, expression)| match expression.resolution() {
            CheckedExpressionResolution::Variant(variant)
                if variant.selected().diagnostic_name() == Some("Bright") =>
            {
                Some(expression)
            }
            _ => None,
        })
        .expect("project enum case retains its checked variant fact");
    assert!(matches!(
        bright.value_type(),
        Some(crate::types::TypeKind::ProjectNominal(nominal))
            if nominal.declaration().name().as_str() == "DialogueMood"
    ));
    let plain = report
        .expressions()
        .find_map(|(_, expression)| match expression.resolution() {
            CheckedExpressionResolution::Variant(variant)
                if variant.selected().diagnostic_name() == Some("value_plain") =>
            {
                Some(expression)
            }
            _ => None,
        })
        .expect("policy graph unit case retains its checked variant fact");
    assert!(matches!(
        plain.value_type(),
        Some(crate::types::TypeKind::Named(name)) if name == "InlineFallback"
    ));
}

#[test]
fn fmt_options_are_closed_and_typed() {
    let valid = fixture(
        r##"
pub character alice { display = "Alice" }

flow @flow.root root {
    let score: i64 = 42i64
    alice(id=@say.story.greeting)[#[fmt(score, style="number", locale="ja-JP", currency="JPY", none="--", color=rgb("#a8b5ff"))][p]]
}
"##,
        None,
    );
    analyze(&valid).expect("fmt accepts its declared option types");

    for arguments in [
        "style=42i64",
        "locale=true",
        "currency=42i64",
        "none=false",
        "color=\"blue\"",
        "fallback=42i64",
        "discard_error=1i64",
        "unknown_option=\"value\"",
    ] {
        let invalid = fixture(
            &format!(
                r#"
pub character alice {{ display = "Alice" }}

flow @flow.root root {{
    let score: i64 = 42i64
    alice(id=@say.story.greeting)[#[fmt(score, {arguments})][p]]
}}
"#
            ),
            None,
        );
        let report = analyze(&invalid).expect("rejected fmt calls remain inspectable");
        let calls = report.calls().collect::<Vec<_>>();
        assert!(
            calls
                .iter()
                .any(|(_, call)| matches!(call.outcome(), CallAnalysisOutcome::Rejected(_))),
            "fmt rejects invalid option expression `{arguments}`; outcomes: {:?}",
            calls
                .iter()
                .map(|(_, call)| call.outcome())
                .collect::<Vec<_>>()
        );
    }
}

#[test]
fn fmt_failure_aliases_are_exclusive_by_presence() {
    for arguments in [
        "on_error=.discard, fallback=\"?\"",
        "fallback=\"?\", discard_error=true",
        "on_error=.discard, discard_error=true",
    ] {
        let invalid = fixture(
            &format!(
                r#"
pub character alice {{ display = "Alice" }}

flow @flow.root root {{
    let score: i64 = 42i64
    alice(id=@say.story.greeting)[#[fmt(score, {arguments})][p]]
}}
"#
            ),
            None,
        );
        match analyze(&invalid) {
            Ok(report) => {
                let calls = report.calls().collect::<Vec<_>>();
                assert!(
                    calls.iter().any(|(_, call)| {
                        matches!(call.outcome(), CallAnalysisOutcome::Rejected(_))
                    }),
                    "fmt rejects simultaneous failure aliases `{arguments}`; outcomes: {:?}",
                    calls
                        .iter()
                        .map(|(_, call)| call.outcome())
                        .collect::<Vec<_>>()
                );
            }
            Err(crate::final_analysis::FinalSemanticAnalysisError::ExpressionTypeUnavailable {
                ..
            }) => {}
            Err(error) => panic!("fmt alias conflict has a rejected call outcome: {error:?}"),
        }
    }
}

fn selected_fmt_parameter<'a>(
    application: &'a CheckedCallApplication,
    parameter: FmtParameterId,
) -> Option<&'a CheckedCallExecutionSource> {
    let index = CallableParameterIndex::try_from_usize(parameter.index()).ok()?;
    let coordinate = CallableParameterCoordinate::new(application.core().current_group(), index);
    application
        .core()
        .execution()
        .arguments()
        .iter()
        .flat_map(|argument| argument.slots())
        .find(|slot| slot.destination() == &CheckedCallOperandDestination::Parameter(coordinate))
        .map(|slot| slot.source())
}

#[test]
fn ordinary_fmt_call_exposes_its_selected_typed_projection() {
    let fixture = fixture(
        r#"
flow @flow.root root {
    let score: i64 = 42i64
    let content = fmt(score, style="number")
}
"#,
        None,
    );
    let report = analyze(&fixture).expect("ordinary fmt call has a checked Content result");
    let calls = report.calls().collect::<Vec<_>>();
    let [(_, call)] = calls.as_slice() else {
        panic!("one ordinary fmt call is retained")
    };
    let application = call
        .selected_application()
        .expect("ordinary fmt call is selected");
    let fmt = application
        .format_call()
        .expect("selected fmt call owns the normalized projection");
    assert_eq!(fmt.call_source().raw().expression(), calls[0].0);
    assert_eq!(
        fmt.value(),
        selected_fmt_parameter(application, FmtParameterId::Value).expect("fmt primary operand")
    );
    assert_eq!(
        fmt.witness(),
        &CheckedDisplayWitness::Scalar(CheckedDisplayScalar::SignedInteger(
            crate::checked_rich_text::CheckedDisplayIntegerWidth::Bits64
        ))
    );
    assert_eq!(
        fmt.style(),
        selected_fmt_parameter(application, FmtParameterId::Style)
    );
    assert!(matches!(
        fmt.failure_policy(),
        CheckedFmtFailurePolicy::InheritCharacterDialogue
    ));
}

#[test]
fn fmt_content_interpolation_retains_selected_sources_and_policy() {
    for (policy, policy_parameter, policy_kind) in [
        ("on_error=.discard", FmtParameterId::OnError, 0),
        ("fallback=\"unavailable\"", FmtParameterId::Fallback, 1),
        ("discard_error=false", FmtParameterId::DiscardError, 2),
    ] {
        let fixture = fixture(
            &format!(
                r##"
pub character alice {{ display = "Alice" }}

flow @flow.root root {{
    let score: i64 = 42i64
    alice(id=@say.story.greeting)[#[fmt(score, style="number", locale="ja-JP", currency="JPY", none="--", color=rgb("#a8b5ff"), {policy})][p]]
}}
"##,
            ),
            None,
        );
        let report = analyze(&fixture).expect("typed fmt content call");
        let (owner, application) = report
            .calls()
            .find_map(|(owner, call)| {
                let application = call.selected_application()?;
                matches!(
                    application
                        .core()
                        .candidates()
                        .selected()
                        .schema()
                        .validator(),
                    crate::callable::CallableValidator::Format
                )
                .then_some((owner, application))
            })
            .expect("fmt interpolation retains its selected typed call");
        let fmt = application
            .format_call()
            .expect("selected fmt call owns the normalized projection");
        assert_eq!(
            fmt.witness(),
            &CheckedDisplayWitness::Scalar(CheckedDisplayScalar::SignedInteger(
                crate::checked_rich_text::CheckedDisplayIntegerWidth::Bits64
            ))
        );
        assert_eq!(fmt.call_source().raw().expression(), owner);
        let content_values = content_values(&report);
        let [(content_expression, content_source)] = content_values.as_slice() else {
            panic!("one exact Content interpolation is retained")
        };
        assert_eq!(*content_expression, owner);
        assert_eq!(content_source.raw(), owner);
        assert_eq!(
            fmt.value(),
            selected_fmt_parameter(application, FmtParameterId::Value)
                .expect("fmt selected value operand")
        );
        for parameter in [
            FmtParameterId::Style,
            FmtParameterId::Locale,
            FmtParameterId::Currency,
            FmtParameterId::NoneValue,
            FmtParameterId::Color,
        ] {
            assert_eq!(
                match parameter {
                    FmtParameterId::Style => fmt.style(),
                    FmtParameterId::Locale => fmt.locale(),
                    FmtParameterId::Currency => fmt.currency(),
                    FmtParameterId::NoneValue => fmt.none(),
                    FmtParameterId::Color => fmt.color(),
                    _ => unreachable!(),
                },
                selected_fmt_parameter(application, parameter),
                "fmt option {parameter:?} keeps its selected source"
            );
        }
        let selected_policy =
            selected_fmt_parameter(application, policy_parameter).expect("selected policy operand");
        match (policy_kind, fmt.failure_policy()) {
            (0, CheckedFmtFailurePolicy::OnError(source))
            | (1, CheckedFmtFailurePolicy::FallbackText(source))
            | (2, CheckedFmtFailurePolicy::DiscardError(source)) => {
                assert_eq!(source.raw(), selected_policy.raw());
                assert_eq!(source.coordinate(), selected_policy.coordinate());
            }
            _ => panic!("fmt policy alias is normalized to the matching typed variant"),
        }
    }
}

#[test]
fn fmt_option_primary_selects_inner_witness_without_a_none_text() {
    let fixture = fixture(
        r#"
pub character alice { display = "Alice" }

flow @flow.root root {
    let nickname: Option<String> = Some("Ada")
    alice(id=@say.story.greeting)[#[fmt(nickname, on_error=.discard)][p]]
}
"#,
        None,
    );
    let report = analyze(&fixture).expect("fmt handles Option through its failure policy");
    let fmt = report
        .calls()
        .find_map(|(_, call)| {
            let application = call.selected_application()?;
            matches!(
                application
                    .core()
                    .candidates()
                    .selected()
                    .schema()
                    .validator(),
                crate::callable::CallableValidator::Format
            )
            .then(|| application.format_call())
            .flatten()
        })
        .expect("selected fmt call retains its admission witness");
    assert_eq!(
        fmt.witness(),
        &CheckedDisplayWitness::Option(Box::new(CheckedDisplayScalar::String))
    );
    assert!(fmt.none().is_none(), "none text is optional for Option<T>");
}

#[test]
fn plain_interpolation_keeps_scalar_witness_and_rejects_option() {
    let valid = fixture(
        r#"
pub character alice { display = "Alice" }

flow @flow.root root {
    let title: String = "Ada"
    alice(id=@say.story.greeting)[#[title][p]]
}
"#,
        None,
    );
    let report = analyze(&valid).expect("String has a closed inline display witness");
    let interpolations = report
        .expressions()
        .find_map(|(_, expression)| match expression.resolution() {
            CheckedExpressionResolution::DialogueApplication { rich_text, .. } => Some(
                rich_text
                    .content()
                    .tokens()
                    .iter()
                    .filter_map(|token| match token {
                        CheckedDialogueToken::Interpolation {
                            expression,
                            source,
                            witness,
                        } => Some((*expression, source.raw(), witness)),
                        _ => None,
                    })
                    .collect::<Vec<_>>(),
            ),
            _ => None,
        })
        .expect("dialogue interpolation");
    let [(expression, source, witness)] = interpolations.as_slice() else {
        panic!("one checked interpolation carries its source and witness")
    };
    assert_eq!(expression, source);
    assert_eq!(
        witness
            .as_ref()
            .expect("supported type has a display witness"),
        &CheckedDisplayWitness::Scalar(CheckedDisplayScalar::String)
    );

    let invalid = fixture(
        r#"
pub character alice { display = "Alice" }

flow @flow.root root {
    let nickname: Option<String> = Some("Ada")
    alice(id=@say.story.greeting)[#[nickname][p]]
}
"#,
        None,
    );
    let error = analyze(&invalid).expect_err("plain interpolation cannot display Option<T>");
    assert!(matches!(
        error,
        crate::final_analysis::FinalSemanticAnalysisError::UnsupportedDialogueDisplayType {
            actual,
            ..
        } if matches!(actual.as_ref(), crate::types::TypeKind::Option(_))
    ));
}

#[test]
fn presentation_content_calls_publish_typed_emissions_and_operands() {
    let fixture = fixture(
        r#"
pub character alice {}

fn opening() {
    alice[#strong()[#style(.italic)[#fx(wave(amplitude=1px, direction=vec2(0.0, 1.0), phase=.glyph_transform))[#ruby("reading")[base]]]]#raw()[raw[p]literal]];
}
"#,
        None,
    );
    let report = analyze(&fixture).expect("typed presentation content calls");
    let insertions = content_insertions(&report);
    assert_eq!(insertions.len(), 5);

    let [strong, style, fx, ruby, raw] = insertions.as_slice() else {
        panic!("expected one insertion for every presentation family");
    };
    let owners = insertions
        .iter()
        .map(|insertion| insertion.site().raw())
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(owners.len(), 5, "each nested call has a distinct HIR site");
    for insertion in &insertions {
        let owner = insertion.site().raw();
        let call = report
            .calls()
            .find(|(expression, _)| *expression == owner)
            .map(|(_, call)| call)
            .expect("each content insertion has a final call fact");
        let application = call
            .selected_application()
            .expect("each content insertion selects one call application");
        assert_eq!(
            application.core().site(),
            crate::callable::CheckedCallSite::AttachedContentApplication {
                expression: owner,
                family: crate::callable::CheckedAttachedContentApplicationFamily::ContentCall,
            }
        );
        assert_eq!(
            application
                .core()
                .candidates()
                .selected()
                .schema()
                .attached_content()
                .map(crate::callable::CallableAttachedContentParameter::execution),
            Some(CallableAttachedContentExecution::Structural),
        );
        let Some(CheckedCallAttachedContentOperand::StructuralPresent { source }) =
            application.core().execution().attached_content()
        else {
            panic!("each body-bearing content call seals one attached operand");
        };
        assert_eq!(source.raw().owner(), owner);
        assert_eq!(source.application(), application.core().stable_site());
    }
    assert_eq!(
        strong.argument().admission(),
        Some(CheckedAttachedContentAdmission::Role(
            CheckedContentRole::Dialogue,
        )),
    );
    assert_eq!(
        style.argument().admission(),
        Some(CheckedAttachedContentAdmission::Role(
            CheckedContentRole::Dialogue,
        )),
    );
    assert_eq!(
        fx.argument().admission(),
        Some(CheckedAttachedContentAdmission::Role(
            CheckedContentRole::Dialogue,
        )),
    );
    assert_eq!(
        ruby.argument().admission(),
        Some(CheckedAttachedContentAdmission::Role(
            CheckedContentRole::Inline,
        )),
    );
    assert_eq!(
        raw.argument().admission(),
        Some(CheckedAttachedContentAdmission::Literal),
    );
    let CheckedContentEmission::Modifier(strong) = strong.emission() else {
        panic!("strong must publish a modifier emission");
    };
    assert_eq!(
        strong.definition(),
        PresentationContentCallableDefinitionId::Strong
    );
    assert!(strong.parameters().is_empty());

    let CheckedContentEmission::Modifier(style) = style.emission() else {
        panic!("style must publish a modifier emission");
    };
    assert_eq!(
        style.definition(),
        PresentationContentCallableDefinitionId::Style(RichTextStyleSelector::Italic)
    );
    assert!(matches!(
        style.parameters(),
        [parameter]
            if parameter.id() == PresentationContentCallableParameterId::Selector
                && matches!(parameter.value(), CheckedCompileTimeValue::Enum(value)
                    if value.variant() == RichTextStyleSelector::Italic.ordinal())
    ));

    let CheckedContentEmission::Fx(fx) = fx.emission() else {
        panic!("fx must publish a modifier emission");
    };
    assert_builtin_row(fx, BuiltinFxCallableRowId::WaveGlyphTransform);

    let CheckedContentEmission::Ruby(ruby) = ruby.emission() else {
        panic!("ruby must publish a ruby emission");
    };
    assert_eq!(ruby.reading(), "reading");

    let CheckedContentEmission::Raw = raw.emission() else {
        panic!("raw must publish a raw emission");
    };
    let checked = raw
        .argument()
        .checked_content()
        .expect("raw owns a checked literal argument");
    assert!(matches!(
        checked.content().tokens(),
        [CheckedDialogueToken::RawLiteral(body)] if body.as_ref() == "raw[p]literal"
    ));
}

#[test]
fn checked_content_reports_publish_report_local_stable_fragment_coordinates() {
    let fixture = fixture(
        r#"
pub character alice {}

fn opening() {
    alice[root #strong()[nested]];
}
"#,
        None,
    );
    let report = analyze(&fixture).expect("checked content fragment coordinates");
    let (_, expression) = report
        .expressions()
        .find(|(_, expression)| {
            matches!(
                expression.resolution(),
                CheckedExpressionResolution::DialogueApplication { .. }
            )
        })
        .expect("one checked dialogue application");
    let CheckedExpressionResolution::DialogueApplication { rich_text, .. } =
        expression.resolution()
    else {
        unreachable!("dialogue application resolution was selected")
    };
    assert!(rich_text.fragment_coordinate().path().segments().is_empty());
    let index = SemanticCoordinateIndex::new(report.accepted_root_catalog(), &report);
    assert_eq!(
        rich_text.fragment_coordinate().owner(),
        &StableCheckedValueCoordinate::Expression(
            index
                .expression(rich_text.content().id().owner())
                .expect("dialogue root has one accepted semantic coordinate"),
        )
    );

    let insertions = content_insertions(&report);
    let [insertion] = insertions.as_slice() else {
        panic!("one structural insertion")
    };
    assert!(matches!(
        insertion.emission(),
        CheckedContentEmission::Modifier(_)
    ));
    assert_eq!(
        insertion.fragment_coordinate(),
        rich_text.fragment_coordinate()
    );
    let nested = insertion
        .argument()
        .checked_content()
        .expect("structural insertion carries its checked body");
    assert_eq!(
        nested.fragment_coordinate(),
        rich_text.fragment_coordinate()
    );
    assert_eq!(
        nested
            .fragment_coordinate()
            .semantic_digest()
            .expect("nested structural fragment identity"),
        rich_text
            .fragment_coordinate()
            .semantic_digest()
            .expect("dialogue root fragment identity"),
    );
}

#[test]
fn project_runtime_content_call_seals_terminal_abi_and_child_fragment() {
    let fixture = fixture(
        r#"
pub character alice {}

fn passthrough()[body: DialogueContent] -> DialogueContent {
    body
}

fn opening() {
    alice[root #passthrough()[nested]];
}
"#,
        None,
    );
    let report = analyze(&fixture).expect("project runtime attached content");
    let executable = fixture.project.analysis_view().expect("executable HIR");
    let (_, module) = executable.modules().next().expect("root HIR module");
    let static_callee = module
        .expressions()
        .find_map(|(_, expression)| {
            let arcweft_lang_hir::expr::HirExprKind::AttachedContentApplication(application) =
                expression.kind()
            else {
                return None;
            };
            let arcweft_lang_hir::dialogue_application::HirAttachedContentApplicationFamily::ContentCall {
                invocation,
                ..
            } = application.family()
            else {
                return None;
            };
            invocation.callee().value_expression()
        })
        .expect("runtime content call static callee");
    assert!(
        report.expression(static_callee).is_none(),
        "static content callees are owned by the attached call site, not the selected expression graph"
    );
    let (item_id, binding) = module
        .items()
        .find_map(|(item_id, item)| {
            let arcweft_lang_hir::item::HirItemKind::Function(function) = item.kind() else {
                return None;
            };
            (function.name().resolved().map(|name| name.as_str()) == Some("passthrough")).then(
                || {
                    (
                        item_id,
                        function
                            .attached_content()
                            .expect("passthrough attached declaration")
                            .binding(),
                    )
                },
            )
        })
        .expect("passthrough function");
    let declaration = fixture
        .symbols
        .callable_symbols()
        .find(|symbol| symbol.source_item() == item_id)
        .map(|symbol| symbol.declaration().clone())
        .expect("passthrough callable declaration");
    let facts = report
        .checked_callables()
        .project_callable(&declaration)
        .expect("checked passthrough callable");
    let attached = facts
        .signature()
        .attached_content()
        .expect("project schema publishes attached content");
    assert_eq!(
        attached.group(),
        facts.signature().groups().last().unwrap().index()
    );
    assert_eq!(attached.presence(), CallableParameterPresence::Required);
    assert_eq!(
        attached.policy(),
        CallableAttachedContentPolicy::Declared(CheckedContentRole::Dialogue)
    );
    assert_eq!(
        attached.execution(),
        CallableAttachedContentExecution::RuntimeContent
    );
    let checked_attached = facts
        .attached_content()
        .expect("final callable interface owns the attached ABI row");
    assert_eq!(checked_attached.binding(), binding);
    assert_eq!(
        checked_attached.presence(),
        CallableParameterPresence::Required
    );
    assert_eq!(checked_attached.abi_position(), 0);
    assert!(checked_attached.default().is_none());
    let dialogue_content = fixture
        .registered
        .environment()
        .typecheck_env()
        .standard_dialogue_content_type()
        .expect("standard DialogueContent type");
    assert_eq!(
        report
            .local(binding)
            .expect("checked attached binding")
            .ty(),
        &dialogue_content
    );
    assert_eq!(checked_attached.binding_type(), &dialogue_content);
    assert_eq!(checked_attached.abi_type(), &dialogue_content);

    let insertions = content_insertions(&report);
    let [insertion] = insertions.as_slice() else {
        panic!("one project ContentResult insertion")
    };
    assert!(matches!(
        insertion.emission(),
        CheckedContentEmission::ContentResult
    ));
    let nested = insertion
        .argument()
        .checked_content()
        .expect("required runtime body is checked once");
    assert_eq!(
        insertion.fragment_coordinate(),
        nested.fragment_coordinate()
    );
    assert_eq!(
        insertion.fragment_coordinate().path().segments()[0].content_result_ordinal(),
        0
    );

    let call = report
        .call(insertion.site().raw())
        .and_then(crate::callable::CallTargetFacts::selected_application)
        .expect("selected project content call");
    let Some(CheckedCallAttachedContentOperand::RuntimePresent {
        source,
        abi_position,
    }) = call.core().execution().attached_content()
    else {
        panic!("project body seals one runtime-present operand")
    };
    assert_eq!(*abi_position, 0);
    assert_eq!(source.raw(), nested.content().id());
    let runtime_operands = call.core().runtime_operands();
    let [
        CheckedCallRuntimeOperand::AttachedContent {
            source: Some(runtime_source),
            presence,
            ty,
            abi_position: runtime_position,
        },
    ] = runtime_operands.as_ref()
    else {
        panic!("attached content is the sole ABI operand")
    };
    assert_eq!(*runtime_source, source);
    assert_eq!(*presence, CallableParameterPresence::Required);
    assert_eq!(*ty, &dialogue_content);
    assert_eq!(*runtime_position, *abi_position);
}

#[test]
fn defaulted_project_content_seals_an_acyclic_interface_row() {
    let fixture = fixture(
        r#"
pub character alice {}

fn fallback()[body: DialogueContent = fallback()] -> DialogueContent {
    body
}

fn opening() {
    alice[#fallback()];
}
"#,
        None,
    );
    let report = analyze(&fixture).expect("self-recursive attached default is finite");
    let executable = fixture.project.analysis_view().expect("executable HIR");
    let (_, module) = executable.modules().next().expect("root HIR module");
    let (item_id, binding, default_source) = module
        .items()
        .find_map(|(item_id, item)| {
            let arcweft_lang_hir::item::HirItemKind::Function(function) = item.kind() else {
                return None;
            };
            if function.name().resolved().map(|name| name.as_str()) != Some("fallback") {
                return None;
            }
            let attached = function
                .attached_content()
                .expect("fallback attached declaration");
            Some((
                item_id,
                attached.binding(),
                attached
                    .presence()
                    .default_value()
                    .expect("fallback default source"),
            ))
        })
        .expect("fallback function");
    let declaration = fixture
        .symbols
        .callable_symbols()
        .find(|symbol| symbol.source_item() == item_id)
        .map(|symbol| symbol.declaration().clone())
        .expect("fallback callable declaration");
    let facts = report
        .checked_callables()
        .project_callable(&declaration)
        .expect("checked fallback callable");
    let attached = facts
        .attached_content()
        .expect("defaulted callable interface row");
    assert_eq!(attached.binding(), binding);
    assert_eq!(attached.presence(), CallableParameterPresence::Defaulted);
    let default = attached.default().expect("checked default row");
    assert_eq!(default.source(), default_source);
    assert!(
        default
            .effects()
            .closed_value()
            .as_ref()
            .expect("closed effect row")
            .is_empty()
    );
    assert_eq!(
        default.suspension(),
        crate::final_analysis::CheckedSuspensionRole::NonSuspending,
        "a recursion SCC with no direct suspension remains non-suspending"
    );
    assert_eq!(
        default.control(),
        crate::final_analysis::CheckedExecutableControlRole::FlowRequired,
        "the recursive ProjectCall still requires Flow control independently of suspension"
    );
    assert_ne!(default.expression().as_bytes(), &[0; 32]);
    assert_ne!(facts.interface_digest().as_bytes(), &[0; 32]);
    let default_call = report
        .call(default_source)
        .and_then(crate::callable::CallTargetFacts::selected_application)
        .expect("default call seals against the callable resolution draft");
    assert!(matches!(
        default_call.core().execution().attached_content(),
        Some(CheckedCallAttachedContentOperand::RuntimeOmitted { .. })
    ));
}

#[test]
fn attached_default_effect_is_exposed_by_the_callable_contract() {
    let fixture = fixture(
        r#"
fn logged(seed: DialogueContent)[body: DialogueContent = {
    log.info("default");
    seed
}] -> DialogueContent { body }
"#,
        None,
    );
    let report = analyze(&fixture).expect("effectful attached default analysis");
    let executable = fixture.project.analysis_view().expect("executable HIR");
    let (_, module) = executable.modules().next().expect("root HIR module");
    let item_id = module
        .items()
        .find_map(|(id, item)| match item.kind() {
            arcweft_lang_hir::item::HirItemKind::Function(function)
                if function.name().resolved().map(|name| name.as_str()) == Some("logged") =>
            {
                Some(id)
            }
            _ => None,
        })
        .expect("logged function item");
    let declaration = fixture
        .symbols
        .callable_symbols()
        .find(|symbol| symbol.source_item() == item_id)
        .map(|symbol| symbol.declaration().clone())
        .expect("logged callable declaration");
    let facts = report
        .checked_callables()
        .project_callable(&declaration)
        .expect("checked logged callable");
    let default = facts
        .attached_content()
        .and_then(|attached| attached.default())
        .expect("checked attached default");
    let log_write = crate::effects::EffectId::parse("log.write").expect("log effect identity");
    assert!(
        default
            .effects()
            .closed_value()
            .is_some_and(|row| row.contains(&log_write))
    );
    assert!(
        facts
            .exposed_row()
            .closed_value()
            .is_some_and(|row| row.contains(&log_write))
    );
}

#[test]
fn attached_default_captures_the_exact_logical_parameter_binding_row() {
    let fixture = fixture(
        r#"
fn fallback(first: DialogueContent)[body: DialogueContent = first] -> DialogueContent {
    body
}
"#,
        None,
    );
    let report = analyze(&fixture).expect("parameter-reading attached default is checked");
    let executable = fixture.project.analysis_view().expect("executable HIR");
    let (_, module) = executable.modules().next().expect("root HIR module");
    let (item, function) = module
        .items()
        .find_map(|(item, hir)| match hir.kind() {
            arcweft_lang_hir::item::HirItemKind::Function(function)
                if function.name().resolved().map(|name| name.as_str()) == Some("fallback") =>
            {
                Some((item, function))
            }
            _ => None,
        })
        .expect("fallback function");
    let declaration = fixture
        .symbols
        .callable_symbols()
        .find(|symbol| symbol.source_item() == item)
        .map(|symbol| symbol.declaration().clone())
        .expect("fallback declaration");
    let default = report
        .checked_callables()
        .project_callable(&declaration)
        .expect("checked fallback")
        .attached_content()
        .and_then(|attached| attached.default())
        .expect("checked attached default");
    let [capture] = default.captures() else {
        panic!("one logical parameter capture")
    };
    let parameter = &function.parameter_groups()[0].parameters()[0];
    assert_eq!(capture.parameter().group().get(), 0);
    assert_eq!(capture.parameter().parameter().get(), 0);
    assert_eq!(capture.pattern(), parameter.pattern());
    assert_ne!(capture.pattern_digest().as_bytes(), &[0; 32]);
    assert_eq!(capture.bindings(), parameter.locals());
    assert_eq!(capture.binding_evidence().len(), parameter.locals().len());
    assert_eq!(capture.used_locals().len(), 1);
    assert_eq!(
        capture.used_locals()[0].local(),
        *parameter.locals().first().expect("first binding")
    );
    assert_eq!(
        default.suspension(),
        crate::final_analysis::CheckedSuspensionRole::NonSuspending
    );
}

#[test]
fn attached_default_capture_retains_the_complete_destructuring_binding_row() {
    let fixture = fixture(
        r#"
fn choose(first: DialogueContent, second: DialogueContent) -> DialogueContent { first }

fn fallback((first, second): (DialogueContent, DialogueContent))[body: DialogueContent = choose(second, first)] -> DialogueContent {
    body
}
"#,
        None,
    );
    let report = analyze(&fixture).expect("destructuring attached default is checked");
    let executable = fixture.project.analysis_view().expect("executable HIR");
    let (_, module) = executable.modules().next().expect("root HIR module");
    let (item, function) = module
        .items()
        .find_map(|(item, hir)| match hir.kind() {
            arcweft_lang_hir::item::HirItemKind::Function(function)
                if function.name().resolved().map(|name| name.as_str()) == Some("fallback") =>
            {
                Some((item, function))
            }
            _ => None,
        })
        .expect("fallback function");
    let declaration = fixture
        .symbols
        .callable_symbols()
        .find(|symbol| symbol.source_item() == item)
        .map(|symbol| symbol.declaration().clone())
        .expect("fallback declaration");
    let default = report
        .checked_callables()
        .project_callable(&declaration)
        .expect("checked fallback")
        .attached_content()
        .and_then(|attached| attached.default())
        .expect("checked attached default");
    let [capture] = default.captures() else {
        panic!("one logical destructuring capture")
    };
    let parameter = &function.parameter_groups()[0].parameters()[0];
    assert_eq!(parameter.locals().len(), 2);
    assert_eq!(capture.pattern(), parameter.pattern());
    assert_eq!(capture.bindings(), parameter.locals());
    assert_eq!(capture.binding_evidence().len(), 2);
    assert_eq!(capture.used_locals().len(), 2);
    assert_eq!(
        capture
            .used_locals()
            .iter()
            .map(|local| local.local())
            .collect::<Vec<_>>(),
        parameter.locals(),
        "used locals are canonicalized by checked binding origin, not reference traversal order"
    );
    for evidence in capture.binding_evidence() {
        assert_eq!(
            report.local(evidence.local()).map(|local| local.ty()),
            Some(evidence.ty()),
            "each child binding retains its independently checked component type"
        );
    }
}

#[test]
fn attached_default_captures_prefix_and_current_group_parameters() {
    let fixture = fixture(
        r#"
fn choose(first: DialogueContent, second: DialogueContent) -> DialogueContent { first }

fn fallback(prefix: DialogueContent)(current: DialogueContent)[body: DialogueContent = choose(prefix, current)] -> DialogueContent {
    body
}
"#,
        None,
    );
    let report = analyze(&fixture).expect("prefix/current attached-default capture analysis");
    let executable = fixture.project.analysis_view().expect("executable HIR");
    let (_, module) = executable.modules().next().expect("root HIR module");
    let item = module
        .items()
        .find_map(|(item, hir)| match hir.kind() {
            arcweft_lang_hir::item::HirItemKind::Function(function)
                if function.name().resolved().map(|name| name.as_str()) == Some("fallback") =>
            {
                Some(item)
            }
            _ => None,
        })
        .expect("fallback function");
    let declaration = fixture
        .symbols
        .callable_symbols()
        .find(|symbol| symbol.source_item() == item)
        .map(|symbol| symbol.declaration().clone())
        .expect("fallback declaration");
    let default = report
        .checked_callables()
        .project_callable(&declaration)
        .expect("checked fallback")
        .attached_content()
        .and_then(|attached| attached.default())
        .expect("checked attached default");

    let [prefix, current] = default.captures() else {
        panic!("one prefix and one current-group capture")
    };
    assert_eq!(
        (
            prefix.parameter().group().get(),
            prefix.parameter().parameter().get()
        ),
        (0, 0)
    );
    assert_eq!(
        (
            current.parameter().group().get(),
            current.parameter().parameter().get()
        ),
        (1, 0)
    );
    assert_eq!(prefix.used_locals().len(), 1);
    assert_eq!(current.used_locals().len(), 1);
}

#[test]
fn recursive_generic_default_captures_parameters_used_only_inside_its_closure() {
    let fixture = fixture(
        r#"
fn fallback<T>(value: T, seed: DialogueContent, depth: i64)[body: DialogueContent = {
    if depth == 0i64 {
        seed
    } else {
        let recur = || fallback(value, seed, depth - 1i64);
        recur()
    }
}] -> DialogueContent { body }
"#,
        None,
    );
    let report = analyze(&fixture).expect("recursive default closure is checked");
    let executable = fixture.project.analysis_view().expect("executable HIR");
    let (_, module) = executable.modules().next().expect("root HIR module");
    let (item, function) = module
        .items()
        .find_map(|(item, hir)| match hir.kind() {
            arcweft_lang_hir::item::HirItemKind::Function(function) => Some((item, function)),
            _ => None,
        })
        .expect("fallback function");
    let declaration = fixture
        .symbols
        .callable_symbols()
        .find(|symbol| symbol.source_item() == item)
        .map(|symbol| symbol.declaration().clone())
        .expect("fallback declaration");
    let default = report
        .checked_callables()
        .project_callable(&declaration)
        .expect("checked fallback")
        .attached_content()
        .and_then(|attached| attached.default())
        .expect("checked attached default");
    let value = function.parameter_groups()[0].parameters()[0].locals()[0];
    assert!(default.captures().iter().any(|capture| {
        capture
            .used_locals()
            .iter()
            .any(|used| used.local() == value)
    }));
}

#[test]
fn attached_default_rest_capture_uses_vec_binding_type() {
    let fixture = fixture(
        r#"
fn choose_rest(items: Vec<DialogueContent>, seed: DialogueContent) -> DialogueContent { seed }

fn fallback(seed: DialogueContent, items: ...DialogueContent)[body: DialogueContent = choose_rest(items, seed)] -> DialogueContent {
    body
}
"#,
        None,
    );
    let report = analyze(&fixture).expect("rest attached-default capture analysis");
    let executable = fixture.project.analysis_view().expect("executable HIR");
    let (_, module) = executable.modules().next().expect("root HIR module");
    let item = module
        .items()
        .find_map(|(item, hir)| match hir.kind() {
            arcweft_lang_hir::item::HirItemKind::Function(function)
                if function.name().resolved().map(|name| name.as_str()) == Some("fallback") =>
            {
                Some(item)
            }
            _ => None,
        })
        .expect("fallback function");
    let declaration = fixture
        .symbols
        .callable_symbols()
        .find(|symbol| symbol.source_item() == item)
        .map(|symbol| symbol.declaration().clone())
        .expect("fallback declaration");
    let default = report
        .checked_callables()
        .project_callable(&declaration)
        .expect("checked fallback")
        .attached_content()
        .and_then(|attached| attached.default())
        .expect("checked attached default");

    let rest = default
        .captures()
        .iter()
        .find(|capture| capture.parameter().parameter().get() == 1)
        .expect("rest logical capture");
    assert!(matches!(
        rest.binding_type(),
        crate::types::TypeKind::Vec(_)
    ));
    assert_eq!(rest.binding_evidence().len(), 1);
    assert!(matches!(
        rest.binding_evidence()[0].ty(),
        crate::types::TypeKind::Vec(_)
    ));
}

#[test]
fn attached_default_rejects_a_free_nonparameter_name_upstream() {
    let fixture = fixture(
        r#"
fn fallback()[body: DialogueContent = missing] -> DialogueContent {
    body
}
"#,
        None,
    );
    assert!(
        analyze(&fixture).is_err(),
        "an attached default cannot publish a capture for an unresolved or nonparameter free local"
    );
}

#[test]
fn ordinary_project_parameter_default_is_rejected_before_runtime_materialization() {
    const SOURCE: &str = r#"
fn invalid(value: i64 = 1i64) -> i64 { value }
"#;
    let report = fixture_registration_error(SOURCE);
    let [diagnostic] = report.diagnostics() else {
        panic!("ordinary parameter default must have one typed registration rejection")
    };
    assert!(matches!(
        diagnostic.kind(),
        crate::registration::CharacterRegistrationDiagnosticKind::CallableCatalog {
            code: crate::callable::CallableDiagnosticCode::UnsupportedProjectParameterDefault,
        }
    ));
    assert_eq!(
        &SOURCE[diagnostic.primary().range().as_range()],
        "1i64",
        "the callable owner must retain the authored default-expression source"
    );
}

#[test]
fn optional_project_content_seals_one_option_abi_for_presence_and_omission() {
    let fixture = fixture(
        r#"
pub character alice {}

fn maybe()[body?: DialogueContent] -> DialogueContent {
    match body {
        .Some(content) => content
        .None => panic("missing optional content")
    }
}

fn opening() {
    alice[#maybe()];
}
"#,
        None,
    );
    let report = analyze(&fixture).expect("optional attached content");
    let executable = fixture.project.analysis_view().expect("executable HIR");
    let (_, module) = executable.modules().next().expect("root HIR module");
    let (item_id, binding) = module
        .items()
        .find_map(|(item_id, item)| {
            let arcweft_lang_hir::item::HirItemKind::Function(function) = item.kind() else {
                return None;
            };
            (function.name().resolved().map(|name| name.as_str()) == Some("maybe")).then(|| {
                (
                    item_id,
                    function
                        .attached_content()
                        .expect("maybe attached declaration")
                        .binding(),
                )
            })
        })
        .expect("maybe function");
    let declaration = fixture
        .symbols
        .callable_symbols()
        .find(|symbol| symbol.source_item() == item_id)
        .map(|symbol| symbol.declaration().clone())
        .expect("maybe callable declaration");
    let facts = report
        .checked_callables()
        .project_callable(&declaration)
        .expect("checked maybe callable");
    let attached = facts
        .attached_content()
        .expect("optional callable interface row");
    assert_eq!(attached.binding(), binding);
    assert_eq!(attached.presence(), CallableParameterPresence::Optional);
    assert!(attached.default().is_none());
    assert_eq!(attached.binding_type(), attached.abi_type());
    assert!(matches!(
        attached.abi_type(),
        crate::types::TypeKind::Option(_)
    ));
    let omitted = report.calls().find_map(|(_, call)| {
        let application = call.selected_application()?;
        matches!(
            application.core().candidates().selected().origin(),
            crate::callable::ResolvedCallableOrigin::Project {
                declaration: selected,
                ..
            } if selected == &declaration
        )
        .then_some(application)
    });
    assert!(matches!(
        omitted.and_then(|application| application.core().execution().attached_content()),
        Some(CheckedCallAttachedContentOperand::RuntimeOmitted { .. })
    ));
}

#[test]
fn inline_attached_content_rejects_dialogue_controls() {
    let fixture = fixture(
        r#"
pub character alice {}

fn opening() {
    alice[#ruby("reading")[base[p]]];
}
"#,
        None,
    );
    assert!(
        analyze(&fixture).is_err(),
        "Ruby's Inline admission must reject a page control",
    );
}

#[test]
fn fx_callable_omitted_phase_selects_the_default_phase_row() {
    let fixture = fixture(
        r#"
pub character alice {}

fn opening() {
    alice[#fx(shake(amplitude=1px))[shake]];
}
"#,
        None,
    );
    let report = analyze(&fixture).expect("defaulted Fx phase");
    let insertions = content_insertions(&report);
    let [insertion] = insertions.as_slice() else {
        panic!("expected one Fx insertion");
    };
    let CheckedContentEmission::Fx(fx) = insertion.emission() else {
        panic!("Fx must publish a modifier emission");
    };
    assert_builtin_row(fx, BuiltinFxCallableRowId::ShakeGlyphTransform);
}

fn typewriter_fixture(arguments: &str) -> super::Fixture {
    let source = format!(
        r#"
pub character alice {{}}

fn opening() {{
    alice[#fx(typewriter({arguments}))[text]];
}}
"#
    );
    fixture(&source, None)
}

fn typewriter_effect(report: &FinalSemanticAnalysis) -> &CheckedContentFxApplication {
    let insertions = content_insertions(report);
    let [insertion] = insertions.as_slice() else {
        panic!("expected one typewriter insertion");
    };
    let CheckedContentEmission::Fx(application) = insertion.emission() else {
        panic!("typewriter must publish an Fx emission");
    };
    application
}

fn assert_builtin_row(application: &CheckedContentFxApplication, expected: BuiltinFxCallableRowId) {
    assert!(matches!(
        application.definition(),
        CheckedFxDefinitionRef::Builtin { row, .. } if *row == expected
    ));
}

fn fx_decision(
    application: &CheckedContentFxApplication,
    expected: BuiltinFxParameterId,
) -> &CheckedFxBindingDecision<CheckedContentFxBinding> {
    application
        .arguments()
        .iter()
        .find_map(|argument| {
            matches!(
                argument.parameter(),
                CheckedFxSourceParameter::Builtin(parameter) if parameter == expected
            )
            .then(|| argument.decision())
        })
        .expect("builtin Fx parameter decision")
}

#[test]
fn typewriter_conditional_cursor_alpha_follows_typed_predicate() {
    let cursor_false = analyze(&typewriter_fixture(
        "characters_per_second=20, cursor=false",
    ))
    .expect("false cursor without inactive alpha");
    let false_effect = typewriter_effect(&cursor_false);
    assert_builtin_row(false_effect, BuiltinFxCallableRowId::TypewriterGlyphMask);
    assert!(matches!(
        fx_decision(false_effect, BuiltinFxParameterId::Cursor),
        CheckedFxBindingDecision::Explicit(binding)
            if matches!(binding, CheckedContentFxBinding::Abi(
                arcweft_presentation::fx::FxDefinitionArgumentValue::Runtime(
                    arcweft_presentation::fx::FxRuntimeValue::Bool(false)
                )
            ))
    ));
    assert!(matches!(
        fx_decision(false_effect, BuiltinFxParameterId::CursorAlpha),
        CheckedFxBindingDecision::Omitted
    ));

    assert!(
        analyze(&typewriter_fixture(
            "characters_per_second=20, cursor=false, cursor_alpha=0.4"
        ))
        .is_err(),
        "explicit inactive conditional parameter must reject"
    );

    let cursor_true = analyze(&typewriter_fixture("characters_per_second=20, cursor=true"))
        .expect("true cursor materializes conditional default");
    let true_effect = typewriter_effect(&cursor_true);
    assert_builtin_row(true_effect, BuiltinFxCallableRowId::TypewriterGlyphMask);
    assert!(matches!(
        fx_decision(true_effect, BuiltinFxParameterId::CursorAlpha),
        CheckedFxBindingDecision::Defaulted
    ));

    let cursor_true_explicit = analyze(&typewriter_fixture(
        "characters_per_second=20, cursor=true, cursor_alpha=0.4",
    ))
    .expect("true cursor retains explicit conditional value");
    let explicit_effect = typewriter_effect(&cursor_true_explicit);
    assert_builtin_row(explicit_effect, BuiltinFxCallableRowId::TypewriterGlyphMask);
    assert!(matches!(
        fx_decision(explicit_effect, BuiltinFxParameterId::CursorAlpha),
        CheckedFxBindingDecision::Explicit(binding)
            if matches!(binding, CheckedContentFxBinding::Abi(
                arcweft_presentation::fx::FxDefinitionArgumentValue::Runtime(
                    arcweft_presentation::fx::FxRuntimeValue::F32(value)
                )
            ) if value.get() == 0.4)
    ));
}

#[test]
fn project_fx_application_seals_definition_schema_defaults_and_closed_bindings() {
    let fixture = fixture(
        r##"
pub character alice {}

#[fx]
fn emphasis(accent: Color = rgb("#ffd060")) -> Fx {
    Fx.text(color = accent)
}

fn opening() {
    alice[#fx(emphasis(accent=rgb("#ff6b8a")))[text]];
}
"##,
        None,
    );
    let report = analyze(&fixture).expect("project Fx application");
    let insertions = content_insertions(&report);
    let [insertion] = insertions.as_slice() else {
        panic!("expected one project Fx insertion");
    };
    let CheckedContentEmission::Fx(application) = insertion.emission() else {
        panic!("project Fx must publish an Fx emission");
    };
    let CheckedFxDefinitionRef::Project { definition, .. } = application.definition() else {
        panic!("project Fx definition identity");
    };
    let parameter_schema = report
        .checked_fx_definitions()
        .get(definition)
        .and_then(crate::final_analysis::CheckedFxDefinition::project)
        .map(CheckedProjectFxDefinition::parameter_schema)
        .expect("project Fx parameter schema lives only in the definition catalog");
    let [parameter] = parameter_schema.parameters() else {
        panic!("project Fx parameter schema");
    };
    assert_eq!(parameter.name(), "accent");
    assert!(matches!(
        parameter.default(),
        Some(arcweft_presentation::fx::FxDefinitionArgumentValue::Runtime(
            arcweft_presentation::fx::FxRuntimeValue::Color(value)
        )) if *value == arcweft_presentation::fx::FxColor::from_rgba8([0xff, 0xd0, 0x60, 0xff])
    ));
    assert!(matches!(
        application.arguments(),
        [argument]
            if matches!(argument.parameter(), CheckedFxSourceParameter::Project(index)
                if index.get() == 0)
                && matches!(argument.decision(), CheckedFxBindingDecision::Explicit(
                    CheckedContentFxBinding::Abi(
                        arcweft_presentation::fx::FxDefinitionArgumentValue::Runtime(
                            arcweft_presentation::fx::FxRuntimeValue::Color(value)
                        )
                    )
                ) if *value == arcweft_presentation::fx::FxColor::from_rgba8([0xff, 0x6b, 0x8a, 0xff]))
    ));
    assert!(report.checked_fx_definitions().get(definition).is_some());
    let checked_definition = report
        .checked_fx_definitions()
        .get(definition)
        .and_then(crate::final_analysis::CheckedFxDefinition::project)
        .expect("project Fx body carrier");
    let CheckedFxGraphExpression::Constructor(call) = checked_definition.body().root() else {
        panic!("Fx.text wrapper must retain one constructor body");
    };
    assert_eq!(
        call.constructor(),
        arcweft_presentation::fx::FxSourceConstructor::Text
    );
    assert!(call.arguments().iter().any(|argument| {
        matches!(
            argument.value(),
            CheckedFxConstructorArgumentValue::Value(CheckedFxSymbolicValue::Parameter(
                parameter
            )) if parameter.index().get() == 0
        )
    }));
}

#[test]
fn project_fx_sampler_accepts_typed_transform_record() {
    let fixture = fixture(
        r#"
#[fx]
fn typed_sampler() -> Fx {
    Fx.transform(sample = |ctx| Transform2D {})
}
"#,
        None,
    );
    let report = analyze(&fixture).expect("typed Transform2D sampler body");
    let project = report
        .checked_fx_definitions()
        .definitions()
        .find_map(|(_, definition)| definition.project())
        .expect("project Fx definition");
    let CheckedFxGraphExpression::Constructor(call) = project.body().root() else {
        panic!("Fx.transform constructor body");
    };
    assert_eq!(
        call.constructor(),
        arcweft_presentation::fx::FxSourceConstructor::Transform
    );
    assert!(call.arguments().iter().any(|argument| matches!(
        argument.value(),
        CheckedFxConstructorArgumentValue::Value(CheckedFxSymbolicValue::Program(_))
    )));
}

#[test]
fn project_fx_sampler_rejects_typed_record_with_wrong_nominal() {
    let fixture = fixture(
        r#"
struct Wrong {}

#[fx]
fn typed_sampler() -> Fx {
    Fx.transform(sample = |ctx| Wrong {})
}
"#,
        None,
    );
    assert!(matches!(
        analyze(&fixture),
        Err(crate::final_analysis::FinalSemanticAnalysisError::FxDefinition { cause, .. }) if matches!(cause.as_ref(), crate::final_analysis::CheckedFxDefinitionSealError::InvalidBody)
    ));
}

#[test]
fn project_fx_sampler_seals_context_math_and_runtime_parameters() {
    let fixture = fixture(
        r#"
#[fx]
fn moving(speed: f32 = 1.0, amplitude: Length = 2px) -> Fx {
    Fx.transform(sample = |ctx| Transform2D {
        translate_y: sin(ctx.time * speed + ctx.ordinal_phase()) * amplitude,
    })
}
"#,
        None,
    );
    let report = analyze(&fixture).expect("typed sampler math seals");
    let project = report
        .checked_fx_definitions()
        .definitions()
        .find_map(|(_, definition)| definition.project())
        .expect("project Fx definition");
    let CheckedFxGraphExpression::Constructor(call) = project.body().root() else {
        panic!("Fx.transform constructor body");
    };
    let program = call
        .arguments()
        .iter()
        .find_map(|argument| match argument.value() {
            CheckedFxConstructorArgumentValue::Value(CheckedFxSymbolicValue::Program(program)) => {
                Some(program)
            }
            _ => None,
        })
        .expect("checked sampler program");
    let sampled = program
        .evaluate(
            arcweft_presentation::fx::ValueProgramInputs {
                parameters: &[
                    arcweft_presentation::fx::FxRuntimeValue::F32(
                        arcweft_presentation::fx::FiniteF32::try_new(1.0).unwrap(),
                    ),
                    arcweft_presentation::fx::FxRuntimeValue::Length(
                        arcweft_presentation::fx::Length::try_pixels(2.0).unwrap(),
                    ),
                ],
                state: &[],
            },
            arcweft_presentation::fx::FxSampleContext::from_elapsed(
                arcweft_presentation::fx::Seconds::try_seconds(0.5).unwrap(),
                0,
                0,
                false,
            ),
            &mut arcweft_presentation::fx::FxEvaluationBudget::new(64),
        )
        .expect("checked sampler evaluates");
    let arcweft_presentation::fx::FxRuntimeValue::Transform2D(transform) = sampled else {
        panic!("sampler returns Transform2D");
    };
    assert!((transform.translate_y.pixels() - 0.5_f32.sin() * 2.0).abs() < 0.0001);
}

#[test]
fn project_fx_sampler_seals_typed_numeric_literals() {
    let fixture = fixture(
        r#"
#[fx]
fn moving() -> Fx {
    Fx.transform(sample = |ctx| Transform2D {
        translate_y: sin(ctx.time + 0.5) * 2px,
    })
}
"#,
        None,
    );
    analyze(&fixture).expect("sampler literals use the typed Fx value domain");
}

#[test]
fn project_fx_sampler_rejects_mixed_units() {
    let fixture = fixture(
        r#"
#[fx]
fn moving(speed: Length = 1px) -> Fx {
    Fx.transform(sample = |ctx| Transform2D {
        translate_y: sin(ctx.time * speed + ctx.ordinal_phase()) * 2px,
    })
}
"#,
        None,
    );
    assert!(matches!(
        analyze(&fixture),
        Err(crate::final_analysis::FinalSemanticAnalysisError::FxDefinition { cause, .. }) if matches!(cause.as_ref(), crate::final_analysis::CheckedFxDefinitionSealError::InvalidBody)
    ));
}

#[test]
fn project_fx_sampler_does_not_treat_shadowed_sin_as_builtin() {
    let fixture = fixture(
        r#"
fn sin(value: f32) -> f32 { value }

#[fx]
fn moving() -> Fx {
    Fx.transform(sample = |ctx| Transform2D {
        translate_y: sin(ctx.time) * 2px,
    })
}
"#,
        None,
    );
    assert!(matches!(
        analyze(&fixture),
        Err(crate::final_analysis::FinalSemanticAnalysisError::FxDefinition { cause, .. }) if matches!(cause.as_ref(), crate::final_analysis::CheckedFxDefinitionSealError::InvalidBody)
    ));
}

#[test]
fn project_fx_numeric_weight_seals_without_ordinary_expression_facts() {
    let fixture = fixture(
        r#"
#[fx]
fn emphasis() -> Fx {
    Fx.text(weight = 700)
}
"#,
        None,
    );
    analyze(&fixture).expect("numeric Fx weight belongs to the symbolic graph");
}

#[test]
fn project_fx_target_short_variant_seals_without_ordinary_expression_facts() {
    let fixture = fixture(
        r#"
#[fx]
fn moving() -> Fx {
    Fx.transform(target = .glyph, sample = |ctx| Transform2D {})
}
"#,
        None,
    );
    analyze(&fixture).expect("typed Fx target belongs to the symbolic graph");
}

#[test]
fn project_fx_builtin_wave_body_seals_default_row_and_short_phase() {
    let fixture = fixture(
        r#"
pub character alice {}

#[fx]
fn gentle_wave() -> Fx {
    wave(phase=.glyph_transform)
}

fn opening() {
    alice[#fx(gentle_wave())[text]];
}
"#,
        None,
    );
    let report = analyze(&fixture).expect("project Fx builtin wave wrapper");
    let project = report
        .checked_fx_definitions()
        .definitions()
        .find_map(|(_, definition)| definition.project())
        .expect("project wave definition");
    let CheckedFxGraphExpression::Builtin(call) = project.body().root() else {
        panic!("wave wrapper must retain a builtin body call");
    };
    assert!(matches!(
        call.definition(),
        CheckedFxDefinitionRef::Builtin {
            row: BuiltinFxCallableRowId::WaveGlyphTransform,
            ..
        }
    ));
    assert!(
        report
            .checked_fx_definitions()
            .definitions()
            .any(|(_, definition)| matches!(
                definition,
                crate::final_analysis::CheckedFxDefinition::Builtin {
                    row: BuiltinFxCallableRowId::WaveGlyphTransform,
                    ..
                }
            ))
    );
}

#[test]
fn project_fx_builtin_shader_seals_its_resource_without_ordinary_expression_facts() {
    use crate::final_analysis::{
        CheckedFxConstant, CheckedFxSymbolicValue, CheckedSymbolicFxBinding,
    };
    use arcweft_presentation::fx::FxDefinitionArgumentValue;

    let fixture = fixture(
        r##"
pub character alice {}

#[fx]
fn stage_tint(tint: Color) -> Fx {
    shader(resource = "screen_tint", amount = 0.65, color = tint, phase = .post_process)
}

fn opening() {
    alice[#fx(stage_tint(tint = rgb("#e458c5")))[text]];
}
"##,
        None,
    );
    let report = analyze(&fixture).expect("project Fx builtin shader wrapper");
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    let project = report
        .checked_fx_definitions()
        .definitions()
        .find_map(|(_, definition)| definition.project())
        .unwrap();
    let CheckedFxGraphExpression::Builtin(call) = project.body().root() else {
        panic!("the project graph owns its checked shader operation");
    };
    assert!(matches!(
        call.definition(),
        CheckedFxDefinitionRef::Builtin {
            row: BuiltinFxCallableRowId::ShaderPostProcess,
            ..
        }
    ));
    let parameter = |id| {
        call.arguments()
            .iter()
            .find(|argument| argument.parameter() == CheckedFxSourceParameter::Builtin(id))
            .unwrap()
            .decision()
    };
    assert!(matches!(parameter(BuiltinFxParameterId::Resource),
        CheckedFxBindingDecision::Explicit(CheckedSymbolicFxBinding::Value(CheckedFxSymbolicValue::Constant(
            CheckedFxConstant::Abi(FxDefinitionArgumentValue::Resource(resource))
        ))) if resource.as_str() == "screen_tint"
    ));
    assert!(matches!(
        parameter(BuiltinFxParameterId::Color),
        CheckedFxBindingDecision::Explicit(CheckedSymbolicFxBinding::Value(
            CheckedFxSymbolicValue::Parameter(_)
        ))
    ));
}

#[test]
fn project_fx_builtin_range_rejects_unproven_symbolic_parameter() {
    let fixture = fixture(
        r#"
#[fx]
fn parameterized_wave(amplitude: Length) -> Fx {
    wave(phase=.glyph_transform, amplitude=amplitude)
}
"#,
        None,
    );
    assert!(matches!(
        analyze(&fixture),
        Err(crate::final_analysis::FinalSemanticAnalysisError::FxDefinition { cause, .. }) if matches!(cause.as_ref(), crate::final_analysis::CheckedFxDefinitionSealError::UnprovableBuiltinConstraint { parameter: BuiltinFxParameterId::Amplitude })
    ));
}
