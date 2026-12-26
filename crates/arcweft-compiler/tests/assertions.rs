use std::{collections::BTreeMap, path::PathBuf, sync::Arc};

use arcweft_compiler::{
    project::{
        AssertionBuildProfile, CompiledProject, ProjectCompilationContext,
        ProjectCompilationSession, ProjectCompileStage, compile_project,
    },
    source::compile_source,
};
use arcweft_core::{
    effect::{
        RuntimeAssertion, RuntimeAssertionFailure, RuntimeAssertionGuardId, RuntimeAssertionProfile,
    },
    plan::FlowOp,
};
use arcweft_lang_hir::{
    item::{HirItemKind, HirPredicateBody, HirProofBody},
    symbol::{CallablePackageId, ProjectSymbolWorldId},
};
use arcweft_lang_sema::{
    assertion::AssertionRuntimePolicy,
    env::TypeCheckEnv,
    final_analysis::{CheckedAssertionDisposition, CheckedItemRole, CheckedStatementPayload},
    registration::ProjectRegistrationFacts,
};
use arcweft_lang_syntax::{
    ast::module_path::CanonicalModulePath, incremental::SyntaxDatabase, parser::ParseOptions,
};
use arcweft_manifest_model::{BuildSpec, PackageId, PackageSpec, PackageVersion};
use arcweft_project::{
    artifact::{ArtifactKeyInput, RuntimePlanArtifactKey},
    fingerprint::BuildDigest,
    incremental::QueryKind,
    sources::{ProjectSourceFile, ProjectSources},
};
use arcweft_resource_model::registry::ResourceTypeRegistry;
use arcweft_source::{
    SourceDocument, SourceDocumentId, SourceName, SourceRange, identity::SourceSnapshotId,
};
use arcweft_verify::{ProofDischarge, ProofObligationKind, verify_project_for_runtime};

#[test]
fn compile_source_rejects_unresolved_prove_before_emitting_a_plan() {
    let source = "flow assertions(flag: bool) { assert.prove(flag || !flag, false, flag) }";
    let error =
        compile_source(source).expect_err("undischarged prove assertion blocks code generation");

    let project = error.project();
    assert_eq!(project.stage(), ProjectCompileStage::RuntimePlanLower);
    let errors = project.diagnostics();
    assert_eq!(errors.len(), 2);
    for (error, condition) in errors.iter().zip(["false", "flag"]) {
        assert_eq!(
            error
                .diagnostic()
                .code()
                .expect("proof rejection has a stable code")
                .as_str(),
            "verify.proof.unresolved"
        );
        let span = error.diagnostic().span().expect("exact failing condition");
        let start = source.rfind(condition).unwrap();
        assert_eq!(
            span.range(),
            SourceRange::new(start, start + condition.len())
        );
        assert_eq!(error.source().unwrap().document().identity(), span.source());
    }
}

#[test]
fn proved_assertion_uses_the_original_analysis_and_emits_no_runtime_guard() {
    let source = "flow assertions(flag: bool) { assert.prove(flag || !flag, flag == flag) }\n";
    let original = compile_assertion_project(source, AssertionBuildProfile::Debug);
    let fresh = compile_assertion_project(source, AssertionBuildProfile::Debug);
    assert_eq!(original.runtime_plan().assertion_site_count(), 0);
    assert!(assertion_guards(&original).is_empty());

    let lease = original.analysis_lease();
    let checked = lease.final_analysis();
    let verification = verify_project_for_runtime(
        lease.hir_project().analysis_view().unwrap(),
        lease.registered_world(),
        checked,
    )
    .unwrap();
    let [first, second] = verification.report().obligations.as_slice() else {
        panic!("both checked conditions must have their own evidence");
    };
    let owner = first.statement.unwrap();
    assert_eq!(second.statement, Some(owner));
    assert_eq!(first.discharge, ProofDischarge::Automatic);
    assert_eq!(second.discharge, ProofDischarge::Automatic);
    assert!(verification.proves_assertion(checked, owner));
    assert!(!verification.proves_assertion(fresh.analysis_lease().final_analysis(), owner));
}

#[test]
fn independent_boolean_conditions_fit_the_executable_proof_budget() {
    let names = (0..20).map(|index| format!("b{index}")).collect::<Vec<_>>();
    let parameters = names
        .iter()
        .map(|name| format!("{name}: bool"))
        .collect::<Vec<_>>()
        .join(", ");
    let claim = names
        .iter()
        .map(|name| format!("({name} || !{name})"))
        .collect::<Vec<_>>()
        .join(" && ");
    let positive = format!("flow assertions({parameters}) {{ assert.prove({claim}) }}\n");
    let compiled = compile_assertion_project(&positive, AssertionBuildProfile::Debug);
    let [obligation] = compiled.verification().obligations.as_slice() else {
        panic!("the statement has one complete checked assertion");
    };
    assert_eq!(obligation.discharge, ProofDischarge::Automatic);
    assert_eq!(compiled.runtime_plan().assertion_site_count(), 0);

    let negative = format!("flow assertions({parameters}) {{ assert.prove({claim} && b0) }}\n");
    let denied = compile_source(&negative).expect_err("b0 = false refutes the assertion");
    let [diagnostic] = denied.project().diagnostics() else {
        panic!("expected one proof diagnostic");
    };
    assert_eq!(diagnostic.stage(), ProjectCompileStage::RuntimePlanLower);
    assert_eq!(
        diagnostic.diagnostic().code().unwrap().as_str(),
        "verify.proof.unresolved",
    );
}

#[test]
fn proof_and_predicate_assertion_context_errors_are_final_sema_diagnostics() {
    for source in [
        "proof invalid() { assert.check(true) }\n",
        "proof invalid() { assert.debug(true) }\n",
        "predicate invalid() { assert.prove(true); true }\n",
    ] {
        let error = compile_source(source)
            .expect_err("invalid assertion context must fail before verification and lowering");
        let project = error.project();
        assert_eq!(project.stage(), ProjectCompileStage::TypeCheck);
        let [diagnostic] = project.diagnostics() else {
            panic!(
                "one exact assertion-context diagnostic: {:?}",
                project.diagnostics()
            )
        };
        assert_eq!(
            diagnostic
                .diagnostic()
                .code()
                .expect("assertion context has a stable code")
                .as_str(),
            "sema.assert.context"
        );
    }
}

#[test]
fn predicate_and_non_unit_proof_missing_tails_are_exact_semantic_diagnostics() {
    for (source, code) in [
        (
            "predicate missing_boolean() {}\n",
            "sema.predicate.missing_boolean_tail",
        ),
        (
            "proof missing_value() -> i64 { let value: i64 = 1; }\n",
            "sema.proof.missing_value_tail",
        ),
    ] {
        let error = compile_source(source)
            .expect_err("a required Predicate/Proof value tail blocks executable publication");
        let project = error.project();
        assert_eq!(project.stage(), ProjectCompileStage::TypeCheck);
        let [diagnostic] = project.diagnostics() else {
            panic!(
                "one terminal missing-tail diagnostic without propagated-item duplication: {:?}",
                project.diagnostics()
            )
        };
        assert_eq!(diagnostic.stage(), ProjectCompileStage::TypeCheck);
        assert_eq!(
            diagnostic
                .diagnostic()
                .code()
                .expect("missing tail has a stable semantic code")
                .as_str(),
            code
        );
        let close = source.rfind('}').expect("fixture close delimiter");
        assert_eq!(
            diagnostic
                .diagnostic()
                .span()
                .expect("missing-tail insertion is the primary span")
                .range(),
            SourceRange::new(close, close)
        );
        assert_eq!(diagnostic.diagnostic().labels().len(), 2);
        assert_eq!(
            diagnostic.diagnostic().labels()[0].span().range(),
            SourceRange::new(close, close)
        );
        assert!(
            !diagnostic.diagnostic().labels()[1]
                .span()
                .range()
                .is_empty()
        );

        let tooling = project
            .compilation_lease()
            .map(arcweft_compiler::project::ProjectCompilationLease::tooling_lease)
            .expect("semantic recovery retains the exact tooling generation");
        let [module] = tooling.modules() else {
            panic!("single-source fixture retains one compiled module")
        };
        let accepted = tooling
            .hir_project()
            .view()
            .module(module.module())
            .expect("tooling project retains the recovered module");
        assert!(Arc::ptr_eq(module.hir(), accepted));
        assert!(project.diagnostics().iter().all(|candidate| {
            candidate
                .diagnostic()
                .code()
                .is_none_or(|candidate| candidate.as_str() != "hir.project.analysis")
        }));
    }
}

#[test]
fn unit_proof_omitted_tail_remains_implicit_unit() {
    compile_source("proof implicit_unit() {}\n")
        .expect("Unit Proof may omit its block tail without recovery");
}

#[test]
fn proof_body_assertion_requires_formal_discharge_before_publication() {
    compile_source("proof established(value: bool) requires value { assert.prove(value) }\n")
        .expect("a body claim entailed by its own premise publishes");
    let claim = "assert.prove(false)";
    let source = "proof pending() { assert.prove(false) }\n";
    let error = compile_source(source)
        .expect_err("undischarged Proof-body Prove assertion blocks code generation");
    let project = error.project();
    assert_eq!(project.stage(), ProjectCompileStage::RuntimePlanLower);
    let [diagnostic] = project.diagnostics() else {
        panic!(
            "one exact unresolved proof diagnostic: {:?}",
            project.diagnostics()
        )
    };
    assert_eq!(
        diagnostic
            .diagnostic()
            .code()
            .expect("unresolved proof has a stable code")
            .as_str(),
        "verify.proof.unresolved"
    );
    let start = source.find(claim).unwrap();
    assert_eq!(
        diagnostic
            .diagnostic()
            .span()
            .expect("original claim span")
            .range(),
        SourceRange::new(start, start + claim.len()),
    );
}

#[test]
fn verifier_consumes_predicate_proof_arena_records() {
    let compiled = compile_assertion_project(
        concat!(
            "predicate ready(value: bool) = value\n",
            "proof readiness() = ()\n",
            "flow opening {}\n",
        ),
        AssertionBuildProfile::Debug,
    );
    let executable = compiled
        .analysis_lease()
        .hir_project()
        .analysis_view()
        .expect("compiled project remains executable");
    let mut predicate_owner = None;
    let mut proof_owner = None;
    for item in executable.items() {
        match item.item().kind() {
            HirItemKind::Predicate(predicate) => {
                predicate_owner = Some(item.id());
                let HirPredicateBody::Expression { expression, .. } = predicate.body() else {
                    panic!("fixture Predicate retains its expression body")
                };
                assert!(
                    compiled
                        .analysis_lease()
                        .final_analysis()
                        .expression(*expression)
                        .is_some()
                );
            }
            HirItemKind::Proof(proof) => {
                proof_owner = Some(item.id());
                let HirProofBody::Expression { expression, .. } = proof.body() else {
                    panic!("fixture Proof retains its expression body")
                };
                assert!(
                    compiled
                        .analysis_lease()
                        .final_analysis()
                        .expression(*expression)
                        .is_some()
                );
            }
            _ => {}
        }
    }
    let predicate_owner = predicate_owner.expect("typed Predicate item");
    let proof_owner = proof_owner.expect("typed Proof item");
    assert!(matches!(
        compiled
            .analysis_lease()
            .final_analysis()
            .item(predicate_owner)
            .expect("Predicate semantic fact")
            .role(),
        CheckedItemRole::Predicate
    ));
    assert!(matches!(
        compiled
            .analysis_lease()
            .final_analysis()
            .item(proof_owner)
            .expect("Proof semantic fact")
            .role(),
        CheckedItemRole::Proof
    ));

    let [artifact] = compiled.verification().proof_artifacts.as_slice() else {
        panic!(
            "one Proof arena record produces one typed artifact: {:?}",
            compiled.verification().proof_artifacts
        )
    };
    assert_eq!(artifact.item(), proof_owner);
    assert_eq!(artifact.snapshot().module(), proof_owner.module());
    let obligation = compiled
        .verification()
        .obligations
        .iter()
        .find(|obligation| obligation.kind == ProofObligationKind::ProofBody)
        .expect("Proof body obligation");
    assert_eq!(obligation.proof_artifact.as_ref(), Some(artifact));
}

#[test]
fn declaration_contracts_share_the_checked_profile_and_keep_source_order() {
    use arcweft_lang_sema::final_analysis::ContractPhase;

    let source = r"
flow assertions()
requires check true
ensures debug false
ensures document false
ensures prove true
{}
";
    for (profile, debug, count) in [
        (
            AssertionBuildProfile::Debug,
            ProofDischarge::RuntimeCheck,
            2,
        ),
        (
            AssertionBuildProfile::Release,
            ProofDischarge::DebugOmitted,
            1,
        ),
    ] {
        let project = compile_assertion_project(source, profile);
        let clauses = &project.verification().obligations;
        assert_eq!(clauses.len(), 4);
        assert_eq!(clauses[0].contract.unwrap().phase, ContractPhase::Requires);
        for clause in &clauses[1..] {
            assert_eq!(clause.contract.unwrap().phase, ContractPhase::Ensures);
        }
        assert_eq!(clauses[0].discharge, ProofDischarge::RuntimeCheck);
        assert_eq!(clauses[1].discharge, debug);
        assert_eq!(clauses[2].discharge, ProofDischarge::Documentation);
        assert_eq!(clauses[3].discharge, ProofDischarge::Automatic);
        let spans = clauses
            .iter()
            .map(|clause| clause.source.as_ref().expect("contract span"))
            .collect::<Vec<_>>();
        assert!(spans.iter().all(|span| span.source() == spans[0].source()));
        assert_eq!(
            spans[0].source().revision(),
            arcweft_source::SourceRevision::for_utf8(source)
        );
        assert!(spans.is_sorted_by(|left, right| left.range().end() <= right.range().start()));
        assert!(
            spans
                .iter()
                .map(|span| &source[span.range().as_range()])
                .eq(["true", "false", "false", "true"])
        );
        assert_eq!(project.runtime_plan().assertion_site_count(), count);
    }
}

#[test]
fn proved_contracts_cover_early_returns_and_require_closed_call_arguments() {
    let source = r"
fn choose(x: i32) -> i32
requires prove x > 0i32
ensures prove result >= old(x)
{
    if x == 4i32 { return 4i32 }
    x
}
flow main() -> i32 { return choose(4i32) }
";
    let project = compile_assertion_project(source, AssertionBuildProfile::Release);
    assert_eq!(project.verification().obligations.len(), 2);
    assert!(project.verification().obligations.iter().all(|c| c.kind
        == ProofObligationKind::FunctionContract
        && c.discharge.is_machine_proven()));
    assert_eq!(project.runtime_plan().assertion_site_count(), 0);
    for rejected in [
        source.replace("choose(4i32)", "choose(0i32)"),
        source.replace("return 4i32", "return 3i32"),
        source.replace("x > 0i32", "false"),
        source.replace("result >= old(x)", "result > old(x)"),
    ] {
        let error = compile_source(&rejected).expect_err("unproved mandatory clause");
        assert!(
            error.project().diagnostics().iter().any(|issue| {
                issue
                    .diagnostic()
                    .code()
                    .is_some_and(|code| code.as_str() == "verify.proof.unresolved")
            }),
            "{error:?}"
        );
    }
}

#[test]
fn vacuous_proof_keeps_a_separate_warning() {
    let source = r"
fn unreachable(x: i32) -> i32
requires x > 1i32
requires x <= 1i32
ensures prove result != x
{ x }
flow main() {}
";
    let project = compile_assertion_project(source, AssertionBuildProfile::Release);
    let report = project.verification();
    assert!(!report.has_errors());
    assert!(
        report.diagnostics.iter().any(|diagnostic| {
            diagnostic.id == "verify.contract.contradictory_requirements"
                && diagnostic.severity == arcweft_verify::Severity::Warning
        }),
        "{report:?}"
    );
}

#[test]
fn project_assertion_profile_is_the_only_debug_runtime_admission_owner() {
    let source = r"
flow assertions {
    assert.debug(true)
    assert.check(true)
}
";
    let debug = compile_assertion_project(source, AssertionBuildProfile::Debug);
    let release = compile_assertion_project(source, AssertionBuildProfile::Release);

    assert_eq!(
        debug.analysis_lease().assertion_build_profile(),
        AssertionBuildProfile::Debug
    );
    assert_eq!(
        release.analysis_lease().assertion_build_profile(),
        AssertionBuildProfile::Release
    );
    assert_eq!(
        assertion_dispositions(&debug),
        vec![
            CheckedAssertionDisposition::Runtime(AssertionRuntimePolicy::DebugGuard),
            CheckedAssertionDisposition::Runtime(AssertionRuntimePolicy::AlwaysGuard),
        ]
    );
    assert_eq!(
        assertion_dispositions(&release),
        vec![
            CheckedAssertionDisposition::OmittedDebug,
            CheckedAssertionDisposition::Runtime(AssertionRuntimePolicy::AlwaysGuard),
        ]
    );
    assert_eq!(debug.runtime_plan().assertion_site_count(), 2);
    assert_eq!(release.runtime_plan().assertion_site_count(), 1);
    assert_eq!(
        assertion_profiles(&debug),
        vec![
            RuntimeAssertionProfile::DebugOnly,
            RuntimeAssertionProfile::Always
        ]
    );
    assert_eq!(
        assertion_profiles(&release),
        vec![RuntimeAssertionProfile::Always]
    );
}

#[test]
fn reloaded_artifact_uses_fresh_inventory_without_old_stmt_equality() {
    let source = "flow assertions { assert.check(true) }\n";
    let old = compile_assertion_project(source, AssertionBuildProfile::Debug);
    let fresh = compile_assertion_project(source, AssertionBuildProfile::Debug);
    let old_guards = assertion_guards(&old);
    let fresh_guards = assertion_guards(&fresh);
    assert_eq!(old_guards, fresh_guards);
    let guard = fresh_guards[0];

    let artifact = runtime_plan_artifact_key();
    let old_context = old
        .execution_diagnostic_context(artifact)
        .expect("old session inventory matches the persisted artifact");
    let fresh_context = fresh
        .execution_diagnostic_context(artifact)
        .expect("fresh session inventory matches the persisted artifact");
    let old_statement = old_context
        .assertions()
        .site(guard)
        .expect("old session assertion site")
        .source();
    let fresh_statement = fresh_context
        .assertions()
        .site(guard)
        .expect("fresh session assertion site")
        .source();
    assert_ne!(old_statement, fresh_statement);

    let fault = fresh_context
        .project_assertion_failure(RuntimeAssertionFailure::new(RuntimeAssertion::new(
            guard,
            "false".to_owned(),
            "failed".to_owned(),
            RuntimeAssertionProfile::Always,
        )))
        .expect("persisted failure joins only the fresh inventory");
    assert_eq!(fault.identity().source(), fresh_statement);
    assert_ne!(fault.identity().source(), old_statement);
}

fn assertion_dispositions(project: &CompiledProject) -> Vec<CheckedAssertionDisposition> {
    project
        .analysis_lease()
        .final_analysis()
        .statements()
        .filter_map(|(_, statement)| match statement.payload() {
            CheckedStatementPayload::Assertion(disposition) => Some(*disposition),
            _ => None,
        })
        .collect()
}

fn assertion_profiles(project: &CompiledProject) -> Vec<RuntimeAssertionProfile> {
    project
        .runtime_plan()
        .plan
        .flows()
        .iter()
        .flat_map(|flow| flow.body().ops().iter())
        .filter_map(|operation| match operation {
            FlowOp::EvaluatedEffect(arcweft_core::effect::RuntimeEffectExpr::Assert {
                profile,
                ..
            }) => Some(*profile),
            _ => None,
        })
        .collect()
}

fn assertion_guards(project: &CompiledProject) -> Vec<RuntimeAssertionGuardId> {
    project
        .runtime_plan()
        .plan
        .flows()
        .iter()
        .flat_map(|flow| flow.body().ops().iter())
        .filter_map(|operation| match operation {
            FlowOp::EvaluatedEffect(arcweft_core::effect::RuntimeEffectExpr::Assert {
                guard,
                ..
            }) => Some(*guard),
            _ => None,
        })
        .collect()
}

fn runtime_plan_artifact_key() -> RuntimePlanArtifactKey {
    RuntimePlanArtifactKey::try_derive(&ArtifactKeyInput {
        compiler_build_id: "compiler".to_owned(),
        query: QueryKind::RuntimePlan,
        artifact_kind: QueryKind::RuntimePlan.artifact_kind(),
        target_triple: "native".to_owned(),
        target_features: vec!["base".to_owned()],
        profile: "debug".to_owned(),
        package: "local.arcweft.assertion-admission".to_owned(),
        logical_item: "runtime-plan".to_owned(),
        source_digest: BuildDigest::of(b"flow assertions { assert.check(true) }\n"),
        dependency_interface_digests: Vec::new(),
        dependency_body_digests: Vec::new(),
        adapter_environment_digest: BuildDigest::of(b"adapter"),
        launch_profile_digest: BuildDigest::of(b"launch"),
        declared_environment_digest: BuildDigest::of(b"environment"),
        format_options_digest: BuildDigest::of(b"options"),
    })
    .expect("typed runtime-plan artifact key")
}

fn compile_assertion_project(source: &str, profile: AssertionBuildProfile) -> CompiledProject {
    const PACKAGE: &str = "local.arcweft.assertion-admission";
    let document = Arc::new(
        SourceDocument::try_new(
            SourceDocumentId::try_new("arcweft-source://src/main.arcw").expect("document ID"),
            SourceName::path("src/main.arcw"),
            source,
        )
        .expect("source document"),
    );
    let manifest = Arc::new(
        SourceDocument::try_new(
            SourceDocumentId::try_new("arcweft-source://arcw.toml").expect("manifest ID"),
            SourceName::path("arcw.toml"),
            "",
        )
        .expect("manifest document"),
    );
    let project = ProjectSources::new(
        PathBuf::from("arcw.toml"),
        PathBuf::new(),
        PackageSpec {
            id: PackageId::new(PACKAGE).expect("package ID"),
            version: PackageVersion::new("0.0.0").expect("package version"),
        },
        BuildSpec::default(),
        Arc::clone(&manifest),
        [ProjectSourceFile::new(
            CanonicalModulePath::crate_root(),
            PathBuf::from("src/main.arcw"),
            Arc::clone(&document),
            [],
        )],
    )
    .expect("single-module project");
    let world = ProjectSymbolWorldId::try_new(
        CallablePackageId::try_new(PACKAGE).expect("callable package ID"),
        document.identity().id().clone(),
        "assertion-admission",
    )
    .expect("symbol world");
    let facts = ProjectRegistrationFacts::try_new(
        world,
        vec![Arc::clone(&manifest), Arc::clone(&document)],
        Vec::new(),
        Vec::new(),
        Vec::new(),
    )
    .expect("registration facts");
    let context = ProjectCompilationContext::new(
        Arc::new(TypeCheckEnv::standard()),
        Arc::new(facts),
        Arc::new(ResourceTypeRegistry::empty()),
        None,
        None,
    )
    .with_assertion_build_profile(profile);
    let mut syntax = SyntaxDatabase::try_new().expect("syntax database");
    let parsed = syntax
        .parse_initial(
            SourceSnapshotId::initial(document.display_name().clone()),
            Arc::clone(&document),
            ParseOptions::default(),
        )
        .expect("parsed source");
    let parsed_sources = BTreeMap::from([(CanonicalModulePath::crate_root(), parsed)]);
    let mut compiler = ProjectCompilationSession::try_new().expect("HIR database");
    compile_project(&mut compiler, &project, &parsed_sources, &context)
        .expect("assertion profile project compiles")
}
