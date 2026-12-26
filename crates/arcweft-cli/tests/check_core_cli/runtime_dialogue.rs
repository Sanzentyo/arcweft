use super::{CommandOutput, temp_arcw};
use std::{ffi::OsStr, fs, path::Path};

const SOURCE: &str = r"
entry cli @entry.run { goto @flow.run }
pub character alice {}
fn configured() -> CharacterDialogue { @<character.alice>() }
flow run {
    let speaker = configured()
    speaker(id=@say.test.configured)[Ready[p]]
}
";

fn assert_source_dialogue_report(output: &CommandOutput) {
    output.assert_success();
    let report: serde_json::Value = output.json();
    assert_eq!(report["outcome"], "pending");
    let steps = report["steps"].as_array().expect("runtime steps");
    assert_eq!(steps.last().unwrap()["fiber_status"]["kind"], "dialogue");
    let activations = steps
        .iter()
        .flat_map(|step| step["flow_events"].as_array().unwrap())
        .filter(|event| event["kind"] == "dialogue_line")
        .collect::<Vec<_>>();
    let [event] = activations.as_slice() else {
        panic!("one dialogue activation: {report}")
    };
    assert_eq!(event["line"], "say.test.configured");
    let _: arcweft_core::runtime_id::DialogueActivationId =
        serde_json::from_value(event["activation"].clone()).unwrap();
    assert!(event.get("target").is_none());
    assert!(event.get("values").is_none());
    for step in steps {
        assert_eq!(step["diagnostics"], serde_json::json!([]), "{report}");
    }
}

fn build_bundle(source: &Path, bundle: &Path) {
    let output = CommandOutput::run([
        OsStr::new("bundle"),
        source.as_os_str(),
        OsStr::new("--output"),
        bundle.as_os_str(),
        OsStr::new("--json"),
    ])
    .expect("build the real source-owned AWFB");
    output.assert_success();
}

#[test]
fn headless_dialogue_binds_original_generation_for_entry_and_flow_in_every_tier() {
    let source = temp_arcw("dialogue-generation", SOURCE);
    for executor in ["bytecode-vm", "aot", "awbc-product"] {
        for explicit_flow in [false, true] {
            let mut args = vec![
                OsStr::new("run"),
                source.as_os_str(),
                OsStr::new("--executor"),
                OsStr::new(executor),
                OsStr::new("--mode"),
                OsStr::new("drain"),
                OsStr::new("--steps"),
                OsStr::new("2"),
                OsStr::new("--max-ops"),
                OsStr::new("64"),
                OsStr::new("--json"),
            ];
            if explicit_flow {
                args.extend([OsStr::new("--flow"), OsStr::new("run")]);
            } else {
                args.extend([OsStr::new("--entry"), OsStr::new("entry.run")]);
            }
            assert_source_dialogue_report(
                &CommandOutput::run(args).expect("run real headless CLI"),
            );
        }
    }
}

#[test]
fn bundled_dialogue_binds_original_generation_for_report_and_resumable_hosts() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("dialogue.arcw");
    fs::write(&source, SOURCE).unwrap();
    let bundle_path = source.with_extension("awfb");
    build_bundle(&source, &bundle_path);
    let bytes = fs::read(&bundle_path).expect("read source-owned AWFB");
    let bundle = arcweft_bundle::ArcweftBundle::from_awfb_slice_with_resource_types(
        &bytes,
        &arcweft_resource_model::registry::ResourceTypeRegistry::empty(),
    )
    .expect("admitted AWFB");
    let options = arcweft_runtime_host::BundleRunnerOptions {
        entry: Some(
            arcweft_core::plan::EntryRuntimeId::from_source_entity_body("entry.run").unwrap(),
        ),
        steps: 2,
        max_ops: 64,
        ..arcweft_runtime_host::BundleRunnerOptions::default()
    };
    let report = arcweft_runtime_host::run_bundle_with_native_adapters(&bundle, &options, &[])
        .expect("bundle report host binds its producer");
    assert_eq!(
        report.outcome,
        arcweft_core::engine::FlowRunOutcome::Pending
    );
    let observed = |steps: &[arcweft_runtime_host::bundle_runner::BundleRunnerStepSummary]| {
        assert!(matches!(
            steps.last().unwrap().fiber_status,
            arcweft_core::engine::FlowStepState::Dialogue
        ));
        assert!(steps.iter().all(|step| step.diagnostics.is_empty()));
        let activations = steps
            .iter()
            .flat_map(|step| &step.flow_events)
            .filter_map(|event| match event {
                arcweft_core::plan::FlowEvent::DialogueLine {
                    activation, line, ..
                } => {
                    assert_eq!(line.public_label().as_str(), "say.test.configured");
                    Some(*activation)
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        let [activation] = activations.as_slice() else {
            panic!("one dialogue activation")
        };
        *activation
    };
    let mut session = arcweft_runtime_host::BundleRunnerSession::with_adapter_installer(
        &bundle,
        &options,
        |_, builder| Ok(builder),
    )
    .expect("resumable host binds its producer");
    while session.step().expect("step admitted bundle").is_some() {}
    assert_eq!(observed(session.steps()), observed(&report.steps));
    let owner = arcweft_core::task::RuntimeProgramOwner::Awbc(
        bundle.admit_runtime_program().unwrap().program_arc(),
    );
    let mut missing_declaration = bundle.clone();
    missing_declaration.character_dialogue_generation = None;
    assert!(matches!(
        missing_declaration.admit_character_dialogue_runtime(owner),
        Err(arcweft_bundle::BundleCodecError::InvalidCharacterDialogueGeneration { .. })
    ));
}
