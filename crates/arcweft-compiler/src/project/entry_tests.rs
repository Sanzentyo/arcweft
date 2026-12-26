use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::Arc,
};

use arcweft_agent_protocol::{
    ids::{SessionId, StableHash},
    protocol::{AgentProjectGraph, AgentSessionInfo},
};
use arcweft_agent_runner::{
    config::{AgentControllerRunConfig, AgentRunnerConfig},
    error::AgentRunError,
    policy::RuntimeAgentPolicy,
    runner::AgentRunner,
    session::{DisabledRagService, ReplayAgentSession},
};
use arcweft_bundle::ArcweftBundle;
use arcweft_core::{
    entry::{EntryBindingIdentity, RootExecutionLimits, RuntimeCommandPolicy, RuntimeEntryRoles},
    plan::{FlowOp, FlowRuntimeId, RuntimeCallableExecutableCode, RuntimeEntryTarget},
    value::{
        RuntimeAgentCompareOp, RuntimeAgentPredicate, RuntimeAgentValue, RuntimeExprKind,
        RuntimeUInt, RuntimeValue,
    },
};
use arcweft_debug_model::sink::NullDebugEventSink;
use arcweft_id::PublicId;
use arcweft_lang_hir::symbol::{CallableDeclarationKey, CallablePackageId, ProjectSymbolWorldId};
use arcweft_lang_sema::{
    env::TypeCheckEnv, project_index::ProjectSemanticIndex, registration::ProjectRegistrationFacts,
};
use arcweft_lang_syntax::{
    ast::module_path::CanonicalModulePath,
    incremental::{ParsedSource, SyntaxDatabase},
    parser::ParseOptions,
};
use arcweft_manifest_model::{BuildSpec, PackageId, PackageSpec, PackageVersion};
use arcweft_project::{
    artifact::{ArtifactKeyInput, RuntimePlanArtifactKey},
    fingerprint::BuildDigest,
    incremental::QueryKind,
    sources::{ProjectSourceFile, ProjectSources},
};
use arcweft_source::{SourceDocument, SourceDocumentId, SourceName, identity::SourceSnapshotId};

use super::{
    CompiledProject, ProjectCompilationContext, ProjectCompilationSession, ProjectCompileError,
    ProjectCompileStage, ProjectEntrySelection, ProjectEntrySelectionKind, compile_project,
};
use crate::{agent::compile_agent_project_bundle, error::CompileAgentError};

mod producer_contract;

fn checked_controller_identity(
    compiled: &CompiledProject,
    entry: &PublicId,
) -> arcweft_core::entry::RuntimeCallableId {
    let checked = compiled
        .analysis_lease()
        .checked_entries()
        .get_public(entry)
        .unwrap()
        .agent()
        .unwrap();
    let declaration = CallableDeclarationKey::Existing(checked.controller().declaration().clone());
    let callable = compiled
        .analysis_lease()
        .final_analysis()
        .checked_callables()
        .project_callable(&declaration)
        .unwrap();
    arcweft_core::entry::RuntimeCallableId::from_checked_digest(
        callable.id().semantic_digest().into_bytes(),
    )
}

fn controller_function_body<'a>(
    plan: &'a arcweft_core::plan::RuntimePlan,
    ops: &[FlowOp],
) -> &'a arcweft_core::plan::RuntimeFunctionSiteBody {
    let [FlowOp::ProjectCall { site }, FlowOp::ReturnExpr(_)] = ops else {
        panic!("controller adapter must call its sole function site and return its result");
    };
    let call = plan.project_call_sites().get(*site).unwrap().plan();
    let arcweft_core::plan::RuntimeCallableTransition::Invoke {
        function: function_site,
        ..
    } = &plan.callable_states().get(call.state()).unwrap().transition
    else {
        panic!("controller entry must invoke its terminal function site");
    };
    plan.function_sites().get(*function_site).unwrap().body()
}

fn first_controller_binding<'a>(
    plan: &'a arcweft_core::plan::RuntimePlan,
    ops: &[FlowOp],
) -> &'a arcweft_core::value::RuntimeExpr {
    match controller_function_body(plan, ops) {
        arcweft_core::plan::RuntimeFunctionSiteBody::Expression(body) => {
            let RuntimeExprKind::Let { expr, .. } = body.kind() else {
                panic!("controller function must bind its authored local");
            };
            expr
        }
        arcweft_core::plan::RuntimeFunctionSiteBody::Executable(body) => {
            let Some(FlowOp::Let { expr, .. }) = body.ops().first() else {
                panic!("controller function must bind its authored local");
            };
            expr
        }
    }
}

fn run_controller_to_host_call(
    plan: &arcweft_core::plan::RuntimePlan,
    flow: &FlowRuntimeId,
) -> arcweft_core::step::RuntimeHostCallRequest {
    use arcweft_core::engine::{Engine, FlowFiberStatus};
    use arcweft_core::step::{RuntimeStepInput, RuntimeStepOptions};
    let mut engine = Engine::for_flow(plan.clone(), flow).expect("controller flow starts");
    for _ in 0..128 {
        let output = engine
            .step(RuntimeStepInput::default(), RuntimeStepOptions::default())
            .output;
        if !output.requests.host_calls.is_empty() {
            assert_eq!(output.requests.host_calls.len(), 1);
            return output
                .requests
                .host_calls
                .into_iter()
                .next()
                .expect("one host call");
        }
        assert!(
            matches!(engine.fiber().frame.status, FlowFiberStatus::Running),
            "{:?}: {:?}",
            engine.fiber().frame.status,
            output.diagnostics
        );
    }
    panic!("controller did not reach its host call within the deterministic step budget");
}
const ENTRY_SOURCE: &str = r"
struct GameState {
    score: i32
}

enum GameEvent {
    Start
}

fn initial_game_state() -> GameState
effects {}
{
    GameState { score = 0i32 }
}

fn reduce_game(current: &GameState, event: GameEvent)
    -> Result<Reduction<GameState>, ReducerError>
effects {}
{
    Ok(Reduction.unchanged(current))
}

flow @flow.opening opening(current: GameState) {
}

entry game @entry.game.main {
    state = GameState
    initializer = initial_game_state
    event = GameEvent
    reducer = reduce_game
    goto @flow.opening
}
";

fn entry_project(
    source_text: &str,
    selected_id: &str,
    selected_kind: ProjectEntrySelectionKind,
) -> (ProjectSources, ProjectCompilationContext) {
    let source_path = PathBuf::from("src/main.arcw");
    let document = Arc::new(
        SourceDocument::try_new(
            SourceDocumentId::try_new("arcweft-project://compiler-entry/src/main.arcw")
                .expect("document id"),
            SourceName::path(source_path.display().to_string()),
            source_text,
        )
        .expect("source document"),
    );
    let project = ProjectSources::new(
        PathBuf::from("arcw.toml"),
        PathBuf::new(),
        PackageSpec {
            id: PackageId::new("org.arcweft.compiler-entry").expect("package ID"),
            version: PackageVersion::new("0.1.0").expect("package version"),
        },
        BuildSpec::default(),
        Arc::new(
            SourceDocument::try_new(
                SourceDocumentId::try_new("arcweft-project://compiler-entry/arcw.toml")
                    .expect("manifest document ID"),
                SourceName::path("arcw.toml"),
                "schema = 1\n[package]\nid = \"org.arcweft.compiler-entry\"\nversion = \"0.1.0\"\n",
            )
            .expect("manifest document"),
        ),
        [ProjectSourceFile::new(
            CanonicalModulePath::crate_root(),
            source_path,
            Arc::clone(&document),
            [],
        )],
    )
    .expect("project");
    let world = ProjectSymbolWorldId::try_new(
        CallablePackageId::try_new(project.package().id.as_str()).expect("package"),
        document.identity().id().clone(),
        "entry-test",
    )
    .expect("world");
    let facts = ProjectRegistrationFacts::try_new(
        world,
        vec![document],
        Vec::new(),
        Vec::new(),
        Vec::new(),
    )
    .expect("facts");
    let selection = ProjectEntrySelection::new(
        PublicId::try_new(selected_id).expect("entry ID"),
        selected_kind,
    );
    let context = ProjectCompilationContext::new(
        Arc::new(TypeCheckEnv::standard()),
        Arc::new(facts),
        Arc::new(arcweft_resource_model::registry::ResourceTypeRegistry::empty()),
        None,
        Some(selection),
    );
    (project, context)
}

fn compile_entry_project(source_text: &str) -> Result<CompiledProject, ProjectCompileError> {
    let (project, context) = entry_project(
        source_text,
        "entry.game.main",
        ProjectEntrySelectionKind::Game,
    );
    let context = context.with_command_policy(RuntimeCommandPolicy::deny_all(
        RootExecutionLimits::engine_default(),
    ));
    compile_attached_project(&project, &context)
}

fn compile_attached_project(
    project: &ProjectSources,
    context: &ProjectCompilationContext,
) -> Result<CompiledProject, ProjectCompileError> {
    let mut syntax = SyntaxDatabase::try_new().expect("entry test syntax database");
    let parsed_sources: BTreeMap<CanonicalModulePath, ParsedSource> = project
        .modules()
        .map(|source| {
            let parsed = syntax
                .parse_initial(
                    SourceSnapshotId::initial(source.document().display_name().clone()),
                    Arc::clone(source.document()),
                    ParseOptions::default(),
                )
                .expect("entry test attached source");
            (source.module().clone(), parsed)
        })
        .collect();
    let mut compiler = ProjectCompilationSession::try_new().expect("entry test HIR database");
    compile_project(&mut compiler, project, &parsed_sources, context)
}

#[test]
fn sel_005_checks_selected_entry_identity_and_kind_before_runtime_lowering() {
    let compiled = compile_entry_project(ENTRY_SOURCE).expect("matching selection compiles");
    assert_eq!(compiled.analysis_lease().checked_entries().len(), 1);
    let plan = &compiled.runtime_plan().plan;
    let entry = plan.entries().first().expect("lowered entry exists");
    let RuntimeEntryRoles::Stateful(roles) = &entry.roles else {
        panic!("checked game entry must project exact stateful roles");
    };
    let expected_binding = EntryBindingIdentity::from_bytes(
        *compiled
            .analysis_lease()
            .checked_entries()
            .entries()
            .next()
            .expect("checked entry exists")
            .binding_digest()
            .as_bytes(),
    );
    assert_eq!(entry.binding, expected_binding);
    assert_eq!(entry.binding, roles.binding);
    assert_eq!(plan.callable_executables().len(), 2);
    assert!(
        plan.callable_executables()
            .iter()
            .all(|executable| matches!(
                &executable.code,
                RuntimeCallableExecutableCode::FunctionSite(_)
            ))
    );
    assert!(plan.pure_helpers().is_empty());
    assert_eq!(plan.flow_executables().len(), 1);
    assert_eq!(
        plan.flow_schemas()[0].parameters[0].name.as_deref(),
        Some("current")
    );
    assert_eq!(
        plan.flow_schemas()[0].parameters[0].passing,
        arcweft_core::plan::RuntimeFunctionParameterPassing::Value
    );
    assert_eq!(
        entry.target,
        RuntimeEntryTarget::Flow(roles.initial_flow.flow.clone())
    );

    let (missing_project, missing_context) = entry_project(
        ENTRY_SOURCE,
        "entry.game.missing",
        ProjectEntrySelectionKind::Game,
    );
    let missing = compile_attached_project(&missing_project, &missing_context)
        .expect_err("missing selected entry is rejected");
    assert_eq!(missing.stage(), ProjectCompileStage::EntrySelection);
    assert!(missing.diagnostics().iter().any(|diagnostic| {
        diagnostic
            .diagnostic()
            .code()
            .is_some_and(|code| code.as_str() == "compiler.entry_selection.missing")
    }));

    let (mismatch_project, mismatch_context) = entry_project(
        ENTRY_SOURCE,
        "entry.game.main",
        ProjectEntrySelectionKind::Agent,
    );
    let mismatch = compile_attached_project(&mismatch_project, &mismatch_context)
        .expect_err("entry kind mismatch is rejected");
    assert_eq!(mismatch.stage(), ProjectCompileStage::EntrySelection);
    assert!(mismatch.diagnostics().iter().any(|diagnostic| {
        diagnostic
            .diagnostic()
            .code()
            .is_some_and(|code| code.as_str() == "compiler.entry_selection.kind_mismatch")
    }));
}

#[test]
fn checked_non_stateful_entry_keeps_its_exact_common_binding() {
    let source = r#"
flow main() -> String {
    return "done"
}

entry cli @entry.cli.main {
    goto @flow.main
}
"#;
    let (project, context) =
        entry_project(source, "entry.cli.main", ProjectEntrySelectionKind::Cli);
    let compiled = compile_attached_project(&project, &context).expect("CLI entry compiles");
    let entry = compiled
        .runtime_plan()
        .plan
        .entries()
        .first()
        .expect("lowered entry exists");
    let checked = compiled
        .analysis_lease()
        .checked_entries()
        .entries()
        .next()
        .expect("checked entry exists");

    assert!(matches!(entry.roles, RuntimeEntryRoles::None));
    assert_eq!(
        entry.binding,
        EntryBindingIdentity::from_bytes(*checked.binding_digest().as_bytes())
    );
}

#[test]
fn runtime_snapshot_uses_only_emitted_entries_even_under_the_same_profile() {
    use crate::incremental::{
        BuildSnapshotRequest, runtime_plan_artifact_key, snapshot_compiled_project,
    };

    let source = r"
entry cli @entry.left { goto @flow.left }
entry cli @entry.right { goto @flow.right }
flow left() -> i32 { return 1i32 }
flow right() -> i32 { return 2i32 }
";
    let build = |selected: &str| {
        let (sources, context) = entry_project(source, selected, ProjectEntrySelectionKind::Cli);
        let compiled = compile_attached_project(&sources, &context).unwrap();
        assert_eq!(compiled.analysis_lease().checked_entries().len(), 2);
        let snapshot = snapshot_compiled_project(
            &sources,
            &compiled,
            BuildSnapshotRequest {
                build_id: "build".to_owned(),
                compiler_build_id: "compiler".to_owned(),
                target_triple: "target".to_owned(),
                target_features: Vec::new(),
                profile: "one-profile".to_owned(),
            },
        );
        assert_eq!(snapshot.selected_entries(), &[selected]);
        runtime_plan_artifact_key(&snapshot, &compiled)
    };
    assert_ne!(build("entry.left"), build("entry.right"));
}

#[test]
fn selected_entry_reaches_choice_goto_flow_without_rooting_unrelated_flows() {
    let source = r#"
entry cli @entry.cli.main { goto @flow.main }

flow main {
    choice @.first {
        @.next "Continue" -> @flow.done
    }
}

flow done() -> String {
    return "done"
}

flow unrelated() -> String {
    return "unrelated"
}
"#;
    let (project, context) =
        entry_project(source, "entry.cli.main", ProjectEntrySelectionKind::Cli);
    let compiled = compile_attached_project(&project, &context)
        .expect("selected Choice target closes over its exact Flow");
    let labels = compiled
        .runtime_plan()
        .plan
        .flows()
        .iter()
        .map(|flow| flow.id.public_label().into_string())
        .collect::<BTreeSet<_>>();

    assert!(labels.contains("flow.main"));
    assert!(labels.contains("flow.done"));
    assert!(!labels.contains("flow.unrelated"));
}

#[test]
fn selected_entry_retains_direct_and_stored_flow_targets() {
    let source = r#"
entry cli @entry.cli.main { goto @flow.main }

flow main() -> String { goto @flow.bridge }

flow bridge() -> String {
    let target: Ref<Flow> = @flow.done
    goto target
}

flow done() -> String { return "done" }
flow unrelated() -> String { return "unrelated" }
"#;
    let (project, context) =
        entry_project(source, "entry.cli.main", ProjectEntrySelectionKind::Cli);
    let compiled = compile_attached_project(&project, &context)
        .expect("selected Flow keeps the original declarations of both reachable references");
    let report = compiled.runtime_plan();
    let plan = &report.plan;
    assert_eq!(
        plan.flows()
            .iter()
            .map(|flow| flow.id.public_label().into_string())
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([
            "flow.bridge".to_owned(),
            "flow.done".to_owned(),
            "flow.main".to_owned(),
        ])
    );
    let entry = &plan.entries()[0];
    let lowered = arcweft_runtime_plan::awbc_lower::AwbcLowerer::for_entry(
        plan,
        &report.dialogue_content_catalog,
        "flow_reference.arcw",
        &entry.id,
    )
    .lower()
    .expect("both checked Flow references lower to verified AWBC");
    let bytes = lowered.program.encode_canonical().unwrap();
    assert!(
        arcweft_core::awbc::schema::AwbcProgram::decode_canonical(
            &bytes,
            arcweft_core::awbc::codec::AwbcDecodeBudget::default(),
        )
        .is_ok()
    );
}

#[test]
fn stateful_project_lowering_requires_explicit_adapter_command_policy() {
    let (project, context) = entry_project(
        ENTRY_SOURCE,
        "entry.game.main",
        ProjectEntrySelectionKind::Game,
    );
    let error = compile_attached_project(&project, &context)
        .expect_err("an absent adapter policy must not become an implicit deny-all policy");

    assert_eq!(error.stage(), ProjectCompileStage::RuntimePlanLower);
    let [failure] = error.diagnostics() else {
        panic!("one command policy rejection: {error:?}")
    };
    assert_eq!(
        failure.diagnostic().code().unwrap().as_str(),
        "compiler.entry.missing_command_policy"
    );
}

#[test]
fn generated_agent_controller_namespace_cannot_alias_an_authored_flow() {
    let source = r"
fn smoke() -> Result<Unit, AgentError>
effects { agent.observe }
{
    Ok(())
}

flow @flow.agent.smoke smoke {
}

entry agent @entry.agent.smoke {
    controller = smoke
}
";
    let (project, context) = entry_project(
        source,
        "entry.agent.smoke",
        ProjectEntrySelectionKind::Agent,
    );
    let compiled = compile_attached_project(&project, &context)
        .expect("checked ordinary-function Agent controller compiles");
    let entry = compiled
        .runtime_plan()
        .plan
        .entries()
        .first()
        .expect("lowered entry exists");
    let RuntimeEntryTarget::Controller(generated) = &entry.target else {
        panic!("Agent entry must target its generated controller flow");
    };
    let authored_declaration = compiled
        .analysis_lease()
        .project_symbols()
        .callable_symbols()
        .find_map(|symbol| match symbol.declaration() {
            CallableDeclarationKey::Flow(declaration)
                if declaration.public_id().as_str() == "flow.agent.smoke" =>
            {
                Some(declaration)
            }
            _ => None,
        })
        .expect("authored Flow retains its checked declaration identity");
    let authored = FlowRuntimeId::from_checked_declaration_digest(
        authored_declaration.semantic_digest().into_bytes(),
        authored_declaration.public_id().as_str(),
    )
    .expect("checked authored Flow identity lowers");

    assert_ne!(generated, &authored);
    assert!(
        FlowRuntimeId::from_source_entity_body("flow.__agent_controller.agent.smoke").is_err(),
        "the generated owner segment must be unavailable to authored flow IDs"
    );
    assert!(
        !compiled
            .runtime_plan()
            .plan
            .flows()
            .iter()
            .any(|flow| { flow.id == authored })
    );
    assert!(
        compiled
            .runtime_plan()
            .plan
            .flows()
            .iter()
            .any(|flow| { flow.id == *generated })
    );
}

#[test]
fn dense_numeric_bench_entries_preserve_all_checked_contract_roles() {
    let mut bindings = BTreeSet::new();
    for ty in arcweft_core::math::RuntimeDenseNumericType::ALL {
        let source = format!(
            "entry bench @entry.dense {{ goto @flow.dense }}\n\nflow dense(value: {}) -> {} {{ return value }}\n",
            ty.source_label(),
            ty.source_label()
        );
        let (project, context) =
            entry_project(&source, "entry.dense", ProjectEntrySelectionKind::Bench);
        let compiled = compile_attached_project(&project, &context)
            .unwrap_or_else(|error| panic!("{}: {error:?}", ty.source_label()));
        let entry = compiled
            .analysis_lease()
            .checked_entries()
            .entries()
            .next()
            .expect("checked Bench entry");
        assert!(bindings.insert(*entry.binding_digest().as_bytes()));
        let plan = &compiled.runtime_plan().plan;
        let runtime_entry = plan.entries().first().expect("one Bench entry");
        assert!(matches!(
            arcweft_core::engine::Engine::for_entry(plan.clone(), &runtime_entry.id),
            Err(arcweft_core::engine::EngineStartError::InvalidFlowInvocation { .. })
        ));
        let flow = plan.resolve_flow_target_value("flow.dense").unwrap();
        assert_eq!(
            plan.flow_schemas()
                .iter()
                .find(|schema| schema.flow == flow)
                .expect("same checked Flow owns the executable schema")
                .parameters
                .len(),
            1
        );
        let awbc = arcweft_runtime_plan::awbc_lower::AwbcLowerer::for_entry(
            plan,
            &compiled.runtime_plan().dialogue_content_catalog,
            "dense_bench.arcw",
            &runtime_entry.id,
        )
        .lower()
        .expect("externally bound Bench lowers to verified AWBC")
        .program;
        let mut staged = arcweft_core::awbc::fiber::FiberState::for_entry(
            &awbc,
            arcweft_core::awbc::schema::AwbcEntryId(0),
            0,
            1,
        )
        .expect("argument-bearing AWBC frames are staged before input admission");
        let registers = staged.frames[0].registers.clone();
        let cursor = staged.cursor;
        assert!(matches!(
            staged.frames[0].bind_positional_arguments(&awbc, &[]),
            Err(arcweft_core::awbc::fiber::FiberStateError::ArgumentCount {
                expected: 1,
                actual: 0
            })
        ));
        assert_eq!(staged.frames[0].registers, registers);
        assert_eq!(staged.cursor, cursor);
        let cli_source = source.replace("entry bench", "entry cli");
        let (cli_project, cli_context) =
            entry_project(&cli_source, "entry.dense", ProjectEntrySelectionKind::Cli);
        assert!(compile_attached_project(&cli_project, &cli_context).is_err());
    }
}

#[test]
fn body_only_change_preserves_binding_and_changes_compile_artifact_identity() {
    let changed = ENTRY_SOURCE.replace(
        "{\n    Ok(Reduction.unchanged(current))\n}\n\nflow",
        "{\n    let marker = 1i32\n    Ok(Reduction.unchanged(current))\n}\n\nflow",
    );
    let baseline = compile_entry_project(ENTRY_SOURCE).expect("baseline compiles");
    let changed = compile_entry_project(&changed).expect("body-only variant compiles");
    let baseline_entry = baseline
        .analysis_lease()
        .checked_entries()
        .entries()
        .next()
        .unwrap();
    let changed_entry = changed
        .analysis_lease()
        .checked_entries()
        .entries()
        .next()
        .unwrap();

    assert_eq!(
        baseline_entry.binding_digest(),
        changed_entry.binding_digest()
    );
    assert_ne!(
        baseline.analysis_lease().compile_units()[0].fingerprint(),
        changed.analysis_lease().compile_units()[0].fingerprint()
    );
}

#[test]
fn entry_event_payload_definitions_are_admitted_without_constructor_expressions() {
    let source = format!(
        "struct Payload {{ flag: bool }}\n{}",
        ENTRY_SOURCE.replace("    Start\n", "    Start(Payload)\n"),
    );
    let compiled =
        compile_entry_project(&source).expect("Entry-only Event payload types are reachable");
    let plan = &compiled.runtime_plan().plan;
    plan.verify()
        .expect("the source proof and executable domains agree");
    assert_eq!(plan.nominal_record_domains().domains().count(), 2);
    let RuntimeEntryRoles::Stateful(roles) = &plan.entries()[0].roles else {
        panic!("stateful entry");
    };
    let event = plan
        .type_table()
        .id_for_semantic(roles.event.semantic_identity)
        .unwrap();
    assert!(plan.variant_domains().get(event).is_some());
}

fn checked_project_index(compiled: &CompiledProject) -> ProjectSemanticIndex {
    compiled.analysis_lease().semantic_index().as_ref().clone()
}

fn agent_target(index: &ProjectSemanticIndex) -> arcweft_agent_protocol::artifact::ProjectBinding {
    crate::agent_project::agent_project_binding(
        index.program_hash().as_str(),
        index.entities().values(),
    )
    .expect("checked target project produces an Agent binding")
}

#[test]
fn selected_agent_entry_lowers_only_its_exact_ordinary_controller() {
    let source = r"
fn first() -> Result<Unit, AgentError>
effects {}
{
    Ok(())
}

fn second() -> Result<Unit, AgentError>
effects {}
{
    Ok(())
}

entry agent @entry.agent.first {
    controller = first
}

entry agent @entry.agent.second {
    controller = second
}
";
    let (project, context) = entry_project(
        source,
        "entry.agent.second",
        ProjectEntrySelectionKind::Agent,
    );
    let compiled =
        compile_attached_project(&project, &context).expect("ordinary Agent controllers compile");
    let index = checked_project_index(&compiled);
    let selected = PublicId::try_new("entry.agent.second").unwrap();
    let artifact = compile_agent_project_bundle(
        &compiled,
        &selected,
        &index,
        agent_target(&index),
        test_runtime_plan_artifact_key(),
    )
    .expect("selected Agent entry compiles");

    assert_eq!(artifact.manifest.entry_id.as_str(), "entry.agent.second");
    assert_eq!(
        artifact.manifest.controller_id.as_str(),
        checked_controller_identity(&compiled, &selected).as_str()
    );
    let product = artifact.bundle.product_awbc().program();
    assert_eq!(product.entries.len(), 1);
    assert_eq!(product.flow_bindings.len(), 1);
    assert_eq!(
        product.entries[0].runtime_id.public_label().into_string(),
        "entry.agent.second"
    );
}

#[test]
fn shared_controller_keeps_one_callable_identity_and_distinct_entry_artifacts() {
    let source = r"
#[budget(steps = 96usize)]
fn shared() -> Result<Unit, AgentError>
effects {}
{
    Ok(())
}

entry agent @entry.agent.alpha {
    controller = shared
}

entry agent @entry.agent.beta {
    controller = shared
}
";
    let (alpha_project, alpha_context) = entry_project(
        source,
        "entry.agent.alpha",
        ProjectEntrySelectionKind::Agent,
    );
    let alpha_compiled = compile_attached_project(&alpha_project, &alpha_context)
        .expect("shared ordinary Agent controller compiles");
    let alpha_index = checked_project_index(&alpha_compiled);
    let alpha = compile_agent_project_bundle(
        &alpha_compiled,
        &PublicId::try_new("entry.agent.alpha").unwrap(),
        &alpha_index,
        agent_target(&alpha_index),
        test_runtime_plan_artifact_key(),
    )
    .expect("alpha entry compiles");
    let (beta_project, beta_context) =
        entry_project(source, "entry.agent.beta", ProjectEntrySelectionKind::Agent);
    let beta_compiled = compile_attached_project(&beta_project, &beta_context)
        .expect("shared ordinary Agent controller compiles for beta selection");
    let beta_index = checked_project_index(&beta_compiled);
    let beta = compile_agent_project_bundle(
        &beta_compiled,
        &PublicId::try_new("entry.agent.beta").unwrap(),
        &beta_index,
        agent_target(&beta_index),
        test_runtime_plan_artifact_key(),
    )
    .expect("beta entry compiles");

    assert_eq!(alpha.manifest.controller_id, beta.manifest.controller_id);
    assert_ne!(alpha.manifest.entry_id, beta.manifest.entry_id);
    assert_ne!(
        alpha.manifest.entry_binding_hash,
        beta.manifest.entry_binding_hash
    );
    assert_eq!(alpha.manifest.budget.max_vm_steps, 96);
    assert_eq!(beta.manifest.budget.max_vm_steps, 96);
}

#[test]
fn agent_artifact_requires_an_exact_agent_entry_and_matching_project_index() {
    let source = r"
fn smoke() -> Result<Unit, AgentError>
effects {}
{
    Ok(())
}

flow cli {
}

entry agent @entry.agent.smoke {
    controller = smoke
}

entry cli @entry.cli.main {
    goto @flow.cli
}
";
    let (project, context) = entry_project(
        source,
        "entry.agent.smoke",
        ProjectEntrySelectionKind::Agent,
    );
    let compiled =
        compile_attached_project(&project, &context).expect("mixed entry project compiles");
    let index = checked_project_index(&compiled);

    assert!(matches!(
        compile_agent_project_bundle(
            &compiled,
            &PublicId::try_new("entry.agent.missing").unwrap(),
            &index,
            agent_target(&index),
            test_runtime_plan_artifact_key(),
        ),
        Err(CompileAgentError::MissingSelectedEntry { .. })
    ));
    assert!(matches!(
        compile_agent_project_bundle(
            &compiled,
            &PublicId::try_new("entry.cli.main").unwrap(),
            &index,
            agent_target(&index),
            test_runtime_plan_artifact_key(),
        ),
        Err(CompileAgentError::SelectedEntryNotAgent { .. })
    ));
}

#[test]
fn agent_controller_uses_callable_local_type_evidence_after_unbound_function() {
    let source = r"
fn unrelated() -> i32
effects {}
{
    1
}

fn controller() -> Result<Unit, AgentError>
effects {}
{
    let count: u32 = 1
    Ok(())
}

entry agent @entry.agent.controller {
    controller = controller
}
";
    let (project, context) = entry_project(
        source,
        "entry.agent.controller",
        ProjectEntrySelectionKind::Agent,
    );
    let compiled = compile_attached_project(&project, &context)
        .expect("controller after unrelated ordinary function compiles");
    let entry = compiled
        .runtime_plan()
        .plan
        .entries()
        .iter()
        .find(|entry| entry.id.public_label().as_str() == "entry.agent.controller")
        .expect("checked Agent entry exists");
    let RuntimeEntryTarget::Controller(controller) = &entry.target else {
        panic!("Agent entry must target a controller flow");
    };
    let flow = compiled
        .runtime_plan()
        .plan
        .flows()
        .iter()
        .find(|flow| &flow.id == controller)
        .expect("controller flow exists");

    let expr = first_controller_binding(&compiled.runtime_plan().plan, flow.body().ops());
    assert!(matches!(
        expr.kind(),
        RuntimeExprKind::Value(RuntimeValue::UInt(RuntimeUInt::U32(1)))
    ));
}

#[test]
fn unbound_agent_effect_function_is_not_discovered_as_a_controller() {
    let source = r"
fn stray() -> Result<Unit, AgentError>
effects { agent.observe }
{
    observe()
    Ok(())
}

fn controller() -> Result<Unit, AgentError>
effects {}
{
    Ok(())
}

entry agent @entry.agent.controller {
    controller = controller
}
";
    let (project, context) = entry_project(
        source,
        "entry.agent.controller",
        ProjectEntrySelectionKind::Agent,
    );
    let error = compile_attached_project(&project, &context)
        .expect_err("Agent operations outside a bound controller require ordinary policy");

    assert!(
        matches!(
            error
                .diagnostics()
                .first()
                .map(super::ProjectCompileDiagnostic::stage),
            Some(ProjectCompileStage::EntryBinding)
        ),
        "the unbound function is rejected by the typed entry-role policy, not selected by body"
    );
    assert!(error.diagnostics().iter().any(|diagnostic| {
        diagnostic
            .diagnostic()
            .code()
            .is_some_and(|code| code.as_str() == "sema.entry.unbound_agent_intrinsic")
    }));
}

#[test]
fn selected_agent_controller_owns_its_intrinsic_call() {
    let source = r"
fn controller() -> Result<Unit, AgentError>
effects { agent.observe }
{
    observe()
    return Ok(())
}

entry agent @entry.agent.controller {
    controller = controller
}
";
    let (project, context) = entry_project(
        source,
        "entry.agent.controller",
        ProjectEntrySelectionKind::Agent,
    );
    let compiled = compile_attached_project(&project, &context)
        .expect("Agent intrinsic inside the exact selected controller compiles");
    assert!(
        compiled
            .analysis_lease()
            .checked_entries()
            .entries()
            .any(|entry| entry.id().public_id().as_str() == "entry.agent.controller")
    );
    let entry = compiled
        .runtime_plan()
        .plan
        .entries()
        .iter()
        .find(|entry| entry.id.public_label().as_str() == "entry.agent.controller")
        .expect("exact selected Agent entry");
    let RuntimeEntryTarget::Controller(controller) = &entry.target else {
        panic!("selected Agent entry retains its exact controller");
    };
    let request = run_controller_to_host_call(&compiled.runtime_plan().plan, controller);
    assert_eq!(request.operation(), "observe");
    assert!(request.args().is_empty());

    let awbc = arcweft_runtime_plan::awbc_lower::AwbcLowerer::for_entry(
        &compiled.runtime_plan().plan,
        &compiled.runtime_plan().dialogue_content_catalog,
        "agent_intrinsic.arcw",
        &entry.id,
    )
    .lower()
    .expect("the host result retains its admitted type through verified AWBC");
    let encoded = awbc.program.encode_canonical().expect("Agent AWBC encodes");
    let program = Arc::new(awbc.program);
    let artifact = arcweft_core::effect::RuntimeArtifactFingerprint::try_from_bytes(
        *blake3::hash(&encoded).as_bytes(),
    )
    .expect("Agent AWBC fingerprint");
    let context = arcweft_core::awbc::vm::VmExecutionContext::for_program(
        artifact,
        compiled
            .view_product()
            .product()
            .admit_awbc_program(Arc::clone(&program))
            .expect("the selected Agent executable retains its compiled View authority"),
    );
    let mut host = arcweft_core::awbc::vm::RejectingVmHost;
    let mut fiber = arcweft_core::awbc::fiber::FiberState::for_entry(
        &program,
        arcweft_core::awbc::schema::AwbcEntryId(0),
        1,
        4096,
    )
    .expect("selected Agent AWBC entry starts");
    let mut host_call = None;
    for _ in 0..128 {
        let output = arcweft_core::awbc::vm::step_with_host_context(
            &program,
            &mut fiber,
            arcweft_core::awbc::vm::VmStepOptions::default(),
            &context,
            &mut host,
        )
        .expect("AWBC controller reaches its host boundary");
        match output.exit {
            arcweft_core::awbc::vm::VmExit::Running => {}
            arcweft_core::awbc::vm::VmExit::Suspended(notice)
                if notice.kind == arcweft_core::awbc::fiber::FiberSuspensionKind::HostCall =>
            {
                let arcweft_core::awbc::fiber::FiberSuspensionReason::HostCall { call, .. } =
                    &fiber.suspension.as_ref().unwrap().reason
                else {
                    panic!("HostCall notice retains its actual HostCall owner")
                };
                host_call = Some(*call);
                break;
            }
            arcweft_core::awbc::vm::VmExit::DialogueResultSelected(value) => {
                panic!("Agent AWBC selected a DialogueLine result: {value:?}")
            }
            exit => panic!("Agent AWBC must suspend for its observe call: {exit:?}"),
        }
    }
    let call = host_call.expect("Agent AWBC reaches observe within the step budget");
    let arcweft_core::awbc::fiber::FiberSuspensionReason::HostCall { args, .. } =
        &fiber.suspension.as_ref().unwrap().reason
    else {
        panic!("observe call arguments remain in their original fiber")
    };
    assert_eq!(
        program.strings[program.host_calls[call.index()].operation.index()],
        "observe"
    );
    assert!(args.is_empty());
}

#[test]
fn selected_agent_controller_lowers_typed_probe_comparison_into_wait_request() {
    let source = r"
signal ready: Watch<bool>

fn controller() -> Result<Unit, AgentError>
effects { agent.observe, agent.wait }
{
    wait(
        all(exists(signal(@signal.ready)), not(signal(@signal.ready).eq(false))),
        timeout = 5s,
        stable_frames = 1u32,
        poll_frames = 1u32,
    )
    return Ok(())
}

entry agent @entry.agent.controller {
    controller = controller
}
";
    let (project, context) = entry_project(
        source,
        "entry.agent.controller",
        ProjectEntrySelectionKind::Agent,
    );
    let compiled = compile_attached_project(&project, &context)
        .expect("typed Agent predicate controller compiles");
    let controller = compiled
        .runtime_plan()
        .plan
        .flows()
        .iter()
        .find(|flow| flow.id.canonical_label().contains("controller"))
        .expect("selected controller flow");
    let request = run_controller_to_host_call(&compiled.runtime_plan().plan, &controller.id);
    assert_eq!(request.operation(), "wait");
    let [predicate] = request.args() else {
        panic!("wait has one positional predicate");
    };
    let RuntimeValue::Agent(RuntimeAgentValue::Predicate(RuntimeAgentPredicate::All {
        predicates,
    })) = predicate.value()
    else {
        panic!("wait request retains the typed conjunction");
    };
    let RuntimeAgentPredicate::Not { predicate } = &predicates.as_slice()[1] else {
        panic!("second predicate retains negation");
    };
    let RuntimeAgentPredicate::Compare { op, value, .. } = predicate.as_ref() else {
        panic!("negation contains the checked probe comparison");
    };
    assert_eq!(*op, RuntimeAgentCompareOp::Eq);
    assert_eq!(value.as_ref(), &RuntimeValue::Bool(false));
}

#[test]
fn selected_agent_controller_lowers_diagnostics_method_into_typed_predicate() {
    let source = r"
fn controller() -> Result<Unit, AgentError>
effects { agent.observe, agent.wait }
{
    wait(diagnostics().has_error(), timeout = 5s)
    return Ok(())
}

entry agent @entry.agent.controller {
    controller = controller
}
";
    let (project, context) = entry_project(
        source,
        "entry.agent.controller",
        ProjectEntrySelectionKind::Agent,
    );
    let compiled = compile_attached_project(&project, &context)
        .expect("typed Agent Diagnostics method controller compiles");
    let controller = compiled
        .runtime_plan()
        .plan
        .flows()
        .iter()
        .find(|flow| flow.id.canonical_label().contains("controller"))
        .expect("selected controller flow");
    let request = run_controller_to_host_call(&compiled.runtime_plan().plan, &controller.id);
    assert_eq!(request.operation(), "wait");
    let [predicate] = request.args() else {
        panic!("wait has one positional predicate");
    };
    assert!(matches!(
        predicate.value(),
        RuntimeValue::Agent(RuntimeAgentValue::Predicate(
            RuntimeAgentPredicate::DiagnosticsHasError
        ))
    ));
}

#[test]
fn each_agent_controller_restarts_evidence_at_its_exact_callable_body() {
    let source = r"
fn first() -> Result<Unit, AgentError>
effects {}
{
    let count: u16 = 1
    Ok(())
}

fn unrelated() -> i64
effects {}
{
    1
}

fn second() -> Result<Unit, AgentError>
effects {}
{
    let count: u64 = 1
    Ok(())
}

entry agent @entry.agent.first {
    controller = first
}

entry agent @entry.agent.second {
    controller = second
}
";
    for (entry_id, expected) in [
        ("entry.agent.first", RuntimeUInt::U16(1)),
        ("entry.agent.second", RuntimeUInt::U64(1)),
    ] {
        let (project, context) = entry_project(source, entry_id, ProjectEntrySelectionKind::Agent);
        let compiled = compile_attached_project(&project, &context)
            .expect("the exact selected ordinary Agent controller compiles");
        let entry = compiled
            .runtime_plan()
            .plan
            .entries()
            .iter()
            .find(|entry| entry.id.public_label().as_str() == entry_id)
            .expect("checked Agent entry exists");
        let RuntimeEntryTarget::Controller(controller) = &entry.target else {
            panic!("Agent entry must target a controller flow");
        };
        let flow = compiled
            .runtime_plan()
            .plan
            .flows()
            .iter()
            .find(|flow| &flow.id == controller)
            .expect("controller flow exists");
        let expr = first_controller_binding(&compiled.runtime_plan().plan, flow.body().ops());
        assert!(matches!(
            expr.kind(),
            RuntimeExprKind::Value(RuntimeValue::UInt(actual)) if actual == &expected
        ));
    }
}

#[test]
fn ordinary_agent_entry_round_trips_and_runs_with_exact_artifact_binding() {
    let source = r"
fn controller() -> Result<Unit, AgentError>
effects {}
{
    Ok(())
}

entry agent @entry.agent.controller {
    controller = controller
}
";
    let (project, context) = entry_project(
        source,
        "entry.agent.controller",
        ProjectEntrySelectionKind::Agent,
    );
    let compiled = compile_attached_project(&project, &context)
        .expect("ordinary Agent entry project compiles");
    let index = checked_project_index(&compiled);
    let artifact = compile_agent_project_bundle(
        &compiled,
        &PublicId::try_new("entry.agent.controller").unwrap(),
        &index,
        agent_target(&index),
        test_runtime_plan_artifact_key(),
    )
    .expect("entry-bound Agent artifact compiles");
    assert!(matches!(
        artifact.bundle.to_json_bytes(),
        Err(
            arcweft_bundle::BundleCodecError::CharacterDialogueAwfbRequired {
                format: arcweft_bundle::BundleFormat::Json,
            }
        )
    ));
    let format = arcweft_bundle::BundleFormat::Awfb;
    let bytes = artifact
        .bundle
        .to_format_bytes(format)
        .expect("bundle encodes");
    let decoded = ArcweftBundle::from_format_slice(format, &bytes).expect("bundle decodes");
    assert_eq!(
        decoded
            .character_dialogue_generation
            .as_ref()
            .unwrap()
            .digest(),
        compiled
            .runtime_plan()
            .character_dialogue_generation
            .as_ref()
            .unwrap()
            .digest(),
    );
    let manifest = decoded.agent.as_ref().expect("final Agent manifest exists");
    assert_eq!(manifest.schema_version, 1);
    assert_eq!(manifest.entry_id.as_str(), "entry.agent.controller");
    assert_eq!(
        manifest.controller_id.as_str(),
        checked_controller_identity(
            &compiled,
            &PublicId::try_new("entry.agent.controller").unwrap()
        )
        .as_str()
    );

    let session = ReplayAgentSession::new(
        AgentSessionInfo {
            session_id: "session.agent-entry-e2e".to_owned(),
            program_hash: manifest.project_binding.program_hash.as_str().to_owned(),
            project_entities: manifest.project_binding.required_entities.clone(),
            project_graph: AgentProjectGraph::default(),
            profile: None,
            capabilities: Vec::new(),
        },
        Vec::new(),
    );
    let mut runner = AgentRunner::new(
        session,
        NullDebugEventSink,
        DisabledRagService,
        RuntimeAgentPolicy::default(),
        AgentRunnerConfig::new(
            SessionId::new("session.agent-entry-e2e").expect("valid session ID"),
        ),
    );
    let report = runner
        .run_controller_bundle(&decoded, AgentControllerRunConfig::default())
        .expect("decoded exact Agent artifact runs");
    assert_eq!(report.exit.returned(), Some(".Ok(...)"));

    let mut tampered = decoded;
    tampered.agent.as_mut().unwrap().entry_binding_hash = StableHash::from_blake3_bytes([9; 32]);
    let tampered_manifest = tampered.agent.as_ref().unwrap();
    let session = ReplayAgentSession::new(
        AgentSessionInfo {
            session_id: "session.agent-entry-e2e".to_owned(),
            program_hash: tampered_manifest
                .project_binding
                .program_hash
                .as_str()
                .to_owned(),
            project_entities: tampered_manifest.project_binding.required_entities.clone(),
            project_graph: AgentProjectGraph::default(),
            profile: None,
            capabilities: Vec::new(),
        },
        Vec::new(),
    );
    let mut runner = AgentRunner::new(
        session,
        NullDebugEventSink,
        DisabledRagService,
        RuntimeAgentPolicy::default(),
        AgentRunnerConfig::new(
            SessionId::new("session.agent-entry-e2e").expect("valid session ID"),
        ),
    );
    assert!(matches!(
        runner.run_controller_bundle(&tampered, AgentControllerRunConfig::default()),
        Err(AgentRunError::AgentArtifactMismatch { .. })
    ));
}

fn test_runtime_plan_artifact_key() -> RuntimePlanArtifactKey {
    RuntimePlanArtifactKey::try_derive(&ArtifactKeyInput {
        compiler_build_id: "compiler-entry-test".to_owned(),
        query: QueryKind::RuntimePlan,
        artifact_kind: QueryKind::RuntimePlan.artifact_kind(),
        target_triple: "native".to_owned(),
        target_features: Vec::new(),
        profile: "debug".to_owned(),
        package: "org.arcweft.compiler-entry".to_owned(),
        logical_item: "runtime-plan".to_owned(),
        source_digest: BuildDigest::of(b"compiler-entry-test-source"),
        dependency_interface_digests: Vec::new(),
        dependency_body_digests: Vec::new(),
        adapter_environment_digest: BuildDigest::of(b"compiler-entry-test-adapter"),
        launch_profile_digest: BuildDigest::ZERO,
        declared_environment_digest: BuildDigest::ZERO,
        format_options_digest: BuildDigest::of(b"compiler-entry-test-options"),
    })
    .expect("typed runtime-plan artifact key")
}

#[test]
fn agent_bundle_reuses_portable_admitted_source_names_without_diagnostic_reconstruction() {
    let source = r"
fn controller() -> Result<Unit, AgentError> effects {} {
    Ok(())
}
entry agent @entry.agent.portable {
    controller = controller
}
";
    let (old_project, _) = entry_project(
        source,
        "entry.agent.portable",
        ProjectEntrySelectionKind::Agent,
    );
    let root = PathBuf::from(std::path::MAIN_SEPARATOR.to_string()).join("private-agent-checkout");
    let path = root.join("controllers/main.arcw");
    let document = Arc::new(
        SourceDocument::try_new(
            old_project.root_module().document().identity().id().clone(),
            SourceName::path(path.display().to_string()),
            source,
        )
        .unwrap(),
    );
    let project = ProjectSources::new(
        root.join("arcw.toml"),
        root,
        old_project.package().clone(),
        old_project.build().clone(),
        Arc::clone(old_project.manifest_document()),
        [ProjectSourceFile::new(
            CanonicalModulePath::crate_root(),
            path.clone(),
            Arc::clone(&document),
            [],
        )],
    )
    .unwrap();
    let world = ProjectSymbolWorldId::try_new(
        CallablePackageId::try_new(project.package().id.as_str()).unwrap(),
        document.identity().id().clone(),
        "portable-agent-test",
    )
    .unwrap();
    let facts = ProjectRegistrationFacts::try_new(
        world,
        vec![Arc::clone(&document)],
        Vec::new(),
        Vec::new(),
        Vec::new(),
    )
    .unwrap();
    let context = ProjectCompilationContext::new(
        Arc::new(TypeCheckEnv::standard()),
        Arc::new(facts),
        Arc::new(arcweft_resource_model::registry::ResourceTypeRegistry::empty()),
        None,
        Some(ProjectEntrySelection::new(
            PublicId::try_new("entry.agent.portable").unwrap(),
            ProjectEntrySelectionKind::Agent,
        )),
    );
    let compiled = compile_attached_project(&project, &context).unwrap();
    let index = checked_project_index(&compiled);
    let artifact = compile_agent_project_bundle(
        &compiled,
        &PublicId::try_new("entry.agent.portable").unwrap(),
        &index,
        agent_target(&index),
        test_runtime_plan_artifact_key(),
    )
    .unwrap();
    assert_eq!(
        artifact.bundle.source_display_name(),
        "controllers/main.arcw"
    );
    assert_eq!(
        artifact.bundle.source_map.documents().len(),
        3,
        "the existing bundle constructor links the two engine-generated sources"
    );
    let product_map = compiled.view_product().product().source_map();
    let authored = product_map
        .try_for_source_identities(&[document.identity()])
        .unwrap();
    assert_eq!(
        authored.documents().len(),
        1,
        "the compiler input remains the exact authored source subset"
    );
    assert_eq!(
        artifact
            .bundle
            .source_map
            .try_for_source_identities(&[document.identity()])
            .unwrap(),
        authored
    );
    assert_eq!(artifact.bundle.source_map, *product_map);
    assert_eq!(product_map.documents().len(), 3);
    assert!(Arc::ptr_eq(
        compiled.analysis_lease().modules()[0]
            .hir()
            .provenance()
            .document(),
        &document
    ));
    assert_eq!(
        document.display_name(),
        &SourceName::path(path.display().to_string())
    );
    let bytes = artifact
        .bundle
        .to_format_bytes(arcweft_bundle::BundleFormat::Awfb)
        .unwrap();
    assert!(
        !bytes
            .windows(b"private-agent-checkout".len())
            .any(|value| value == b"private-agent-checkout")
    );
    let decoded =
        ArcweftBundle::from_format_slice(arcweft_bundle::BundleFormat::Awfb, &bytes).unwrap();
    assert_eq!(decoded.source_map, artifact.bundle.source_map);
    assert_eq!(decoded.source_display_name(), "controllers/main.arcw");
    assert_eq!(decoded.agent.as_ref().unwrap().schema_version, 1);
}
